//! Who may use Anvil over HTTP (`anvil_server::access`).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use anvil_server::access::{
    self, Access, Admit, At, By, GetStatus, PaneTicket, Password, Refused, SetName, SetState,
    SignOut, SignOutEverywhere, State, Status, TurnOn, Uses, Watch, Who,
    tailscale::{self, Offer, Step, Tailscale},
};
use anvil_server::actors::{Event, EventBus, Publish};
use anvil_server::ipc::{Frame, Ipc, Request};
use anvil_server::otp::Handle;
use anvil_server::workbench::Workbench;
use futures::{SinkExt, StreamExt};
use reqwest::header::{
    ACCEPT, CONTENT_TYPE, COOKIE, HeaderMap, LOCATION, ORIGIN, RETRY_AFTER, SET_COOKIE,
};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

use crate::{local_prs, support, terminals};

const PASSWORD: &str = "correct-horse-7c1f";
const FORM: &str = "application/x-www-form-urlencoded";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// No redirects: each answer is looked at itself.
fn http() -> Client {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

fn password(typed: &str) -> Password {
    Password::new(typed.to_owned())
}

/// What the password page's form sends. The tests' passwords need no escaping.
fn form(typed: &str) -> String {
    format!("username=anvil&password={typed}")
}

struct Served {
    dir: tempfile::TempDir,
    access: Handle<Access>,
    actors: anvil_server::Actors,
    /// As a browser reaches it: behind the check.
    base: String,
    now: std::sync::Arc<std::sync::atomic::AtomicI64>,
}

async fn served() -> Served {
    let dir = tempfile::tempdir().unwrap();
    let (clock, now) = support::clock(1_800_000_000_000);
    let mut anvil = support::anvil(&dir.path().join("anvil.db"), clock).await;
    // VS Code's server is the stand-in: it says what it was asked, then echoes.
    let vscode = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fake-reh");
    anvil.actors.workbench = Workbench::new(dir.path(), vscode);
    let base = anvil_server::serve_loopback(&anvil.actors, "127.0.0.1:0")
        .await
        .unwrap();
    Served {
        dir,
        access: anvil.actors.access.clone(),
        actors: anvil.actors,
        base,
        now,
    }
}

/// `served`, with a password and browser access on.
async fn on() -> Served {
    let s = served().await;
    access::set_password(&s.access, password(PASSWORD), By::Desktop)
        .await
        .unwrap();
    s.access
        .send(SetState(State::ThisMac))
        .await
        .unwrap()
        .unwrap();
    s
}

impl Served {
    /// What the password page's form sends.
    async fn type_password(&self, typed: &str) -> Response {
        http()
            .post(format!("{}/sign-in?to=%2Fqueue%3Fa%3D1", self.base))
            .header(CONTENT_TYPE, FORM)
            .body(form(typed))
            .send()
            .await
            .unwrap()
    }

    /// Signs a browser in: its cookie, as it sends it back.
    async fn browser(&self) -> String {
        cookie(self.type_password(PASSWORD).await.headers())
    }

    /// The desktop pane's cookie.
    async fn pane(&self) -> String {
        let ticket = self.access.send(PaneTicket).await.unwrap();
        let url = format!("{}/workbench?ticket={ticket}", self.base);
        cookie(http().get(url).send().await.unwrap().headers())
    }

    async fn who(&self, cookie: &str) -> Option<Who> {
        let admitted = self
            .access
            .send(Admit(vec![cookie.to_owned()], At::Loopback))
            .await;
        admitted.unwrap().who
    }

    async fn call(&self, cookie: &str, method: &str, body: Value) -> (u16, Value) {
        let res = http()
            .post(format!("{}/api/anvil.v1.{method}", self.base))
            .header(COOKIE, cookie)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = res.status().as_u16();
        (status, res.json().await.unwrap_or(Value::Null))
    }

    async fn ok(&self, cookie: &str, method: &str, body: Value) -> Value {
        let (status, v) = self.call(cookie, method, body).await;
        assert_eq!(status, 200, "{method}: {v}");
        v
    }

    /// Starts a session whose program prints back each line it is sent.
    async fn session(&self, cookie: &str) -> String {
        anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
        let cli = r#"sh -c 'while IFS= read -r l; do printf "got %s\n" "$l"; done' fake"#;
        let settings = json!({ "settings": { "terminals": { "claudeCommand": cli } } });
        self.ok(cookie, "SettingsService/UpdateSettings", settings)
            .await;
        let start = json!({ "kind": "claude", "cwd": self.dir.path(), "prompt": "", "cols": 80, "rows": 24 });
        let v = self
            .ok(cookie, "TerminalService/StartTerminal", start)
            .await;
        v["session"]["id"].as_str().unwrap().to_owned()
    }

    async fn socket(&self, cookie: &str, path: &str, token: &Value) -> terminals::Socket {
        let mut req = format!("{}{path}", self.base.replace("http://", "ws://"))
            .into_client_request()
            .unwrap();
        for (name, value) in [
            ("origin", self.base.as_str()),
            ("cookie", cookie),
            ("sec-websocket-protocol", token.as_str().unwrap_or_default()),
        ] {
            if value.is_empty() {
                continue;
            }
            req.headers_mut().insert(name, value.parse().unwrap());
        }
        tokio_tungstenite::connect_async(req).await.unwrap().0
    }

    /// A live stream as a page follows it, its request sent.
    async fn stream(&self, cookie: &str, rpc: &str) -> terminals::Socket {
        let path = format!("/stream/anvil.v1.{rpc}");
        let mut socket = self.socket(cookie, &path, &Value::Null).await;
        let request = Message::Binary(b"\0\0\0\0\x02{}".to_vec().into());
        socket.send(request).await.unwrap();
        socket
    }

    /// Everything a page keeps open: live updates (over HTTP and a WebSocket), a terminal on `session`, and VS Code.
    async fn open(&self, cookie: &str, session: &str) -> Open {
        let updates = http()
            .post(format!("{}/api/anvil.v1.HealthService/Watch", self.base))
            .header(COOKIE, cookie)
            .header(CONTENT_TYPE, "application/connect+json")
            .body(b"\0\0\0\0\x02{}".to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(updates.status(), 200);
        let terminal = self
            .ok(cookie, "TerminalService/GetTerminalToken", json!({}))
            .await;
        let vscode = self
            .ok(cookie, "WorkbenchService/StartWorkbench", json!({}))
            .await;
        let mut open = Open {
            bus: self.actors.bus.clone(),
            updates,
            stream: self.stream(cookie, "HealthService/Watch").await,
            terminal: self
                .socket(cookie, &format!("/terminal/{session}"), &terminal["token"])
                .await,
            vscode: self
                .socket(
                    cookie,
                    "/workbench/socket?reconnectionToken=r1&reconnection=false&skipWebSocketFrames=false",
                    &vscode["token"],
                )
                .await,
        };
        open.works("hello").await;
        open
    }
}

/// A socket's next message; `None` once it is closed or cut.
async fn next(socket: &mut terminals::Socket) -> Option<Message> {
    let message = socket.next().await?.ok()?;
    (!message.is_close()).then_some(message)
}

struct Open {
    bus: Handle<EventBus>,
    updates: Response,
    stream: terminals::Socket,
    terminal: terminals::Socket,
    vscode: terminals::Socket,
}

impl Open {
    /// Each of them still answers.
    async fn works(&mut self, say: &str) {
        let wait = Duration::from_secs(10);
        // As the clock's next tick, which every open page gets.
        self.bus.cast(Publish(Event::Tick(1))).unwrap();
        let tick = tokio::time::timeout(wait, self.updates.chunk()).await;
        assert!(tick.unwrap().unwrap().is_some(), "{say}: updates");
        let tick = async { while !next(&mut self.stream).await.unwrap().is_binary() {} };
        let done = tokio::time::timeout(wait, tick).await;
        assert!(done.is_ok(), "{say}: the stream's socket");
        for (what, socket) in [
            ("terminal", &mut self.terminal),
            ("VS Code", &mut self.vscode),
        ] {
            let line = Message::Binary(format!("{say}\n").into_bytes().into());
            socket.send(line).await.unwrap();
            let mut seen = String::new();
            let answer = async {
                while !seen.contains(say) {
                    let bytes = socket.next().await.unwrap().unwrap().into_data();
                    seen.push_str(&String::from_utf8_lossy(&bytes));
                }
            };
            let done = tokio::time::timeout(wait, answer).await;
            assert!(done.is_ok(), "{say}: {what} said only {seen:?}");
        }
    }

    /// Each of them ends by itself, at once.
    async fn ends(mut self, why: &str) {
        let wait = Duration::from_secs(2);
        let updates = async { while let Ok(Some(_)) = self.updates.chunk().await {} };
        let done = tokio::time::timeout(wait, updates).await;
        assert!(done.is_ok(), "{why}: updates stayed open");
        let rest = async { while next(&mut self.stream).await.is_some() {} };
        let done = tokio::time::timeout(wait, rest).await;
        assert!(done.is_ok(), "{why}: the stream's socket stayed open");
        for (what, mut socket) in [("terminal", self.terminal), ("VS Code", self.vscode)] {
            let rest = async { while let Some(Ok(Message::Binary(_))) = socket.next().await {} };
            let done = tokio::time::timeout(wait, rest).await;
            assert!(done.is_ok(), "{why}: {what} stayed open");
        }
    }
}

fn cookie(headers: &HeaderMap) -> String {
    let set = headers[SET_COOKIE].to_str().unwrap();
    set.split_once("; ").unwrap().0.to_owned()
}

/// Moves tokio's clock without waiting.
async fn pass(time: Duration) {
    tokio::time::pause();
    tokio::time::advance(time).await;
    tokio::time::resume();
}

#[tokio::test]
async fn a_pane_ticket_works_once() {
    let s = served().await;
    let open = async |ticket: &str| -> Response {
        http()
            .get(format!("{}/workbench", s.base))
            .query(&[("path", "/a folder/b&c"), ("ticket", ticket)])
            .send()
            .await
            .unwrap()
    };
    // Every answer goes to the same address without the ticket.
    let redirected = |res: &Response, ticket: &str| {
        assert_eq!(res.status(), 303);
        assert_eq!(
            res.headers()[LOCATION],
            "/workbench?path=%2Fa+folder%2Fb%26c"
        );
        assert!(!format!("{:?}", res.headers()).contains(ticket));
    };

    let ticket = s.access.send(PaneTicket).await.unwrap();
    let first = open(&ticket).await;
    redirected(&first, &ticket);
    let set = first.headers()[SET_COOKIE].to_str().unwrap();
    let (pair, attributes) = set.split_once("; ").unwrap();
    assert_eq!(
        attributes,
        "Path=/; HttpOnly; Secure; SameSite=None; Partitioned"
    );
    assert!(pair.starts_with("anvil_pane_"), "{pair}");
    assert_eq!(s.who(pair).await, Some(Who::Pane));
    let name = pair.split_once('=').unwrap().0;
    assert_eq!(s.who(&format!("{name}={ticket}")).await, None);

    let again = open(&ticket).await;
    redirected(&again, &ticket);
    assert!(!again.headers().contains_key(SET_COOKIE), "used twice");

    let unknown = open("0123").await;
    redirected(&unknown, "0123");
    assert!(
        !unknown.headers().contains_key(SET_COOKIE),
        "never given out"
    );

    let (young, old) = (
        s.access.send(PaneTicket).await.unwrap(),
        s.access.send(PaneTicket).await.unwrap(),
    );
    pass(Duration::from_secs(50)).await;
    assert!(open(&young).await.headers().contains_key(SET_COOKIE));
    pass(Duration::from_secs(11)).await;
    let late = open(&old).await;
    redirected(&late, &old);
    assert!(!late.headers().contains_key(SET_COOKIE), "too old");
}

/// The files under `dir` that hold `secret`.
fn holding(dir: &Path, secret: &str) -> Vec<std::path::PathBuf> {
    let mut found = vec![];
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_dir() {
            found.extend(holding(&path, secret));
        } else if kind.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            if bytes.windows(secret.len()).any(|w| w == secret.as_bytes()) {
                found.push(path);
            }
        }
    }
    found
}

