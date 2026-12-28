//! Hands out pieces of the file and moves work from slow connections to free ones.
use crate::rangeset::RangeSet;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub const MIN_CHUNK: u64 = 1 << 20;
const ALIGN: u64 = 1 << 16;
/// Below this a split costs more in round trips than it saves.
const MIN_STEAL: u64 = 256 << 10;
/// On a full line, small last pieces finish close together, so none has to be cut.
const LAST_CHUNK: u64 = 256 << 10;

/// So many connections are only opened when the line has room for more.
const CROWD: usize = 64;

/// Whether the user's own line is the limit. On a full line a byte sent twice, or sent
/// and dropped, costs time, and idle connections cost nothing.
const OPEN: u8 = 0;
const FULL: u8 = 1;
/// Full before, but the connections still busy cannot fill it; one more may help.
const SAGGING: u8 = 2;

/// A piece being downloaded by one connection.
pub struct Seg {
    pub id: u64,
    pub start: u64,
    pos: AtomicU64,
    end: AtomicU64,
    pub cancel: CancellationToken,
    /// Measured bytes per second.
    speed: AtomicU64,
    last_pos: AtomicU64,
    started: Instant,
    last_move: Mutex<Instant>,
    /// Another connection is downloading the same bytes.
    twinned: AtomicBool,
    /// The reply runs to the end of the file, so it is cut in any case and taking from it is free.
    open_ended: bool,
}

impl Seg {
    pub fn pos(&self) -> u64 {
        self.pos.load(Relaxed)
    }
    pub fn end(&self) -> u64 {
        self.end.load(Relaxed)
    }
    pub fn advance(&self, n: u64) {
        self.pos.fetch_add(n, Relaxed);
    }
    pub fn left(&self) -> u64 {
        self.end().saturating_sub(self.pos())
    }
    pub fn speed(&self) -> u64 {
        self.speed.load(Relaxed)
    }
}

pub struct Tuning {
    pub steal: bool,
    pub hedge: bool,
    pub recycle: bool,
    pub thrifty: bool,
    /// Seconds that a request costs before its data arrives. If known, work is shared out in
    /// finer pieces, so that all connections finish together.
    pub request_cost: Option<f64>,
    pub max_chunk: u64,
}

struct Inner {
    pending: Vec<(u64, u64)>,
    active: HashMap<u64, Arc<Seg>>,
    done: RangeSet,
    next_id: u64,
}

pub struct Sched {
    len: u64,
    tuning: Tuning,
    inner: Mutex<Inner>,
    line: AtomicU8,
    /// When a reply was last cut on a full line.
    last_cut: Mutex<Option<Instant>>,
    /// Signals that work was put back.
    pub returned: tokio::sync::Notify,
    pub finished: CancellationToken,
}

impl Sched {
    pub fn new(len: u64, done: RangeSet, tuning: Tuning) -> Self {
        let mut pending = done.missing(0, len);
        pending.reverse(); // Popped from the back, so the lowest offset goes first.
        let finished = CancellationToken::new();
        if done.total() >= len {
            finished.cancel();
        }
        Self {
            len,
            tuning,
            inner: Mutex::new(Inner { pending, active: HashMap::new(), done, next_id: 0 }),
            line: AtomicU8::new(OPEN),
            last_cut: Mutex::default(),
            returned: Default::default(),
            finished,
        }
    }

    /// Reports the speed of the line, if it is known to be the limit, and the current total.
    pub fn set_line(&self, full: Option<f64>, now: f64) {
        // A cut wastes data, which lowers the speed for a while. Taking that for a sign that
        // more cuts are needed would make it worse each time.
        let settled = self.last_cut.lock().unwrap().is_none_or(|t| t.elapsed() > Duration::from_millis(800));
        let state = match full.filter(|_| self.tuning.thrifty) {
            None => OPEN,
            Some(rate) if now < rate * 0.9 && settled => SAGGING,
            Some(_) => FULL,
        };
        self.line.store(state, Relaxed);
        if state != OPEN {
            self.cut_open_ended();
        }
    }

