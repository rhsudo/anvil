// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Anvil's desktop app: the server runs in this process and the window loads `packages/web/`. The page reaches the API over IPC
//! (`rpc_fetch`, `rpc_cancel` → `anvil_server::ipc`) and the agent sessions reach Anvil on its Unix socket
//! (`anvil_server::local::mcp`). The Workbench sub-tab's iframe is the exception: VS Code needs an `http` origin, so
//! the app also serves Anvil on loopback (`anvil_server::serve_loopback`), as the command-line server does, and the iframe loads from it.
//! The window starts hidden: `tauri_plugin_window_state` puts it back where it was as it is built, then `setup` shows it.
//! Closing it only hides it: Anvil runs until Quit, for the agents and for browsers. The Dock icon and the menu bar icon
//! (`menu_bar_icon`) open it again.

use anvil_server::Actors;
use anvil_server::access::PaneTicket;
use anvil_server::ipc::{Frame, Ipc, Request, TerminalViews};
use anvil_server::local::terminals::{self, Input};
use anvil_server::proto::anvil::v1::TerminalSession;
use anvil_server::startup::{self, Lock, Started};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, Runtime, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tauri_plugin_window_state::StateFlags;

/// The menu bar icon's items: this one, and `session:<id>` for each open session.
const OPEN: &str = "open";
const SESSION: &str = "session:";

/// The window is on its way out of full screen. Tauri says it is out as soon as it is asked to leave.
static LEAVING_FULL_SCREEN: AtomicBool = AtomicBool::new(false);
/// It was closed in full screen: hide it once it is out.
static HIDE_ONCE_OUT: AtomicBool = AtomicBool::new(false);

fn main() {
    if let Err(e) = run() {
        eprintln!("anvil: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    // `anvil-app pty|mcp|hook stop …`: the terminal helper and the agent CLIs' way in, started from this binary
    // (`current_exe`). They run before any Tauri code, so they never get a window, WebKit or a Dock icon.
    let args: Vec<String> = std::env::args().collect();
    if let Some(done) = anvil_server::local::relay::subcommand(&args) {
        return Ok(done?);
    }
    // SAFETY: no thread runs yet; Tauri starts below.
    unsafe { startup::adopt_login_path() };
    tauri::Builder::default()
        // Not VISIBLE: a window hidden at quit would be saved hidden and never shown again; `setup` shows it.
        // Not DECORATIONS: the overlay title bar is fixed by the config.
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(StateFlags::all() - StateFlags::VISIBLE - StateFlags::DECORATIONS)
                .build(),
        )
        .plugin(tauri_plugin_cli::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .menu(menu)
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            if id == OPEN || id.starts_with(SESSION) {
                show(app);
            }
            // The page acts on its own items (`packages/web/src/routes/+layout.svelte`, `menu()`); the predefined ones act natively.
            if let Err(e) = app.emit("menu", id) {
                eprintln!("anvil: the menu's {id:?}: {e}");
            }
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if let Err(e) = hide(window) {
                    eprintln!("anvil: hiding the window: {e}");
                }
            }
        })
        .setup(|app| {
            #[cfg(target_os = "macos")]
            watch_full_screen(app.handle());
            // The config's window was built, and restored by the plugin, before `setup` runs.
            if let Some(window) = app.get_webview_window("main") {
                window.show()?;
                window.set_focus()?;
            }
            let db = startup::db_path(std::env::var_os("ANVIL_DB"));
            match tauri::async_runtime::block_on(startup::start(&db, "the app")) {
                Ok(Started { actors, lock }) => {
                    let addr =
                        std::env::var("ANVIL_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());
                    let http = tauri::async_runtime::block_on(anvil_server::serve_loopback(
                        &actors, &addr,
                    ))
                    .map_err(|e| format!("Anvil's loopback server: {e}"));
                    // Without it the window and the Dock icon still work.
                    if let Err(e) = menu_bar_icon(app.handle(), &actors) {
                        eprintln!("anvil: the menu bar icon: {e}");
                    }
                    app.manage(Backend {
                        ipc: Ipc::new(anvil_server::app(&actors)),
                        terminals: TerminalViews::new(actors.terminals.clone()),
                        actors,
                        _lock: lock,
                        http,
                    });
                }
                // Another Anvil on this database, or its socket can't be served: say so, then quit.
                Err(e) => {
                    let handle = app.handle().clone();
                    app.dialog()
                        .message(e.to_string())
                        .title("Anvil can't start")
                        .kind(MessageDialogKind::Error)
                        .show(move |_| handle.exit(1));
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            rpc_fetch,
            rpc_cancel,
            terminal_open,
            terminal_send,
            terminal_close,
            http_origin,
            workbench_ticket
        ])
        .build(tauri::generate_context!())?
        .run(|app, event| match event {
            // The Dock icon.
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => show(app),
            // However it was asked to quit. The process ends right after, without destructors.
            RunEvent::Exit => {
                if let Some(backend) = app.try_state::<Backend>() {
                    tauri::async_runtime::block_on(backend.actors.workbench.stop());
                }
            }
            _ => {}
        });
    Ok(())
}

fn show<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    HIDE_ONCE_OUT.store(false, Relaxed);
    let shown = window
        .unminimize()
        .and_then(|()| window.show())
        .and_then(|()| window.set_focus());
    if let Err(e) = shown {
        eprintln!("anvil: showing the window: {e}");
    }
}

fn hide<R: Runtime>(window: &tauri::Window<R>) -> tauri::Result<()> {
    if !window.is_fullscreen()? && !LEAVING_FULL_SCREEN.load(Relaxed) {
        return window.hide();
    }
    // Hidden in full screen, a window leaves its empty space on the screen.
    HIDE_ONCE_OUT.store(true, Relaxed);
    window.set_fullscreen(false)
}

/// Hears from macOS when the window starts to leave full screen and when it is out: Tauri has no event for either.
#[cfg(target_os = "macos")]
fn watch_full_screen<R: Runtime>(app: &AppHandle<R>) {
    use objc2_app_kit::{
        NSWindowDidExitFullScreenNotification, NSWindowWillExitFullScreenNotification,
    };
    use objc2_foundation::NSNotificationCenter;
    let leaving = block2::RcBlock::new(|_| LEAVING_FULL_SCREEN.store(true, Relaxed));
    let app = app.clone();
    let out = block2::RcBlock::new(move |_| {
        LEAVING_FULL_SCREEN.store(false, Relaxed);
        if HIDE_ONCE_OUT.swap(false, Relaxed)
            && let Some(window) = app.get_webview_window("main")
            && let Err(e) = window.hide()
        {
            eprintln!("anvil: hiding the window: {e}");
        }
    });
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: AppKit posts both on the main thread, where the blocks run; the center keeps them for the app's life.
    unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWindowWillExitFullScreenNotification),
            None,
            None,
            &leaving,
        );
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWindowDidExitFullScreenNotification),
            None,
            None,
            &out,
        );
    }
}