#[tokio::test]
async fn only_hashes_are_kept_and_nothing_secret_is_logged() {
    let s = on().await;
    let first = s.browser().await;
    let value = first.split_once('=').unwrap().1.to_owned();
    assert!(value.len() >= 64, "a long random cookie");

    // Every later answer: the page signed in, a call, a wrong password, the password again.
    let mut said = String::new();
    for res in [
        http()
            .get(format!("{}/", s.base))
            .header(COOKIE, &first)
            .send()
            .await
            .unwrap(),
        http()
            .get(format!("{}/api/health", s.base))
            .header(COOKIE, &first)
            .send()
            .await
            .unwrap(),
        s.type_password("not-it").await,
        s.type_password(PASSWORD).await,
    ] {
        said += &format!("{:?}", res.headers());
        said += &res.text().await.unwrap();
    }
    said += &format!("{:?}", s.access.send(GetStatus).await.unwrap());
    for secret in [PASSWORD, value.as_str()] {
        assert!(!said.contains(secret), "in an answer");
        assert_eq!(
            holding(s.dir.path(), secret),
            Vec::<std::path::PathBuf>::new()
        );
    }
    // The search does find what is stored: the hashes.
    assert!(!holding(s.dir.path(), "$argon2id$").is_empty());

    // A sign-in is noted as used once an hour, and ends after 30 days unused.
    let used_at = async || -> i64 {
        sqlx::query_scalar("SELECT MIN(used_at) FROM sign_ins")
            .fetch_one(&s.actors.pool)
            .await
            .unwrap()
    };
    let start = used_at().await;
    let tick = |ms| s.now.fetch_add(ms, std::sync::atomic::Ordering::SeqCst);
    let second = s.browser().await;
    tick(DAY_MS / 48);
    for c in [&first, &second] {
        assert_eq!(s.who(c).await, Some(Who::Browser));
    }
    assert_eq!(used_at().await, start, "written within the hour");
    tick(29 * DAY_MS);
    assert_eq!(s.who(&first).await, Some(Who::Browser));
    tick(2 * DAY_MS);
    assert_eq!(s.who(&first).await, Some(Who::Browser), "used 2 days ago");
    assert_eq!(s.who(&second).await, None, "unused for 31 days");

    // The real binary: what it prints, and what it keeps.
    let dir = tempfile::tempdir().unwrap();
    let mut anvil = Binary::start(dir.path()).await;
    anvil.access(&["password"], PASSWORD);
    anvil.access(&["on"], "");
    let typed = http()
        .post(format!("{}/sign-in", anvil.base))
        .header(CONTENT_TYPE, FORM)
        .body(form(PASSWORD))
        .send()
        .await
        .unwrap();
    let browser = cookie(typed.headers());
    let value = browser.split_once('=').unwrap().1;
    for secret in [PASSWORD, value] {
        // The process's output is a file in `dir` too.
        assert_eq!(
            holding(dir.path(), secret),
            Vec::<std::path::PathBuf>::new()
        );
    }

    // A sign-in outlives a restart, and so does the check.
    anvil.process.kill().await.unwrap();
    let anvil = Binary::start(dir.path()).await;
    let health = http().get(format!("{}/api/health", anvil.base));
    let signed_in = health.try_clone().unwrap().header(COOKIE, &browser);
    assert_eq!(signed_in.send().await.unwrap().status(), 200);
    assert_eq!(health.send().await.unwrap().status(), 401);
}

/// A browser's request for a page, as `Accept` says it.
const HTML: &str = "text/html,application/xhtml+xml,*/*;q=0.8";

