//! Hands out pieces of the file and moves work from slow connections to free ones.
use crate::rangeset::RangeSet;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

pub const MIN_CHUNK: u64 = 1 << 20;
const ALIGN: u64 = 1 << 16;
/// Below this a split costs more in round trips than it saves.
const MIN_STEAL: u64 = 256 << 10;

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
            finished,
        }
    }

    fn activate(inner: &mut Inner, start: u64, end: u64, twinned: bool) -> Arc<Seg> {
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
        Some(Self::activate(&mut i, s, cut, false))
    }

    /// Picks the most useful work for a free connection that runs at `speed`.
    pub fn next(&self, speed: u64, target: usize) -> Option<Arc<Seg>> {
        let mut i = self.inner.lock().unwrap();
        let i = &mut *i;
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
            let chunk = chunk.max(MIN_CHUNK).min(self.tuning.max_chunk.max(ALIGN));
            let mut cut = (s + chunk).next_multiple_of(ALIGN);
            if cut >= e || (e - cut < chunk / 2 && e - s <= self.tuning.max_chunk) {
                cut = e;
            } else {
                i.pending.push((cut, e));
            }
            return Some(Self::activate(i, s, cut, false));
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
        let victim = i
            .active
            .values()
            .filter(|s| !s.twinned.load(Relaxed) && s.left() > 0)
            .max_by(|a, b| eta(a).total_cmp(&eta(b)))?
            .clone();
        let (pos, end, left) = (victim.pos(), victim.end(), victim.left());
        let time = eta(&victim);

        if self.tuning.steal && left >= 2 * MIN_STEAL && time > 0.4 {
            // Split so both sides should finish together.
            let theirs = pace(&victim);
            let keep = (left as f64 * (theirs / (theirs + mine)).clamp(0.05, 0.95)) as u64;
            let mid = (pos + keep).next_multiple_of(ALIGN);
            if mid < end {
                victim.end.store(mid, Relaxed);
                return Some(Self::activate(i, mid, end, false));
            }
        }
        if self.tuning.hedge && time > 0.4 && victim.started.elapsed().as_millis() > 300 {
            victim.twinned.store(true, Relaxed);
            return Some(Self::activate(i, pos, end, true));
        }
        None
    }

    /// The first reply runs to the end of the file, so its connection can carry on
    /// into the next unassigned piece without a new request.
    pub fn extend(&self, seg: &Seg, read_through: bool) -> bool {
        let mut i = self.inner.lock().unwrap();
        if seg.twinned.load(Relaxed) {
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
        if !self.tuning.recycle || speeds.len() < 4 {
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
        let t = Tuning { steal: true, hedge: true, recycle: true, max_chunk: 256 << 20 };
        Sched::new(len, RangeSet::default(), t)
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
