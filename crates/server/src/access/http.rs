//! The check in front of everything Anvil serves over HTTP (`crate::served`, `crate::webview_host`). IPC doesn't pass
//! here: only the app's own window reaches it.

use axum::body::{Body, HttpBody};
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Form};
use futures::StreamExt;
use url::form_urlencoded;

use super::{Access, Admit, GetStatus, Password, Refused, SetCookie, SignedIn, TradeTicket};
use crate::otp::Handle;

/// Where the password page sends the password.
pub const SIGN_IN: &str = "/sign-in";
pub const WORKBENCH: &str = "/workbench";
/// On every refusal of `check`'s own, so Anvil's page knows to go to `SIGN_IN`: a forge's 401 comes through without it.
const SIGN_IN_FIRST: &str = "x-anvil-sign-in";

fn text(headers: &HeaderMap, name: impl header::AsHeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

/// A request's `Cookie` headers.
pub fn cookies(headers: &HeaderMap) -> Vec<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|c| c.to_str().ok().map(str::to_owned))
        .collect()
}

/// Whether the page that sent a request is at the address it was sent to; `None` when the request names no page.
pub fn own_origin(headers: &HeaderMap) -> Option<bool> {
    // Not `text`: an `Origin` that can't be read is one that isn't ours.
    let origin = headers.get(header::ORIGIN)?;
    let host = text(headers, header::HOST).unwrap_or_default();
    Some(origin.as_bytes() == format!("http://{host}").as_bytes())
}

/// Whether one of Anvil's own pages asks, or no page does. `Sec-Fetch-Site` is the browser's own word: a page can't set
/// it. A program that is no browser sends neither header.
pub fn own_page(headers: &HeaderMap) -> bool {
    own_origin(headers).unwrap_or_else(|| {
        text(headers, "sec-fetch-site").is_none_or(|s| s == "same-origin" || s == "none")
    })
}

/// Opening a page, by a link or in a frame, which another site may do: the app's window frames the pane so. No other
/// site may frame one (`frame-ancestors`), or read what it opens.
fn opens_a_page(method: &Method, headers: &HeaderMap) -> bool {
    method == Method::GET
        && !headers.contains_key(header::ORIGIN)
        && text(headers, "sec-fetch-mode") == Some("navigate")
}

/// The two requests that carry their own proof: the password, and the desktop pane's ticket. Neither answers with
/// anything but a redirect or the password page.
fn proves_itself(method: &Method, uri: &Uri) -> bool {
    (method == Method::POST && uri.path() == SIGN_IN)
        || (method == Method::GET && uri.path() == WORKBENCH && ticket(uri).0.is_some())
}

