//! A shared speed limit that can change while downloads run.
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct Limiter {
    /// Bytes per second; 0 means unlimited.
    rate: AtomicU64,
    next: Mutex<Option<Instant>>,
}

impl Limiter {
    pub fn set(&self, bytes_per_second: u64) {
        self.rate.store(bytes_per_second, Relaxed);
        *self.next.lock().unwrap() = None;
    }

    pub fn rate(&self) -> u64 {
        self.rate.load(Relaxed)
    }

    pub async fn take(&self, bytes: usize) {
        let rate = self.rate.load(Relaxed);
        if rate == 0 {
            return;
        }
        let wait = {
            let now = Instant::now();
            let mut next = self.next.lock().unwrap();
            let at = next.unwrap_or(now).max(now) + Duration::from_secs_f64(bytes as f64 / rate as f64);
            *next = Some(at);
            at - now
        };
        // Short waits, so a changed limit takes effect soon.
        tokio::time::sleep(wait.min(Duration::from_secs(5))).await;
    }
}