#[tokio::test]
async fn every_route_and_call_refuses_a_browser_that_is_not_signed_in() {
    let s = on().await;
    let webviews = anvil_server::start_webview_host(&s.access).await.unwrap();
    let mut paths = anvil_server::ways_in(&s.actors);
    // The list is the real one: calls, a stream, and the routes.
    assert!(paths.len() > 100, "{}", paths.len());
    for known in [
        "/api/anvil.v1.SettingsService/GetSettings",
        "/api/anvil.v1.TerminalService/GetTerminalToken",
        "/api/health",
        "/terminal/{id}",
        "/workbench/socket",
        "/workbench/resource",
        "/manifest.webmanifest",
    ] {
        assert!(paths.iter().any(|p| p == known), "{known} in {paths:?}");
    }
    // The UI's files and pages, and an address nobody has.
    paths.extend(
        [
            "/",
            "/index.html",
            "/pr/1",
            "/_app/version.json",
            "/nothing",
        ]
        .map(String::from),
    );
    let urls = paths
        .iter()
        .map(|p| format!("{}{}", s.base, p.replace("{id}", "some-session")))
        .chain(["/", "/_app/immutable/assets/index.html"].map(|p| format!("{webviews}{p}")));

    let http = http();
    for url in urls {
        for (method, accept, upgrade) in [
            (Method::GET, HTML, false),
            (Method::GET, "*/*", false),
            (Method::POST, "*/*", false),
            (Method::GET, "*/*", true),
        ] {
            // Sending the password is how a browser signs in: below.
            if url.ends_with("/sign-in") && method == Method::POST {
                continue;
            }
            let mut req = http
                .request(method.clone(), &url)
                .header(ACCEPT, accept)
                .header(
                    COOKIE,
                    "anvil_browser=1; anvil_browser_00000000=1; anvil_pane=1",
                );
            if method == Method::POST {
                req = req.header("content-type", "application/json").body("{}");
            }
            if upgrade {
                req = req
                    .header("connection", "upgrade")
                    .header("upgrade", "websocket")
                    .header("sec-websocket-version", "13")
                    .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
            }
            let res = req.send().await.unwrap();
            let what = format!("{method} {url} ({accept}, upgrade: {upgrade})");
            assert_eq!(res.status(), 401, "{what}");
            assert!(!res.headers().contains_key(SET_COOKIE), "{what}");
            assert!(res.headers().contains_key("x-anvil-sign-in"), "{what}");
            let body = res.text().await.unwrap();
            if accept == HTML {
                assert!(body.contains("type=\"password\""), "{what}: {body}");
            } else {
                assert_eq!(body, "Sign in to Anvil first", "{what}");
            }
        }
    }
    // The two requests that prove themselves: a wrong password, and a ticket that is no good.
    let wrong = s.type_password("not-it").await;
    assert_eq!(wrong.status(), 401);
    assert!(!wrong.headers().contains_key(SET_COOKIE));
    let ticket = http
        .get(format!("{}/workbench?path=/&ticket=0123", s.base))
        .send()
        .await
        .unwrap();
    assert_eq!(ticket.status(), 303);
    assert!(!ticket.headers().contains_key(SET_COOKIE));

    // Signed in, both the browser and the desktop's pane get through, to the page they asked for.
    let right = s.type_password(PASSWORD).await;
    assert_eq!(right.status(), 303);
    assert_eq!(right.headers()[LOCATION], "/queue?a=1");
    for cookie in [cookie(right.headers()), s.pane().await] {
        let get = async |url: String| {
            let res = http.get(url).header(COOKIE, &cookie).send().await.unwrap();
            res.status().as_u16()
        };
        assert_eq!(get(format!("{}/api/health", s.base)).await, 200);
        assert_eq!(get(format!("{webviews}/")).await, 404);
        let call = http
            .post(format!(
                "{}/api/anvil.v1.SettingsService/GetSettings",
                s.base
            ))
            .header(COOKIE, &cookie)
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(call.status(), 200);
    }
    // Never on to another site.
    for to in [
        "https%3A%2F%2Fevil.example",
        "%2F%2Fevil.example",
        "%2F%5Cevil.example",
    ] {
        let res = http
            .post(format!("{}/sign-in?to={to}", s.base))
            .header(CONTENT_TYPE, FORM)
            .body(form(PASSWORD))
            .send()
            .await
            .unwrap();
        assert_eq!(res.headers()[LOCATION], "/", "{to}");
    }

    // The page to send a browser to: the password's form, or on to `to` once signed in.
    let ask = http
        .get(format!("{}/sign-in?to=%2Fqueue", s.base))
        .header(ACCEPT, HTML);
    let on = ask.try_clone().unwrap().header(COOKIE, s.browser().await);
    let form = ask.send().await.unwrap();
    assert_eq!(form.status(), 401);
    let form = form.text().await.unwrap();
    assert!(form.contains("action=\"/sign-in?to=%2Fqueue\""), "{form}");
    assert_eq!(on.send().await.unwrap().headers()[LOCATION], "/queue");
}

#[tokio::test]
async fn with_access_off_no_browser_gets_in() {
    // Off from the start, on, and off again: a browser signed in between is out too.
    let s = served().await;
    let webviews = anvil_server::start_webview_host(&s.access).await.unwrap();
    let mut urls: Vec<_> = anvil_server::ways_in(&s.actors)
        .iter()
        .map(String::as_str)
        .chain(["/", "/index.html", "/pr/1", "/_app/version.json"])
        .map(|p| format!("{}{}", s.base, p.replace("{id}", "some-session")))
        .collect();
    urls.push(format!("{webviews}/_app/immutable/assets/index.html"));
    let refused = async |cookie: &str| {
        for url in &urls {
            for (method, accept) in [
                (Method::GET, HTML),
                (Method::GET, "*/*"),
                (Method::POST, "*/*"),
            ] {
                let what = format!("{method} {url} ({accept})");
                // The password's form: tried below.
                if url.ends_with("/sign-in") && method == Method::POST {
                    continue;
                }
                let mut req = http()
                    .request(method.clone(), url)
                    .header(ACCEPT, accept)
                    .header(COOKIE, cookie);
                if method == Method::POST {
                    req = req.header(CONTENT_TYPE, "application/json").body("{}");
                }
                let res = req.send().await.unwrap();
                assert_eq!(res.status(), 403, "{what}");
                assert!(res.headers().contains_key("x-anvil-sign-in"), "{what}");
                let body = res.text().await.unwrap();
                if accept == HTML {
                    assert!(body.contains("Settings › Browser access"), "{what}: {body}");
                    assert!(!body.contains("<form"), "{what}: {body}");
                } else {
                    assert_eq!(body, "Browser access is off", "{what}");
                }
            }
        }
        // The right password opens nothing either.
        let typed = s.type_password(PASSWORD).await;
        assert!(!typed.headers().contains_key(SET_COOKIE));
    };
    // The desktop's pane is no browser: its ticket works, on or off.
    let pane_works = async || {
        let pane = s.pane().await;
        s.ok(&pane, "SettingsService/GetSettings", json!({})).await;
        let files = http().get(format!("{webviews}/")).header(COOKIE, &pane);
        assert_eq!(files.send().await.unwrap().status(), 404);
    };
    refused("anvil_browser=1").await;
    pane_works().await;

    access::set_password(&s.access, password(PASSWORD), By::Desktop)
        .await
        .unwrap();
    refused("anvil_browser=1").await;
    let turn = async |state| s.access.send(SetState(state)).await.unwrap().unwrap();
    turn(State::ThisMac).await;
    let browser = s.browser().await;
    s.ok(&browser, "SettingsService/GetSettings", json!({}))
        .await;
    turn(State::Off).await;
    refused(&browser).await;
    pane_works().await;
}

#[tokio::test]
async fn another_origin_is_refused_even_when_signed_in() {
    let s = on().await;
    let http = http();
    let port = s.base.rsplit(':').next().unwrap();
    let call = "/api/anvil.v1.SettingsService/GetSettings";
    for cookie in [s.browser().await, s.pane().await] {
        let ask = async |method: Method, path: &str, headers: &[(&str, &str)]| {
            let mut req = http
                .request(method.clone(), format!("{}{path}", s.base))
                .header(COOKIE, &cookie);
            if method == Method::POST {
                req = req.header("content-type", "application/json").body("{}");
            }
            for (name, value) in headers {
                req = req.header(*name, *value);
            }
            req.send().await.unwrap().status().as_u16()
        };
        let own = format!("http://127.0.0.1:{port}");
        assert_eq!(ask(Method::POST, call, &[("origin", &own)]).await, 200);
        assert_eq!(
            ask(
                Method::GET,
                "/api/health",
                &[("sec-fetch-site", "same-origin")]
            )
            .await,
            200
        );
        // Another site, another port of this Mac (a webview, a dev server), the other name, HTTPS, a sandboxed frame.
        for origin in [
            "https://evil.example",
            "http://127.0.0.1:1",
            &format!("http://localhost:{port}"),
            &format!("https://127.0.0.1:{port}"),
            "null",
            "tauri://localhost",
        ] {
            let from = [("origin", origin)];
            assert_eq!(ask(Method::POST, call, &from).await, 403, "{origin}");
            assert_eq!(
                ask(Method::GET, "/workbench/resource?path=/x", &from).await,
                403,
                "{origin}"
            );
            let socket = [
                ("origin", origin),
                ("connection", "upgrade"),
                ("upgrade", "websocket"),
                ("sec-websocket-version", "13"),
                ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ];
            for path in [
                "/terminal/x",
                "/workbench/socket",
                "/stream/anvil.v1.HealthService/Watch",
            ] {
                assert_eq!(
                    ask(Method::GET, path, &socket).await,
                    403,
                    "{origin} {path}"
                );
            }
        }
        for site in ["cross-site", "same-site"] {
            let file = [("sec-fetch-site", site), ("sec-fetch-mode", "no-cors")];
            assert_eq!(
                ask(Method::GET, "/workbench/resource?path=/x", &file).await,
                403
            );
            assert_eq!(ask(Method::GET, "/api/health", &file).await, 403);
            // A link to a page opens it; an extension's file is no page.
            let link = [("sec-fetch-site", site), ("sec-fetch-mode", "navigate")];
            assert_ne!(ask(Method::GET, "/", &link).await, 403);
            // The app's window frames the pane so, and the pane its webviews.
            let frame = [link[0], link[1], ("sec-fetch-dest", "iframe")];
            // Let through; the page itself is there only once the UI is built.
            let framed = ask(Method::GET, "/workbench", &frame).await;
            assert!(![401, 403].contains(&framed), "{site}: {framed}");
            assert_eq!(
                ask(Method::GET, "/workbench/resource?path=/x", &link).await,
                403
            );
        }
    }
    // Another site can't send the password form, signed in or not, nor call with access off.
    let form = http
        .post(format!("{}/sign-in", s.base))
        .header(ORIGIN, "https://evil.example")
        .header(CONTENT_TYPE, FORM)
        .body(form(PASSWORD));
    assert_eq!(form.send().await.unwrap().status(), 403);
    s.access.send(SetState(State::Off)).await.unwrap().unwrap();
    let off = http
        .get(format!("{}/api/health", s.base))
        .header(ORIGIN, "https://evil.example");
    assert_eq!(off.send().await.unwrap().status(), 403);

    // Anvil listens on this machine alone.
    for addr in ["0.0.0.0:0", "[::]:0", "192.168.1.20:7878"] {
        let refused = anvil_server::bind_loopback(addr).await.unwrap_err();
        assert!(
            refused.to_string().contains("only listens on this machine"),
            "{refused}"
        );
    }
    for addr in ["127.0.0.1:0", "localhost:0"] {
        anvil_server::bind_loopback(addr).await.unwrap();
    }
}

