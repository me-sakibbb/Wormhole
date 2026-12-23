//! Started by the browser. Passes messages between it and the app.
use std::fs::File;
use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;
use wormhole_ipc::{connect, read_frame, write_frame};

const DETACHED_PROCESS: u32 = 8;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Starts the app hidden. It must outlive the browser, which may group its helpers.
fn launch() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let Some(app) = std::env::current_exe().ok().map(|p| p.with_file_name("wormhole-app.exe")) else { return };
        for flags in [DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB, DETACHED_PROCESS] {
            if std::process::Command::new(&app).arg("--hidden").creation_flags(flags).spawn().is_ok() {
                return;
            }
        }
    });
}

fn reach_app() -> io::Result<File> {
    let mut last = None;
    for _ in 0..50 {
        match connect() {
            Ok(p) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Err(e),
            Err(e) => {
                if e.kind() == io::ErrorKind::NotFound {
                    launch();
                }
                last = Some(e);
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    Err(last.unwrap())
}

fn relay(request: &[u8]) -> io::Result<Vec<u8>> {
    let mut pipe = reach_app()?;
    write_frame(&mut pipe, request)?;
    read_frame(&mut pipe)
}

fn main() {
    // Rust's stdin and stdout are already binary on Windows.
    let out = Arc::new(Mutex::new(io::stdout()));
    let mut input = io::stdin().lock();
    let mut jobs = Vec::new();
    while let Ok(request) = read_frame(&mut input) {
        let out = out.clone();
        jobs.push(std::thread::spawn(move || {
            let reply = relay(&request).unwrap_or_else(|e| {
                let v: serde_json::Value = serde_json::from_slice(&request).unwrap_or_default();
                let error = format!("Wormhole is not running: {e}");
                serde_json::json!({ "id": v["id"], "ok": false, "error": error }).to_string().into_bytes()
            });
            let mut out = out.lock().unwrap();
            let _ = write_frame(&mut *out, &reply);
            let _ = out.flush();
        }));
        jobs.retain(|j| !j.is_finished());
    }
    for j in jobs {
        let _ = j.join();
    }
}
