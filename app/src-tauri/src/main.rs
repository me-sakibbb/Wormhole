#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod updates;

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager as _, State, WindowEvent};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use wormhole_core::diagnose::{self, Finding, Fix};
use wormhole_core::{Event, Item, Kind, Live, Manager, NewDownload, Settings, SpeedGraph, Tools, VideoMenu, category};

use wormhole_engine::{log, platform};
use wormhole_ipc::{Body, Message, Reply};

type Res<T> = Result<T, String>;

/// Whether the browser extension has been in touch since the app started.
#[derive(Default)]
struct BrowserSeen(AtomicBool);

#[tauri::command]
fn browser_seen(seen: State<BrowserSeen>) -> bool {
    seen.0.load(Relaxed)
}

#[tauri::command]
fn list(m: State<Manager>) -> Res<Vec<Item>> {
    m.list()
}

#[tauri::command]
fn live(m: State<Manager>) -> Vec<Live> {
    m.live()
}

#[tauri::command]
fn speeds(m: State<Manager>, id: i64) -> Option<SpeedGraph> {
    m.speeds(id)
}

// Commands that start downloads are async so that they run inside the Tokio runtime.
#[tauri::command]
async fn add(m: State<'_, Manager>, download: NewDownload) -> Res<i64> {
    m.add(download)
}

/// Lists the qualities and subtitles of a video; nothing for other addresses.
#[tauri::command]
async fn video_menu(m: State<'_, Manager>, url: String, kind: Option<Kind>) -> Res<Option<VideoMenu>> {
    m.video_menu(&url, &[], &[], kind, None).await
}

#[tauri::command]
async fn pause(m: State<'_, Manager>, id: i64) -> Res<()> {
    m.pause(id)
}

/// Stops recording a broadcast and saves what there is.
#[tauri::command]
fn finish(m: State<Manager>, id: i64) {
    m.finish(id);
}

/// Gets a yt-dlp that is newer than its last release, and tries again.
#[tauri::command]
async fn newest_tools(m: State<'_, Manager>, id: i64) -> Res<()> {
    m.newest_tools(id).await
}

#[tauri::command]
async fn resume(m: State<'_, Manager>, id: i64) -> Res<()> {
    m.resume(id)
}

#[tauri::command]
async fn remove(m: State<'_, Manager>, id: i64, delete_file: bool) -> Res<()> {
    m.remove(id, delete_file)
}

#[tauri::command]
async fn set_folder(m: State<'_, Manager>, id: i64, dir: std::path::PathBuf) -> Res<()> {
    m.set_folder(id, &dir).await
}

/// Links the user has copied, to fill in the form they just opened.
#[tauri::command]
fn copied_links(app: AppHandle) -> Option<String> {
    let text = app.clipboard().read_text().ok()?.trim().to_string();
    let is_link = |w: &str| url::Url::parse(w).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "ftp" | "ftps" | "magnet"));
    (!text.is_empty() && text.len() < 20_000 && text.split_whitespace().all(is_link)).then_some(text)
}

/// Connects in advance while the user is still filling in the form.
#[tauri::command]
async fn warm(url: String) {
    if let Ok(url) = url::Url::parse(&url) {
        wormhole_engine::warm::warm(&url).await;
    }
}

#[tauri::command]
fn settings(m: State<Manager>) -> Settings {
    m.settings()
}

#[tauri::command]
async fn save_settings(m: State<'_, Manager>, settings: Settings) -> Res<()> {
    m.set_settings(settings)
}

/// Opens by list entry, so the page can never ask for an arbitrary path.
#[tauri::command]
fn open(app: AppHandle, m: State<Manager>, id: i64, folder: bool) -> Res<()> {
    let item = m.list()?.into_iter().find(|i| i.id == id).ok_or("That download is no longer listed.")?;
    let path = item.path.filter(|p| p.exists());
    let result = match (path, folder) {
        (Some(p), true) => app.opener().reveal_item_in_dir(p),
        (Some(p), false) => app.opener().open_path(p.to_string_lossy(), None::<&str>),
        (None, true) => app.opener().open_path(item.dir.to_string_lossy(), None::<&str>),
        (None, false) => return Err("The file has been moved or deleted.".into()),
    };
    result.map_err(|e| e.to_string())
}