    /// The first reply has to be cut at some point, which wastes whatever is under way. That is
    /// least while many connections share the line, so do it well before the end.
    fn cut_open_ended(&self) {
        let i = &mut *self.inner.lock().unwrap();
        // With nothing left to hand out, `next` takes from it as needed.
        if i.pending.is_empty() {
            return;
        }
        let Some(s) = i.active.values().find(|s| s.open_ended && s.speed() > 0) else { return };
        // Far enough ahead that the connection cannot get there meanwhile.
        let (cut, end) = ((s.pos() + s.speed().max(MIN_CHUNK)).next_multiple_of(ALIGN), s.end());
        if cut + MIN_CHUNK < end {
            s.end.store(cut, Relaxed);
            *self.last_cut.lock().unwrap() = Some(Instant::now());
            i.pending.push((cut, end));
            i.pending.sort_unstable_by(|a, b| b.cmp(a));
        }
    }

    pub fn line_full(&self) -> bool {
        self.line.load(Relaxed) != OPEN
    }

    fn activate(inner: &mut Inner, start: u64, end: u64, twinned: bool, open_ended: bool) -> Arc<Seg> {
        inner.next_id += 1;
        let now = Instant::now();
        let seg = Arc::new(Seg {
            id: inner.next_id,
            start,
            pos: AtomicU64::new(start),
            end: AtomicU64::new(end),
            cancel: CancellationToken::new(),
            speed: AtomicU64::new(0),
            last_pos: AtomicU64::new(start),
            started: now,
            last_move: Mutex::new(now),
            twinned: AtomicBool::new(twinned),
            open_ended,
        });
        inner.active.insert(seg.id, seg.clone());
        seg
    }

    /// The first connection's share. It already has an open-ended reply, so it gets
    /// a large piece that others may later take from.
    pub fn first(&self, want: u64) -> Option<Arc<Seg>> {
        let mut i = self.inner.lock().unwrap();
        let (s, e) = i.pending.pop()?;
        let cut = s.saturating_add(want).min(e - 1).next_multiple_of(ALIGN).min(e);
        if cut < e {
            i.pending.push((cut, e));
        }
        Some(Self::activate(&mut i, s, cut, false, true))
    }

    /// With nothing left to hand out, gives back most of a piece that is far larger than its
    /// share. Halving it again and again would take as many steps as there are connections.
    fn share_out(&self, i: &mut Inner, target: usize) {
        if self.tuning.request_cost.is_none() || !self.tuning.steal || self.line_full() {
            return;
        }
        let none_left = i.pending.is_empty();
        // The open-ended reply is cut in any case. Doing that before the many others get their
        // pieces spares them a second request.
        if !none_left && target < CROWD {
            return;
        }
        let waiting: u64 = i.pending.iter().map(|(a, b)| b - a).sum();
        let share = (waiting + i.active.values().map(|s| s.left()).sum::<u64>()) / target.max(1) as u64;
        let largest = i.active.values().filter(|s| !s.twinned.load(Relaxed) && (none_left || s.open_ended)).max_by_key(|s| s.left());
        if let Some(s) = largest.filter(|s| s.speed() > 0 && s.left() > 4 * share.max(MIN_CHUNK)) {
            // Far enough ahead that the connection cannot get there meanwhile.
            let (cut, end) = ((s.pos() + share.max(MIN_CHUNK).max(s.speed() / 4)).next_multiple_of(ALIGN), s.end());
            if cut + MIN_CHUNK < end {
                s.end.store(cut, Relaxed);
                i.pending.push((cut, end));
                i.pending.sort_unstable_by(|a, b| b.cmp(a));
            }
        }
    }

