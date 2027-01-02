//! Records live HLS broadcasts until they end or the user has enough.
//!
//! Each new part is added to a file at once, so a crash costs a few seconds at most. After a
//! pause, or where adverts change the format, a new file begins; `mux` puts them together.
use crate::hls::{self, Names};
use crate::segments::{self, Input, Missing, Rules};
use crate::{Piece, Segment, Work, known, playlist};
use hyper::header::HeaderMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use url::Url;
use wormhole_engine::{Cause, Error, Progress, Result, log};

/// Parts fetched before the progress is saved.
const BATCH: usize = 40;
/// How long a broadcast may be unreachable before it counts as over.
const LOST: Duration = Duration::from_secs(60);
/// How long expired links are tried before asking for new ones.
const RENEW: Duration = Duration::from_secs(5);
/// The same if the connection itself is gone. The list then waits and continues later.
const OFFLINE: Duration = Duration::from_secs(20);

/// One playlist to follow.
#[derive(Debug, Clone)]
pub struct Feed {
    /// The same on several servers.
    pub places: Vec<Url>,
    pub names: Names,
    pub sound: bool,
    pub headers: HeaderMap,
    pub site: Url,
    /// What was already listed while finding out that it is live.
    pub seen: Option<hls::Media>,
    /// Somebody can look up new links when these stop working.
    pub renewable: bool,
}

#[derive(Serialize, Deserialize, Clone)]
struct Recorded {
    name: String,
    /// Session, stretch of the broadcast, and change of the format within it.
    place: (u64, u64, u64),
    bytes: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    session: u64,
    next: Option<u64>,
    files: Vec<Recorded>,
    seconds: f64,
    missing: Vec<Missing>,
}

fn state_path(folder: &Path, feed: usize) -> PathBuf {
    folder.join(format!("live-{feed}.json"))
}

impl Saved {
    fn load(folder: &Path, feed: usize) -> Self {
        fs::read(state_path(folder, feed)).ok().and_then(|s| serde_json::from_slice(&s).ok()).unwrap_or_default()
    }

    fn save(&self, folder: &Path, feed: usize) -> Result<()> {
        let tmp = folder.join(format!("live-{feed}.tmp"));
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(self).expect("plain data"))?;
        f.sync_all()?;
        drop(f);
        Ok(fs::rename(tmp, state_path(folder, feed))?)
    }

    fn size(&self) -> u64 {
        self.files.iter().map(|f| f.bytes).sum()
    }

    /// Adds finished parts to the file they belong to. The state is saved only after the data.
    fn add(&mut self, folder: &Path, feed: usize, place: (u64, u64, u64), from: &Path) -> Result<()> {
        if self.files.last().is_none_or(|f| f.place != place) {
            self.files.push(Recorded { name: format!("live-{feed}-{}", self.files.len()), place, bytes: 0 });
        }
        let last = self.files.last_mut().expect("just added");
        let mut to = fs::OpenOptions::new().create(true).truncate(false).write(true).open(folder.join(&last.name))?;
        // A crash may have left more than was recorded.
        to.set_len(last.bytes)?;
        std::io::Seek::seek(&mut to, std::io::SeekFrom::End(0))?;
        last.bytes += std::io::copy(&mut fs::File::open(from)?, &mut to)?;
        to.sync_data()?;
        Ok(())
    }
}

/// Whether an earlier run has already recorded something.
pub fn begun(folder: &Path) -> bool {
    size(folder) > 0
}

pub fn size(folder: &Path) -> u64 {
    (0..2).map(|i| Saved::load(folder, i).size()).sum()
}

/// Totals of all feeds, for the progress.
#[derive(Default)]
struct Sums {
    done: AtomicU64,
    received: AtomicU64,
    connections: AtomicUsize,
}

/// Follows all feeds to the end. What was recorded stays in the folder if this is cancelled.
pub async fn record(work: &Work, feeds: &[Feed]) -> Result<(Vec<Piece>, segments::Fetched, Option<String>)> {
    let sums = Sums::default();
    let (a, b) = match feeds {
        [a] => (follow(work, 0, a, &sums).await?, None),
        [a, b] => tokio::try_join!(follow(work, 0, a, &sums), async { follow(work, 1, b, &sums).await.map(Some) })?,
        _ => return Err(known(Cause::Unreadable, "The broadcast has an unknown form.")),
    };
    let sound = |i: usize| feeds[i].sound;
    let note = a.1.clone();
    Ok(pieces(&work.folder, [Some((a.0, sound(0))), b.map(|b| (b.0, sound(1)))].into_iter().flatten().collect(), sums.received.load(Relaxed), note))
}

