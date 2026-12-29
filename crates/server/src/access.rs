//! Who may use Anvil over HTTP. The access server is the one owner of whether browser access is on, the password's hash
//! and the sign-ins; `http` is the check that asks it on every request. The desktop's VS Code pane never types the
//! password: it is a page on loopback HTTP inside the app's window, so the window asks for a ticket over IPC and the
//! pane's first request trades it for a cookie. Passwords, tickets and cookies are never logged; only hashes are stored.

pub mod http;
pub mod tailscale;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::local::terminals::random_hex;
use crate::otp::{CallError, Ctx, GenServer, Handle, HandleCall, Reply};
use crate::review::queue::Clock;
use crate::{casts, requests};
use tailscale::{Entry, Offer, Step, Stopped, Tailscale, What};

const TICKET_LIFE: Duration = Duration::from_secs(60);
const HOUR_MS: i64 = 60 * 60 * 1000;
/// A browser that isn't used for this long is signed out.
const UNUSED_MS: i64 = 30 * 24 * HOUR_MS;
/// This many wrong passwords in a row are free; from then on each next try waits, twice as long each time.
const FREE_TRIES: u32 = 3;
const LONGEST_NAME: usize = 60;
const LONGEST_WAIT: Duration = Duration::from_secs(5 * 60);
/// The cookies' names, each followed by `_` and this Anvil's id: cookies aren't kept apart by port, so two Anvils on
/// one Mac would overwrite each other's.
const PANE_COOKIE: &str = "anvil_pane";
const BROWSER_COOKIE: &str = "anvil_browser";

/// Whether a browser may sign in, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    /// At Anvil's loopback address.
    ThisMac,
    /// At this machine's HTTPS name on the reader's Tailscale network, and nowhere else.
    Tailscale,
}

/// Which of Anvil's addresses a request came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    Loopback,
    /// This name, over HTTPS.
    Name(String),
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Off => "off",
            State::ThisMac => "this_mac",
            State::Tailscale => "tailscale",
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        [State::Off, State::ThisMac, State::Tailscale]
            .into_iter()
            .find(|s| s.as_str() == text)
            .ok_or_else(|| format!("unknown access state {text:?}"))
    }
}

/// A password as typed. No `Debug` and no serialised form, so it can't be logged or returned by accident.
#[derive(Clone)]
pub struct Password(String);

impl Password {
    pub fn new(typed: String) -> Self {
        Self(typed)
    }
}

/// A `Set-Cookie` that signs a browser or the pane in. No `Debug`: it holds the sign-in.
pub struct SetCookie(String);

impl SetCookie {
    /// For the response's header, and nothing else.
    pub fn header(self) -> String {
        self.0
    }
}

/// Who sets a password.
pub enum By {
    /// The app's window, over IPC.
    Desktop,
    /// `sudo anvil access`.
    Root,
    /// A signed-in browser, which gives the password it replaces.
    Browser { current: Password },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The wrong password; how long until the next try, when it has to wait.
    Wrong(Option<Duration>),
    /// Too many wrong passwords: not even looked at.
    Wait(Duration),
    /// An empty password can't be set.
    Empty,
    /// Not a name: more than one line, or too long.
    Name,
    /// Access is off, or no password is set yet.
    NotOn,
    NoPassword,
    /// Anvil is still at work with Tailscale, or it is on already.
    Busy,
    /// Tailscale's reason, in plain words.
    Tailscale(String),
    Failed(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Wrong(None) => f.write_str("Wrong password."),
            Refused::Wrong(Some(w)) => {
                write!(f, "Wrong password. You can try again in {}.", spoken(*w))
            }
            Refused::Wait(w) => write!(
                f,
                "Too many wrong passwords. You can try again in {}.",
                spoken(*w)
            ),
            Refused::Empty => f.write_str("The password is empty."),
            Refused::Name => write!(
                f,
                "A name is one line of at most {LONGEST_NAME} characters."
            ),
            Refused::NotOn => f.write_str("Browser access is off."),
            Refused::NoPassword => f.write_str("Set a password first."),
            Refused::Busy => f.write_str(
                "Anvil is setting Tailscale up or using it already. Turn browser access off first.",
            ),
            Refused::Tailscale(why) => f.write_str(why),
            Refused::Failed(e) => write!(f, "Anvil could not do it: {e}"),
        }
    }
}

impl From<CallError> for Refused {
    fn from(e: CallError) -> Self {
        Refused::Failed(e.to_string())
    }
}

impl From<sqlx::Error> for Refused {
    fn from(e: sqlx::Error) -> Self {
        Refused::Failed(e.to_string())
    }
}

/// Whole seconds, rounded up: "1 second", "40 seconds".
pub(crate) fn seconds(wait: Duration) -> u64 {
    wait.as_millis().div_ceil(1000) as u64
}