#[tokio::test]
async fn wrong_passwords_are_slowed_down() {
    let s = on().await;
    let wait = |res: &Response| -> Option<u64> {
        let after = res.headers().get(RETRY_AFTER)?;
        after.to_str().unwrap().parse().ok()
    };
    // Two wrong ones cost nothing; the third starts the waiting, and each next one doubles it.
    for _ in 0..2 {
        let res = s.type_password("not-it").await;
        assert_eq!((res.status().as_u16(), wait(&res)), (401, None));
    }
    for seconds in [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300] {
        let res = s.type_password("not-it").await;
        assert_eq!((res.status().as_u16(), wait(&res)), (401, Some(seconds)));
        assert!(res.text().await.unwrap().contains("You can try again in"));
        if seconds > 1 {
            // Not even the right one, from any browser, until then.
            let early = s.type_password(PASSWORD).await;
            assert_eq!(early.status(), 429, "after {seconds} s");
            assert!(!early.headers().contains_key(SET_COOKIE));
            assert!(
                early
                    .text()
                    .await
                    .unwrap()
                    .contains("Too many wrong passwords")
            );
            // The same count wherever a password is taken: a browser that changes it.
            let by = By::Browser {
                current: password(PASSWORD),
            };
            let change = access::set_password(&s.access, password("other"), by).await;
            assert!(matches!(change, Err(Refused::Wait(_))), "{change:?}");
        }
        pass(Duration::from_secs(seconds)).await;
    }
    // A right one ends it.
    assert_eq!(s.type_password(PASSWORD).await.status(), 303);
    let res = s.type_password("not-it").await;
    assert_eq!((res.status().as_u16(), wait(&res)), (401, None));

    // Many at once get no extra tries: 2 more until the wait, the others not looked at.
    let many = futures::future::join_all((0..8).map(|_| s.type_password("not-it"))).await;
    let looked_at = many.iter().filter(|r| r.status() == 401).count();
    assert_eq!(looked_at, 2);

    // The desktop never waits, and its new password works at once.
    let pane = s.pane().await;
    assert_eq!(s.who(&pane).await, Some(Who::Pane));
    access::set_password(&s.access, password("new-one"), By::Desktop)
        .await
        .unwrap();
    assert_eq!(s.type_password("new-one").await.status(), 303);
}

/// The real `anvil`, with its database in `dir` and its output in `dir/output`. Killed when dropped.
struct Binary {
    process: tokio::process::Child,
    db: std::path::PathBuf,
    base: String,
}

impl Binary {
    async fn start(dir: &Path) -> Self {
        Self::with(dir, &[]).await
    }