/// Opens the address of a download in the browser, to log in or to get it there.
#[tauri::command]
fn open_page(app: AppHandle, m: State<Manager>, id: i64) -> Res<()> {
    let item = m.list()?.into_iter().find(|i| i.id == id).ok_or("That download is no longer listed.")?;
    let url = url::Url::parse(&item.url).ok().filter(|u| matches!(u.scheme(), "http" | "https")).ok_or("A browser cannot open this address.")?;
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Opens the page a download came from. The next fitting download there continues this one.
#[tauri::command]
fn new_link(app: AppHandle, m: State<Manager>, id: i64) -> Res<()> {
    app.opener().open_url(m.renew(id)?, None::<&str>).map_err(|e| e.to_string())
}

/// Saves a web page although no video was found on it.
#[tauri::command]
async fn save_page(m: State<'_, Manager>, id: i64) -> Res<()> {
    m.save_page(id)
}

/// Puts a description of a failure on the clipboard.
#[tauri::command]
fn copy_report(app: AppHandle, m: State<Manager>, id: i64) -> Res<()> {
    app.clipboard().write_text(m.report(id)?).map_err(|e| e.to_string())
}

/// Something that went wrong while starting.
#[tauri::command]
fn notice(m: State<Manager>) -> Option<String> {
    m.notice()
}

pub fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Brings up the window with this download selected, so the user sees that it has begun.
fn show_started(app: &AppHandle, id: i64) {
    show(app);
    let _ = app.emit("started", id);
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

/// Offers copied links that look like files.
async fn watch_clipboard(app: AppHandle, m: Manager) {
    let mut last = app.clipboard().read_text().unwrap_or_default();
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if !m.settings().watch_clipboard {
            continue;
        }
        let Ok(text) = app.clipboard().read_text() else { continue };
        if text == last {
            continue;
        }
        last = text;
        let link = last.trim();
        let is_file = url::Url::parse(link)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "ftp" | "ftps" | "magnet") && (category(u.path()) != "Other" || Kind::of(&u) != Kind::File));
        if is_file {
            show(&app);
            let _ = app.emit("offer", link);
        }
    }
}

fn kind(name: Option<&str>) -> Option<Kind> {
    match name {
        Some("stream") => Some(Kind::Stream),
        Some("video") => Some(Kind::Video),
        Some("torrent") => Some(Kind::Torrent),
        Some("file") => Some(Kind::File),
        _ => None,
    }
}

