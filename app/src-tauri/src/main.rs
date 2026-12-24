#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::time::Duration;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager as _, State, WindowEvent};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use wormhole_core::diagnose::{self, Finding, Fix};
use wormhole_core::{Event, Item, Live, Manager, NewDownload, Settings, category};

use wormhole_ipc::{Body, Message, Reply};

type Res<T> = Result<T, String>;

#[tauri::command]
fn list(m: State<Manager>) -> Res<Vec<Item>> {
    m.list()
}

#[tauri::command]
fn live(m: State<Manager>) -> Vec<Live> {
    m.live()
}

// Commands that start downloads are async so that they run inside the Tokio runtime.
#[tauri::command]
async fn add(m: State<'_, Manager>, download: NewDownload) -> Res<i64> {
    m.add(download)
}

#[tauri::command]
async fn pause(m: State<'_, Manager>, id: i64) -> Res<()> {
    m.pause(id)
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

pub fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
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
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && category(u.path()) != "Other");
        if is_file {
            show(&app);
            let _ = app.emit("offer", link);
        }
    }
}

/// Requests from the browser extension.
async fn answer(app: AppHandle, m: Manager, msg: Message) -> Reply {
    let result = match msg.body {
        Body::Ping => Ok(()),
        Body::Show => {
            show(&app);
            Ok(())
        }
        Body::Capture { url, headers, name, size, mime } => {
            m.capture(NewDownload { url, headers, name, ..Default::default() }, size, mime).await.map(drop)
        }
        Body::Add { links } => {
            let mut result = Ok(());
            for l in links {
                // One bad link must not stop the rest.
                if let Err(e) = m.add(NewDownload { url: l.url, headers: l.headers, ..Default::default() }) {
                    result = Err(e);
                }
            }
            result
        }
    };
    Reply { id: msg.id, ok: result.is_ok(), error: result.err() }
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
fn extension_folder(app: AppHandle) -> Res<()> {
    let dir = app.path().resource_dir().map_err(|e| e.to_string())?.join("extension");
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

fn main() {
    wormhole_engine::platform::raise_priority();
    tauri::Builder::default()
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
            list, live, add, pause, resume, remove, settings, save_settings, open, extension_folder,
            diagnose_network, fix_network
        ])
        .setup(|app| {
            // Overridable so that tests never touch the real list.
            let data = match std::env::var_os("WORMHOLE_DATA") {
                Some(d) => d.into(),
                None => app.path().app_local_data_dir()?,
            };
            let m = Manager::open(&data)?;
            app.manage(m.clone());

            let host = std::env::current_exe()?.with_file_name("wormhole-host.exe");
            if host.exists()
                && let Err(e) = wormhole_ipc::register(&host, &data)
            {
                eprintln!("browser capture is unavailable: {e}");
            }
            let (handle, queue) = (app.handle().clone(), m.clone());
            tauri::async_runtime::spawn(async move {
                let r = wormhole_ipc::serve(move |msg| answer(handle.clone(), queue.clone(), msg)).await;
                eprintln!("browser capture stopped: {r:?}");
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
        .run(tauri::generate_context!())
        .expect("could not start Wormhole");
}