fn spoken(wait: Duration) -> String {
    match seconds(wait) {
        1 => "1 second".into(),
        n => format!("{n} seconds"),
    }
}

/// Who a request comes from, by its cookies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Pane,
    Browser,
}

pub struct Admitted {
    pub state: State,
    /// Whether a password lets a browser in at the address this request came to.
    pub here: bool,
    /// Where it does; `None` while access is off.
    pub address: Option<String>,
    pub who: Option<Who>,
    /// A browser's: what stays open after the request ends with it. The desktop's pane has none, so it is never cut.
    pub signed_in: Option<SignedIn>,
}

/// A browser's sign-in, as an open stream or socket watches it.
#[derive(Clone)]
pub struct SignedIn {
    open: watch::Receiver<()>,
    id: String,
}

impl SignedIn {
    /// What others may know it by (`SignIns`): neither its cookie nor the cookie's hash.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns once the sign-in has ended.
    pub async fn ended(mut self) {
        while self.open.changed().await.is_ok() {}
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// This Anvil's name: the one it was given, else the machine's.
    pub name: String,
    pub state: State,
    pub password_set: bool,
    pub browsers: usize,
    /// Where browsers open Anvil, or would once access is on; `None` when it serves nowhere.
    pub address: Option<String>,
    /// What Anvil is doing with Tailscale now.
    pub step: Option<Step>,
    /// What the reader should know: a set-up that failed, or an address that is down.
    pub problem: Option<String>,
}

/// What this server is told as Anvil starts, kept when it restarts.
#[derive(Clone, Default)]
pub struct Ground {
    pub tailscale: Tailscale,
    /// Where Anvil listens.
    pub anvil: Option<SocketAddr>,
    /// Where VS Code's webview host does.
    pub webview: Option<SocketAddr>,
}
pub type SharedGround = Arc<Mutex<Ground>>;

/// What a job with Tailscale works from.
pub struct Work {
    pub tailscale: Tailscale,
    pub anvil: Option<SocketAddr>,
    pub webview: Option<SocketAddr>,
    pub entries: Vec<Entry>,
}

/// Anvil's work with Tailscale. One job at a time.
enum Setup {
    Idle,
    /// `dropped`: the reader turned access off meanwhile, so it ends by removing what it added.
    Running {
        step: Step,
        dropped: bool,
    },
    Failed(String),
}

fn urls(entries: &[Entry]) -> String {
    entries
        .iter()
        .map(Entry::url)
        .collect::<Vec<_>>()
        .join(" and ")
}

/// The machine's own name: on a Mac the one in System Settings, else the host name.
async fn machine_name() -> &'static str {
    static NAME: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    async fn says(program: &str, args: &[&str]) -> Option<String> {
        let out = tokio::process::Command::new(program)
            .args(args)
            .output()
            .await
            .ok()?;
        let name = String::from_utf8(out.stdout).ok()?.trim().to_owned();
        (out.status.success() && !name.is_empty()).then_some(name)
    }
    NAME.get_or_init(|| async {
        match says("/usr/sbin/scutil", &["--get", "ComputerName"]).await {
            Some(name) => name,
            None => says("hostname", &[]).await.unwrap_or("This machine".into()),
        }
    })
    .await
}

struct Browser {
    /// The sign-in's id.
    id: String,
    /// As stored: up to an hour behind.
    used_at: i64,
    /// Never sent on: dropping it, by whatever takes this entry away, ends every `SignedIn`. A restart of the access
    /// server does too, and the browser, still in the table, connects again.
    open: watch::Sender<()>,
}

impl Browser {
    fn new(id: String, used_at: i64) -> Self {
        let open = watch::Sender::new(());
        Self { id, used_at, open }
    }
}

pub struct Access {
    pool: SqlitePool,
    now: Clock,
    /// This Anvil among those on this Mac: part of its cookies' names.
    id: String,
    state: State,
    /// The password's Argon2id hash.
    password: Option<String>,
    /// The name this Anvil was given; `None` is the machine's own.
    name: Option<String>,
    /// The signed-in browsers, by their cookie's hash.
    browsers: HashMap<String, Browser>,
    /// Passwords tried since the last right one, counted before they are checked: many at once get no extra tries.
    tries: u32,
    wait_until: Option<Instant>,
    /// Goes up when the password or the state changes: a password checked before then signs nobody in.
    epoch: u64,
    /// The tickets not traded yet, and when each was given out.
    tickets: HashMap<String, Instant>,
    panes: HashSet<String>,
    ground: SharedGround,
    webview_port: Option<u16>,
    /// What Anvil added to Tailscale, or is adding.
    entries: Vec<Entry>,
    setup: Setup,
    /// Tells every `Watch` to read the status again: sent by whatever changes something `GetStatus` answers.
    changed: watch::Sender<()>,
}

