//! How the browser extension reaches the app.
//!
//! Browsers frame each message as a 32-bit length followed by JSON. The pipe uses the
//! same framing, so the relay between them never has to understand the messages.
#![cfg(windows)]

mod register;
mod security;

pub use register::{EXTENSION_ID, HOST_NAME, register};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read, Write};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

/// Browsers reject replies above 1 MiB; requests are links and headers, so far smaller.
const MAX: usize = 1 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    /// Protocol version, so old extensions keep working after an update.
    pub v: u32,
    pub id: u64,
    #[serde(flatten)]
    pub body: Body,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Body {
    Ping,
    /// Take over a browser download, if the app can fetch the same file. Files from forms have a
    /// name of their own, so that versions which cannot send forms refuse them.
    #[serde(alias = "form")]
    Capture {
        url: String,
        #[serde(default)]
        headers: Vec<(String, String)>,
        name: Option<String>,
        /// What the browser was told, to detect login pages served in place of the file.
        size: Option<u64>,
        mime: Option<String>,
        /// The web page that the download came from.
        #[serde(default)]
        page: Option<String>,
        /// What a form sent to get the file.
        #[serde(default)]
        form: Option<Form>,
    },
    /// Add links the user picked.
    Add { links: Vec<Link> },
    Show,
    /// List the qualities and subtitles of a video.
    Options { link: Link },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Form {
    #[serde(rename = "type")]
    pub mime: String,
    /// One character for each byte, as JSON has no bytes.
    pub data: String,
}

impl Form {
    pub fn bytes(&self) -> Option<Vec<u8>> {
        self.data.chars().map(|c| u8::try_from(c).ok()).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// The login for a video page, as the browser describes it.
    #[serde(default)]
    pub cookies: serde_json::Value,
    /// "file", "stream", "video" or "torrent"; worked out from the address if missing.
    pub kind: Option<String>,
    pub name: Option<String>,
    /// Quality and subtitles, as the app understands them.
    #[serde(default)]
    pub pick: Option<serde_json::Value>,
    #[serde(default)]
    pub page: Option<String>,
    /// The text of a stream's playlist that has no address of its own.
    #[serde(default)]
    pub playlist: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Reply {
    pub id: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<serde_json::Value>,
}

fn too_big() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "message too large")
}

pub fn read_frame(r: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX {
        return Err(too_big());
    }
    let mut data = vec![0; len];
    r.read_exact(&mut data)?;
    Ok(data)
}

pub fn write_frame(w: &mut impl Write, data: &[u8]) -> io::Result<()> {
    if data.len() > MAX {
        return Err(too_big());
    }
    // One write, so replies from different threads cannot interleave.
    let mut out = (data.len() as u32).to_ne_bytes().to_vec();
    out.extend_from_slice(data);
    w.write_all(&out)?;
    w.flush()
}

/// Separate for each Windows account. Tests set a different name.
pub fn pipe_name() -> io::Result<String> {
    let suffix = std::env::var("WORMHOLE_PIPE").unwrap_or_default();
    Ok(format!(r"\\.\pipe\wormhole{suffix}-{}", security::user_sid()?))
}

/// Connects to the running app, refusing a pipe that another account created.
pub fn connect() -> io::Result<File> {
    let pipe = File::options().read(true).write(true).open(pipe_name()?)?;
    security::check_owner(&pipe)?;
    Ok(pipe)
}

fn listen(first: bool) -> io::Result<NamedPipeServer> {
    let mut security = security::OnlyThisUser::new()?;
    let mut options = ServerOptions::new();
    options.first_pipe_instance(first).reject_remote_clients(true);
    // SAFETY: the attributes are valid and outlive the call.
    unsafe { options.create_with_security_attributes_raw(pipe_name()?, security.as_ptr()) }
}

/// Answers requests until the process ends.
pub async fn serve<F, R>(handle: F) -> io::Result<()>
where
    F: Fn(Message) -> R + Clone + Send + Sync + 'static,
    R: Future<Output = Reply> + Send,
{
    let mut pipe = listen(true)?;
    loop {
        pipe.connect().await?;
        let mut client = std::mem::replace(&mut pipe, listen(false)?);
        let handle = handle.clone();
        tokio::spawn(async move {
            let _: io::Result<()> = async {
                let len = client.read_u32_le().await? as usize;
                if len > MAX {
                    return Err(too_big());
                }
                let mut data = vec![0; len];
                client.read_exact(&mut data).await?;
                let reply = match serde_json::from_slice::<Message>(&data) {
                    Ok(m) => handle(m).await,
                    Err(e) => {
                        // Keep the id so the extension can match the failure to its request.
                        let v: serde_json::Value = serde_json::from_slice(&data).unwrap_or_default();
                        Reply { id: v["id"].as_u64().unwrap_or(0), ok: false, error: Some(e.to_string()), menu: None }
                    }
                };
                let out = serde_json::to_vec(&reply)?;
                client.write_u32_le(out.len() as u32).await?;
                client.write_all(&out).await?;
                client.flush().await?;
                // Closing early could discard the reply, so wait for the other side.
                let _ = client.read_u8().await;
                Ok(())
            }
            .await;
        });
    }
}