    /// Picks the most useful work for a free connection that runs at `speed`.
    pub fn next(&self, speed: u64, target: usize) -> Option<Arc<Seg>> {
        let mut i = self.inner.lock().unwrap();
        let i = &mut *i;
        self.share_out(i, target);
        while let Some((s, e)) = i.pending.pop() {
            let mut gaps = i.done.missing(s, e);
            if gaps.is_empty() {
                continue;
            }
            gaps.reverse();
            let (s, e) = gaps.pop().unwrap();
            i.pending.extend(gaps);
            let left: u64 = e - s + i.pending.iter().map(|(a, b)| b - a).sum::<u64>();
            let share = left / (2 * target as u64).max(1);
            let chunk = if speed > 0 { (speed * 5).min(share) } else { share.min(16 << 20) };
            let least = if self.line_full() {
                LAST_CHUNK
            } else if self.tuning.request_cost.is_some() {
                // One equal piece for each connection still waiting for one.
                (left / target.saturating_sub(i.active.len()).max(1) as u64).clamp(LAST_CHUNK, MIN_CHUNK)
            } else if self.tuning.thrifty && i.active.values().all(|s| s.speed() == 0) {
                // The start of a small file: equal parts for all who still wait for one, so that
                // nobody has to begin by cutting another's.
                (left / target.saturating_sub(i.active.len()).max(1) as u64).clamp(LAST_CHUNK, MIN_CHUNK)
            } else {
                MIN_CHUNK
            };
            let chunk = chunk.max(least).min(self.tuning.max_chunk.max(ALIGN));
            let mut cut = (s + chunk).next_multiple_of(ALIGN);
            if cut >= e || (e - cut < chunk / 2 && e - s <= self.tuning.max_chunk) {
                cut = e;
            } else {
                i.pending.push((cut, e));
            }
            return Some(Self::activate(i, s, cut, false, false));
        }

        // Nothing unassigned: help whichever piece will finish last.
        let known: Vec<u64> = i.active.values().map(|s| s.speed()).filter(|&s| s > 0).collect();
        let average = known.iter().sum::<u64>() / known.len().max(1) as u64;
        let mine = if speed > 0 { speed } else { average }.max(1) as f64;
        // A connection that has only just started has no reading yet; assume it is typical.
        let pace = |s: &Seg| match s.speed() {
            0 if s.started.elapsed().as_millis() < 1500 => mine,
            v => v.max(average / 20).max(1) as f64,
        };
        let eta = |s: &Seg| s.left() as f64 / pace(s);
        let line = self.line.load(Relaxed);
        let stalled = |s: &Seg| s.speed() <= average / 20 && s.started.elapsed().as_millis() >= 1500;
        let victim = i
            .active
            .values()
            .filter(|s| !s.twinned.load(Relaxed) && s.left() > 0)
            .filter(|s| line != FULL || s.open_ended || stalled(s))
            // Before anything is measured, there is no telling who needs help.
            .filter(|s| !self.tuning.thrifty || !known.is_empty() || s.open_ended || stalled(s))
            .max_by(|a, b| eta(a).total_cmp(&eta(b)))?
            .clone();
        let (pos, end, left) = (victim.pos(), victim.end(), victim.left());
        let time = eta(&victim);
        let worthwhile = self.tuning.request_cost.map_or(0.4, |c| (3.0 * c).clamp(0.1, 0.4));

        // On a slow connection even a small piece takes long, and `time` accounts for that.
        let least = if self.tuning.request_cost.is_some() { 2 * ALIGN } else { 2 * MIN_STEAL };
        if self.tuning.steal && left >= least && time > worthwhile {
            // Split so both sides should finish together.
            let theirs = pace(&victim);
            let keep = (left as f64 * (theirs / (theirs + mine)).clamp(0.05, 0.95)) as u64;
            let mid = (pos + keep).next_multiple_of(ALIGN);
            if mid < end {
                if line == SAGGING {
                    self.line.store(FULL, Relaxed);
                    *self.last_cut.lock().unwrap() = Some(Instant::now());
                }
                victim.end.store(mid, Relaxed);
                return Some(Self::activate(i, mid, end, false, false));
            }
        }
        // A copy only helps if it arrives first; between equals it just takes speed away.
        let worth = !self.tuning.thrifty || stalled(&victim) || (line == OPEN && mine >= 2.0 * pace(&victim));
        if self.tuning.hedge && worth && time > 0.4 && victim.started.elapsed().as_millis() > 300 {
            victim.twinned.store(true, Relaxed);
            return Some(Self::activate(i, pos, end, true, false));
        }
        None
    }

    /// The first reply runs to the end of the file, so its connection can carry on
    /// into the next unassigned piece without a new request.
    pub fn extend(&self, seg: &Seg, read_through: bool) -> bool {
        let mut i = self.inner.lock().unwrap();
        if seg.twinned.load(Relaxed) || (self.line_full() && !read_through) {
            return false;
        }
        let pos = seg.pos();
        let Some(at) = i.pending.iter().rposition(|&(s, _)| s == pos || (read_through && s >= pos)) else {
            return false;
        };
        let (_, e) = i.pending.remove(at);
        seg.end.store(e, Relaxed);
        true
    }