/// A ticket for one load of the desktop's pane. Only the app's window may ask, over IPC.
pub struct PaneTicket;
/// Trades a ticket for the pane's cookie; `None` when it is unknown, used or too old.
pub struct TradeTicket(pub String);
/// Whose cookies these are (a request's `Cookie` headers), at the address the request came to.
pub struct Admit(pub Vec<String>, pub At);
/// Turns browser access on for this Mac, or off. A change signs every browser out: a sign-in is for one address.
/// Tailscale has its own way on, `TurnOn`.
pub struct SetState(pub State);
/// Turns it on through Tailscale, adding what `tailscale::offer` showed. Answers at once; `Watch` tells how it goes.
pub struct TurnOn(pub Offer);
/// The Tailscale program, as Anvil starts.
pub struct Uses(pub Tailscale);
/// Anvil listens here.
pub struct Serves(pub SocketAddr);
/// The port VS Code's webview host had last; `None` before the first.
pub struct WebviewPort;
/// The webview host listens here.
pub struct ServesWebviews(pub SocketAddr);
/// Where a caller at this address reaches the webview host.
pub struct Previews(pub At);
/// A change since the last look; ends when this server does.
pub struct Watch;
/// Only a job with Tailscale (`tailscale`) sends these three.
pub struct GetGround;
pub struct GetEntries;
pub enum Report {
    /// About to add these.
    Adding(Vec<Entry>),
    Connecting,
    /// All of it is there and answers.
    On,
    Removed(What),
    /// The job is over, with nothing of Anvil's left in Tailscale unless it says so.
    Ended(Option<String>),
}
/// Signs out the browser these cookies are (a request's `Cookie` headers).
pub struct SignOut(pub Vec<String>);
/// Names this Anvil; empty is the machine's own name again.
pub struct SetName(pub String);
/// Signs every browser out; access stays on.
pub struct SignOutEverywhere;
/// The ids of the browsers signed in now.
pub struct SignIns;
pub struct GetStatus;
/// Counts a try and gives what to check it against. Only `checked` sends it.
pub struct Try {
    _private: (),
}
/// What a checked password is for.
enum Then {
    SignIn,
    Replace(String),
}
/// A try's result. Only `checked` sends it.
pub struct Tried {
    epoch: u64,
    right: bool,
    then: Then,
}
/// Stores a password's hash. Only `set_password` sends it, for a caller who needs no old password.
pub struct Store {
    hash: String,
}
/// What to check a try against.
pub struct Against {
    hash: String,
    epoch: u64,
}

requests!(Access, Call {
    PaneTicket => String;
    TradeTicket => Option<SetCookie>;
    Admit => Admitted;
    SetState => Result<(), Refused>;
    TurnOn => Result<(), Refused>;
    Uses => ();
    Serves => ();
    WebviewPort => Option<u16>;
    ServesWebviews => Result<(), Refused>;
    Previews => Option<String>;
    Watch => watch::Receiver<()>;
    GetGround => Work;
    GetEntries => Vec<Entry>;
    Report => Result<(), Stopped>;
    SignOut => Result<(), Refused>;
    SignOutEverywhere => Result<(), Refused>;
    SignIns => HashSet<String>;
    SetName => Result<(), Refused>;
    GetStatus => Status;
    Try => Result<Against, Refused>;
    Tried => Result<Option<SetCookie>, Refused>;
    Store => Result<(), Refused>;
});
casts!(Access, Cast {});

fn hashed(cookie: &str) -> String {
    Sha256::digest(cookie.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The cookies in a request's `Cookie` headers.
fn cookies(headers: &[String]) -> impl Iterator<Item = (&str, &str)> {
    headers
        .iter()
        .flat_map(|h| h.split(';'))
        .filter_map(|c| c.trim().split_once('='))
}

/// Hashing is slow on purpose, so it runs beside the server's loop.
async fn slow<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, Refused> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Refused::Failed(e.to_string()))
}

async fn hash(password: Password) -> Result<String, Refused> {
    if password.0.is_empty() {
        return Err(Refused::Empty);
    }
    slow(move || {
        let hash: Result<PasswordHash, _> = Argon2::default().hash_password(password.0.as_bytes());
        hash.map(|h| h.to_string())
            .map_err(|e| Refused::Failed(e.to_string()))
    })
    .await?
}

/// Checks a password a browser typed, and does `then` when it is right.
async fn checked(
    access: &Handle<Access>,
    typed: Password,
    then: Then,
) -> Result<Option<SetCookie>, Refused> {
    let Against { hash, epoch } = access.send(Try { _private: () }).await??;
    let right = slow(move || {
        PasswordHash::new(&hash).is_ok_and(|h| {
            Argon2::default()
                .verify_password(typed.0.as_bytes(), &h)
                .is_ok()
        })
    })
    .await?;
    access.send(Tried { epoch, right, then }).await?
}

