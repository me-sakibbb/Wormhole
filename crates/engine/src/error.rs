use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid address: {0}")]
    Url(String),
    #[error("could not connect to {host}: {source}")]
    Connect { host: String, source: io::Error },
    #[error("network error: {0}")]
    Network(String),
    #[error("server answered HTTP {0}")]
    Status(u16),
    #[error("This site allows only a few requests per link, and this link is used up. Get a new link and try again; Wormhole will use one connection for this site from now on.")]
    LinkUsedUp,
    #[error("too many redirects")]
    Redirects,
    #[error("server sent an invalid reply: {0}")]
    Protocol(String),
    #[error("the file changed on the server during the download")]
    Changed,
    /// The partial file is kept.
    #[error("the link no longer leads to this file")]
    NotTheFile,
    #[error("not enough disk space: need {need} bytes, {free} free")]
    NoSpace { need: u64, free: u64 },
    #[error("disk error: {0}")]
    Disk(#[from] io::Error),
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    Checksum { expected: String, actual: String },
    /// The server asks to come back after this time.
    #[error("server answered HTTP {0}")]
    Busy(u16, std::time::Duration),
    #[error("the security certificate of {host} is not valid: {why}")]
    Certificate { host: String, why: String },
    /// Not a file to save; see `Options::identify`.
    #[error("the address leads to something other than a file")]
    LeadsTo(crate::identify::Lead),
    /// A known cause, and a full sentence for the user.
    #[error("{1}")]
    Known(Cause, String),
    /// Already a full sentence for the user.
    #[error("{0}")]
    Other(String),
    #[error("cancelled")]
    Cancelled,
}

/// Causes that the user can do something about, or that need no second try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The site shows this only to people who are logged in.
    Login,
    /// The address leads to a web page.
    WebPage,
    Protected,
    /// yt-dlp, Deno or ffmpeg is missing.
    Tools,
    Live,
    /// The site or the stream cannot be read.
    Unreadable,
    /// The page has several videos to choose from.
    Several,
    /// No one shares the torrent at the moment.
    NoPeers,
    BadTorrent,
    /// The file came from a form, which must not be sent again without the user.
    Form,
}

impl Error {
    /// Whether trying the same download again could plausibly work.
    pub fn is_transient(&self) -> bool {
        match self {
            Error::Connect { .. } | Error::Network(_) | Error::Changed | Error::Busy(..) | Error::Known(Cause::NoPeers, _) => true,
            Error::Status(s) => matches!(s, 401 | 403 | 408 | 410 | 425 | 429 | 500..=599),
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
