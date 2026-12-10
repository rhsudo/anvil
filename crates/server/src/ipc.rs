//! The app's way into Anvil (goals/tauri, group 2). A request to `/api/...` goes through the same axum router as
//! HTTP, in memory, and its response comes back as frames: the head, the body's chunks as they come, then the end.
//! Connect errors are ordinary responses here too, so the page's Connect client handles both ways alike.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{self, HeaderValue, header};
use futures::StreamExt;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::task::AbortHandle;
use tower::ServiceExt;

use crate::local::terminals::{Input, Terminals};
use crate::workbench::Workbench;

/// One piece of a response.
#[derive(Debug)]
pub enum Frame {
    Head {
        status: u16,
        headers: Vec<(String, String)>,
    },
    Chunk(Bytes),
    End,
    /// The request never reached a handler, or the body failed midway.
    Error(String),
}

pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone)]
pub struct Ipc {
    router: Router,
    running: Arc<Mutex<HashMap<u64, AbortHandle>>>,
}

impl Ipc {
    pub fn new(router: Router) -> Self {
        Self {
            router,
            running: Arc::default(),
        }
    }

    /// Runs `request` as call `id`, handing each frame to `sink`. `sink` returns false once nobody listens (the
    /// window closed), which ends the call as a closed connection would.
    pub fn fetch(
        &self,
        id: u64,
        request: Request,
        mut sink: impl FnMut(Frame) -> bool + Send + 'static,
    ) {
        let router = self.router.clone();
        let running = self.running.clone();
        // Held across the spawn, so a call that ends at once still finds its entry to remove.
        let mut map = running.lock().unwrap_or_else(PoisonError::into_inner);
        let task = tokio::spawn({
            let running = running.clone();
            async move {
                respond(router, request, &mut sink).await;
                let mut map = running.lock().unwrap_or_else(PoisonError::into_inner);
                // Only its own entry: a reloaded page may have reused the id.
                if map.get(&id).map(AbortHandle::id) == Some(tokio::task::id()) {
                    map.remove(&id);
                }
            }
        });
        // A reused id means the page that started the old call is gone (reloaded): stop it, or nothing could.
        if let Some(old) = map.insert(id, task.abort_handle()) {
            old.abort();
        }
    }

    /// Stops call `id`. Its response body is dropped, as when an HTTP connection closes; work it only watched (an AI
    /// run, say) goes on.
    pub fn cancel(&self, id: u64) {
        let handle = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
        if let Some(handle) = handle {
            handle.abort();
        }
    }
}

/// Only the API: the terminal WebSocket stays HTTP with its own token (the agent CLIs use Anvil's socket, `local::mcp`).
fn allowed(path: &str) -> bool {
    path.starts_with("/api/") && !path.split(['/', '?']).any(|segment| segment == "..")
}

async fn respond(router: Router, request: Request, sink: &mut impl FnMut(Frame) -> bool) {
    if !allowed(&request.path) {
        sink(Frame::Error(format!(
            "{} is not served to the app",
            request.path
        )));
        return;
    }
    let mut builder = http::Request::builder()
        .method(request.method.as_str())
        .uri(request.path.as_str());
    for (name, value) in &request.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let mut req = match builder.body(Body::from(request.body)) {
        Ok(req) => req,
        Err(e) => {
            sink(Frame::Error(e.to_string()));
            return;
        }
    };
    // The app's own call: the loopback check sees what a local browser tab would send.
    req.headers_mut()
        .insert(header::HOST, HeaderValue::from_static("127.0.0.1"));
    let response = match router.oneshot(req).await {
        Ok(response) => response,
        Err(never) => match never {},
    };
    let head = Frame::Head {
        status: response.status().as_u16(),
        headers: response
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_string())))
            .collect(),
    };
    if !sink(head) {
        return;
    }
    let mut body = response.into_body().into_data_stream();
    while let Some(chunk) = body.next().await {
        match chunk {
            Ok(bytes) => {
                if !sink(Frame::Chunk(bytes)) {
                    return;
                }
            }
            Err(e) => {
                sink(Frame::Error(e.to_string()));
                return;
            }
        }
    }
    sink(Frame::End);
}

/// The views the page has open over IPC, by its id for each: where its input goes, and its task.
struct Views<I> {
    views: Arc<Mutex<HashMap<u64, OpenView<I>>>>,
}

impl<I> Clone for Views<I> {
    fn clone(&self) -> Self {
        Self {
            views: self.views.clone(),
        }
    }
}

struct OpenView<I> {
    input: UnboundedSender<I>,
    task: AbortHandle,
}

impl<I: Send + 'static> Views<I> {
    fn new() -> Self {
        Self {
            views: Arc::default(),
        }
    }

    /// Runs `run` (given the view's input) as view `view`; it leaves the map when it returns.
    fn open<F>(&self, view: u64, run: impl FnOnce(UnboundedReceiver<I>) -> F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let (input, typed) = tokio::sync::mpsc::unbounded_channel();
        let run = run(typed);
        // Held across the spawn, so a `close` that comes while the view is still attaching finds it.
        let mut map = self.views.lock().unwrap_or_else(PoisonError::into_inner);
        let task = tokio::spawn({
            let views = self.views.clone();
            async move {
                run.await;
                let mut map = views.lock().unwrap_or_else(PoisonError::into_inner);
                // Only its own entry: a reloaded page may have reused the id.
                if map.get(&view).map(|open| open.task.id()) == Some(tokio::task::id()) {
                    map.remove(&view);
                }
            }
        });
        // A reused id means the page that opened the old view is gone: end it.
        let open = OpenView {
            input,
            task: task.abort_handle(),
        };
        if let Some(old) = map.insert(view, open) {
            old.task.abort();
        }
    }

    fn send(&self, view: u64, input: I) -> bool {
        let views = self.views.lock().unwrap_or_else(PoisonError::into_inner);
        views
            .get(&view)
            .is_some_and(|open| open.input.send(input).is_ok())
    }

    fn close(&self, view: u64) {
        let gone = self
            .views
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&view);
        if let Some(open) = gone {
            open.task.abort();
        }
    }
}

