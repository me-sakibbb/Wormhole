//! The speed of a download over its whole life, in a fixed amount of space.
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use wormhole_engine::Progress;

/// Must be even, because neighbours are merged in pairs when it is full.
const MOST: usize = 240;
const FIRST_STEP: f64 = 0.25;

/// Bytes received in each equal share of the time. Pauses are left out.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Speeds {
    /// Seconds each entry covers. Doubles whenever there is no room left.
    step: f64,
    /// Seconds of the last entry that have passed.
    used: f64,
    bytes: Vec<f64>,
}

/// What the graph shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpeedGraph {
    pub seconds: f64,
    /// Bytes per second, at equal distances.
    pub speeds: Vec<u64>,
    pub average: u64,
}

impl Default for Speeds {
    fn default() -> Self {
        Self { step: FIRST_STEP, used: 0.0, bytes: vec![] }
    }
}

impl Speeds {
    pub fn add(&mut self, seconds: f64, bytes: u64) {
        let rate = bytes as f64 / seconds.max(1e-3);
        let mut left = seconds.max(1e-3);
        while left > 1e-9 {
            if self.bytes.is_empty() || self.used >= self.step - 1e-9 {
                if self.bytes.len() == MOST {
                    self.bytes = self.bytes.chunks(2).map(|c| c.iter().sum()).collect();
                    self.step *= 2.0;
                }
                self.bytes.push(0.0);
                self.used = 0.0;
            }
            let part = left.min(self.step - self.used);
            *self.bytes.last_mut().unwrap() += rate * part;
            self.used += part;
            left -= part;
        }
    }

    /// Drops the silence at the end, while the file was checked or joined.
    fn trim(&mut self) {
        while self.bytes.last() == Some(&0.0) {
            self.bytes.pop();
            self.used = self.step;
        }
    }

    pub fn graph(&self) -> Option<SpeedGraph> {
        let (last, whole) = self.bytes.split_last()?;
        let seconds = whole.len() as f64 * self.step + self.used;
        let total: f64 = self.bytes.iter().sum();
        let mut speeds: Vec<u64> = whole.iter().map(|b| (b / self.step) as u64).collect();
        // A moment is too short to judge a speed by.
        if whole.is_empty() || self.used >= self.step / 2.0 {
            speeds.push((last / self.used) as u64);
        }
        Some(SpeedGraph { seconds, speeds, average: (total / seconds) as u64 })
    }
}

/// Follows one run of a download.
pub struct Recorder {
    pub speeds: Speeds,
    progress: watch::Receiver<Progress>,
    received: u64,
    at: Instant,
}

impl Recorder {
    pub fn new(speeds: Speeds, progress: watch::Receiver<Progress>) -> Self {
        Self { speeds, progress, received: 0, at: Instant::now() }
    }

    fn note(&mut self, received: u64) {
        let now = Instant::now();
        // Finding the file is not part of downloading it.
        if received > 0 {
            self.speeds.add((now - self.at).as_secs_f64(), received.saturating_sub(self.received));
        }
        self.received = received;
        self.at = now;
    }

    /// Records until dropped.
    pub async fn follow(&mut self) {
        loop {
            // Without news for a second, nothing has arrived.
            let news = tokio::time::timeout(Duration::from_secs(1), self.progress.changed()).await;
            if matches!(news, Ok(Err(_))) {
                return std::future::pending().await;
            }
            if news.is_err() || self.at.elapsed() >= Duration::from_millis(50) {
                let received = self.progress.borrow_and_update().received;
                self.note(received);
            }
        }
    }

    /// `received` is the final figure, if the download succeeded.
    pub fn finish(mut self, received: Option<u64>) -> Speeds {
        let last = self.progress.borrow().received;
        let received = received.unwrap_or(last).max(self.received);
        if received > self.received {
            self.note(received);
        }
        self.speeds.trim();
        self.speeds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_downloads_keep_their_total_in_little_space() {
        let mut s = Speeds::default();
        for i in 0..100_000 {
            s.add(0.1, if i < 50_000 { 100 } else { 300 });
        }
        let g = s.graph().unwrap();
        assert!(g.speeds.len() <= MOST && g.speeds.len() >= MOST / 2);
        assert!((g.seconds - 10_000.0).abs() < 1.0, "{}", g.seconds);
        assert!((1_999..=2_001).contains(&g.average), "{}", g.average);
        assert!((999..=1_001).contains(&g.speeds[1]) && (2_999..=3_001).contains(&g.speeds[g.speeds.len() - 2]));
    }

    #[test]
    fn stalls_show_but_the_quiet_end_does_not() {
        let mut s = Speeds::default();
        for (seconds, bytes) in [(0.25, 100), (0.5, 0), (0.25, 100), (3.0, 0)] {
            s.add(seconds, bytes);
        }
        s.trim();
        assert_eq!(s.graph().unwrap(), SpeedGraph { seconds: 1.0, speeds: vec![400, 0, 0, 400], average: 200 });
        assert_eq!(Speeds::default().graph(), None);
    }
}