/// Signs a browser in: the cookie to give it.
pub async fn sign_in(access: &Handle<Access>, typed: Password) -> Result<SetCookie, Refused> {
    checked(access, typed, Then::SignIn)
        .await?
        .ok_or(Refused::NotOn)
}

/// Sets the password, which signs every browser out. Only a browser needs the old one.
pub async fn set_password(
    access: &Handle<Access>,
    password: Password,
    by: By,
) -> Result<(), Refused> {
    let hash = hash(password).await?;
    match by {
        By::Desktop | By::Root => access.send(Store { hash }).await?,
        By::Browser { current } => checked(access, current, Then::Replace(hash))
            .await
            .map(drop),
    }
}

/// What `anvil access` asks of a running Anvil, over its socket (`local::mcp`).
#[derive(serde::Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
enum Command {
    Password {
        password: String,
    },
    On,
    Off,
    Status,
    /// The desktop pane's ticket, for the browser tests that stand in for the app's window. Not in a build we ship.
    #[cfg(debug_assertions)]
    Ticket,
}

/// Answers `anvil access`. Only for root: the caller checks that.
pub async fn command(access: &Handle<Access>, input: serde_json::Value) -> Result<String, String> {
    let command = serde_json::from_value(input).map_err(|_| "Not an access command.".to_owned())?;
    let done: Result<String, Refused> = async {
        Ok(match command {
            Command::Password { password } => {
                set_password(access, Password(password), By::Root).await?;
                "The password is set. Every browser is signed out.".into()
            }
            Command::On => {
                access.send(SetState(State::ThisMac)).await??;
                "Browser access is on, for this Mac only.".into()
            }
            Command::Off => {
                access.send(SetState(State::Off)).await??;
                "Browser access is off. Every browser is signed out.".into()
            }
            #[cfg(debug_assertions)]
            Command::Ticket => access.send(PaneTicket).await?,
            Command::Status => {
                let s = access.send(GetStatus).await?;
                let on = match s.state {
                    State::Off => "off",
                    State::ThisMac => "on, for this Mac only",
                    State::Tailscale => "on, through Tailscale",
                };
                let more = [
                    s.address.map(|a| format!("\nAddress: {a}")),
                    s.problem.map(|p| format!("\nProblem: {p}")),
                ];
                let password = if s.password_set { "set" } else { "not set" };
                format!(
                    "Browser access: {on}\nPassword: {password}\nSigned-in browsers: {}{}",
                    s.browsers,
                    more.into_iter().flatten().collect::<String>()
                )
            }
        })
    }
    .await;
    done.map_err(|e| e.to_string())
}

impl Access {
    /// How long until a password may be tried.
    fn wait(&self) -> Option<Duration> {
        self.wait_until
            .map(|until| until.saturating_duration_since(Instant::now()))
            .filter(|left| !left.is_zero())
    }

    /// After `FREE_TRIES`: 1 second, 2, 4, up to `LONGEST_WAIT`.
    fn start_wait(&mut self) {
        if let Some(over) = self.tries.checked_sub(FREE_TRIES) {
            let wait = Duration::from_secs(1 << over.min(16)).min(LONGEST_WAIT);
            self.wait_until = Some(Instant::now() + wait);
        }
    }

    fn ground(&self) -> MutexGuard<'_, Ground> {
        self.ground.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn entry(&self, what: What) -> Option<&Entry> {
        self.entries.iter().find(|e| e.what == what)
    }

    fn loopback(&self) -> Option<String> {
        self.ground().anvil.map(|a| format!("http://{a}"))
    }

    /// Where browsers open Anvil while access is on.
    fn address(&self) -> Option<String> {
        match self.state {
            State::Tailscale => self.entry(What::Anvil).map(Entry::url),
            State::Off | State::ThisMac => self.loopback(),
        }
    }

    /// Whether the chosen address is `at`.
    fn here(&self, at: &At) -> bool {
        match (self.state, at) {
            (State::ThisMac, At::Loopback) => true,
            (State::Tailscale, At::Name(name)) => self.entries.iter().any(|e| e.name == *name),
            _ => false,
        }
    }

    /// Whether Tailscale's entries point at a port that Anvil could not get this time.
    fn down(&self) -> bool {
        let ground = self.ground();
        let served = |what| match what {
            What::Anvil => ground.anvil,
            What::Previews => ground.webview,
        };
        self.state == State::Tailscale
            && !self
                .entries
                .iter()
                .all(|e| served(e.what).is_some_and(|a| e.target == format!("http://{a}")))
    }

    fn problem(&self) -> Option<String> {
        match &self.setup {
            Setup::Failed(why) => Some(why.clone()),
            _ if self.down() => Some(
                "This address is down: Anvil could not get the port that Tailscale leads to. Quit the program that has \
                 it and start Anvil again, or turn browser access off and on."
                    .into(),
            ),
            _ => None,
        }
    }