/// The app's terminal views (goals/tauri, group 4): the same views the browser opens over its WebSocket, without the
/// Origin and token checks, since only the app's own commands reach them.
#[derive(Clone)]
pub struct TerminalViews {
    terminals: Terminals,
    views: Views<Input>,
}

impl TerminalViews {
    pub fn new(terminals: Terminals) -> Self {
        Self {
            terminals,
            views: Views::new(),
        }
    }

    /// Opens view `view` of `session`: `Head` once it's open, the screen and then output as `Chunk`s, `End` when the
    /// session ends; `Error` when it isn't running. A `sink` that returns false ends the view.
    pub fn open(
        &self,
        view: u64,
        session: String,
        mut sink: impl FnMut(Frame) -> bool + Send + 'static,
    ) {
        let terminals = self.terminals.clone();
        self.views.open(view, move |typed| async move {
            watch(terminals, session, typed, &mut sink).await;
        });
    }

    /// Keys or a resize for view `view`, in the order they're sent; false when the view has ended (the page hears so
    /// from its `End`).
    pub fn send(&self, view: u64, input: Input) -> bool {
        self.views.send(view, input)
    }

    /// Ends view `view`, even while it is still attaching; the session goes on.
    pub fn close(&self, view: u64) {
        self.views.close(view)
    }
}

/// The app's workbench connections: what `/workbench/socket` relays for a browser, without its Origin and token
/// checks, since only the app's own commands reach them.
#[derive(Clone)]
pub struct WorkbenchViews {
    workbench: Workbench,
    views: Views<Vec<u8>>,
}

impl WorkbenchViews {
    pub fn new(workbench: Workbench) -> Self {
        Self {
            workbench,
            views: Views::new(),
        }
    }

    /// Opens connection `view` to the server with the page's `query` (`Workbench::connect`): `Head` once connected,
    /// the server's bytes as `Chunk`s, `End` when it closes; `Error` when it cannot be reached. A `sink` that returns
    /// false ends it.
    pub fn open(
        &self,
        view: u64,
        query: String,
        mut sink: impl FnMut(Frame) -> bool + Send + 'static,
    ) {
        let workbench = self.workbench.clone();
        self.views.open(view, move |typed| async move {
            relay(workbench, query, typed, &mut sink).await;
        });
    }

    /// Bytes for connection `view`, in the order they're sent; false when it has ended.
    pub fn send(&self, view: u64, bytes: Vec<u8>) -> bool {
        self.views.send(view, bytes)
    }

    /// Ends connection `view`, even while it is still connecting.
    pub fn close(&self, view: u64) {
        self.views.close(view)
    }
}

async fn relay(
    workbench: Workbench,
    query: String,
    mut typed: UnboundedReceiver<Vec<u8>>,
    sink: &mut impl FnMut(Frame) -> bool,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let stream = match workbench.connect(&query).await {
        Ok(s) => s,
        Err(e) => {
            sink(Frame::Error(e));
            return;
        }
    };
    if !sink(Frame::Head {
        status: 200,
        headers: vec![],
    }) {
        return;
    }
    let (mut from, mut to) = stream.into_split();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            n = from.read(&mut buf) => match n {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if !sink(Frame::Chunk(Bytes::copy_from_slice(&buf[..n]))) {
                        return;
                    }
                }
            },
            bytes = typed.recv() => match bytes {
                Some(bytes) => {
                    if to.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                None => return,
            },
        }
    }
    sink(Frame::End);
}

async fn watch(
    terminals: Terminals,
    session: String,
    typed: UnboundedReceiver<Input>,
    sink: &mut impl FnMut(Frame) -> bool,
) {
    let Some(mut output) = terminals.attach(&session, typed).await else {
        sink(Frame::Error("That session is not running".into()));
        return;
    };
    if !sink(Frame::Head {
        status: 200,
        headers: vec![],
    }) {
        return;
    }
    while let Some(bytes) = output.recv().await {
        if !sink(Frame::Chunk(bytes.into())) {
            return;
        }
    }
    sink(Frame::End);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_view_that_ends_leaves_no_entry() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("a.db")).await.unwrap();
        let actors = crate::start_actors(pool, std::time::Duration::from_secs(60))
            .await
            .unwrap();
        let views = TerminalViews::new(actors.terminals.clone());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        views.open(1, "no-such-session".into(), move |frame| {
            tx.send(frame).is_ok()
        });
        assert!(matches!(rx.recv().await, Some(Frame::Error(_))));
        assert!(rx.recv().await.is_none(), "the view's task is done");
        assert!(views.views.views.lock().unwrap().is_empty());
    }
}
