// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Anvil's desktop app: the server runs in this process and the window loads `ui/`. The page reaches the API over IPC
//! (`rpc_fetch`, `rpc_cancel` → `anvil_server::ipc`); the server also listens on `ANVIL_ADDR` for the CLI sessions'
//! `/mcp` and `/hook/stop` until group 5 of goals/tauri moves them to a Unix socket.

use anvil_server::Actors;
use anvil_server::ipc::{Frame, Ipc, Request, TerminalViews};
use anvil_server::local::terminals::{self, Input};
use anvil_server::startup::{self, Lock, Started};
use serde::Deserialize;
use serde_json::json;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

fn main() {
    if let Err(e) = run() {
        eprintln!("anvil: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    // `anvil-app pty <socket>`: the terminal helper, started from this binary (`current_exe`). It runs before any Tauri
    // code, so it never gets a window, WebKit or a Dock icon.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("pty") {
        let socket = args
            .get(2)
            .ok_or_else(|| std::io::Error::other("usage: anvil-app pty <socket>"))?;
        return Ok(anvil_server::local::pty::run(socket.into())?);
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_cli::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let db = startup::db_path(std::env::var_os("ANVIL_DB"));
            let addr = std::env::var("ANVIL_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());
            match tauri::async_runtime::block_on(startup::start(&db, &addr, "the app")) {
                Ok(Started {
                    actors,
                    listener,
                    lock,
                }) => {
                    let router = anvil_server::app(&actors);
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = axum::serve(listener, router).await {
                            eprintln!("anvil: serving {addr} stopped: {e}");
                        }
                    });
                    app.manage(Backend {
                        ipc: Ipc::new(anvil_server::app(&actors)),
                        terminals: TerminalViews::new(actors.terminals.clone()),
                        _actors: actors,
                        _lock: lock,
                    });
                }
                // Another Anvil on this database, or the address in use: say so, then quit.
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
            terminal_close
        ])
        .run(tauri::generate_context!())?;
    Ok(())
}

/// The running server, held for the app's lifetime: the IPC dispatch, the terminal views, its servers and the
/// database lock.
struct Backend {
    ipc: Ipc,
    terminals: TerminalViews,
    _actors: Actors,
    _lock: Lock,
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

/// Ends a view; its session goes on.
#[tauri::command]
fn terminal_close(app: AppHandle, view: u64) {
    if let Some(backend) = app.try_state::<Backend>() {
        backend.terminals.close(view);
    }
}