    /// A connection stopped working on `seg`; anything unread goes back in the queue.
    pub fn release(&self, seg: &Seg) {
        let mut i = self.inner.lock().unwrap();
        if i.active.remove(&seg.id).is_none() {
            return;
        }
        let (pos, end) = (seg.pos(), seg.end());
        if pos < end {
            i.pending.push((pos, end));
            i.pending.sort_unstable_by(|a, b| b.cmp(a));
            self.returned.notify_one();
        } else if seg.twinned.load(Relaxed) {
            // Whoever finishes first stops the duplicate.
            for other in i.active.values() {
                if other.twinned.load(Relaxed) && other.end() == end {
                    other.cancel.cancel();
                }
            }
        }
    }

    /// Data for this range is safely in the file.
    pub fn mark_done(&self, start: u64, end: u64) {
        let mut i = self.inner.lock().unwrap();
        i.done.insert(start, end.min(self.len));
        if i.done.total() >= self.len {
            self.finished.cancel();
        }
    }

    pub fn done(&self) -> RangeSet {
        self.inner.lock().unwrap().done.clone()
    }

    /// How far the file is complete from its beginning.
    pub fn front(&self) -> u64 {
        self.inner.lock().unwrap().done.missing(0, self.len).first().map_or(self.len, |g| g.0)
    }

    pub fn done_bytes(&self) -> u64 {
        self.inner.lock().unwrap().done.total()
    }

    pub fn active(&self) -> Vec<Arc<Seg>> {
        self.inner.lock().unwrap().active.values().cloned().collect()
    }

