// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Anvil's desktop app: the server runs in this process and the window loads `ui/`. The page reaches the API over IPC
//! (`rpc_fetch`, `rpc_cancel` → `anvil_server::ipc`) and the agent sessions reach Anvil on its Unix socket
//! (`anvil_server::local::mcp`): the app opens no TCP port.

use anvil_server::Actors;
use anvil_server::ipc::{Frame, Ipc, Request, TerminalViews, WorkbenchViews};
use anvil_server::local::terminals::{self, Input};
use anvil_server::startup::{self, Lock, Started};
use serde::Deserialize;
use serde_json::json;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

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
    tauri::Builder::default()
        .plugin(tauri_plugin_cli::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .menu(menu)
        .on_menu_event(|app, event| {
            // The page acts on its own items (`ui/src/routes/+layout.svelte`, `menu()`); the predefined ones act natively.
            if let Err(e) = app.emit("menu", event.id().as_ref()) {
                eprintln!("anvil: the menu's {:?}: {e}", event.id());
            }
        })
        .setup(|app| {
            let db = startup::db_path(std::env::var_os("ANVIL_DB"));
            match tauri::async_runtime::block_on(startup::start(&db, "the app")) {
                Ok(Started { actors, lock }) => {
                    app.manage(Backend {
                        ipc: Ipc::new(anvil_server::app(&actors)),
                        terminals: TerminalViews::new(actors.terminals.clone()),
                        workbench: WorkbenchViews::new(actors.workbench.clone()),
                        actors,
                        _lock: lock,
                        webview: Default::default(),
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
        // An extension's file the workbench loads by URL (`anvil_server::workbench::resource`, the browser's way).
        // The window's own page is the only one that can ask.
        .register_asynchronous_uri_scheme_protocol("anvil-resource", |ctx, request, responder| {
            let Some(backend) = ctx.app_handle().try_state::<Backend>() else {
                return responder.respond(status(503));
            };
            let workbench = backend.actors.workbench.clone();
            let path =
                anvil_server::workbench::resource_path(request.uri().query().unwrap_or_default())
                    .unwrap_or_default();
            tauri::async_runtime::spawn(async move {
                responder.respond(match workbench.resource(&path).await {
                    Ok((bytes, mime)) => tauri::http::Response::builder()
                        .header(tauri::http::header::CONTENT_TYPE, mime)
                        // The window's page is on `tauri://localhost`, another origin than this scheme.
                        .header(tauri::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                        .body(bytes)
                        .unwrap_or_else(|_| status(500)),
                    Err(code) => status(code.as_u16()),
                });
            });
        })
        .invoke_handler(tauri::generate_handler![
            rpc_fetch,
            rpc_cancel,
            terminal_open,
            terminal_send,
            terminal_close,
            workbench_open,
            workbench_send,
            workbench_close,
            webview_host
        ])
        .run(tauri::generate_context!())?;
    Ok(())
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
    workbench: WorkbenchViews,
    actors: Actors,
    _lock: Lock,
    webview: anvil_server::WebviewHost,
}

/// Where the workbench's webviews load their frame in the app (`anvil_server::webview_host`), started on first use.
#[tauri::command]
async fn webview_host(app: AppHandle) -> Result<String, String> {
    let backend = app.try_state::<Backend>().ok_or("Anvil did not start")?;
    backend
        .webview
        .origin()
        .await
        .map_err(|e| format!("the webview host: {e}"))
}

#[derive(Deserialize)]
struct FetchArgs {
    id: u64,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// One API call from the page (`ui/src/lib/ipc.ts`).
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

/// A terminal view (`IpcSocket` in `ui/src/lib/ipc.ts`): the same frames as a call, for as long as it's open.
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

/// Keys (`bytes`) or the view's size (`text`, `{"resize":[cols,rows]}`). Not `async`: sync commands run one after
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

/// A connection to the workbench's server (`IpcSocket` in `ui/src/lib/ipc.ts`, opened by the workbench's socket
/// factory): the same frames as a terminal view. `query` is VS Code's; `Workbench::connect` keeps what it needs.
#[tauri::command]
async fn workbench_open(
    app: AppHandle,
    view: u64,
    query: String,
    channel: Channel<InvokeResponseBody>,
) {
    if let Some(backend) = app.try_state::<Backend>() {
        backend.workbench.open(view, query, to(channel));
    }
}

/// Bytes for the server. Not `async`, as `terminal_send`: they reach it in the order they were sent.
#[tauri::command]
fn workbench_send(app: AppHandle, view: u64, bytes: Option<Vec<u8>>) {
    if let (Some(backend), Some(bytes)) = (app.try_state::<Backend>(), bytes) {
        backend.workbench.send(view, bytes);
    }
}

#[tauri::command]
fn workbench_close(app: AppHandle, view: u64) {
    if let Some(backend) = app.try_state::<Backend>() {
        backend.workbench.close(view);
    }
}

/// Ends a view; its session goes on.
#[tauri::command]
fn terminal_close(app: AppHandle, view: u64) {
    if let Some(backend) = app.try_state::<Backend>() {
        backend.terminals.close(view);
    }
}

/// An empty response with `code`.
fn status(code: u16) -> tauri::http::Response<Vec<u8>> {
    let mut res = tauri::http::Response::new(Vec::new());
    *res.status_mut() = tauri::http::StatusCode::from_u16(code)
        .unwrap_or(tauri::http::StatusCode::INTERNAL_SERVER_ERROR);
    res
}
