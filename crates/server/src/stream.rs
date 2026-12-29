//! A browser's live streams, each over a WebSocket of its own: a browser opens six HTTP/1.1 connections to a host, all its
//! tabs together, and a stream over HTTP holds one. Connect's bytes are the same as over HTTP; the frames around them are
//! the app's (`packages/web/src/lib/ipc.ts`): the head, the body's chunks, then the end.

use axum::Extension;
use axum::Router;
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use serde_json::json;
use tokio::time::{Instant, timeout};
use tower::ServiceExt;

use crate::access::{SignedIn, http};
use crate::local::terminals::{PING_EVERY, SILENT_FOR};

/// `GET /stream/{service}/{method}`: the server stream `/api/{service}/{method}` of `rpcs`; its request is the page's
/// first message. Browsers apply no CORS to WebSockets, so the Origin must be Anvil's own. It has no token of its own, as
/// a terminal has: it serves only what the same page may call over HTTP.
pub async fn socket(
    rpcs: Router,
    rpc: String,
    headers: HeaderMap,
    signed_in: Option<Extension<SignedIn>>,
    ws: WebSocketUpgrade,
) -> Response {
    if http::own_origin(&headers) != Some(true) {
        return (StatusCode::FORBIDDEN, "Wrong origin").into_response();
    }
    let Ok(uri) = format!("/api/{rpc}").parse::<Uri>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut request = Request::new(());
    *request.method_mut() = Method::POST;
    *request.uri_mut() = uri;
    *request.headers_mut() = headers;
    // Only a stream answers this: a unary call stays on HTTP.
    request.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/connect+json"),
    );
    if let Some(Extension(signed_in)) = &signed_in {
        request.extensions_mut().insert(signed_in.clone());
    }
    ws.on_upgrade(move |socket| {
        http::while_signed_in(signed_in, async {
            over_socket(rpcs, request, socket).await;
        })
    })
}

fn text(frame: serde_json::Value) -> Message {
    Message::Text(frame.to_string().into())
}

/// Runs until the stream ends or the page goes; `None` for a page that is gone. Returning drops the stream, which ends
/// what it followed.
async fn over_socket(rpcs: Router, request: Request<()>, mut socket: WebSocket) -> Option<()> {
    let Ok(Some(Ok(Message::Binary(body)))) = timeout(SILENT_FOR, socket.recv()).await else {
        return None;
    };
    let response = match rpcs.oneshot(request.map(|()| Body::from(body))).await {
        Ok(response) => response,
        Err(never) => match never {},
    };
    let headers: Vec<_> = response
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str(), v.to_str().ok()?)))
        .collect();
    let head = json!({ "head": { "status": response.status().as_u16(), "headers": headers } });
    send(&mut socket, text(head)).await?;

    let mut chunks = response.into_body().into_data_stream();
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut heard = Instant::now();
    loop {
        tokio::select! {
            chunk = chunks.next() => match chunk {
                Some(Ok(bytes)) => send(&mut socket, Message::Binary(bytes)).await?,
                Some(Err(e)) => return send(&mut socket, text(json!({ "error": e.to_string() }))).await,
                None => return send(&mut socket, text(json!({ "end": true }))).await,
            },
            _ = ping.tick() => {
                // A locked phone closes nothing.
                if heard.elapsed() > SILENT_FOR {
                    return None;
                }
                send(&mut socket, Message::Ping(Default::default())).await?;
                // A page can't see a ping: this tells it that its connection is alive.
                send(&mut socket, text(json!({ "alive": true }))).await?;
            }
            message = socket.recv() => {
                message?.ok()?;
                heard = Instant::now();
            }
        }
    }
}

/// `None` when the page is gone: one that is stops taking what is sent.
async fn send(socket: &mut WebSocket, message: Message) -> Option<()> {
    timeout(SILENT_FOR, socket.send(message)).await.ok()?.ok()
}