/// The menu bar icon: Open Anvil, the open sessions, Quit Anvil.
fn menu_bar_icon<R: Runtime>(app: &AppHandle<R>, actors: &Actors) -> tauri::Result<()> {
    let icon = TrayIconBuilder::new()
        .icon_templated(tauri::include_image!("icons/menu-bar.png"))
        .tooltip("Anvil")
        .menu(&icon_menu(app, &[])?)
        .build(app)?;
    let app = app.clone();
    let mut sessions = actors.terminals.watch();
    tauri::async_runtime::spawn(async move {
        let mut shown = vec![];
        loop {
            let open = open_sessions(&sessions.borrow_and_update().sessions);
            // Only when it differs: the list is read again every 2 seconds, and a new menu closes an open one.
            if open != shown {
                let set = icon_menu(&app, &open).and_then(|menu| icon.set_menu(Some(menu)));
                if let Err(e) = set {
                    eprintln!("anvil: the menu bar icon's sessions: {e}");
                }
                shown = open;
            }
            if sessions.changed().await.is_err() {
                return;
            }
        }
    });
    Ok(())
}

/// Each running session's id and name.
fn open_sessions(sessions: &[TerminalSession]) -> Vec<(String, String)> {
    sessions
        .iter()
        .filter(|s| s.running)
        .map(|s| (s.id.clone(), terminals::session_name(s)))
        .collect()
}

fn icon_menu<R: Runtime>(
    app: &AppHandle<R>,
    sessions: &[(String, String)],
) -> tauri::Result<Menu<R>> {
    let mut menu = MenuBuilder::new(app).text(OPEN, "Open Anvil").separator();
    for (id, name) in sessions {
        let mut label: String = name.chars().take(60).collect();
        if label.len() < name.len() {
            label.push('…');
        }
        // A single `&` would mark a key.
        menu = menu.text(format!("{SESSION}{id}"), label.replace('&', "&&"));
    }
    if !sessions.is_empty() {
        menu = menu.separator();
    }
    // macOS's own Quit, as in the app's menu.
    menu.item(&PredefinedMenuItem::quit(app, Some("Quit Anvil"))?)
        .build()
}

/// The menu bar. ⌘W closes the open tab, not the window, and ⌘, opens Settings; both reach the page even when no
/// field has focus. Edit keeps copy and paste working in the window.
fn menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let settings = MenuItemBuilder::with_id("settings", "Settings…")
        .accelerator("CmdOrCtrl+,")
        .build(app)?;
    let close_tab = MenuItemBuilder::with_id("close-tab", "Close Tab")
        .accelerator("CmdOrCtrl+W")
        .build(app)?;
    let anvil = SubmenuBuilder::new(app, "Anvil")
        .about(None)
        .separator()
        .item(&settings)
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;
    let file = SubmenuBuilder::new(app, "File").item(&close_tab).build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .minimize()
        .fullscreen()
        .build()?;
    MenuBuilder::new(app)
        .items(&[&anvil, &file, &edit, &window])
        .build()
}

