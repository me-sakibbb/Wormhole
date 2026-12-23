//! Hashes the file while it downloads, following the finished front part.
use crate::sched::Sched;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread::JoinHandle;
use std::time::Duration;

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn hash_file(path: &Path) -> io::Result<String> {
    let (mut f, mut hash, mut buf) = (File::open(path)?, Sha256::new(), vec![0; 1 << 20]);
    loop {
        match f.read(&mut buf)? {
            0 => return Ok(hex(&hash.finalize())),
            n => hash.update(&buf[..n]),
        }
    }
}

pub struct Follower {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Option<String>>,
}

impl Follower {
    pub fn start(path: &Path, sched: Arc<Sched>, len: u64) -> io::Result<Self> {
        let mut f = File::open(path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            let (mut hash, mut buf, mut at) = (Sha256::new(), vec![0; 1 << 20], 0u64);
            while at < len {
                let ready = sched.front();
                if ready <= at {
                    if stopped.load(Relaxed) {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                let n = (ready - at).min(buf.len() as u64) as usize;
                f.read_exact(&mut buf[..n]).ok()?;
                hash.update(&buf[..n]);
                at += n as u64;
            }
            Some(hex(&hash.finalize()))
        });
        Ok(Self { stop, thread })
    }

    /// The hash, if the whole file has arrived.
    pub fn finish(self) -> Option<String> {
        self.stop.store(true, Relaxed);
        self.thread.join().ok().flatten()
    }
}
