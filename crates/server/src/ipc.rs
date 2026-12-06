//! The app's way into Anvil (goals/tauri, group 2). A request to `/api/...` goes through the same axum router as
//! HTTP, in memory, and its response comes back as frames: the head, the body's chunks as they come, then the end.
//! Connect errors are ordinary responses here too, so the page's Connect client handles both ways alike.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{self, HeaderValue, header};
use futures::StreamExt;
use tokio::task::AbortHandle;
use tower::ServiceExt;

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

/// Only the API: `/mcp`, `/hook/stop` and the terminal socket stay HTTP with their own tokens.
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
