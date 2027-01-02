//! Says what went wrong in words that help, and what the user can do about it.
use crate::Kind;
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::time::Duration;
use wormhole_engine::{Cause, Error};

/// Buttons the app shows beside a problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Retry,
    /// Open the page the download came from, and continue with the link clicked there.
    NewLink,
    /// Open the page to log in.
    Login,
    /// Keep the web page that came instead of a file.
    SavePage,
    InstallTools,
    /// Change to a version of yt-dlp that is newer than its last release.
    NewestTools,
    /// Show the list of videos on the page.
    ChooseVideos,
    ChooseFolder,
    /// Let the browser download it.
    Browser,
    Report,
}
use Action::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    /// Stays the same in every version, for tests and reports.
    pub code: String,
    pub title: String,
    pub detail: String,
    pub actions: Vec<Action>,
}

fn p(code: &str, title: &str, detail: impl Into<String>, actions: &[Action]) -> Problem {
    Problem::new(code, title, detail, actions)
}

impl Problem {
    pub fn new(code: &str, title: &str, detail: impl Into<String>, actions: &[Action]) -> Self {
        Self { code: code.into(), title: title.into(), detail: detail.into(), actions: actions.to_vec() }
    }

    pub fn text(&self) -> String {
        if self.detail.is_empty() { format!("{}.", self.title) } else { format!("{}. {}", self.title, self.detail) }
    }

    /// A pasted address that the site refuses from the start.
    pub fn refused() -> Self {
        let why = "It may need a login, have expired, or be open only to browsers. Open it in your browser and start the download there.";
        p("refused", "The site refuses this address", why, &[Browser, Retry, Report])
    }

    /// `page` tells whether the page that the download came from is known.
    pub fn of(e: &Error, kind: Kind, page: bool) -> Self {
        // A new link is only of use for a plain file; the others look their links up again.
        let link = if page && kind == Kind::File { NewLink } else { Browser };
        match e {
            Error::NotTheFile | Error::Status(403 | 410) => p(
                "link_expired",
                "The link no longer works",
                "The site refuses it, probably because it has expired or needs a login. What has arrived so far is kept.",
                &[link, Retry, Report],
            ),
            Error::LinkUsedUp => p("link_used_up", "This link is used up", "The site allows only a few requests per link. Get a new link; Wormhole will use one connection for this site from now on.", &[link, Report]),
            Error::Status(401) => p("login", "The site asks for a login", "Log in on the site in your browser, then start the download there again.", &[link, Retry]),
            Error::Status(404) => p("not_found", "The file is no longer there", "The server does not know this address.", &[link, Retry]),
            Error::Status(429) | Error::Busy(429, _) => p("busy", "The site is refusing more downloads for now", "It allows only a certain number in a given time.", &[Retry, link]),
            Error::Status(s @ 500..) | Error::Busy(s, _) => p("server", "The site has a problem of its own", format!("It answered with error {s}. Trying again later usually helps."), &[Retry, Report]),
            Error::Status(s) => p("refused", "The site refused the download", format!("It answered with error {s}."), &[Retry, link, Report]),
            Error::Connect { host, source } => match source.raw_os_error() {
                // Host not found, try again, no data.
                Some(11001 | 11002 | 11004) => p("no_such_site", "The site could not be found", format!("There is no server called {host}, or your DNS service does not answer."), &[Retry, Report]),
                _ => p("unreachable", "The site does not answer", format!("No connection to {host} was possible ({source})."), &[Retry, link, Report]),
            },
            Error::Certificate { host, why } => p(
                "certificate",
                "The connection to the site is not secure",
                format!("The security certificate of {host} {why}. Somebody could be altering the download, so Wormhole does not accept it. Check the date and time of this PC."),
                &[Retry, Browser],
            ),
            Error::Network(why) => p("network", "The connection broke off", format!("Several tries did not help ({why})."), &[Retry, Report]),
            Error::NoSpace { need, free } => p("disk_full", "There is not enough room on the drive", format!("{} more are needed, and {} are free.", size(*need), size(*free)), &[ChooseFolder, Retry]),
            Error::Disk(e) => Self::disk(e),
            Error::Checksum { .. } => p("checksum", "The file is damaged", "Its checksum is not the expected one, so Wormhole deleted it. Either the checksum belongs to another version, or the file was altered on the way.", &[Retry, Report]),
            Error::Changed => p("changed", "The file keeps changing on the server", "", &[Retry, Report]),
            Error::Redirects => p("redirects", "The site sends the download round in circles", "This often means that it needs a login.", &[link, Retry, Report]),
            Error::Url(why) => p("address", "The address is not valid", why.as_str(), &[Report]),
            Error::Protocol(why) => p("protocol", "The server sent an answer that makes no sense", why.as_str(), &[Retry, link, Report]),
            Error::Known(cause, text) => match cause {
                Cause::Login => p("login", "This needs a login", text.as_str(), &[Login, Retry]),
                Cause::WebPage => p("web_page", "This is a web page, not a file", text.as_str(), &[Browser, SavePage, Report]),
                Cause::Protected => p("protected", "This is copy-protected", text.as_str(), &[]),
                Cause::Tools => p("tools", "The video tools are missing", text.as_str(), &[InstallTools, Retry, Browser, SavePage]),
                Cause::Live => p("live", "This is a live broadcast", text.as_str(), &[Retry]),
                Cause::Unreadable => p("unreadable", "No video could be read from this address", text.as_str(), &[Retry, Browser, Report]),
                Cause::Several => p("several", "This page has several videos", text.as_str(), &[ChooseVideos]),
                Cause::NoPeers => p("no_peers", "Nobody is sharing this torrent right now", "It can only be downloaded while somebody else has it open. Try again later.", &[Retry]),
                Cause::Form => p("form", "This file came from a form", "Sending a form twice could repeat an order or a payment, so start the download again on the page.", &[link]),
                Cause::BadTorrent => p("bad_torrent", "This torrent cannot be used", text.as_str(), &[Report]),
            },
            Error::LeadsTo(_) => p("web_page", "This is a web page, not a file", "", &[Browser, SavePage]),
            Error::Other(text) => p("other", "The download failed", text.as_str(), &[Retry, Report]),
            Error::Cancelled => p("cancelled", "The download was stopped", "", &[Retry]),
        }
    }