/// The running server, held for the app's lifetime: the IPC dispatch, the terminal views, its servers and the
/// database lock.
struct Backend {
    ipc: Ipc,
    terminals: TerminalViews,
    actors: Actors,
    _lock: Lock,
    /// `serve_loopback`'s origin, or why it could not serve.
    http: Result<String, String>,
}

/// Where Anvil answers on loopback HTTP (`http://127.0.0.1:<port>`): the Workbench sub-tab's iframe loads from it.
#[tauri::command]
fn http_origin(app: AppHandle) -> Result<String, String> {
    let backend = app.try_state::<Backend>().ok_or("Anvil did not start")?;
    backend.http.clone()
}

/// A ticket that signs the Workbench sub-tab's iframe in (`anvil_server::access`), good for one load.
#[tauri::command]
async fn workbench_ticket(app: AppHandle) -> Result<String, String> {
    let backend = app.try_state::<Backend>().ok_or("Anvil did not start")?;
    let ticket = backend.actors.access.send(PaneTicket).await;
    ticket.map_err(|e| format!("Anvil gave the workbench no ticket: {e}"))
}

#[derive(Deserialize)]
struct FetchArgs {
    id: u64,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// One API call from the page (`packages/web/src/lib/ipc.ts`).
#[tauri::command]
async fn rpc_fetch(app: AppHandle, request: FetchArgs, channel: Channel<InvokeResponseBody>) {
    // No backend when startup failed: the dialog is up and the app is quitting.
    let Some(backend) = app.try_state::<Backend>() else {
        return;
    };
    backend.ipc.fetch(
        request.id,
        Request {
            method: request.method,
            path: request.path,
            headers: request.headers,
            body: request.body,
        },
        to(channel),
    );
}

/// Sends frames to the page: the head, end and errors as JSON, body chunks raw (never base64). False once the page
/// is gone, which ends the call or view.
fn to(channel: Channel<InvokeResponseBody>) -> impl FnMut(Frame) -> bool + Send + 'static {
    move |frame| {
        let message = match frame {
            Frame::Head { status, headers } => InvokeResponseBody::Json(
                json!({"head": {"status": status, "headers": headers}}).to_string(),
            ),
            Frame::Chunk(bytes) => InvokeResponseBody::Raw(bytes.to_vec()),
            Frame::Size(size) => InvokeResponseBody::Json(size.json()),
            Frame::End => InvokeResponseBody::Json(json!({"end": true}).to_string()),
            Frame::Error(message) => {
                InvokeResponseBody::Json(json!({"error": message}).to_string())
            }
        };
        channel.send(message).is_ok()
    }
}

#[tauri::command]
async fn rpc_cancel(app: AppHandle, id: u64) {
    if let Some(backend) = app.try_state::<Backend>() {
        backend.ipc.cancel(id);
    }
}

/// A terminal view (`IpcSocket` in `packages/web/src/lib/ipc.ts`): the same frames as a call, for as long as it's open.
#[tauri::command]
async fn terminal_open(
    app: AppHandle,
    view: u64,
    session: String,
    channel: Channel<InvokeResponseBody>,
) {
    if let Some(backend) = app.try_state::<Backend>() {
        backend.terminals.open(view, session, to(channel));
    }
}

/// Keys (`bytes`), or the view's size and that it was used (`text`, `terminals::control`). Not `async`: sync commands run one after
/// another on the main thread, so keystrokes reach the session in the order they were typed.
#[tauri::command]
fn terminal_send(app: AppHandle, view: u64, bytes: Option<Vec<u8>>, text: Option<String>) {
    let input = match (bytes, text) {
        (Some(bytes), _) => Some(Input::Bytes(bytes)),
        (None, Some(text)) => terminals::control(&text),
        (None, None) => None,
    };
    if let (Some(backend), Some(input)) = (app.try_state::<Backend>(), input) {
        // A view that has ended takes no more input; the page already has its End.
        backend.terminals.send(view, input);
    }
}

/// Ends a view; its session goes on.
#[tauri::command]
fn terminal_close(app: AppHandle, view: u64) {
    if let Some(backend) = app.try_state::<Backend>() {
        backend.terminals.close(view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_bar_icon_lists_running_sessions_by_name() {
        let session = |id: &str, kind: &str, title: &str, running| TerminalSession {
            id: id.into(),
            title: title.into(),
            kind: kind.into(),
            cwd: "/work/anvil/".into(),
            running,
            ..Default::default()
        };
        let open = open_sessions(&[
            session("a", "claude", "Fix the queue ", true),
            session("b", "claude", "", true),
            session("d", "shell", "", true),
            session("c", "claude", "Done", false),
        ]);
        let named = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        assert_eq!(
            open,
            [
                named("a", "Fix the queue "),
                named("b", "Claude Code · anvil"),
                named("d", "Shell · anvil")
            ]
        );
    }
}