    /// Updates speeds, and stops connections that have stalled or lag far behind.
    pub fn tick(&self, now: Instant, dt: f64) {
        let i = self.inner.lock().unwrap();
        let mut speeds = Vec::new();
        for s in i.active.values() {
            let pos = s.pos();
            let moved = pos - s.last_pos.swap(pos, Relaxed);
            let sample = moved as f64 / dt.max(0.001);
            let old = s.speed() as f64;
            let new = if old == 0.0 { sample } else { old + (sample - old) * (1.0 - (-dt / 0.7).exp()) };
            s.speed.store(new as u64, Relaxed);
            let mut last = s.last_move.lock().unwrap();
            if moved > 0 {
                *last = now;
            } else if now.saturating_duration_since(*last).as_secs() >= 10 {
                s.cancel.cancel();
            }
            speeds.push(new as u64);
        }
        if !self.tuning.recycle || speeds.len() < 4 || self.line_full() {
            return;
        }
        speeds.sort_unstable();
        let median = speeds[speeds.len() / 2];
        let slow = i.active.values().find(|s| {
            now.saturating_duration_since(s.started).as_secs() >= 5
                && s.speed() < median * 3 / 10
                && s.left() / s.speed().max(1) > 3
        });
        if let Some(s) = slow {
            s.cancel.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sched(len: u64) -> Sched {
        let t = Tuning { steal: true, hedge: true, recycle: true, thrifty: true, request_cost: None, max_chunk: 256 << 20 };
        Sched::new(len, RangeSet::default(), t)
    }

    #[test]
    fn many_connections_share_one_large_piece_at_once() {
        let mut s = sched(100 << 20);
        s.tuning.request_cost = Some(0.01);
        let first = s.first(100 << 20).unwrap();
        first.advance(2 << 20);
        first.speed.store(2_500_000, Relaxed);
        let mut parts: Vec<_> = (0..127).map_while(|_| s.next(0, 128)).collect();
        assert!(parts.len() >= 95, "{}", parts.len());
        parts.push(first);
        assert!(parts.iter().all(|p| p.left() <= 2 << 20), "{:?}", parts.iter().map(|p| p.left()).max());
        parts.sort_by_key(|p| p.pos());
        assert_eq!(parts.iter().map(|p| p.left()).sum::<u64>(), 98 << 20);
        assert!(parts.windows(2).all(|w| w[0].end() == w[1].pos()), "overlap or gap");
    }

    #[test]
    fn hands_out_every_byte_once() {
        let s = sched(100 << 20);
        let first = s.first(25 << 20).unwrap();
        first.advance(first.left());
        s.release(&first);
        s.mark_done(first.start, first.end());
        while let Some(p) = s.next(1 << 20, 8) {
            assert_eq!(p.pos(), p.start);
            p.advance(p.left());
            s.release(&p);
            assert!(s.done().missing(p.start, p.end()) == vec![(p.start, p.end())], "overlap");
            s.mark_done(p.start, p.end());
        }
        assert!(s.finished.is_cancelled());
    }

    #[test]
    fn steals_in_proportion_to_speed() {
        let s = sched(64 << 20);
        let slow = s.first(64 << 20).unwrap();
        slow.speed.store(1 << 20, Relaxed);
        let got = s.next(3 << 20, 2).unwrap();
        assert_eq!(slow.end(), got.start);
        assert_eq!(got.end(), 64 << 20);
        assert_eq!(slow.left(), 16 << 20);
    }

    /// A long piece with a bounded reply, and nothing left to hand out.
    fn last_piece(speed: u64) -> (Sched, Arc<Seg>) {
        let s = sched(16 << 20);
        let first = s.first(1 << 20).unwrap();
        let last = s.next(0, 1).unwrap();
        first.advance(first.left());
        s.release(&first);
        last.speed.store(speed, Relaxed);
        while s.inner.lock().unwrap().pending.pop().is_some() {}
        (s, last)
    }

    #[test]
    fn a_full_line_is_left_alone_until_it_sags() {
        let (s, last) = last_piece(1 << 20);
        let end = last.end();
        s.set_line(Some(10e6), 9.9e6);
        assert!(s.next(1 << 20, 2).is_none());
        assert_eq!(last.end(), end);
        s.set_line(Some(10e6), 5e6);
        assert!(s.next(1 << 20, 2).is_some(), "too few connections to fill the line");
        assert!(last.end() < end);
        // One at a time, and the waste of that cut must not lead to the next.
        s.set_line(Some(10e6), 5e6);
        assert!(s.next(1 << 20, 3).is_none());
    }

    #[test]
    fn a_stalled_connection_gets_help_even_on_a_full_line() {
        let (s, last) = last_piece(0);
        let end = last.end();
        s.set_line(Some(10e6), 10e6);
        assert!(s.next(1 << 20, 2).is_none());
        std::thread::sleep(Duration::from_millis(1600));
        assert_eq!(s.next(1 << 20, 2).unwrap().end(), end);
    }

    #[test]
    fn equals_do_not_copy_each_other() {
        let s = sched(500 << 10);
        let a = s.first(500 << 10).unwrap();
        a.speed.store(100_000, Relaxed);
        std::thread::sleep(Duration::from_millis(320));
        assert!(s.next(110_000, 2).is_none());
        assert!(s.next(250_000, 2).is_some());
    }

    #[test]
    fn a_full_line_ends_the_open_reply_early() {
        let s = sched(100 << 20);
        let first = s.first(25 << 20).unwrap();
        first.advance(5 << 20);
        first.speed.store(1 << 20, Relaxed);
        s.set_line(Some(10e6), 10e6);
        assert_eq!(first.end(), 6 << 20);
        first.advance(first.left());
        assert!(!s.extend(&first, false), "it would grow into one long piece again");
        s.release(&first);
        assert_eq!(s.next(0, 16).unwrap().start, 6 << 20);
    }

    #[test]
    fn a_small_file_is_shared_out_equally() {
        let s = sched(20 << 20);
        let _first = s.first(5 << 20).unwrap();
        let parts: Vec<u64> = (0..31).map(|_| s.next(0, 32).unwrap().left()).collect();
        assert_eq!(parts.iter().sum::<u64>(), 15 << 20);
        assert!(parts.iter().max().unwrap() < &(2 * parts.iter().min().unwrap()), "{parts:?}");
    }

    #[test]
    fn failed_work_is_requeued() {
        let s = sched(8 << 20);
        let a = s.first(8 << 20).unwrap();
        a.advance(1000);
        s.release(&a);
        let b = s.next(0, 1).unwrap();
        assert_eq!(b.start, 1000);
    }

    #[test]
    fn hedge_winner_stops_the_other() {
        let s = sched(200 << 10);
        let a = s.first(200 << 10).unwrap();
        a.speed.store(1000, Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(320));
        let b = s.next(1 << 20, 2).unwrap();
        assert_eq!((b.start, b.end()), (0, 200 << 10));
        b.advance(b.left());
        s.release(&b);
        assert!(a.cancel.is_cancelled());
    }
}