    fn disk(e: &std::io::Error) -> Self {
        let again = &[ChooseFolder, Retry, Report];
        match (e.kind(), e.raw_os_error()) {
            (ErrorKind::StorageFull, _) => p("disk_full", "The drive is full", "Make some room or choose another folder. What has arrived so far is kept.", &[Retry, ChooseFolder]),
            (ErrorKind::PermissionDenied, _) => p("no_permission", "Wormhole may not write to this folder", "Windows, a virus scanner or another program prevents it. \"Controlled folder access\" in Windows Security is a common reason.", again),
            // File too large for FAT32.
            (ErrorKind::FileTooLarge, _) | (_, Some(223)) => p("too_big", "This drive cannot hold files over 4 GB", "It uses the old FAT32 format. Choose a folder on another drive.", &[ChooseFolder]),
            (ErrorKind::ReadOnlyFilesystem, _) => p("read_only", "This drive is write-protected", "", again),
            // Path, device or network share missing; not ready; removed; disconnected.
            (ErrorKind::NotFound, _) | (_, Some(3 | 15 | 21 | 53 | 55 | 64 | 67 | 433 | 1006 | 1167)) => p("drive_gone", "The folder or its drive is no longer there", "Connect the drive again or choose another folder.", again),
            _ => p("disk", "Windows could not save the file", e.to_string(), again),
        }
    }
}

fn size(n: u64) -> String {
    if n >= 1_000_000_000 { format!("{:.1} GB", n as f64 / 1e9) } else { format!("{} MB", n.div_ceil(1_000_000)) }
}

/// How long to wait before each further try, and how long to go on altogether.
pub const PATIENCE: [Duration; 5] = [Duration::from_secs(30), Duration::from_secs(120), Duration::from_secs(300), Duration::from_secs(900), Duration::from_secs(1800)];
pub const GIVE_UP: Duration = Duration::from_secs(86_400);
/// Tries for a download that has never received anything; the address may simply be wrong.
const FEW: u32 = 3;

/// What to do about a failure once the engine has given up. None if waiting would not help.
pub fn wait(e: &Error, online: bool, begun: bool, tries: u32, patience: &[Duration]) -> Option<(Duration, Problem)> {
    if !e.is_transient() || matches!(e, Error::Status(401 | 403 | 410) | Error::Changed) {
        return None;
    }
    let steps = patience[(tries as usize).min(patience.len() - 1)];
    if !online {
        let p = Problem::new("offline", "Waiting for the internet", "The download continues by itself once this PC is connected again.", &[Retry]);
        return Some((Duration::MAX, p));
    }
    let lost = matches!(e, Error::Connect { .. } | Error::Network(_));
    if !begun && (lost || tries >= FEW) {
        return None;
    }
    let after = match e {
        Error::Busy(_, asked) => steps.max(*asked),
        _ => steps,
    };
    let why = Problem::of(e, Kind::File, false);
    Some((after, Problem { title: format!("{}, so Wormhole will try again", why.title), actions: vec![Retry], ..why }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_errors_are_told_apart() {
        let code = |n| Problem::of(&Error::Disk(std::io::Error::from_raw_os_error(n)), Kind::File, false).code;
        #[cfg(windows)]
        assert_eq!([112, 5, 3, 1167, 223, 19, 1117].map(code), ["disk_full", "no_permission", "drive_gone", "drive_gone", "too_big", "read_only", "disk"]);
        #[cfg(not(windows))]
        let _ = code;
    }

    #[test]
    fn waits_only_when_that_can_help() {
        let broken = || Error::Network("x".into());
        let w = |e: &Error, online, begun, tries| wait(e, online, begun, tries, &PATIENCE).map(|w| w.0);
        assert_eq!(w(&broken(), true, true, 0), Some(PATIENCE[0]));
        assert_eq!(w(&broken(), true, true, 99), Some(PATIENCE[4]));
        assert_eq!(w(&broken(), true, false, 0), None, "a wrong address fails at once");
        assert_eq!(w(&broken(), false, false, 0), Some(Duration::MAX));
        assert_eq!(w(&Error::Status(503), true, false, 0), Some(PATIENCE[0]));
        assert_eq!(w(&Error::Status(503), true, false, 3), None);
        assert_eq!(w(&Error::Busy(429, Duration::from_secs(600)), true, false, 0), Some(Duration::from_secs(600)));
        for e in [Error::Status(403), Error::Status(404), Error::NotTheFile, Error::Redirects] {
            assert_eq!(w(&e, true, true, 0), None);
        }
    }
}