fn is_web(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

fn cookies(all: serde_json::Value) -> Vec<wormhole_core::Cookie> {
    serde_json::from_value(all).unwrap_or_default()
}

/// Requests from the browser extension.
async fn answer(app: AppHandle, m: Manager, msg: Message) -> Reply {
    if !app.state::<BrowserSeen>().0.swap(true, Relaxed) {
        let _ = app.emit("browser", ());
    }
    let mut menu = None;
    let result = match msg.body {
        Body::Ping => Ok(()),
        Body::Show => {
            show(&app);
            Ok(())
        }
        Body::Capture { url, headers, name, size, mime, page, form } => {
            let given = form.is_some();
            let form = form.and_then(|f| Some(wormhole_engine::Form { data: f.bytes()?, mime: f.mime }));
            let readable = form.is_some() == given;
            let new = NewDownload { url, headers, name, page: page.filter(|p| is_web(p)), form, ..Default::default() };
            // Asking without the form would bring something else.
            if readable { m.capture(new, size, mime).await.map(|id| show_started(&app, id)) } else { Err("the form could not be read".into()) }
        }
        Body::Add { links } => {
            let mut result = Ok(());
            for l in links {
                let kind = kind(l.kind.as_deref());
                let pick = l.pick.and_then(|p| serde_json::from_value(p).ok());
                // One bad link must not stop the rest.
                match m.add(NewDownload { url: l.url, headers: l.headers, cookies: cookies(l.cookies), name: l.name, kind, pick, page: l.page.filter(|p| is_web(p)), playlist: l.playlist, ..Default::default() }) {
                    Ok(id) => show_started(&app, id),
                    Err(e) => result = Err(e),
                }
            }
            result
        }
        Body::Options { link } => m.video_menu(&link.url, &link.headers, &cookies(link.cookies), kind(link.kind.as_deref()), link.playlist).await.map(|found| {
            menu = found.and_then(|f| serde_json::to_value(f).ok());
        }),
    };
    Reply { id: msg.id, ok: result.is_ok(), error: result.err(), menu }
}

#[tauri::command]
async fn diagnose_network() -> Res<Vec<Finding>> {
    tauri::async_runtime::spawn_blocking(diagnose::diagnose).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn fix_network(fix: Fix) -> Res<Option<Fix>> {
    tauri::async_runtime::spawn_blocking(move || diagnose::apply(fix)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn tools(m: State<Manager>) -> Tools {
    m.tools()
}

/// Reports progress through "tools" events: bytes so far and in total, and nothing at the end.
#[tauri::command]
async fn install_tools(app: AppHandle, m: State<'_, Manager>) -> Res<Tools> {
    let (tx, mut rx) = tokio::sync::watch::channel(wormhole_engine::Progress::default());
    let handle = app.clone();
    let watch = tauri::async_runtime::spawn(async move {
        while rx.changed().await.is_ok() {
            let now = { let p = rx.borrow_and_update(); (p.done, p.total) };
            let _ = app.emit("tools", Some(now));
        }
    });
    let result = m.install_tools(tx).await;
    watch.abort();
    let _ = watch.await; // So that no late figure follows the end.
    let _ = handle.emit("tools", None::<()>);
    result.map(|_| m.tools())
}

/// The file comes from the system's own file dialog, which only the user can operate.
#[tauri::command]
async fn add_torrent(app: AppHandle, m: State<'_, Manager>, dir: Option<std::path::PathBuf>) -> Res<bool> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().add_filter("Torrents", &["torrent"]).pick_file(move |f| {
        let _ = tx.send(f);
    });
    let Some(file) = rx.await.ok().flatten() else { return Ok(false) };
    let path = file.into_path().map_err(|e| e.to_string())?;
    if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > 32 << 20 {
        return Err("This is not a valid torrent file.".into());
    }
    let torrent = std::fs::read(path).map_err(|e| e.to_string())?;
    m.add_torrent_file(&torrent, NewDownload { dir, ..Default::default() }).map(|_| true)
}

#[tauri::command]
fn extension_path(app: AppHandle) -> Res<String> {
    let dir = app.path().resource_dir().map_err(|e| e.to_string())?.join("extension");
    // Browsers do not understand the \\?\ that Tauri puts in front.
    Ok(dir.to_string_lossy().trim_start_matches(r"\\?\").to_string())
}

#[tauri::command]
fn extension_folder(app: AppHandle) -> Res<()> {
    app.opener().open_path(extension_path(app.clone())?, None::<&str>).map_err(|e| e.to_string())
}

/// The page can name one of these, but never an address or path of its own.
#[tauri::command]
fn about(app: AppHandle, page: &str) -> Res<()> {
    let result = match page {
        "source" => app.opener().open_url(env!("CARGO_PKG_REPOSITORY"), None::<&str>),
        "licenses" => {
            let dir = app.path().resource_dir().map_err(|e| e.to_string())?.join("licenses");
            app.opener().open_path(dir.to_string_lossy(), None::<&str>)
        }
        _ => return Err("There is no such page.".into()),
    };
    result.map_err(|e| e.to_string())
}

/// Without a window, nobody would learn why nothing happens.
fn give_up(e: impl std::fmt::Display) -> ! {
    log::note(format!("could not start: {e}"));
    platform::message("Wormhole could not start", &format!("{e}\n\nStarting it again or restarting the PC may help."));
    std::process::exit(1)
}

fn main() {
    platform::raise_priority();
    let started = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|a| a == "--hidden") {
                show(app)
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .invoke_handler(tauri::generate_handler![
            list, live, speeds, add, video_menu, open_page, new_link, save_page, copy_report, notice, pause, finish, newest_tools, resume, remove, settings, save_settings, open, extension_folder, extension_path, browser_seen,
            diagnose_network, fix_network, tools, install_tools, add_torrent, set_folder, warm, copied_links, about,
            updates::update, updates::check_update, updates::later, updates::install_update, updates::cancel_update
        ])
        .setup(|app| {
            // Overridable so that tests never touch the real list.
            let data = match std::env::var_os("WORMHOLE_DATA") {
                Some(d) => d.into(),
                None => app.path().app_local_data_dir()?,
            };
            let m = Manager::open(&data).unwrap_or_else(|e| give_up(e));
            app.manage(m.clone());
            app.manage(BrowserSeen::default());
            app.manage(updates::Updates::new(&data));
            tauri::async_runtime::spawn(updates::watch(app.handle().clone(), m.clone()));

            let host = std::env::current_exe()?.with_file_name("wormhole-host.exe");
            if host.exists()
                && let Err(e) = wormhole_ipc::register(&host, &data)
            {
                log::note(format!("browser capture is unavailable: {e}"));
            }
            let (handle, queue) = (app.handle().clone(), m.clone());
            tauri::async_runtime::spawn(async move {
                loop {
                    let (handle, queue) = (handle.clone(), queue.clone());
                    let r = wormhole_ipc::serve(move |msg| answer(handle.clone(), queue.clone(), msg)).await;
                    log::note(format!("browser capture stopped and starts again: {r:?}"));
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            });
            // The browser starts the app in the background.
            if !std::env::args().any(|a| a == "--hidden") {
                show(app.handle());
            }

            let handle = app.handle().clone();
            let mut events = m.events();
            tauri::async_runtime::spawn(async move {
                use tokio::sync::broadcast::error::RecvError;
                loop {
                    match events.recv().await {
                        Ok(Event::Finished { name, .. }) => notify(&handle, "Download complete", &name),
                        Ok(Event::Failed { name, error, .. }) => notify(&handle, &format!("{name} failed"), &error),
                        Ok(Event::Changed) | Err(RecvError::Lagged(_)) => {
                            let _ = handle.emit("changed", ());
                        }
                        Err(RecvError::Closed) => return,
                    }
                }
            });
            let queue = m.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    queue.pump();
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            });
            tauri::async_runtime::spawn(watch_clipboard(app.handle().clone(), m));

            let open = MenuItem::with_id(app, "open", "Open Wormhole", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().ok_or("missing icon")?.clone())
                .tooltip("Wormhole")
                .menu(&Menu::with_items(app, &[&open, &quit])?)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "open" => show(app),
                    "quit" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            app.state::<Manager>().inner().clone().shutdown().await;
                            app.exit(0);
                        });
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        show(tray.app_handle());
                    }
                })
                .build(app)?;
            Ok(())
        })
        .on_window_event(|w, e| {
            // Closing the window keeps downloads going; Quit is in the tray menu.
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .run(tauri::generate_context!());
    if let Err(e) = started {
        give_up(e);
    }
}