/// What earlier runs recorded, for when the broadcast is gone.
pub fn recorded(folder: &Path) -> (Vec<Piece>, segments::Fetched, Option<String>) {
    let all: Vec<_> = (0..2).map(|i| Saved::load(folder, i)).collect();
    let all = all.into_iter().enumerate().filter(|(_, s)| !s.files.is_empty()).map(|(i, s)| (s, i == 1)).collect();
    pieces(folder, all, 0, Some("The broadcast is no longer there, so this is what was recorded before.".into()))
}

fn pieces(folder: &Path, all: Vec<(Saved, bool)>, received: u64, note: Option<String>) -> (Vec<Piece>, segments::Fetched, Option<String>) {
    let places: BTreeSet<_> = all.iter().flat_map(|(s, _)| &s.files).map(|f| f.place).collect();
    let (mut out, mut fetched) = (Vec::new(), segments::Fetched { received, ..Default::default() });
    for (s, sound) in all {
        for f in s.files.iter().filter(|f| f.bytes > 0) {
            let stretch = places.iter().position(|p| *p == f.place).unwrap_or(0);
            out.push(Piece { stretch, sound, path: folder.join(&f.name) });
        }
        fetched.missing.extend(s.missing);
    }
    (out, fetched, note)
}

async fn follow(work: &Work, number: usize, feed: &Feed, sums: &Sums) -> Result<(Saved, Option<String>)> {
    let folder = &work.folder;
    let mut saved = Saved::load(folder, number);
    saved.session += 1;
    saved.save(folder, number)?;
    sums.done.fetch_add(saved.size(), Relaxed);
    let (mut places, mut names) = (feed.places.clone(), feed.names.clone());
    let (mut lost, mut seen): (Option<Instant>, _) = (None, feed.seen.clone());
    let (mut turn, mut chosen) = (0, false);
    // Changes of the format inside one stretch.
    let (mut change, mut format) = (0, None);
    loop {
        report(work, sums);
        let url = places[turn % places.len()].clone();
        let load = async {
            if let Some(m) = seen.take() {
                return Ok(hls::Playlist::Media(m));
            }
            let (text, base) = playlist(&url, &feed.site, &feed.headers).await?;
            hls::parse(&text, &base, &work.job.choice, &names)
        };
        let list = tokio::select! {
            l = load => l,
            _ = work.job.finish.cancelled() => return Ok((saved, None)),
            _ = work.cancel.cancelled() => return Err(Error::Cancelled),
        };
        let problem = match list {
            Ok(hls::Playlist::Master { video, audio, names: n }) if !chosen => {
                places = if video.is_empty() { audio } else { video };
                names = n;
                chosen = true;
                continue;
            }
            Ok(hls::Playlist::Master { .. }) => return Err(known(Cause::Unreadable, "The stream's playlists refer to each other.")),
            Ok(hls::Playlist::Media(m)) => {
                let (ended, target) = (m.ended, m.target.clamp(1.0, 30.0));
                let first = m.parts.first().map(|p| p.sequence);
                let last = m.parts.last().map(|p| p.sequence);
                if let (Some(next), Some(first), Some(last)) = (saved.next, first, last) {
                    if last + 1 < next {
                        // It counts from the beginning again, so it is a new broadcast.
                        (saved.session, saved.next) = (saved.session + 1, None);
                    } else if first > next {
                        let seconds = (first - next) as f64 * target;
                        // Time spent on pause is no gap that needs mentioning.
                        if saved.files.last().is_some_and(|f| f.place.0 == saved.session) {
                            saved.missing.push(Missing::at(saved.seconds, seconds));
                        }
                        saved.next = Some(first);
                    }
                }
                let fresh: Vec<_> = m.parts.into_iter().filter(|p| saved.next.is_none_or(|n| p.sequence >= n)).collect();
                let any = fresh.last().map(|p| p.segment.seconds);
                let mut problem = None;
                let mut rest = &fresh[..];
                while let Some(one) = rest.first() {
                    let like = |p: &hls::Part| (p.stretch, p.map.as_ref().map(|m| (m.url.clone(), m.range)));
                    let kind = like(one);
                    let n = rest.iter().take(BATCH).take_while(|p| like(p) == kind).count();
                    let (batch, after) = rest.split_at(n);
                    if format.as_ref() != Some(&kind) {
                        change = if format.as_ref().is_some_and(|f| f.0 == kind.0) { change + 1 } else { 0 };
                        format = Some(kind);
                    }
                    let place = (saved.session, one.stretch, change);
                    let real = batch.iter().any(|p| !p.segment.gap);
                    let begins = saved.files.last().is_none_or(|f| f.place != place);
                    let segments: Vec<Segment> = one.map.iter().filter(|_| begins).cloned().chain(batch.iter().map(|p| p.segment.clone())).collect();
                    match get(work, number, feed, segments, saved.seconds, sums).await {
                        // Nothing has ever come, so this is no gap but a stream that does not work.
                        Ok(Some(got)) if real && saved.size() == 0 && got.1.len() >= batch.len() => {
                            problem = Some(Error::Status(404));
                            break;
                        }
                        Ok(Some(got)) => {
                            saved.add(folder, number, place, &got.0)?;
                            saved.missing.extend(got.1);
                            saved.seconds += batch.iter().map(|p| p.segment.seconds).sum::<f64>();
                            saved.next = batch.last().map(|p| p.sequence + 1);
                            saved.save(folder, number)?;
                            report(work, sums);
                            lost = None;
                        }
                        Ok(None) => return Ok((saved, None)),
                        Err(e) => {
                            problem = Some(e);
                            break;
                        }
                    }
                    rest = after;
                }
                let Some(e) = problem else {
                    if ended {
                        return Ok((saved, None));
                    }
                    lost = None;
                    // New parts come at this pace. If there was none yet, look again sooner.
                    let wait = any.filter(|s| *s > 0.0).unwrap_or(target / 2.0).clamp(0.5, 15.0);
                    if pause(work, Duration::from_secs_f64(wait)).await? { continue } else { return Ok((saved, None)) }
                };
                e
            }
            Err(e) => e,
        };
        if matches!(problem, Error::Cancelled | Error::Disk(_) | Error::NoSpace { .. }) {
            return Err(problem);
        }
        let since = *lost.get_or_insert_with(Instant::now);
        let offline = matches!(problem, Error::Network(_) | Error::Connect { .. });
        if offline && since.elapsed() > OFFLINE {
            return Err(problem);
        }
        if feed.renewable && matches!(problem, Error::Status(401 | 403 | 404 | 410)) && since.elapsed() > RENEW {
            return Err(problem);
        }
        if !offline && (since.elapsed() > LOST || saved.files.is_empty() && !problem.is_transient()) {
            if saved.files.is_empty() {
                return Err(problem);
            }
            log::note(format!("the broadcast broke off: {problem}"));
            return Ok((saved, Some("The broadcast broke off, and this is what was recorded until then.".into())));
        }
        turn += 1;
        if !pause(work, Duration::from_secs(2)).await? {
            return Ok((saved, None));
        }
    }
}

