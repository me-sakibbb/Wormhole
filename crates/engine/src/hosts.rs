//! Remembers how many connections worked best for each server.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

fn file() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_DATA_HOME"))?;
    Some(PathBuf::from(base).join("Wormhole").join("servers.json"))
}

fn read() -> BTreeMap<String, usize> {
    file().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn recall(host: &str) -> Option<usize> {
    let _guard = LOCK.lock().unwrap();
    read().get(host).copied()
}

pub fn remember(host: &str, connections: usize) {
    let _guard = LOCK.lock().unwrap();
    let Some(path) = file() else { return };
    let mut all = read();
    if all.insert(host.into(), connections) == Some(connections) {
        return;
    }
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let tmp = path.with_extension("tmp");
    if serde_json::to_vec_pretty(&all).is_ok_and(|b| std::fs::write(&tmp, b).is_ok()) {
        let _ = std::fs::rename(tmp, path);
    }
}