    async fn with(dir: &Path, env: &[(&str, &str)]) -> Self {
        let said = dir.join("output");
        let output = std::fs::File::create(&said).unwrap();
        let db = dir.join("anvil.db");
        let process = tokio::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
            .env("ANVIL_DB", &db)
            .env("ANVIL_ADDR", "127.0.0.1:0")
            .env("ANVIL_SESSION_TOOLS", "off")
            .env_remove("ANVIL_TAILSCALE")
            .envs(env.iter().copied())
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        for _ in 0..200 {
            // The address it prints is the one it listens on, whatever port it was given.
            let said = std::fs::read_to_string(&said).unwrap();
            let base = said
                .lines()
                .find_map(|l| l.strip_prefix("Anvil: ")?.split(' ').next());
            if let Some(base) = base
                && reqwest::get(format!("{base}/api/health")).await.is_ok()
            {
                let base = base.to_owned();
                return Self { process, db, base };
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("Anvil never answered");
    }

    fn run(&self, args: &[&str], stdin: &str, uid: u32) -> Output {
        use std::os::unix::process::CommandExt;
        let mut child = Command::new(env!("CARGO_BIN_EXE_anvil"))
            .arg("access")
            .args(args)
            .args(["--db", self.db.to_str().unwrap()])
            .uid(uid)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A command that takes no password may be gone already.
        let _ = writeln!(child.stdin.take().unwrap(), "{stdin}");
        child.wait_with_output().unwrap()
    }

    /// As root, which must work: what it said.
    fn access(&self, args: &[&str], stdin: &str) -> String {
        let out = self.run(args, stdin, 0);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    async fn sign_in(&self, typed: &str) -> Response {
        let to = http().post(format!("{}/sign-in", self.base));
        to.header(CONTENT_TYPE, FORM)
            .body(form(typed))
            .send()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn the_password_is_replaced_from_the_desktop_or_with_sudo() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: only reads this process's user id. The tests' container runs as root.
    assert_eq!(unsafe { libc::geteuid() }, 0, "this test needs root");
    let dir = tempfile::tempdir().unwrap();
    let anvil = Binary::start(dir.path()).await;

    // Nothing to turn on without a password.
    let early = anvil.run(&["on"], "", 0);
    assert!(!early.status.success());
    assert!(String::from_utf8_lossy(&early.stderr).contains("Set a password first"));
    assert!(
        anvil
            .access(&["status"], "")
            .contains("Browser access: off\nPassword: not set")
    );

    anvil.access(&["password"], "first-one");
    anvil.access(&["on"], "");
    let signed_in = anvil.sign_in("first-one").await;
    assert_eq!(signed_in.status(), 303);
    let status = anvil.access(&["status"], "");
    assert!(status.contains("on, for this Mac only"), "{status}");
    assert!(
        status.contains("Password: set\nSigned-in browsers: 1"),
        "{status}"
    );
    let health = async || {
        let url = format!("{}/api/health", anvil.base);
        let req = http().get(url).header(COOKIE, cookie(signed_in.headers()));
        req.send().await.unwrap().status().as_u16()
    };
    assert_eq!(health().await, 200);

    // Forgotten: a new one without the old, and every browser is signed out.
    anvil.access(&["password"], "second-one");
    assert_eq!(health().await, 401);
    assert_eq!(anvil.sign_in("first-one").await.status(), 401);
    assert_eq!(anvil.sign_in("second-one").await.status(), 303);
    assert!(
        !anvil.run(&["password"], "", 0).status.success(),
        "an empty password"
    );
    assert!(
        !anvil
            .run(&["password", "as-argument"], "", 0)
            .status
            .success()
    );

    // Anyone but root is refused, even one who can open the socket.
    let open = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    open(dir.path(), 0o755);
    open(&dir.path().join("anvil.sock"), 0o666);
    for args in [["off"], ["password"], ["status"], ["ticket"]] {
        let refused = anvil.run(&args, "third-one", 65534);
        assert!(!refused.status.success(), "{args:?}");
        let said = String::from_utf8_lossy(&refused.stderr);
        assert!(said.contains("run it with sudo"), "{args:?}: {said}");
    }
    assert_eq!(anvil.sign_in("second-one").await.status(), 303);
    anvil.access(&["off"], "");
    assert!(
        anvil
            .access(&["status"], "")
            .contains("Browser access: off\nPassword: set\nSigned-in browsers: 0")
    );

    // The desktop needs no old password; a browser does, and its own sign-in ends with the change.
    let s = on().await;
    let browser = s.browser().await;
    access::set_password(&s.access, password("from-the-app"), By::Desktop)
        .await
        .unwrap();
    assert_eq!(s.who(&browser).await, None);
    let change = async |current: &str| {
        let by = By::Browser {
            current: password(current),
        };
        access::set_password(&s.access, password("from-a-browser"), by).await
    };
    assert_eq!(change("not-it").await, Err(Refused::Wrong(None)));
    assert_eq!(s.type_password("from-a-browser").await.status(), 401);
    change("from-the-app").await.unwrap();
    assert_eq!(s.type_password("from-a-browser").await.status(), 303);
}

#[tokio::test]
async fn a_live_stream_comes_over_a_websocket() {
    let s = on().await;
    let cookie = s.browser().await;
    let said = async |socket: &mut terminals::Socket| loop {
        let message = next(socket).await.expect("open");
        if let Message::Text(text) = &message {
            let frame: Value = serde_json::from_str(text).unwrap();
            if frame.get("alive").is_none() {
                return Ok(frame);
            }
        } else if let Message::Binary(bytes) = message {
            return Err(bytes);
        }
    };
    let mut stream = s.stream(&cookie, "TerminalService/WatchTerminals").await;
    let head = said(&mut stream).await.unwrap();
    assert_eq!(head["head"]["status"], 200, "{head}");
    // Connect's own bytes: a flag, the length, the message.
    let bytes = said(&mut stream).await.unwrap_err();
    assert_eq!(bytes[0], 0);
    let length = u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize;
    assert_eq!(bytes.len(), 5 + length);
    let message: Value = serde_json::from_slice(&bytes[5..]).unwrap();
    assert!(message.is_object(), "{message}");

    // Only streams: a call is refused, as Connect refuses one in a stream (a last message with the error).
    for path in ["SettingsService/GetSettings", "SettingsService/None"] {
        let mut call = s.stream(&cookie, path).await;
        said(&mut call).await.unwrap();
        let bytes = said(&mut call).await.unwrap_err();
        assert_eq!(bytes[0], 2, "{path}: {bytes:?}");
        let last: Value = serde_json::from_slice(&bytes[5..]).unwrap();
        assert!(last["error"]["code"].is_string(), "{path}: {last}");
    }
}

/// A locked phone closes nothing: its connection stays, and nothing answers on it.
#[tokio::test]
async fn a_stream_whose_page_went_silent_is_ended() {
    let s = on().await;
    let cookie = s.browser().await;
    let mut awake = s.stream(&cookie, "HealthService/Watch").await;
    let mut locked = s.stream(&cookie, "HealthService/Watch").await;
    // Reading is what answers a ping: only the one awake reads.
    let until = tokio::time::Instant::now() + Duration::from_secs(23);
    while let Ok(message) = tokio::time::timeout_at(until, next(&mut awake)).await {
        assert!(message.is_some(), "the page that answers was cut");
    }
    let rest = async { while next(&mut locked).await.is_some() {} };
    let done = tokio::time::timeout(Duration::from_secs(1), rest).await;
    assert!(done.is_ok(), "the silent page's stream goes on");
}

#[tokio::test]
async fn signing_out_everywhere_closes_open_streams_and_sockets() {
    if !terminals::may_open_pty() {
        return;
    }
    let s = on().await;
    let pane = s.pane().await;
    let session = s.session(&pane).await;
    let mut desktop = s.open(&pane, &session).await;

    // Signing out ends that browser alone.
    let (one, other) = (s.browser().await, s.browser().await);
    let ones = s.open(&one, &session).await;
    let mut others = s.open(&other, &session).await;
    s.access
        .send(SignOut(vec![format!("a=b; {one}")]))
        .await
        .unwrap()
        .unwrap();
    ones.ends("signed out").await;
    assert_eq!(s.who(&one).await, None);
    others.works("other").await;
    assert_eq!(s.who(&other).await, Some(Who::Browser));

    // Everywhere, a new password and access off end every browser's.
    let (a, b) = (s.browser().await, s.browser().await);
    let open = [
        others,
        s.open(&a, &session).await,
        s.open(&b, &session).await,
    ];
    s.access.send(SignOutEverywhere).await.unwrap().unwrap();
    for o in open {
        o.ends("signed out everywhere").await;
    }
    for cookie in [&other, &a, &b] {
        assert_eq!(s.who(cookie).await, None);
    }

    let open = s.open(&s.browser().await, &session).await;
    access::set_password(&s.access, password(PASSWORD), By::Desktop)
        .await
        .unwrap();
    open.ends("a new password").await;

    let open = s.open(&s.browser().await, &session).await;
    s.access.send(SetState(State::Off)).await.unwrap().unwrap();
    open.ends("access off").await;

    // A database that fails keeps nobody in; signing out again, once it works, deletes the row too.
    s.access
        .send(SetState(State::ThisMac))
        .await
        .unwrap()
        .unwrap();
    let sql = async |sql: &'static str| {
        sqlx::query(sql).execute(&s.actors.pool).await.unwrap();
    };
    let (a, b) = (s.browser().await, s.browser().await);
    sql("CREATE TRIGGER full BEFORE DELETE ON sign_ins BEGIN SELECT RAISE(ABORT, 'full'); END")
        .await;
    let one = s.access.send(SignOut(vec![a.clone()])).await.unwrap();
    assert!(matches!(one, Err(Refused::Failed(_))), "{one:?}");
    assert_eq!(s.who(&a).await, None);
    assert_eq!(s.who(&b).await, Some(Who::Browser));
    let all = s.access.send(SignOutEverywhere).await.unwrap();
    assert!(matches!(all, Err(Refused::Failed(_))), "{all:?}");
    assert_eq!(s.who(&b).await, None);
    sql("DROP TRIGGER full").await;
    for cookie in [a, b] {
        s.access.send(SignOut(vec![cookie])).await.unwrap().unwrap();
    }
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sign_ins")
        .fetch_one(&s.actors.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);

    // The call that signs out is still answered: only a stream is cut. connectrpc gives neither's size.
    for (kind, body) in [
        ("application/json", "done"),
        ("application/connect+json", ""),
    ] {
        let (out, access) = (s.access.clone(), s.access.clone());
        let sign_out = axum::routing::get(async move || {
            out.send(SignOutEverywhere).await.unwrap().unwrap();
            let body = futures::stream::iter([Ok::<_, std::io::Error>("done")]);
            ([(CONTENT_TYPE, kind)], axum::body::Body::from_stream(body))
        });
        let app = axum::Router::new().route("/", sign_out);
        let app = app.layer(axum::middleware::from_fn(move |request, next| {
            access::http::check(access.clone(), request, next)
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let res = http().get(at).header(COOKIE, s.browser().await).send();
        assert_eq!(res.await.unwrap().text().await.unwrap(), body, "{kind}");
    }

    // The desktop noticed nothing, and the session behind the terminals went on.
    desktop.works("desktop").await;
    assert_eq!(s.who(&pane).await, Some(Who::Pane));
}

/// The name is from before the reader changed this: nothing asks for the password again. The goal's final gate finds
/// the test by its name.
#[tokio::test]
async fn a_merge_an_approval_and_a_terminal_need_a_recent_password() {
    if !terminals::may_open_pty() {
        return;
    }
    let s = on().await;
    let days = |n| {
        s.now
            .fetch_add(n * DAY_MS, std::sync::atomic::Ordering::SeqCst)
    };
    let browser = s.browser().await;
    // The password was typed 58 days ago, and the browser used since.
    days(29);
    assert_eq!(s.who(&browser).await, Some(Who::Browser));
    days(29);

    let repo = local_prs::repo(s.dir.path());
    let path = repo.display().to_string();
    let head = local_prs::git(&repo, &["rev-parse", "feature"]);
    let pr = json!({ "local": { "path": path }, "index": 1 });
    let create = json!({ "path": path, "head": "feature", "base": "main", "title": "Feature", "body": "Why." });
    s.ok(&browser, "LocalService/CreateLocalPr", create).await;
    let approve = json!({ "pr": pr, "event": "approve", "body": "Good.", "headSha": head });
    s.ok(&browser, "PrService/SubmitReview", approve).await;
    let merge = json!({ "pr": pr, "kind": "merge", "headSha": head, "method": "squash" });
    let v = s.ok(&browser, "PrService/RunPrAction", merge).await;
    assert_eq!(v["actions"]["state"], "merged", "{v}");
    // A terminal and VS Code.
    let session = s.session(&browser).await;
    s.open(&browser, &session).await;
    // A card's approval: no card waits here, and the browser is told just what the desktop's pane is.
    let pane = s.pane().await;
    for card in [
        "IssueService/DecideProposal",
        "GoalService/DecideGoalProposal",
    ] {
        let decide = json!({ "sessionId": session, "decision": "DECISION_APPROVE" });
        let said = s.call(&browser, card, decide.clone()).await;
        assert_eq!(said, s.call(&pane, card, decide).await, "{card}");
        assert!(![401, 403].contains(&said.0), "{card}: {said:?}");
    }

    // The server ends a sign-in, whatever the page does: on signing out, a new password, and 30 days unused.
    let refused = async |cookie: &str| {
        let (status, _) = s
            .call(cookie, "TerminalService/GetTerminalToken", json!({}))
            .await;
        status == 401
    };
    assert!(!refused(&browser).await);
    let signed_out = s.access.send(SignOut(vec![browser.clone()])).await;
    signed_out.unwrap().unwrap();
    assert!(refused(&browser).await, "signed out");
    let browser = s.browser().await;
    let change = async |current: &str| {
        let by = By::Browser {
            current: password(current),
        };
        access::set_password(&s.access, password("new-one"), by).await
    };
    // Only this needs the current password.
    assert_eq!(change("not-it").await, Err(Refused::Wrong(None)));
    assert!(!refused(&browser).await);
    change(PASSWORD).await.unwrap();
    assert!(refused(&browser).await, "a new password");
    let browser = cookie(s.type_password("new-one").await.headers());
    days(30);
    let watch = s.access.send(Watch).await.unwrap();
    assert!(refused(&browser).await, "unused for 30 days");
    assert!(watch.has_changed().unwrap(), "whoever watches hears of it");
}

/// What the app's window gets for a call, over IPC: the status and the answer.
async fn from_the_app(s: &Served, method: &str, body: Value) -> (u16, Value) {
    let ipc = Ipc::new(anvil_server::app(&s.actors));
    let (tx, mut frames) = tokio::sync::mpsc::unbounded_channel();
    let request = Request {
        method: "POST".into(),
        path: format!("/api/anvil.v1.{method}"),
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_string().into_bytes(),
    };
    ipc.fetch(1, request, move |frame| tx.send(frame).is_ok());
    let (mut code, mut answer) = (0, vec![]);
    while let Some(frame) = frames.recv().await {
        match frame {
            Frame::Head { status, .. } => code = status,
            Frame::Chunk(bytes) => answer.extend_from_slice(&bytes),
            Frame::End => break,
            Frame::Error(e) => panic!("{method}: {e}"),
            Frame::Size(_) => panic!("{method}: a terminal's frame"),
        }
    }
    (code, serde_json::from_slice(&answer).unwrap())
}

#[tokio::test]
async fn only_the_app_sets_a_password_without_the_current_one() {
    let s = served().await;
    let set = |password: &str, current: &str| json!({ "password": password, "current": current });
    const SET: &str = "AccessService/SetPassword";
    const STATE: &str = "AccessService/SetAccess";
    let on = json!({ "state": "ACCESS_STATE_THIS_MAC" });

    // The app, from nothing: a password first, then on, at the address served.
    assert_eq!(from_the_app(&s, STATE, on.clone()).await.0, 400);
    assert_eq!(from_the_app(&s, SET, set("", "")).await.0, 400);
    assert_eq!(from_the_app(&s, SET, set(PASSWORD, "")).await.0, 200);
    let (status, now) = from_the_app(&s, STATE, on).await;
    assert_eq!(status, 200, "{now}");
    assert_eq!(now["access"]["state"], "ACCESS_STATE_THIS_MAC");
    assert_eq!(now["access"]["address"], s.base);
    assert!(!now.to_string().contains(PASSWORD));

    // A browser and the desktop's own pane, which runs extensions, give the current one.
    for cookie in [s.browser().await, s.pane().await] {
        for current in ["", "not-it"] {
            let (status, said) = s.call(&cookie, SET, set("taken-over", current)).await;
            assert_eq!(status, 403, "{said}");
        }
        // Still the password; and the right one ends the tries.
        assert_eq!(s.type_password(PASSWORD).await.status(), 303);
    }
    let browser = s.browser().await;
    s.ok(&browser, SET, set("second-one", PASSWORD)).await;
    assert_eq!(s.who(&browser).await, None);
    assert_eq!(from_the_app(&s, SET, set("third-one", "")).await.0, 200);

    // Signing out is this browser's alone.
    let two = [
        cookie(s.type_password("third-one").await.headers()),
        cookie(s.type_password("third-one").await.headers()),
    ];
    s.ok(&two[0], "AccessService/SignOut", json!({})).await;
    assert_eq!(s.who(&two[0]).await, None);
    assert_eq!(s.who(&two[1]).await, Some(Who::Browser));
    s.ok(&two[1], "AccessService/SignOutEverywhere", json!({}))
        .await;
    assert_eq!(s.who(&two[1]).await, None);
}

/// A page can hear an older status after its own call's answer: only the next one puts it right.
#[tokio::test]
async fn whoever_watches_hears_of_every_change() {
    let s = on().await;
    let mut watch = s.access.send(Watch).await.unwrap();
    let mut heard = |what: &str| {
        assert!(watch.has_changed().unwrap(), "{what}");
        watch.mark_unchanged();
    };
    let one = s.browser().await;
    heard("a sign-in");
    s.access
        .send(SetName("Studio".into()))
        .await
        .unwrap()
        .unwrap();
    heard("a new name");
    s.access.send(SignOut(vec![one])).await.unwrap().unwrap();
    heard("one browser signed out");
    s.access.send(SignOutEverywhere).await.unwrap().unwrap();
    heard("every browser signed out");
    access::set_password(&s.access, password(PASSWORD), By::Desktop)
        .await
        .unwrap();
    heard("a password from the app");
}

#[tokio::test]
async fn the_password_page_has_a_name_when_the_access_server_is_gone() {
    let mut s = served().await;
    s.actors.access = Handle::new();
    let listener = anvil_server::bind_loopback("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, anvil_server::served(&s.actors)).await });
    let page = http()
        .post(format!("{base}/sign-in"))
        .header(CONTENT_TYPE, FORM)
        .body(form(PASSWORD))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), 500);
    let page = page.text().await.unwrap();
    assert!(
        page.contains("<title>This machine · Anvil</title>"),
        "{page}"
    );
}

/// What a phone's home screen shows: only the password page comes without a sign-in, with the icon inside it.
#[tokio::test]
async fn the_home_screen_app_is_named_after_this_anvil_and_needs_a_sign_in() {
    let s = on().await;
    let name = r#"Studio "2" <b> \ }"#;
    s.access.send(SetName(name.into())).await.unwrap().unwrap();
    let get = |path: &str| http().get(format!("{}{path}", s.base));

    let refused = get("/manifest.webmanifest").send().await.unwrap();
    assert_eq!(refused.status(), 401);
    assert_eq!(refused.text().await.unwrap(), "Sign in to Anvil first");

    let page = get("/inbox")
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    let policy = page.headers()["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("img-src data:;"), "{policy}");
    let page = page.text().await.unwrap();
    assert!(
        page.contains(r#"<link rel="apple-touch-icon" href="data:image/png;base64,iVBOR"#),
        "{page}"
    );
    assert!(
        page.contains(r#"content="Studio &quot;2&quot; &lt;b&gt; \ }""#),
        "{page}"
    );

    let manifest = get("/manifest.webmanifest")
        .header(COOKIE, s.browser().await)
        .send()
        .await
        .unwrap();
    assert_eq!(
        manifest.headers()[CONTENT_TYPE],
        "application/manifest+json"
    );
    let manifest: Value = serde_json::from_str(&manifest.text().await.unwrap()).unwrap();
    assert_eq!(manifest["short_name"], name);
    assert_eq!(manifest["name"], format!("{name} · Anvil"));
    assert_eq!(manifest["display"], "standalone");
    let icon = manifest["icons"][0]["src"].as_str().unwrap();
    assert!(icon.starts_with("data:image/png;base64,iVBOR"), "{icon}");
}

const NAME: &str = "studio.tail1234.ts.net";

/// The stand-in for Tailscale (tests/fake-tailscale), in a folder of its own.
struct Fake(tempfile::TempDir);

impl Fake {
    /// Connected as `NAME`, with someone else's pages there already: on 443, on another name's 8443, and 8444 public.
    fn new() -> Self {
        let fake = Self(tempfile::tempdir().unwrap());
        // A link, not a copy: a program just written can be "busy" while another test starts one.
        let program = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fake-tailscale/tailscale.mjs")
            .canonicalize()
            .unwrap();
        std::os::unix::fs::symlink(program, fake.program()).unwrap();
        fake.put(
            "status.json",
            &json!({
                "BackendState": "Running",
                "Self": { "DNSName": format!("{NAME}.") },
                "CertDomains": [NAME],
            }),
        );
        fake.put("serve.json", &Self::theirs());
        fake
    }

    fn theirs() -> Value {
        json!({
            "TCP": { "443": { "HTTPS": true } },
            "Web": { format!("{NAME}:443"): { "Handlers": { "/": { "Proxy": "http://127.0.0.1:3000" } } } },
            "AllowFunnel": { format!("{NAME}:8444"): true },
        })
    }

    fn program(&self) -> std::path::PathBuf {
        self.0.path().join("tailscale")
    }

    fn put(&self, name: &str, value: &Value) {
        std::fs::write(self.0.path().join(name), value.to_string()).unwrap();
    }

    fn remove(&self, name: &str) {
        std::fs::remove_file(self.0.path().join(name)).unwrap();
    }

    fn serve(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.0.path().join("serve.json")).unwrap()).unwrap()
    }

    /// The calls that change something.
    fn changes(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.0.path().join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str::<Vec<String>>(l).unwrap())
            .filter(|args| args[0] == "serve" && args[1] != "status")
            .collect()
    }
}

/// `served`, with a password and the stand-in.
async fn beside(fake: &Fake) -> Served {
    let s = served().await;
    access::set_password(&s.access, password(PASSWORD), By::Desktop)
        .await
        .unwrap();
    let uses = Uses(Tailscale::at(fake.program()));
    s.access.send(uses).await.unwrap();
    s
}

/// `beside`, with browser access on through Tailscale.
async fn on_tailscale(fake: &Fake) -> Served {
    let s = beside(fake).await;
    s.agree().await;
    let now = s.settled().await;
    assert_eq!((now.state, &now.problem), (State::Tailscale, &None));
    s
}

impl Served {
    async fn agree(&self) -> Offer {
        let offer = tailscale::offer(&self.access).await.unwrap();
        self.access
            .send(TurnOn(offer.clone()))
            .await
            .unwrap()
            .unwrap();
        offer
    }

    async fn status(&self) -> Status {
        self.access.send(GetStatus).await.unwrap()
    }

    async fn until(&self, what: &str, holds: impl Fn(&Status) -> bool) -> Status {
        for _ in 0..500 {
            let now = self.status().await;
            if holds(&now) {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never {what}");
    }

    async fn settled(&self) -> Status {
        self.until("settled", |s| s.step.is_none()).await
    }

    async fn turn(&self, state: State) {
        self.access.send(SetState(state)).await.unwrap().unwrap();
    }

    /// A request as Tailscale passes it on: to `host`, over HTTPS.
    fn through(&self, method: Method, host: &str, path: &str) -> reqwest::RequestBuilder {
        http()
            .request(method, format!("{}{path}", self.base))
            .header("host", host)
            .header("x-forwarded-proto", "https")
    }

    /// What signing in at `host`, through Tailscale, answers.
    async fn sign_in_through(&self, host: &str) -> Response {
        self.through(Method::POST, host, "/sign-in")
            .header(ORIGIN, format!("https://{host}"))
            .header(CONTENT_TYPE, FORM)
            .body(form(PASSWORD))
            .send()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn tests_never_find_the_real_tailscale() {
    use std::os::unix::fs::PermissionsExt;
    const DEBUG: &str = "This is a debug build of Anvil, which never looks for Tailscale";
    // As installed: first on PATH, and it leaves a mark when it runs.
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("bin");
    std::fs::create_dir(&real).unwrap();
    let ran = dir.path().join("ran");
    let program = real.join("tailscale");
    std::fs::write(&program, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", real.display(), std::env::var("PATH").unwrap());

    let offered = async |env: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let anvil = Binary::with(dir.path(), env).await;
        anvil.access(&["password"], PASSWORD);
        anvil.access(&["on"], "");
        let cookie = cookie(anvil.sign_in(PASSWORD).await.headers());
        let url = format!("{}/api/anvil.v1.AccessService/OfferTailscale", anvil.base);
        let asked = http().post(url).header(COOKIE, cookie).json(&json!({}));
        asked.send().await.unwrap().text().await.unwrap()
    };
    let said = offered(&[("PATH", &path)]).await;
    assert!(said.contains(DEBUG), "{said}");
    // The stand-in it is given is the one it runs.
    let fake = Fake::new();
    let given = fake.program();
    let said = offered(&[
        ("PATH", &path),
        ("ANVIL_TAILSCALE", given.to_str().unwrap()),
    ])
    .await;
    assert!(said.contains(NAME), "{said}");
    assert!(!ran.exists(), "the installed Tailscale ran");

    // A server a test starts has none at all.
    let s = served().await;
    let said = tailscale::offer(&s.access).await.unwrap_err();
    assert!(said.contains(DEBUG), "{said}");
}

#[tokio::test]
async fn tailscale_gets_only_what_was_agreed_and_loses_only_that() {
    let fake = Fake::new();
    let s = beside(&fake).await;
    let theirs = Fake::theirs();

    // Looking changes nothing. 443 is someone's, and 8444 would be public.
    let offer = tailscale::offer(&s.access).await.unwrap();
    assert_eq!(offer.anvil, format!("https://{NAME}:8443"));
    assert_eq!(offer.previews, format!("https://{NAME}:8445"));
    assert_eq!(fake.changes(), Vec::<Vec<String>>::new());
    assert_eq!(s.status().await.state, State::Off);

    // Agreed to something else, or not through the agreement at all: nothing is added.
    let other = Offer {
        previews: format!("https://{NAME}:9000"),
        ..offer.clone()
    };
    s.access.send(TurnOn(other)).await.unwrap().unwrap();
    let now = s.settled().await;
    assert!(now.problem.unwrap().contains("added nothing"));
    let direct = s.access.send(SetState(State::Tailscale)).await.unwrap();
    assert!(matches!(direct, Err(Refused::Tailscale(_))), "{direct:?}");
    assert_eq!(fake.changes(), Vec::<Vec<String>>::new());

    // Agreed: those two and no more, on once Anvil answered there. Whoever was signed in on this Mac is out.
    s.turn(State::ThisMac).await;
    let browser = s.browser().await;
    std::fs::write(fake.0.path().join("hold"), "").unwrap();
    s.agree().await;
    let connecting = s
        .until("connecting", |s| s.step == Some(Step::Connecting))
        .await;
    assert_eq!(connecting.state, State::ThisMac);
    let twice = s.access.send(TurnOn(offer.clone())).await.unwrap();
    assert_eq!(twice, Err(Refused::Busy));
    fake.remove("hold");
    let now = s.settled().await;
    assert_eq!((now.state, now.problem), (State::Tailscale, None));
    assert_eq!(now.address, Some(offer.anvil.clone()));
    assert_eq!(s.who(&browser).await, None);
    assert_eq!(now.browsers, 0);
    let on = fake.serve();
    let page = |port: u16| on["Web"][format!("{NAME}:{port}")]["Handlers"]["/"]["Proxy"].clone();
    assert_eq!(page(443), "http://127.0.0.1:3000");
    assert_eq!(page(8443), s.base);
    assert_ne!(page(8445), Value::Null);
    assert_eq!(on["Web"].as_object().unwrap().len(), 3);
    assert_eq!(on["AllowFunnel"], theirs["AllowFunnel"]);

    // Off: both go, and nothing else.
    s.turn(State::Off).await;
    let now = s.settled().await;
    assert_eq!((now.state, now.problem), (State::Off, None));
    assert_eq!(fake.serve(), theirs);

    // One that someone changed since is theirs; the other page they put beside Anvil's stays too.
    s.agree().await;
    s.settled().await;
    let mut changed = fake.serve();
    changed["Web"][format!("{NAME}:8443")]["Handlers"]["/"] =
        json!({ "Proxy": "http://127.0.0.1:9" });
    changed["Web"][format!("{NAME}:8445")]["Handlers"]["/mine"] = json!({ "Text": "hi" });
    fake.put("serve.json", &changed);
    s.turn(State::Off).await;
    assert_eq!(s.settled().await.problem, None);
    changed["Web"][format!("{NAME}:8445")]["Handlers"] = json!({ "/mine": { "Text": "hi" } });
    assert_eq!(fake.serve(), changed);
    fake.put("serve.json", &theirs);

    // Half-way failures: the second entry, then the first call. What was added goes again, and the reason is said.
    for part in ["--https=8445 http", "call"] {
        fake.put("fail.json", &json!([part, "no luck today"]));
        s.agree().await;
        let now = s.settled().await;
        assert_eq!(now.state, State::Off, "{part}");
        assert!(now.problem.unwrap().contains("no luck today"), "{part}");
        assert_eq!(fake.serve(), theirs, "{part}");
    }
    fake.remove("fail.json");

    // Turned off meanwhile: it ends without being on.
    std::fs::write(fake.0.path().join("hold"), "").unwrap();
    s.agree().await;
    s.until("connecting", |s| s.step == Some(Step::Connecting))
        .await;
    s.turn(State::Off).await;
    fake.remove("hold");
    let now = s.settled().await;
    assert_eq!((now.state, now.problem), (State::Off, None));
    assert_eq!(fake.serve(), theirs);

    // Tailscale doesn't let go: access is off all the same, it says so, and turning off again tries again.
    s.agree().await;
    s.settled().await;
    fake.put("fail.json", &json!(["off", "not now"]));
    s.turn(State::Off).await;
    let now = s.settled().await;
    assert_eq!(now.state, State::Off);
    assert!(now.problem.unwrap().contains("not now"));
    fake.remove("fail.json");
    s.turn(State::Off).await;
    assert_eq!(s.settled().await.problem, None);
    assert_eq!(fake.serve(), theirs);

    // Tailscale that can't do it says why before anything is added.
    let before = fake.changes().len();
    for (status, why) in [
        (json!({ "BackendState": "Stopped" }), "isn't connected"),
        (
            json!({ "BackendState": "Running", "Self": { "DNSName": format!("{NAME}.") } }),
            "HTTPS is off",
        ),
    ] {
        fake.put("status.json", &status);
        let said = tailscale::offer(&s.access).await.unwrap_err();
        assert!(said.contains(why), "{said}");
    }
    assert_eq!(fake.changes().len(), before);
}

#[tokio::test]
async fn what_a_stopped_anvil_left_in_tailscale_waits_for_the_reader() {
    let fake = Fake::new();
    let s = beside(&fake).await;
    std::fs::write(fake.0.path().join("hold"), "").unwrap();
    s.agree().await;
    s.until("connecting", |s| s.step == Some(Step::Connecting))
        .await;
    // The database as an Anvil that stops now leaves it, opened by the next one.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("anvil.db");
    sqlx::query("VACUUM INTO ?")
        .bind(db.to_str().unwrap())
        .execute(&s.actors.pool)
        .await
        .unwrap();
    s.turn(State::Off).await;
    let left = fake.serve();
    let (clock, now) = support::clock(1_800_000_000_000);
    let actors = support::anvil(&db, clock).await.actors;
    let base = anvil_server::serve_loopback(&actors, "127.0.0.1:0")
        .await
        .unwrap();
    let next = Served {
        access: actors.access.clone(),
        dir,
        actors,
        base,
        now,
    };
    let uses = Uses(Tailscale::at(fake.program()));
    next.access.send(uses).await.unwrap();
    let status = next.status().await;
    assert_eq!((status.state, status.step), (State::Off, None));
    let said = status.problem.unwrap();
    assert!(said.contains(&format!("https://{NAME}:8443")), "{said}");
    assert_eq!(fake.serve(), left, "nothing changes by itself");
    next.turn(State::Off).await;
    assert_eq!(next.settled().await.problem, None);
    assert_eq!(fake.serve(), Fake::theirs());
}

#[tokio::test]
async fn vs_code_previews_use_an_address_the_caller_can_reach() {
    const START: &str = "WorkbenchService/StartWorkbench";
    let fake = Fake::new();
    let s = on_tailscale(&fake).await;
    let previews = format!("https://{NAME}:8445");
    let webviews = fake.serve()["Web"][format!("{NAME}:8445")]["Handlers"]["/"]["Proxy"]
        .as_str()
        .unwrap()
        .to_owned();

    let host = format!("{NAME}:8443");
    let browser = cookie(s.sign_in_through(&host).await.headers());
    let res = s
        .through(Method::POST, &host, &format!("/api/anvil.v1.{START}"))
        .header(COOKIE, &browser)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let said: Value = res.json().await.unwrap();
    assert_eq!(said["webviewOrigin"], previews);
    // That port answers the browser's own cookie, and nobody without it.
    for (cookie, status) in [(browser.as_str(), 404), ("a=1", 401)] {
        let asked = http()
            .get(format!("{webviews}/"))
            .header("host", format!("{NAME}:8445"))
            .header("x-forwarded-proto", "https")
            .header(COOKIE, cookie);
        assert_eq!(asked.send().await.unwrap().status(), status);
    }

    // The desktop's pane stays on loopback, by the name its page has; so does a browser on this Mac.
    let pane = s.pane().await;
    assert_eq!(
        s.ok(&pane, START, json!({})).await["webviewOrigin"],
        webviews
    );
    s.turn(State::ThisMac).await;
    s.settled().await;
    let browser = s.browser().await;
    let on_mac = s.ok(&browser, START, json!({})).await;
    assert_eq!(on_mac["webviewOrigin"], webviews);
    let by_name = http()
        .post(format!("{}/api/anvil.v1.{START}", s.base))
        .header("host", s.base.replace("http://127.0.0.1", "localhost"))
        .header(COOKIE, &browser)
        .json(&json!({}));
    let by_name: Value = by_name.send().await.unwrap().json().await.unwrap();
    assert_eq!(
        by_name["webviewOrigin"],
        webviews.replace("127.0.0.1", "localhost")
    );

    // The port is kept: the next Anvil on this database takes it again, or another while it is taken.
    drop(s);
    let dir = tempfile::tempdir().unwrap();
    let port = async |anvil: Binary| {
        anvil.access(&["password"], PASSWORD);
        anvil.access(&["on"], "");
        let cookie = cookie(anvil.sign_in(PASSWORD).await.headers());
        let url = format!("{}/api/anvil.v1.{START}", anvil.base);
        let said = http().post(url).header(COOKIE, cookie).json(&json!({}));
        let said: Value = said.send().await.unwrap().json().await.unwrap();
        said["webviewOrigin"].as_str().unwrap().to_owned()
    };
    let first = port(Binary::start(dir.path()).await).await;
    let taken = first.replace("http://", "");
    let again = port(free_again(&taken, dir.path()).await).await;
    assert_eq!(again, first);
    let _other = wait_free(&taken).await;
    assert_ne!(port(Binary::start(dir.path()).await).await, first);
}

/// Waits until a killed Anvil's port is free and takes it, so no other test can in between.
async fn wait_free(addr: &str) -> std::net::TcpListener {
    for _ in 0..200 {
        if let Ok(held) = std::net::TcpListener::bind(addr) {
            return held;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{addr} stays taken");
}

async fn free_again(addr: &str, dir: &Path) -> Binary {
    drop(wait_free(addr).await);
    Binary::start(dir).await
}

#[tokio::test]
async fn only_the_chosen_address_is_answered() {
    let fake = Fake::new();
    let s = beside(&fake).await;
    let host = format!("{NAME}:8443");
    const HEALTH: &str = "/api/health";
    let status = async |req: reqwest::RequestBuilder| req.send().await.unwrap().status().as_u16();
    // The desktop's pane, by ticket on loopback, works in every state.
    let pane_works = async || {
        let pane = s.pane().await;
        s.ok(&pane, "SettingsService/GetSettings", json!({})).await;
        // It is loopback's alone.
        let elsewhere = s.through(Method::GET, &host, HEALTH).header(COOKIE, &pane);
        assert!([401, 403].contains(&status(elsewhere).await));
    };
    // A name Anvil isn't at gets the same few words, whatever it asks and whatever cookie it has.
    let nowhere = async |req: reqwest::RequestBuilder, what: &str| {
        let res = req.header(ACCEPT, HTML).send().await.unwrap();
        assert_eq!(res.status(), 403, "{what}");
        assert!(!res.headers().contains_key(SET_COOKIE), "{what}");
        let said = res.text().await.unwrap();
        assert_eq!(said, "Anvil doesn't answer at this address", "{what}");
    };

    // Off, then this Mac only: no name answers, even with a signed-in browser's cookie or the password.
    pane_works().await;
    nowhere(s.through(Method::GET, &host, "/"), "off").await;
    s.turn(State::ThisMac).await;
    pane_works().await;
    let signed_in = s.type_password(PASSWORD).await;
    let set = signed_in.headers()[SET_COOKIE].to_str().unwrap();
    assert!(!set.contains("Secure"), "http: {set}");
    let here = cookie(signed_in.headers());
    let url = format!("{}{HEALTH}", s.base);
    assert_eq!(status(http().get(&url).header(COOKIE, &here)).await, 200);
    nowhere(
        s.through(Method::GET, &host, "/").header(COOKIE, &here),
        "this Mac",
    )
    .await;
    assert_eq!(s.sign_in_through(&host).await.status(), 403);

    // Tailscale: that name over HTTPS, and no other way in.
    s.agree().await;
    assert_eq!(s.settled().await.state, State::Tailscale);
    pane_works().await;
    let page = s.through(Method::GET, &host, "/").header(ACCEPT, HTML);
    let page = page.send().await.unwrap();
    assert_eq!(page.status(), 401);
    assert!(page.text().await.unwrap().contains("type=\"password\""));
    let signed_in = s.sign_in_through(&host).await;
    assert_eq!(signed_in.status(), 303);
    let set = signed_in.headers()[SET_COOKIE].to_str().unwrap();
    assert!(set.ends_with("; Secure"), "https: {set}");
    let browser = cookie(signed_in.headers());
    let with = |req: reqwest::RequestBuilder| req.header(COOKIE, &browser);
    assert_eq!(
        status(with(s.through(Method::GET, &host, HEALTH))).await,
        200
    );
    let shouting = host.to_uppercase();
    assert_eq!(
        status(with(s.through(Method::GET, &shouting, HEALTH))).await,
        200
    );
    // A page of that address may call; one of this Mac, of plain HTTP or of the previews' port may not.
    for (origin, expected) in [
        (format!("https://{host}"), 200),
        (format!("http://{host}"), 403),
        (format!("https://{NAME}:8445"), 403),
        (s.base.clone(), 403),
    ] {
        let call = with(s.through(Method::GET, &host, HEALTH)).header(ORIGIN, &origin);
        assert_eq!(status(call).await, expected, "{origin}");
    }
    let plain = http().get(&url).header("host", &host);
    nowhere(with(plain), "http").await;
    let public = s.through(Method::GET, &host, "/");
    nowhere(
        with(public.header("tailscale-funnel-request", "?1")),
        "public",
    )
    .await;
    for other in ["100.101.102.103", "studio", "evil.example", "[fd7a::1]"] {
        nowhere(with(s.through(Method::GET, other, "/")), other).await;
    }
    // Loopback says where Anvil is, takes no password and no browser, and still no page of another origin.
    let mac = with(http().get(format!("{}/pr/1", s.base))).header(ACCEPT, HTML);
    let mac = mac.send().await.unwrap();
    assert_eq!(mac.status(), 403);
    let said = mac.text().await.unwrap();
    assert!(said.contains(&format!("href=\"https://{host}\"")), "{said}");
    assert!(!said.contains("<form"), "{said}");
    assert_eq!(status(with(http().get(&url))).await, 403);
    let typed = s.type_password(PASSWORD).await;
    assert_eq!(typed.status(), 403);
    assert!(!typed.headers().contains_key(SET_COOKIE));

    // Started again on another port: Tailscale leads nowhere, Settings says so, and nothing changes by itself.
    let before = fake.serve();
    assert_eq!(s.status().await.problem, None);
    anvil_server::serve_loopback(&s.actors, "127.0.0.1:0")
        .await
        .unwrap();
    let now = s.status().await;
    assert_eq!((now.state, now.step), (State::Tailscale, None));
    assert!(now.problem.unwrap().contains("This address is down"));
    assert_eq!(fake.serve(), before);
}