/// False once the user has enough.
async fn pause(work: &Work, time: Duration) -> Result<bool> {
    tokio::select! {
        _ = tokio::time::sleep(time) => Ok(true),
        _ = work.job.finish.cancelled() => Ok(false),
        _ = work.cancel.cancelled() => Err(Error::Cancelled),
    }
}

fn report(work: &Work, sums: &Sums) {
    work.progress.send_replace(Progress {
        name: work.name.clone(),
        done: sums.done.load(Relaxed),
        received: sums.received.load(Relaxed),
        connections: sums.connections.load(Relaxed),
        live: true,
        ..Default::default()
    });
}

/// Fetches parts into one file. None if the user has enough and they did not come in time.
async fn get(work: &Work, number: usize, feed: &Feed, parts: Vec<Segment>, begins: f64, sums: &Sums) -> Result<Option<(PathBuf, Vec<Missing>)>> {
    // A folder of its own, because `fetch` keeps a record in it.
    let folder = work.folder.join(format!("next-{number}"));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder)?;
    let file = folder.join("parts");
    let input = Input { file: file.clone(), segments: parts, headers: feed.headers.clone(), site: feed.site.clone(), sound: feed.sound, begins };
    let stop: CancellationToken = work.cancel.child_token();
    let before = AtomicU64::new(0);
    let fetch = segments::fetch(vec![input], work.opts.clone(), Rules { reload: None, may_miss: 1.0 }, &stop, |p| {
        sums.received.fetch_add(p.received - before.swap(p.received, Relaxed), Relaxed);
        sums.connections.store(p.connections, Relaxed);
        report(work, sums);
    });
    let enough = async {
        work.job.finish.cancelled().await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    };
    let got = tokio::select! {
        r = fetch => r?,
        _ = enough => return Ok(None),
    };
    sums.received.fetch_add(got.received - before.load(Relaxed).min(got.received), Relaxed);
    sums.done.fetch_add(fs::metadata(&file)?.len(), Relaxed);
    sums.connections.store(0, Relaxed);
    Ok(Some((file, got.missing)))
}

/// Chooses what to follow if only the address of the broadcast is known.
pub fn feed(url: Url, sound: bool, headers: HeaderMap) -> Feed {
    Feed { places: vec![url.clone()], names: Names::new(), sound, headers, site: url, seen: None, renewable: true }
}