/// Lets a signed-in request through. Everything else gets a refusal or, opening a page, the password page; with browser
/// access off, where to turn it on.
pub async fn check(access: Handle<Access>, mut request: Request, next: Next) -> Response {
    if !own_page(request.headers()) && !opens_a_page(request.method(), request.headers()) {
        return (StatusCode::FORBIDDEN, "Not from Anvil's page").into_response();
    }
    if proves_itself(request.method(), request.uri()) {
        return next.run(request).await;
    }
    match access.send(Admit(cookies(request.headers()))).await {
        Ok(a) if a.who.is_some() => {
            let Some(signed_in) = a.signed_in else {
                return next.run(request).await;
            };
            request.extensions_mut().insert(signed_in.clone());
            cut_off(next.run(request).await, signed_in)
        }
        Ok(a) => refuse(&access, request, a.on).await,
        // Closed when the access server can't answer.
        Err(e) => {
            eprintln!("anvil: checking a request: {e}");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

async fn refuse(access: &Handle<Access>, request: Request, on: bool) -> Response {
    let page = request.method() == Method::GET
        && text(request.headers(), header::ACCEPT).is_some_and(|a| a.contains("text/html"));
    let uri = request.uri();
    let mut response = match (page, on) {
        (true, true) if uri.path() == SIGN_IN => {
            password_page(access, StatusCode::UNAUTHORIZED, &next_page(uri), None).await
        }
        (true, true) => {
            let to = uri.path_and_query().map_or("/", |p| p.as_str());
            password_page(access, StatusCode::UNAUTHORIZED, to, None).await
        }
        (true, false) => html(StatusCode::FORBIDDEN, include_str!("off.html").to_owned()),
        (false, true) => (StatusCode::UNAUTHORIZED, "Sign in to Anvil first").into_response(),
        (false, false) => (StatusCode::FORBIDDEN, "Browser access is off").into_response(),
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(SIGN_IN_FIRST, HeaderValue::from_static("1"));
    response
}

/// Ends a stream with its browser's sign-in. An answer that is whole already is left alone, or signing out would cut
/// its own: one in memory, or a unary RPC's (connectrpc gives those no size, only their content type).
fn cut_off(response: Response, signed_in: SignedIn) -> Response {
    let unary = matches!(
        text(response.headers(), header::CONTENT_TYPE),
        Some("application/json" | "application/proto")
    );
    if unary || response.body().size_hint().exact().is_some() {
        return response;
    }
    response.map(|body| Body::from_stream(body.into_data_stream().take_until(signed_in.ended())))
}

/// Runs a WebSocket, which `check` can't end from outside, until its browser's sign-in ends. Every one must run in this.
pub async fn while_signed_in(
    signed_in: Option<Extension<SignedIn>>,
    socket: impl Future<Output = ()>,
) {
    match signed_in {
        Some(Extension(signed_in)) => tokio::select! {
            () = signed_in.ended() => {}
            () = socket => {}
        },
        None => socket.await,
    }
}

/// The one page a browser that isn't signed in gets. `to` is where it goes once it is.
async fn password_page(
    access: &Handle<Access>,
    status: StatusCode,
    to: &str,
    refused: Option<&Refused>,
) -> Response {
    let name = match access.send(GetStatus).await {
        Ok(s) => s.name,
        Err(e) => {
            eprintln!("anvil: naming the password page: {e}");
            "This machine".to_owned()
        }
    };
    let to: String = form_urlencoded::byte_serialize(to.as_bytes()).collect();
    let page = include_str!("password.html")
        .replace("{{to}}", &to)
        .replace(
            "{{refused}}",
            &refused.map(ToString::to_string).unwrap_or_default(),
        )
        // The one text the reader wrote, so last: it can't fill in another.
        .replace("{{name}}", &escaped(&name));
    html(status, page)
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A page of the check's own: no script, and nothing from anywhere else.
fn html(status: StatusCode, page: String) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
            ),
        ],
        page,
    )
        .into_response()
}

fn redirect(to: &str) -> Response {
    (
        StatusCode::SEE_OTHER,
        [(header::LOCATION, to), (header::CACHE_CONTROL, "no-store")],
    )
        .into_response()
}

fn with_cookie(mut response: Response, cookie: SetCookie) -> Response {
    // Hex and fixed words: always a valid header.
    if let Ok(value) = cookie.header().parse() {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

/// Where a sign-in goes next: a path of Anvil's own, never another site (`//host`, `/\host`) nor this form.
fn next_page(uri: &Uri) -> String {
    form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .find(|(k, _)| k == "to")
        .map(|(_, to)| to.into_owned())
        .filter(|to| {
            to.starts_with('/')
                && !to.starts_with("//")
                && !to.starts_with(SIGN_IN)
                && to.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        })
        .unwrap_or_else(|| "/".to_owned())
}

#[derive(serde::Deserialize)]
pub struct Typed {
    password: String,
}

/// `POST /sign-in`: the password page's form.
pub async fn sign_in(access: Handle<Access>, uri: Uri, Form(typed): Form<Typed>) -> Response {
    let to = next_page(&uri);
    match super::sign_in(&access, Password::new(typed.password)).await {
        Ok(cookie) => with_cookie(redirect(&to), cookie),
        Err(Refused::NotOn) => redirect(&to),
        Err(refused) => {
            let (status, wait) = match &refused {
                Refused::Wrong(wait) => (StatusCode::UNAUTHORIZED, *wait),
                Refused::Wait(wait) => (StatusCode::TOO_MANY_REQUESTS, Some(*wait)),
                _ => (StatusCode::INTERNAL_SERVER_ERROR, None),
            };
            let mut page = password_page(&access, status, &to, Some(&refused)).await;
            if let Some(wait) = wait {
                page.headers_mut()
                    .insert(header::RETRY_AFTER, super::seconds(wait).into());
            }
            page
        }
    }
}

/// `GET /sign-in`, signed in already (`check` answers everyone else): on to where it goes next.
pub async fn sign_in_page(uri: Uri) -> Response {
    redirect(&next_page(&uri))
}

/// A `/workbench` address's ticket, and the address without it.
fn ticket(uri: &Uri) -> (Option<String>, String) {
    let (tickets, rest): (Vec<_>, Vec<_>) =
        form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .into_owned()
            .partition(|(key, _)| key == "ticket");
    let rest = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(rest)
        .finish();
    (
        tickets.into_iter().next().map(|(_, t)| t),
        format!("{WORKBENCH}?{rest}"),
    )
}

/// `GET /workbench`: the workbench's page. With `?ticket=…`, trades it for the pane's cookie and redirects to the same
/// address without it. A ticket that is no good gets the redirect and no cookie.
pub async fn workbench_page(access: Handle<Access>, uri: Uri) -> Response {
    let (Some(ticket), rest) = ticket(&uri) else {
        return crate::ui(uri).await.into_response();
    };
    let back = redirect(&rest);
    match access.send(TradeTicket(ticket)).await {
        Ok(Some(cookie)) => with_cookie(back, cookie),
        Ok(None) => back,
        Err(e) => {
            eprintln!("anvil: trading a workbench ticket: {e}");
            back
        }
    }
}
