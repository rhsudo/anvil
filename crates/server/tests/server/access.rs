//! Who may use Anvil over HTTP (`anvil_server::access`).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use anvil_server::access::{
    self, Access, Admit, By, GetStatus, PaneTicket, Password, Refused, SetState, State, Who,
};
use anvil_server::otp::Handle;
use reqwest::header::{
    ACCEPT, CONTENT_TYPE, COOKIE, HeaderMap, LOCATION, ORIGIN, RETRY_AFTER, SET_COOKIE,
};
use reqwest::{Client, Method, Response};

use crate::support;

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
    let anvil = support::anvil(&dir.path().join("anvil.db"), clock).await;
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
        let admitted = self.access.send(Admit(vec![cookie.to_owned()])).await;
        admitted.unwrap().who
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

    // Off, a browser on this Mac works as before (until the page that says otherwise).
    s.access.send(SetState(State::Off)).await.unwrap().unwrap();
    let off = http
        .get(format!("{}/api/health", s.base))
        .send()
        .await
        .unwrap();
    assert_eq!(off.status(), 200);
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
            for path in ["/terminal/x", "/workbench/socket"] {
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
        let port = {
            let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            free.local_addr().unwrap().port()
        };
        let output = std::fs::File::create(dir.join("output")).unwrap();
        let (db, base) = (dir.join("anvil.db"), format!("http://127.0.0.1:{port}"));
        let process = tokio::process::Command::new(env!("CARGO_BIN_EXE_anvil"))
            .env("ANVIL_DB", &db)
            .env("ANVIL_ADDR", format!("127.0.0.1:{port}"))
            .env("ANVIL_SESSION_TOOLS", "off")
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        for _ in 0..200 {
            if reqwest::get(format!("{base}/api/health")).await.is_ok() {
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
    for args in [["off"], ["password"], ["status"]] {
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
