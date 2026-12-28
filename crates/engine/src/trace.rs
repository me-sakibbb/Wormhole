//! Shows where the time of a download goes. Set WORMHOLE_TRACE to the moment to count from,
//! in seconds since 1970, and every step is printed with its time.
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn mark(what: impl FnOnce() -> String) {
    static FROM: OnceLock<Option<f64>> = OnceLock::new();
    let from = FROM.get_or_init(|| std::env::var("WORMHOLE_TRACE").ok()?.parse().ok());
    if let Some(from) = from {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        eprintln!("{:8.3}  {}", now - from, what());
    }
}
