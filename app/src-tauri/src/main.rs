// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Anvil's desktop app: the server runs in this process and the window loads `ui/`. The page reaches the API over IPC
//! (`rpc_fetch`, `rpc_cancel` → `anvil_server::ipc`); the server also listens on `ANVIL_ADDR` for the CLI sessions'
//! `/mcp` and `/hook/stop` until group 5 of goals/tauri moves them to a Unix socket.

use anvil_server::Actors;
use anvil_server::ipc::{Frame, Ipc, Request};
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
        .invoke_handler(tauri::generate_handler![rpc_fetch, rpc_cancel])
        .run(tauri::generate_context!())?;
    Ok(())
}

/// The running server, held for the app's lifetime: the IPC dispatch, its servers and the database lock.
struct Backend {
    ipc: Ipc,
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

/// One API call from the page (`ui/src/lib/ipc.ts`). The head, end and errors go as JSON; body chunks go raw.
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
        },
    );
}

#[tauri::command]
async fn rpc_cancel(app: AppHandle, id: u64) {
    if let Some(backend) = app.try_state::<Backend>() {
        backend.ipc.cancel(id);
    }
}
