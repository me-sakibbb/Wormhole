//! Says what the app would find at an address, without downloading it. For `scripts/sites.py`.
use url::Url;
use wormhole_engine::connection::header_map;
use wormhole_engine::identify::{self, Lead};
use wormhole_engine::{Error, probe::probe};
use wormhole_media::{Kind, menu, tools};

async fn look(address: &str) -> Result<String, Error> {
    let mut url = Url::parse(address).map_err(|e| Error::Url(e.to_string()))?;
    let mut kind = Kind::of(&url);
    if matches!(kind, Kind::File | Kind::Torrent) {
        let mut p = probe(&url, &header_map(&[]), 0, &[]).await?;
        let mime = identify::plain(p.mime.as_deref());
        let start = match identify::worth_a_look(&mime, p.len) {
            true => p.body.next().await.and_then(Result::ok).unwrap_or_default(),
            false => Default::default(),
        };
        kind = match identify::lead(&mime, &p.url, &start, false) {
            Some(Lead::Stream) => Kind::Stream,
            Some(Lead::Torrent) => return Ok(format!("torrent {}", p.name)),
            Some(Lead::Page) => Kind::Video,
            None => return Ok(format!("file {} ({}, {} bytes)", p.name, mime, p.len.map_or("?".into(), |l| l.to_string()))),
        };
        if kind == Kind::Stream {
            url = p.url;
        }
    }
    let m = menu(url.as_str(), &[], &[], kind, None, &tools::find(&tools::default_dir())).await?;
    Ok(match m.entries.len() {
        0 => format!("video {:?}, {} qualities, {} subtitles", m.title, m.qualities.len(), m.subtitles.len()),
        n => format!("list {:?} of {n}", m.title),
    })
}

#[tokio::main]
async fn main() {
    let address = std::env::args().nth(1).expect("an address");
    match look(&address).await {
        Ok(what) => println!("{what}"),
        Err(e) => {
            println!("{e}");
            std::process::exit(1);
        }
    }
}
