//! Tells the user about new versions and installs them.
use crate::{Res, notify};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager as _, State};
use wormhole_core::update::{self, Source, Update};
use wormhole_core::{CancellationToken, Manager};

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Updates {
    found: Mutex<Option<Update>>,
    /// Holds the version whose window the user has already closed.
    seen: PathBuf,
    folder: PathBuf,
    installing: Mutex<Option<CancellationToken>>,
}

/// What the page shows. The popup opens by itself only once per version.
#[derive(Clone, Serialize)]
pub struct Offer {
    #[serde(flatten)]
    update: Update,
    popup: bool,
}

impl Updates {
    pub fn new(data: &Path) -> Self {
        Self { found: Mutex::default(), seen: data.join("update-seen.txt"), folder: data.join("update"), installing: Mutex::default() }
    }

    fn offer(&self) -> Option<Offer> {
        let update = self.found.lock().unwrap().clone()?;
        let popup = std::fs::read_to_string(&self.seen).unwrap_or_default() != update.version;
        Some(Offer { update, popup })
    }
}

/// Tests can name another list of releases, whose files must come from the same place.
fn source() -> Source {
    match std::env::var("WORMHOLE_UPDATES") {
        Ok(base) => Source { list: format!("{base}/releases.json"), files: format!("{base}/") },
        Err(_) => Source::default(),
    }
}

async fn look(app: &AppHandle) -> Res<Option<Offer>> {
    let found = update::check(&source(), VERSION).await?;
    let updates = app.state::<Updates>();
    *updates.found.lock().unwrap() = found;
    let offer = updates.offer();
    let _ = app.emit("update", &offer);
    Ok(offer)
}

/// Looks shortly after the start and then every few hours.
pub async fn watch(app: AppHandle, m: Manager) {
    // The installer of the last update is no longer needed.
    let _ = std::fs::remove_dir_all(&app.state::<Updates>().folder);
    let mut told = String::new();
    tokio::time::sleep(Duration::from_secs(5)).await;
    loop {
        let mut wait = Duration::from_secs(6 * 3600);
        if m.settings().check_updates {
            match look(&app).await {
                Ok(Some(o)) if o.popup && o.update.version != told => {
                    told = o.update.version;
                    notify(&app, &format!("Wormhole {told} is available"), "Open Wormhole to see what is new and to update.");
                }
                Ok(_) => {}
                Err(_) => wait = Duration::from_secs(600), // Probably offline.
            }
        }
        tokio::time::sleep(wait).await;
    }
}

#[tauri::command]
pub fn update(updates: State<Updates>) -> Option<Offer> {
    updates.offer()
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> Res<Option<Offer>> {
    look(&app).await
}

/// The user has seen this version, so its popup does not open by itself again.
#[tauri::command]
pub fn later(updates: State<Updates>) {
    if let Some(u) = &*updates.found.lock().unwrap() {
        let _ = std::fs::write(&updates.seen, &u.version);
    }
}

#[tauri::command]
pub fn cancel_update(updates: State<Updates>) {
    if let Some(c) = &*updates.installing.lock().unwrap() {
        c.cancel();
    }
}

/// Downloads the new version, then closes Wormhole and lets the installer open it again.
/// Reports progress through "update-progress" events: bytes so far.
#[tauri::command]
pub async fn install_update(app: AppHandle, m: State<'_, Manager>, updates: State<'_, Updates>) -> Res<()> {
    let update = updates.found.lock().unwrap().clone().ok_or("There is no newer version.")?;
    let cancel = CancellationToken::new();
    {
        let mut now = updates.installing.lock().unwrap();
        if now.is_some() {
            return Err("The update is already being downloaded.".into());
        }
        *now = Some(cancel.clone());
    }
    let (tx, mut rx) = tokio::sync::watch::channel(wormhole_engine::Progress::default());
    let handle = app.clone();
    let progress = tauri::async_runtime::spawn(async move {
        while rx.changed().await.is_ok() {
            let done = rx.borrow_and_update().done;
            let _ = handle.emit("update-progress", done);
        }
    });
    let installer = update::fetch(&update, &updates.folder, cancel.clone(), tx).await;
    progress.abort();
    *updates.installing.lock().unwrap() = None;
    let installer = installer?;
    if cancel.is_cancelled() {
        return Ok(());
    }
    // Running downloads keep their progress and go on when Wormhole opens again.
    m.shutdown().await;
    // Shows only a progress bar, and starts Wormhole at the end.
    if let Err(e) = std::process::Command::new(installer).args(["/P", "/R", "/UPDATE"]).spawn() {
        notify(&app, "The update could not be installed", &e.to_string());
        app.restart();
    }
    app.exit(0);
    Ok(())
}