    async fn store_state(&mut self, state: State) -> Result<(), Refused> {
        sqlx::query("UPDATE access SET state = ?")
            .bind(state.as_str())
            .execute(&self.pool)
            .await?;
        let moved = self.state != state;
        self.state = state;
        self.epoch += 1;
        if moved || state == State::Off {
            self.sign_everyone_out().await?;
        }
        Ok(())
    }

    async fn store_webview_port(&mut self, port: Option<u16>) -> Result<(), Refused> {
        if self.webview_port != port {
            sqlx::query("UPDATE access SET webview_port = ?")
                .bind(port)
                .execute(&self.pool)
                .await?;
            self.webview_port = port;
        }
        Ok(())
    }

    async fn store_entries(&mut self, entries: Vec<Entry>) -> Result<(), Refused> {
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query("DELETE FROM tailscale_entries")
            .execute(&mut *tx)
            .await?;
        for e in &entries {
            sqlx::query(
                "INSERT INTO tailscale_entries (what, name, port, target) VALUES (?, ?, ?, ?)",
            )
            .bind(e.what.as_str())
            .bind(&e.name)
            .bind(e.port)
            .bind(&e.target)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        self.entries = entries;
        Ok(())
    }

    async fn sign_everyone_out(&mut self) -> Result<(), Refused> {
        // First: a database that fails keeps nobody in.
        self.browsers.clear();
        self.changed.send_replace(());
        sqlx::query("DELETE FROM sign_ins")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn replace(&mut self, hash: String) -> Result<(), Refused> {
        let mut tx = crate::begin(&self.pool).await?;
        sqlx::query("UPDATE access SET password = ?")
            .bind(&hash)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM sign_ins")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.password = Some(hash);
        self.browsers.clear();
        self.forget_tries();
        self.epoch += 1;
        self.changed.send_replace(());
        Ok(())
    }

    fn forget_tries(&mut self) {
        self.tries = 0;
        self.wait_until = None;
    }

    async fn new_browser(&mut self) -> Result<SetCookie, Refused> {
        let cookie = random_hex(32);
        let (hash, now, id) = (hashed(&cookie), (self.now)(), random_hex(16));
        sqlx::query("INSERT INTO sign_ins (cookie, used_at, id) VALUES (?, ?, ?)")
            .bind(&hash)
            .bind(now)
            .bind(&id)
            .execute(&self.pool)
            .await?;
        self.browsers.insert(hash, Browser::new(id, now));
        // Lax: a link to Anvil from another page opens signed in. `http` refuses everything else from another site.
        // The server ends a sign-in; the cookie itself lasts as long as browsers let one.
        let secure = match self.state {
            State::Tailscale => "; Secure",
            // WebKit keeps no `Secure` cookie from http.
            State::Off | State::ThisMac => "",
        };
        Ok(SetCookie(format!(
            "{BROWSER_COOKIE}_{}={cookie}; Path=/; HttpOnly; SameSite=Lax; Max-Age=34560000{secure}",
            self.id
        )))
    }

    /// The sign-in `cookie` is, if any; notes that it was used.
    async fn browser(&mut self, cookie: &str) -> Option<SignedIn> {
        let hash = hashed(cookie);
        let now = (self.now)();
        let browser = self.browsers.get_mut(&hash)?;
        let signed_in = SignedIn {
            open: browser.open.subscribe(),
            id: browser.id.clone(),
        };
        let since = now - browser.used_at;
        let write = if since >= UNUSED_MS {
            self.browsers.remove(&hash);
            self.changed.send_replace(());
            sqlx::query("DELETE FROM sign_ins WHERE cookie = ?").bind(&hash)
        } else if since >= HOUR_MS {
            browser.used_at = now;
            sqlx::query("UPDATE sign_ins SET used_at = ? WHERE cookie = ?")
                .bind(now)
                .bind(&hash)
        } else {
            return Some(signed_in);
        };
        if let Err(e) = write.execute(&self.pool).await {
            eprintln!("anvil: noting when a browser was last used: {e}");
        }
        (since < UNUSED_MS).then_some(signed_in)
    }
}

impl GenServer for Access {
    type Args = (SqlitePool, Clock, SharedGround);
    type Call = Call;
    type Cast = Cast;
    type Info = ();

    async fn init((pool, now, ground): Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        let failed = |e: sqlx::Error| format!("reading browser access: {e}");
        type Row = (String, Option<String>, Option<String>, Option<u16>);
        let (state, password, name, webview_port): Row =
            sqlx::query_as("SELECT state, password, name, webview_port FROM access")
                .fetch_one(&pool)
                .await
                .map_err(failed)?;
        let state = State::parse(&state)?;
        let entries: Vec<(String, String, u16, String)> =
            sqlx::query_as("SELECT what, name, port, target FROM tailscale_entries ORDER BY what")
                .fetch_all(&pool)
                .await
                .map_err(failed)?;
        let entries = entries
            .into_iter()
            .map(|(what, name, port, target)| {
                Ok(Entry {
                    what: What::parse(&what)?,
                    name,
                    port,
                    target,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        sqlx::query("DELETE FROM sign_ins WHERE used_at <= ?")
            .bind(now() - UNUSED_MS)
            .execute(&pool)
            .await
            .map_err(failed)?;
        let browsers: Vec<(String, String, i64)> =
            sqlx::query_as("SELECT cookie, id, used_at FROM sign_ins")
                .fetch_all(&pool)
                .await
                .map_err(failed)?;
        let path = pool.connect_options().get_filename().to_path_buf();
        // The same path however it was written, so a restart keeps its browsers' cookies.
        let path = path.canonicalize().unwrap_or(path);
        Ok(Self {
            id: hashed(&path.to_string_lossy())[..8].to_owned(),
            // Only the reader changes Tailscale, so what is left waits for them.
            setup: match state != State::Tailscale && !entries.is_empty() {
                true => Setup::Failed(format!(
                    "Anvil stopped while it was changing Tailscale. What it added may still be there: {}.",
                    urls(&entries)
                )),
                false => Setup::Idle,
            },
            state,
            ground,
            webview_port,
            entries,
            changed: watch::Sender::new(()),
            password,
            name,
            browsers: browsers
                .into_iter()
                .map(|(cookie, id, used_at)| (cookie, Browser::new(id, used_at)))
                .collect(),
            pool,
            now,
            tries: 0,
            wait_until: None,
            epoch: 0,
            tickets: HashMap::new(),
            panes: HashSet::new(),
        })
    }
}

impl HandleCall<PaneTicket> for Access {
    async fn handle_call(&mut self, _: PaneTicket, _: &Ctx<Self>) -> Reply<Self, PaneTicket> {
        self.tickets
            .retain(|_, given| given.elapsed() < TICKET_LIFE);
        let ticket = random_hex(32);
        self.tickets.insert(ticket.clone(), Instant::now());
        Reply::now(ticket)
    }
}

impl HandleCall<TradeTicket> for Access {
    async fn handle_call(
        &mut self,
        TradeTicket(ticket): TradeTicket,
        _: &Ctx<Self>,
    ) -> Reply<Self, TradeTicket> {
        let given = self.tickets.remove(&ticket);
        Reply::now(given.filter(|g| g.elapsed() < TICKET_LIFE).map(|_| {
            let pane = random_hex(32);
            self.panes.insert(hashed(&pane));
            // WebKit sends a framed page's cookie back only when it is `Partitioned`, which needs `Secure` and
            // `SameSite=None`; it accepts `Secure` on http://127.0.0.1.
            SetCookie(format!(
                "{PANE_COOKIE}_{}={pane}; Path=/; HttpOnly; Secure; SameSite=None; Partitioned",
                self.id
            ))
        }))
    }
}

impl HandleCall<Admit> for Access {
    async fn handle_call(
        &mut self,
        Admit(headers, at): Admit,
        _: &Ctx<Self>,
    ) -> Reply<Self, Admit> {
        let here = self.here(&at);
        let (pane, browser) = (
            format!("{PANE_COOKIE}_{}", self.id),
            format!("{BROWSER_COOKIE}_{}", self.id),
        );
        let (mut who, mut signed_in) = (None, None);
        for (name, value) in cookies(&headers) {
            if name == pane && at == At::Loopback && self.panes.contains(&hashed(value)) {
                who = Some(Who::Pane);
            } else if name == browser && here {
                signed_in = self.browser(value).await;
                who = signed_in.as_ref().map(|_| Who::Browser);
            }
            if who.is_some() {
                break;
            }
        }
        Reply::now(Admitted {
            state: self.state,
            here,
            address: (self.state != State::Off).then(|| self.address()).flatten(),
            who,
            signed_in,
        })
    }
}

impl HandleCall<SignOut> for Access {
    async fn handle_call(
        &mut self,
        SignOut(headers): SignOut,
        _: &Ctx<Self>,
    ) -> Reply<Self, SignOut> {
        let ours = format!("{BROWSER_COOKIE}_{}", self.id);
        for (_, value) in cookies(&headers).filter(|(name, _)| *name == ours) {
            let hash = hashed(value);
            // First, as in `sign_everyone_out`; signing out again deletes a row that stayed.
            self.browsers.remove(&hash);
            self.changed.send_replace(());
            let gone = sqlx::query("DELETE FROM sign_ins WHERE cookie = ?")
                .bind(&hash)
                .execute(&self.pool);
            if let Err(e) = gone.await {
                return Reply::now(Err(e.into()));
            }
        }
        Reply::now(Ok(()))
    }
}

impl HandleCall<SignOutEverywhere> for Access {
    async fn handle_call(
        &mut self,
        _: SignOutEverywhere,
        _: &Ctx<Self>,
    ) -> Reply<Self, SignOutEverywhere> {
        Reply::now(self.sign_everyone_out().await)
    }
}

impl HandleCall<SignIns> for Access {
    async fn handle_call(&mut self, _: SignIns, _: &Ctx<Self>) -> Reply<Self, SignIns> {
        // One unused for too long is signed out when it next asks: until then it is still listed.
        let oldest = (self.now)() - UNUSED_MS;
        let used = self.browsers.values().filter(|b| b.used_at > oldest);
        Reply::now(used.map(|b| b.id.clone()).collect())
    }
}

impl HandleCall<SetName> for Access {
    async fn handle_call(&mut self, SetName(name): SetName, _: &Ctx<Self>) -> Reply<Self, SetName> {
        let name = name.trim().to_owned();
        if name.chars().count() > LONGEST_NAME || name.chars().any(char::is_control) {
            return Reply::now(Err(Refused::Name));
        }
        let name = (!name.is_empty()).then_some(name);
        let stored = sqlx::query("UPDATE access SET name = ?")
            .bind(&name)
            .execute(&self.pool);
        if let Err(e) = stored.await {
            return Reply::now(Err(e.into()));
        }
        self.name = name;
        self.changed.send_replace(());
        Reply::now(Ok(()))
    }
}

impl HandleCall<SetState> for Access {
    async fn handle_call(
        &mut self,
        SetState(state): SetState,
        me: &Ctx<Self>,
    ) -> Reply<Self, SetState> {
        if state == State::Tailscale {
            return Reply::now(Err(Refused::Tailscale(
                "Look at what Anvil will add to Tailscale first.".into(),
            )));
        }
        if state != State::Off && self.password.is_none() {
            return Reply::now(Err(Refused::NoPassword));
        }
        // Browsers first: they are out even when Tailscale doesn't answer.
        let done = self.store_state(state).await;
        match &mut self.setup {
            Setup::Running { step, dropped } => (*step, *dropped) = (Step::Removing, true),
            Setup::Idle | Setup::Failed(_) if self.entries.is_empty() => self.setup = Setup::Idle,
            Setup::Idle | Setup::Failed(_) => {
                self.setup = Setup::Running {
                    step: Step::Removing,
                    dropped: true,
                };
                let tailscale = self.ground().tailscale.clone();
                tokio::spawn(tailscale::clean_up(me.handle(), tailscale, None));
            }
        }
        self.changed.send_replace(());
        Reply::now(done)
    }
}

impl HandleCall<GetStatus> for Access {
    async fn handle_call(&mut self, _: GetStatus, _: &Ctx<Self>) -> Reply<Self, GetStatus> {
        let name = match &self.name {
            Some(name) => name.clone(),
            None => machine_name().await.to_owned(),
        };
        Reply::now(Status {
            name,
            state: self.state,
            password_set: self.password.is_some(),
            browsers: self.browsers.len(),
            address: self.address(),
            step: match self.setup {
                Setup::Running { step, .. } => Some(step),
                Setup::Idle | Setup::Failed(_) => None,
            },
            problem: self.problem(),
        })
    }
}

impl HandleCall<Try> for Access {
    async fn handle_call(&mut self, _: Try, _: &Ctx<Self>) -> Reply<Self, Try> {
        let (Some(hash), true) = (self.password.clone(), self.state != State::Off) else {
            return Reply::now(Err(Refused::NotOn));
        };
        if let Some(left) = self.wait() {
            return Reply::now(Err(Refused::Wait(left)));
        }
        self.tries += 1;
        self.start_wait();
        Reply::now(Ok(Against {
            hash,
            epoch: self.epoch,
        }))
    }
}

impl HandleCall<Tried> for Access {
    async fn handle_call(&mut self, tried: Tried, _: &Ctx<Self>) -> Reply<Self, Tried> {
        if !tried.right || tried.epoch != self.epoch {
            // From the answer on, not from when the slow hash began.
            self.start_wait();
            return Reply::now(Err(Refused::Wrong(self.wait())));
        }
        self.forget_tries();
        let done = match tried.then {
            Then::SignIn => self.new_browser().await.map(Some),
            Then::Replace(hash) => self.replace(hash).await.map(|()| None),
        };
        self.changed.send_replace(());
        Reply::now(done)
    }
}

impl HandleCall<Store> for Access {
    async fn handle_call(&mut self, Store { hash }: Store, _: &Ctx<Self>) -> Reply<Self, Store> {
        Reply::now(self.replace(hash).await)
    }
}

impl HandleCall<TurnOn> for Access {
    async fn handle_call(&mut self, TurnOn(agreed): TurnOn, me: &Ctx<Self>) -> Reply<Self, TurnOn> {
        if self.password.is_none() {
            return Reply::now(Err(Refused::NoPassword));
        }
        if self.state == State::Tailscale || matches!(self.setup, Setup::Running { .. }) {
            return Reply::now(Err(Refused::Busy));
        }
        self.setup = Setup::Running {
            step: Step::Adding,
            dropped: false,
        };
        self.changed.send_replace(());
        let tailscale = self.ground().tailscale.clone();
        tokio::spawn(tailscale::turn_on(me.handle(), tailscale, agreed));
        Reply::now(Ok(()))
    }
}

impl HandleCall<Report> for Access {
    async fn handle_call(&mut self, report: Report, _: &Ctx<Self>) -> Reply<Self, Report> {
        let dropped = matches!(self.setup, Setup::Running { dropped: true, .. });
        let at = |step| Setup::Running { step, dropped };
        let done = match report {
            Report::Adding(_) | Report::Connecting | Report::On if dropped => {
                self.setup = at(Step::Removing);
                self.changed.send_replace(());
                return Reply::now(Err(Stopped(None)));
            }
            Report::Adding(entries) => {
                self.setup = at(Step::Adding);
                self.store_entries(entries).await
            }
            Report::Connecting => {
                self.setup = at(Step::Connecting);
                Ok(())
            }
            Report::On => {
                // The entries lead to the ports of now, so these are the ones to come back to.
                let webview = self.ground().webview.map(|a| a.port());
                let on = async {
                    self.store_webview_port(webview).await?;
                    self.store_state(State::Tailscale).await
                };
                let on = on.await;
                if on.is_ok() {
                    self.setup = Setup::Idle;
                }
                on
            }
            Report::Removed(what) => {
                self.setup = at(Step::Removing);
                let left = self.entries.iter().filter(|e| e.what != what);
                self.store_entries(left.cloned().collect()).await
            }
            Report::Ended(why) => {
                self.setup = why.map_or(Setup::Idle, Setup::Failed);
                Ok(())
            }
        };
        self.changed.send_replace(());
        Reply::now(done.map_err(|e| Stopped(Some(e.to_string()))))
    }
}

impl HandleCall<GetGround> for Access {
    async fn handle_call(&mut self, _: GetGround, _: &Ctx<Self>) -> Reply<Self, GetGround> {
        let ground = self.ground().clone();
        Reply::now(Work {
            tailscale: ground.tailscale,
            anvil: ground.anvil,
            webview: ground.webview,
            entries: self.entries.clone(),
        })
    }
}

impl HandleCall<GetEntries> for Access {
    async fn handle_call(&mut self, _: GetEntries, _: &Ctx<Self>) -> Reply<Self, GetEntries> {
        Reply::now(self.entries.clone())
    }
}

impl HandleCall<Uses> for Access {
    async fn handle_call(&mut self, Uses(tailscale): Uses, _: &Ctx<Self>) -> Reply<Self, Uses> {
        self.ground().tailscale = tailscale;
        Reply::now(())
    }
}

impl HandleCall<Serves> for Access {
    async fn handle_call(&mut self, Serves(at): Serves, _: &Ctx<Self>) -> Reply<Self, Serves> {
        self.ground().anvil = Some(at);
        self.changed.send_replace(());
        Reply::now(())
    }
}

impl HandleCall<WebviewPort> for Access {
    async fn handle_call(&mut self, _: WebviewPort, _: &Ctx<Self>) -> Reply<Self, WebviewPort> {
        Reply::now(self.webview_port)
    }
}

impl HandleCall<ServesWebviews> for Access {
    async fn handle_call(
        &mut self,
        ServesWebviews(at): ServesWebviews,
        _: &Ctx<Self>,
    ) -> Reply<Self, ServesWebviews> {
        self.ground().webview = Some(at);
        self.changed.send_replace(());
        // Tailscale's entry points at the port it had: that one is kept, for the next start to try again.
        Reply::now(match self.state {
            State::Tailscale => Ok(()),
            State::Off | State::ThisMac => self.store_webview_port(Some(at.port())).await,
        })
    }
}

impl HandleCall<Previews> for Access {
    async fn handle_call(
        &mut self,
        Previews(at): Previews,
        _: &Ctx<Self>,
    ) -> Reply<Self, Previews> {
        Reply::now(match at {
            At::Loopback => self.ground().webview.map(|a| format!("http://{a}")),
            At::Name(_) => self.entry(What::Previews).map(Entry::url),
        })
    }
}

impl HandleCall<Watch> for Access {
    async fn handle_call(&mut self, _: Watch, _: &Ctx<Self>) -> Reply<Self, Watch> {
        Reply::now(self.changed.subscribe())
    }
}
