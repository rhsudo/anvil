//! Notifications: a signed-in browser that asked for them is told once of each thing that waits for the reader, of
//! failed checks on main and of finished goals, through its own push service (`docs/decisions.md`, Notifications).
//!
//! A look (`Push::look`) reads what waits from its owners, off the server's loop. The server alone says what each
//! browser was told of, and stores it before anything is sent: a restart sends nothing twice, and a message on its way
//! when Anvil stops is lost. No address and no key is logged, printed or returned.

pub mod crypto;
mod send;
mod words;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::agreement::{ECDH_P256, PrivateKey};
use futures::StreamExt;
use serde_json::json;
use sqlx::SqlitePool;
use url::Url;

use crate::access::{Access, SignIns};
use crate::actors::{AppError, Contact, Mode};
use crate::local::goals::Goals;
use crate::local::inbox::Inbox;
use crate::local::issues::Issues;
use crate::local::terminals::Terminals;
use crate::local::waits::{InboxItem, Kind, inbox_items};
use crate::otp::{CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, Reply};
use crate::review::queue::Clock;
use crate::{casts, requests};
use crypto::Keys;
pub use send::{Https, Outcome, Post, Sender};

/// How often it looks while a browser has notifications on; the point of contact is looked for as often.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// A failed message is tried again after 10 s, 20, 40… until this long after the first try.
const TRY_FOR_MS: i64 = 60 * 60 * 1000;
const TRY_AFTER_MS: i64 = 10 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// What was sent is forgotten this long after the thing is gone: one missing for a moment (the proposals after a
/// restart) isn't sent again.
const KEPT_MS: i64 = 30 * DAY_MS;
/// Messages on their way at once.
const AT_ONCE: usize = 4;
const LONGEST_ADDRESS: usize = 2048;

/// What the caller chooses: the way to the push services, and how often to look.
#[derive(Clone)]
pub struct Setup {
    pub sender: Arc<dyn Sender>,
    pub every: Duration,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            sender: send::usual(),
            every: LOOK_EVERY,
        }
    }
}

/// Whom a look asks.
#[derive(Clone)]
pub struct Owners {
    pub pool: SqlitePool,
    pub access: Handle<Access>,
    pub inbox: Inbox,
    pub issues: Issues,
    pub goals: Goals,
    pub terminals: Terminals,
    pub now: Clock,
}

/// Where a browser takes messages, as it says itself. No `Debug`: whoever has it can write to that browser.
#[derive(Clone)]
pub struct Subscription {
    pub endpoint: String,
    pub keys: Keys,
}

/// What a browser is told of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches {
    pub waits: bool,
    /// Checks failed on main.
    pub checks: bool,
    /// A goal is finished.
    pub goals: bool,
}

/// How notifications are for one browser.
pub struct Now {
    /// `None`: off.
    pub switches: Option<Switches>,
    /// Anvil's public key, which the browser takes messages from.
    pub key: Vec<u8>,
}

/// The one switch a thing is under.
#[derive(Clone, Copy)]
enum Topic {
    Waits,
    Checks,
    Goals,
}

impl Switches {
    fn has(self, topic: Topic) -> bool {
        match topic {
            Topic::Waits => self.waits,
            Topic::Checks => self.checks,
            Topic::Goals => self.goals,
        }
    }
}

/// Whether a thing is to be told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Due {
    Now,
    /// The mode hides it in the Inbox too.
    Hidden,
    /// An agent sees to it: the reader's only once that agent is gone.
    Agents,
}

/// Something to tell of.
struct Thing {
    /// The same for as long as it is the same thing.
    id: String,
    topic: Topic,
    due: Due,
    title: String,
    says: String,
    link: String,
}

/// What a look found.
pub struct Found {
    things: Vec<Thing>,
    /// The Inbox's badge.
    waiting: usize,
}

/// One message for one browser.
pub struct Out {
    sign_in: String,
    item: String,
    title: String,
    says: String,
    link: String,
    first_ms: i64,
    tries: u32,
}

/// `Out` with where it goes.
pub struct Addressed {
    out: Out,
    to: Subscription,
    key: Vec<u8>,
    waiting: usize,
}

const OFF: &str = "Notifications are off in this browser.";

fn starting() -> AppError {
    AppError::Precondition("Anvil is still starting. Try again in a moment.".into())
}

fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("Notifications are unavailable: {e}"))
}

/// A cheap handle to the `push` server.
#[derive(Clone)]
pub struct Push {
    server: Handle<PushServer>,
    owners: Owners,
    setup: Setup,
}

impl Push {
    pub fn new(owners: Owners, setup: Setup) -> Self {
        Self {
            server: Handle::new(),
            owners,
            setup,
        }
    }

    pub fn child_spec(&self) -> ChildSpec {
        ChildSpec::worker("push", &self.server, self.clone())
    }

    /// Turns notifications on for the browser with this sign-in, or changes its switches or its address. What waits
    /// already is not sent: the reader just looked.
    pub async fn turn_on(
        &self,
        sign_in: &str,
        to: Subscription,
        switches: Switches,
    ) -> Result<(), AppError> {
        let found = self.found().await?.ok_or_else(starting)?;
        let on = TurnOn {
            sign_in: sign_in.to_owned(),
            to,
            switches,
            found,
        };
        self.server.send(on).await.map_err(down)?
    }

    pub async fn now(&self, sign_in: &str) -> Result<Now, AppError> {
        let get = GetNow(sign_in.to_owned());
        self.server.send(get).await.map_err(down)?
    }

    pub async fn turn_off(&self, sign_in: &str) -> Result<(), AppError> {
        let off = TurnOff(sign_in.to_owned());
        self.server.send(off).await.map_err(down)?
    }

    /// Refused while they are off.
    pub async fn set(&self, sign_in: &str, switches: Switches) -> Result<(), AppError> {
        let set = Set(sign_in.to_owned(), switches);
        self.server.send(set).await.map_err(down)?
    }

    /// Sends this browser one notification, whatever its switches say, and says why when its push service didn't take it.
    pub async fn test(&self, sign_in: &str) -> Result<(), AppError> {
        // The count is right on this one too.
        let waiting = self.found().await?.ok_or_else(starting)?.waiting;
        let test = Test(sign_in.to_owned(), waiting);
        let to = self.server.send(test).await.map_err(down)??;
        let why = match self.deliver(to).await {
            Some(Outcome::Taken) => return Ok(()),
            Some(Outcome::Gone) => "This browser no longer takes them. Turn them on again.",
            Some(Outcome::Refused(_)) => "The browser's push service refused it.",
            Some(Outcome::Failed) => "The browser's push service didn't answer. Try again.",
            None => OFF,
        };
        Err(AppError::Precondition(why.into()))
    }

    /// Looks once: sends what is new and what is due for another try, and returns when that is over.
    pub async fn look(&self) -> Result<(), AppError> {
        // Unknown still: what the point of contact answers would go to the reader.
        let Some(found) = self.found().await? else {
            return Ok(());
        };
        let decide = Decide { found };
        let out = self.server.send(decide).await.map_err(down)??;
        futures::stream::iter(out)
            .for_each_concurrent(AT_ONCE, |a| async {
                self.deliver(a).await;
            })
            .await;
        Ok(())
    }

    /// Everything there is to tell of; `None` while Anvil doesn't know which sessions run.
    async fn found(&self) -> Result<Option<Found>, AppError> {
        let o = &self.owners;
        if !o.terminals.known().await {
            return Ok(None);
        }
        let (keys, goals) = (o.issues.keys().await?, o.goals.names().await?);
        let inbox = o.inbox.watch().borrow().clone();
        let proposals = o.issues.watch().borrow().proposals.clone();
        let sessions = o.terminals.watch().borrow().sessions.clone();
        let mode = o.terminals.current_mode();
        let contact = crate::actors::contact(&o.pool).await?;
        let key = |issue: &str| keys.get(issue).map_or("", String::as_str);
        let mut found = Found {
            things: vec![],
            waiting: 0,
        };
        for item in inbox_items(&inbox, &proposals, &sessions, &keys) {
            if !item.waiting {
                continue;
            }
            let running = contact
                .as_ref()
                .and_then(|c| Some((c, o.terminals.repo_session(&item.repo, c.kind)?)));
            // Red checks went to the session that works on the pull request.
            let given = matches!(item.kind, Kind::PrChecks { .. })
                && o.goals.made_by(&item.url).await?.is_some();
            let due = due(&item, mode, running, given);
            found.waiting += usize::from(!hidden(&item, mode));
            let goal = goals.iter().find(|g| g.id == item.goal);
            let title = match (goal, &item.kind) {
                (Some(g), _) => words::named(key(&g.issue), &g.title),
                (None, Kind::Proposal(_)) => words::named(key(&item.issue), &item.title),
                (None, _) => words::named("", folder(&item.repo)),
            };
            found.things.push(Thing {
                topic: match item.kind {
                    Kind::MainChecks { .. } => Topic::Checks,
                    _ => Topic::Waits,
                },
                due,
                title,
                says: words::sentence(&item),
                link: item.link(),
                id: item.id,
            });
        }
        let done = goals.iter().filter(|g| g.done).map(|g| Thing {
            id: format!("goal {}", g.id),
            topic: Topic::Goals,
            due: Due::Now,
            title: words::named(key(&g.issue), &g.title),
            says: words::DONE.into(),
            link: format!("/local/goal?id={}", g.id),
        });
        found.things.extend(done);
        Ok(Some(found))
    }

    /// Sends one message; `None` when its browser is no longer signed in.
    async fn deliver(&self, a: Addressed) -> Option<Outcome> {
        let outcome = match self.owners.access.send(SignIns).await {
            Ok(signed_in) if !signed_in.contains(&a.out.sign_in) => return None,
            Ok(_) => match post(&a, (self.owners.now)()) {
                Some(post) => self.setup.sender.send(post).await,
                None => Outcome::Refused(None),
            },
            Err(_) => Outcome::Failed,
        };
        // Down: the message is lost, as when Anvil stops.
        let ended = Ended(a.out, a.to.endpoint, outcome);
        self.server.send(ended).await.ok();
        Some(outcome)
    }
}

fn folder(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

/// Whether this mode hides it in the Inbox.
fn hidden(item: &InboxItem, mode: Mode) -> bool {
    mode != Mode::Assistant && matches!(item.kind, Kind::Proposal(_) | Kind::Step(_))
}

/// `contact`: the repository's running point of contact. `given`: its pull request's work session has it.
fn due(item: &InboxItem, mode: Mode, contact: Option<(&Contact, String)>, given: bool) -> Due {
    let contacts = contact.is_some_and(|(c, session)| {
        // Its own waits for the reader, and so does Anvil's.
        let anothers = !item.session.is_empty() && item.session != session;
        anothers
            && !item.readers
            && match item.kind {
                // Every message of a session goes to it.
                Kind::Message | Kind::Question => true,
                Kind::Proposal(_) | Kind::Step(_) => c.decides,
                Kind::Merge(_) | Kind::PrChecks { .. } | Kind::MainChecks { .. } => false,
            }
    });
    match contacts || given {
        true => Due::Agents,
        false if hidden(item, mode) => Due::Hidden,
        false => Due::Now,
    }
}

/// `None`: it can't be encrypted for this browser.
fn post(a: &Addressed, now_ms: i64) -> Option<Post> {
    let to = Url::parse(&a.to.endpoint).ok()?;
    let text = json!({
        "title": a.out.title,
        "body": a.out.says,
        "url": a.out.link,
        "waiting": a.waiting,
    });
    let mut salt = [0; 16];
    getrandom::fill(&mut salt).ok()?;
    let mine = PrivateKey::generate(&ECDH_P256).ok()?;
    let service = to.origin().ascii_serialization();
    Some(Post {
        authorization: crypto::authorization(&a.key, &service, now_ms / 1000).ok()?,
        body: crypto::encrypt(&a.to.keys, text.to_string().as_bytes(), &mine, salt).ok()?,
        to,
    })
}

pub struct TurnOn {
    sign_in: String,
    to: Subscription,
    switches: Switches,
    found: Found,
}
/// Says what to send now, and stores that it was.
pub struct Decide {
    found: Found,
}
pub struct GetNow(String);
pub struct TurnOff(String);
pub struct Set(String, Switches);
/// The test's message for this browser, with how many things wait.
pub struct Test(String, usize);
/// How a message to this address went.
pub struct Ended(Out, String, Outcome);

requests!(PushServer, Call {
    TurnOn => Result<(), AppError>;
    Decide => Result<Vec<Addressed>, AppError>;
    Ended => ();
    GetNow => Result<Now, AppError>;
    TurnOff => Result<(), AppError>;
    Set => Result<(), AppError>;
    Test => Result<Addressed, AppError>;
});
casts!(PushServer, Cast {});

pub enum Info {
    Look,
    Looked,
}

pub struct PushServer {
    push: Push,
    pool: SqlitePool,
    /// The messages to try again, and when. In memory only: what Anvil's stop cuts off was stored as sent.
    again: Vec<(i64, Out)>,
    /// A look is under way or set: none is while no browser has notifications on.
    looking: bool,
}

type BrowserRow = (String, String, Vec<u8>, Vec<u8>, bool, bool, bool);

impl PushServer {
    fn start_looking(&mut self, me: &Ctx<Self>) {
        if !std::mem::replace(&mut self.looking, true) {
            me.send_after(self.push.setup.every, Info::Look);
        }
    }

    async fn any(&self) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM push_browsers)")
            .fetch_one(&self.pool)
            .await
    }

    /// The key messages are signed with, made the first time.
    async fn key(&self) -> Result<Vec<u8>, AppError> {
        let read = sqlx::query_scalar("SELECT pkcs8 FROM push_key");
        if let Some(key) = read.fetch_optional(&self.pool).await? {
            return Ok(key);
        }
        let key = crypto::new_key()
            .map_err(|_| AppError::Precondition("Anvil could not make a signing key.".into()))?;
        sqlx::query("INSERT INTO push_key (id, pkcs8) VALUES (1, ?)")
            .bind(&key)
            .execute(&self.pool)
            .await?;
        Ok(key)
    }

    async fn now(&self, sign_in: &str) -> Result<Now, AppError> {
        let row: Option<(bool, bool, bool)> =
            sqlx::query_as("SELECT waits, checks, goals FROM push_browsers WHERE sign_in = ?")
                .bind(sign_in)
                .fetch_optional(&self.pool)
                .await?;
        let key = crypto::public_key(&self.key().await?);
        Ok(Now {
            switches: row.map(|(waits, checks, goals)| Switches {
                waits,
                checks,
                goals,
            }),
            key: key.map_err(|_| {
                AppError::Precondition("Anvil could not read its signing key.".into())
            })?,
        })
    }

    async fn turn_off(&mut self, sign_in: &str) -> Result<(), AppError> {
        sqlx::query("DELETE FROM push_browsers WHERE sign_in = ?")
            .bind(sign_in)
            .execute(&self.pool)
            .await?;
        // On again, it starts anew.
        self.again.retain(|(_, o)| o.sign_in != sign_in);
        Ok(())
    }

    async fn set(&self, sign_in: &str, to: Switches) -> Result<(), AppError> {
        let set = sqlx::query(
            "UPDATE push_browsers SET waits = ?, checks = ?, goals = ? WHERE sign_in = ?",
        )
        .bind(to.waits)
        .bind(to.checks)
        .bind(to.goals)
        .bind(sign_in)
        .execute(&self.pool)
        .await?;
        match set.rows_affected() {
            0 => Err(AppError::Precondition(OFF.into())),
            _ => Ok(()),
        }
    }

    async fn test(&self, sign_in: String, waiting: usize) -> Result<Addressed, AppError> {
        let row: Option<(String, Vec<u8>, Vec<u8>)> =
            sqlx::query_as("SELECT endpoint, p256dh, auth FROM push_browsers WHERE sign_in = ?")
                .bind(&sign_in)
                .fetch_optional(&self.pool)
                .await?;
        let (endpoint, p256dh, auth) = row.ok_or_else(|| AppError::Precondition(OFF.into()))?;
        let (title, says) = words::TEST;
        Ok(Addressed {
            // Nothing a look finds has this id, so a test that failed isn't tried again by itself.
            out: Out {
                sign_in,
                item: "test".into(),
                title: title.into(),
                says: says.into(),
                link: "/settings?section=notifications".into(),
                first_ms: (self.push.owners.now)(),
                tries: 0,
            },
            to: Subscription {
                endpoint,
                keys: Keys { p256dh, auth },
            },
            key: self.key().await?,
            waiting,
        })
    }

    async fn turn_on(&self, m: TurnOn) -> Result<(), AppError> {
        let refused = |why: &str| Err(AppError::Invalid(why.into()));
        let https = Url::parse(&m.to.endpoint)
            .is_ok_and(|u| u.scheme() == "https" && u.username().is_empty());
        if !https || m.to.endpoint.len() > LONGEST_ADDRESS {
            return refused("The browser's push address is not one Anvil can use.");
        }
        if !m.to.keys.valid() {
            return refused("The browser's push keys are not valid.");
        }
        let now = (self.push.owners.now)();
        let mut tx = crate::begin(&self.pool).await?;
        // The same browser, signed in again.
        sqlx::query("DELETE FROM push_browsers WHERE endpoint = ? AND sign_in != ?")
            .bind(&m.to.endpoint)
            .bind(&m.sign_in)
            .execute(&mut *tx)
            .await?;
        let known: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM push_browsers WHERE sign_in = ?)")
                .bind(&m.sign_in)
                .fetch_one(&mut *tx)
                .await?;
        sqlx::query(
            "INSERT INTO push_browsers (sign_in, endpoint, p256dh, auth, waits, checks, goals) \
             VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT (sign_in) DO UPDATE SET endpoint = excluded.endpoint, \
             p256dh = excluded.p256dh, auth = excluded.auth, waits = excluded.waits, checks = excluded.checks, \
             goals = excluded.goals",
        )
        .bind(&m.sign_in)
        .bind(&m.to.endpoint)
        .bind(&m.to.keys.p256dh)
        .bind(&m.to.keys.auth)
        .bind(m.switches.waits)
        .bind(m.switches.checks)
        .bind(m.switches.goals)
        .execute(&mut *tx)
        .await?;
        if !known {
            // What an agent sees to may still come to the reader later.
            let there = m.found.things.iter().filter(|t| t.due != Due::Agents);
            for t in there {
                store(&mut tx, &m.sign_in, &t.id, "", now).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    async fn decide(&mut self, m: Decide) -> Result<Vec<Addressed>, AppError> {
        let now = (self.push.owners.now)();
        let browsers: Vec<BrowserRow> = sqlx::query_as(
            "SELECT sign_in, endpoint, p256dh, auth, waits, checks, goals FROM push_browsers",
        )
        .fetch_all(&self.pool)
        .await?;
        if browsers.is_empty() {
            return Ok(vec![]);
        }
        let key = self.key().await?;
        // Asked here, not by the look before it: a browser that turned them on meanwhile would look signed out.
        let access = &self.push.owners.access;
        let signed_in = access.send(SignIns).await.map_err(down)?;
        let mut to = HashMap::new();
        let mut out = vec![];
        let mut tx = crate::begin(&self.pool).await?;
        for (sign_in, endpoint, p256dh, auth, waits, checks, goals) in browsers {
            if !signed_in.contains(&sign_in) {
                // With it goes what it was told of.
                sqlx::query("DELETE FROM push_browsers WHERE sign_in = ?")
                    .bind(&sign_in)
                    .execute(&mut *tx)
                    .await?;
                continue;
            }
            let switches = Switches {
                waits,
                checks,
                goals,
            };
            let rows: Vec<(String, String, i64)> =
                sqlx::query_as("SELECT item, words, seen_ms FROM push_sent WHERE sign_in = ?")
                    .bind(&sign_in)
                    .fetch_all(&mut *tx)
                    .await?;
            let mut said: HashSet<String> = rows.iter().map(|r| r.1.clone()).collect();
            let sent: HashMap<&str, i64> = rows.iter().map(|r| (r.0.as_str(), r.2)).collect();
            for t in &m.found.things {
                match sent.get(t.id.as_str()) {
                    Some(seen) if now - seen < DAY_MS => {}
                    Some(_) => {
                        sqlx::query(
                            "UPDATE push_sent SET seen_ms = ? WHERE sign_in = ? AND item = ?",
                        )
                        .bind(now)
                        .bind(&sign_in)
                        .bind(&t.id)
                        .execute(&mut *tx)
                        .await?;
                    }
                    None if t.due != Due::Now => {}
                    // Its switch is off: it isn't sent when that goes on either.
                    None if !switches.has(t.topic) => {
                        store(&mut tx, &sign_in, &t.id, "", now).await?;
                    }
                    None => {
                        let says = unlike(&said, &t.title, &t.says);
                        let words = format!("{}\n{says}", t.title);
                        store(&mut tx, &sign_in, &t.id, &words, now).await?;
                        said.insert(words);
                        out.push(Out {
                            sign_in: sign_in.clone(),
                            item: t.id.clone(),
                            title: t.title.clone(),
                            says,
                            link: t.link.clone(),
                            first_ms: now,
                            tries: 0,
                        });
                    }
                }
            }
            let keys = Keys { p256dh, auth };
            to.insert(sign_in, (Subscription { endpoint, keys }, switches));
        }
        sqlx::query("DELETE FROM push_sent WHERE seen_ms < ?")
            .bind(now - KEPT_MS)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        // Another try, while it still is to be told and its switch is on.
        let due: HashMap<&str, Topic> = m
            .found
            .things
            .iter()
            .filter(|t| t.due == Due::Now)
            .map(|t| (t.id.as_str(), t.topic))
            .collect();
        for (at, o) in std::mem::take(&mut self.again) {
            let still = due.get(o.item.as_str()).is_some_and(|topic| {
                to.get(&o.sign_in)
                    .is_some_and(|(_, switches)| switches.has(*topic))
            });
            match still {
                false => {}
                true if at > now => self.again.push((at, o)),
                true => out.push(o),
            }
        }
        let addressed = out.into_iter().filter_map(|out| {
            let (to, _) = to.get(&out.sign_in)?;
            Some(Addressed {
                to: to.clone(),
                key: key.clone(),
                waiting: m.found.waiting,
                out,
            })
        });
        Ok(addressed.collect())
    }

    async fn ended(&mut self, Ended(mut out, endpoint, outcome): Ended) {
        let now = (self.push.owners.now)();
        match outcome {
            Outcome::Taken => {}
            Outcome::Gone => {
                // Not one the browser has given a newer address.
                let gone =
                    sqlx::query("DELETE FROM push_browsers WHERE sign_in = ? AND endpoint = ?")
                        .bind(&out.sign_in)
                        .bind(&endpoint)
                        .execute(&self.pool);
                if let Err(e) = gone.await {
                    eprintln!("anvil: forgetting a browser's push address failed: {e}");
                }
            }
            Outcome::Refused(status) => eprintln!(
                "anvil: a push service refused a notification ({})",
                status.map_or("no answer".into(), |s| s.to_string())
            ),
            Outcome::Failed => {
                let at = now + (TRY_AFTER_MS << out.tries.min(16));
                out.tries += 1;
                if at - out.first_ms <= TRY_FOR_MS {
                    self.again.push((at, out));
                }
            }
        }
    }
}

/// `says`, numbered when this browser was already told the same words of something else.
fn unlike(said: &HashSet<String>, title: &str, says: &str) -> String {
    let taken = |says: &str| said.contains(&format!("{title}\n{says}"));
    if !taken(says) {
        return says.to_owned();
    }
    let mut n = 2;
    while taken(&format!("{says} ({n})")) {
        n += 1;
    }
    format!("{says} ({n})")
}

async fn store(
    tx: &mut sqlx::SqliteConnection,
    sign_in: &str,
    item: &str,
    words: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO push_sent (sign_in, item, words, seen_ms) VALUES (?, ?, ?, ?)")
        .bind(sign_in)
        .bind(item)
        .bind(words)
        .bind(now)
        .execute(tx)
        .await
        .map(drop)
}

impl GenServer for PushServer {
    type Args = Push;
    type Call = Call;
    type Cast = Cast;
    type Info = Info;

    async fn init(push: Push, me: &Ctx<Self>) -> Result<Self, String> {
        let mut s = Self {
            pool: push.owners.pool.clone(),
            push,
            again: vec![],
            looking: false,
        };
        let any = s.any().await;
        if any.map_err(|e| format!("reading who gets notifications: {e}"))? {
            s.start_looking(me);
        }
        Ok(s)
    }

    async fn handle_info(&mut self, msg: Info, me: &Ctx<Self>) -> Flow {
        match msg {
            Info::Look => match self.any().await {
                Ok(false) => self.looking = false,
                Ok(true) | Err(_) => {
                    let push = self.push.clone();
                    let look = tokio::spawn(async move {
                        if let Err(e) = push.look().await {
                            eprintln!("anvil: looking for what to notify of failed: {e:?}");
                        }
                    });
                    me.monitor(look, |_| Info::Looked);
                }
            },
            Info::Looked => {
                self.looking = false;
                self.start_looking(me);
            }
        }
        Flow::Continue
    }
}

impl HandleCall<TurnOn> for PushServer {
    async fn handle_call(&mut self, m: TurnOn, me: &Ctx<Self>) -> Reply<Self, TurnOn> {
        let done = self.turn_on(m).await;
        if done.is_ok() {
            self.start_looking(me);
        }
        Reply::now(done)
    }
}

impl HandleCall<Decide> for PushServer {
    async fn handle_call(&mut self, m: Decide, _: &Ctx<Self>) -> Reply<Self, Decide> {
        Reply::now(self.decide(m).await)
    }
}

impl HandleCall<Ended> for PushServer {
    async fn handle_call(&mut self, m: Ended, _: &Ctx<Self>) -> Reply<Self, Ended> {
        self.ended(m).await;
        Reply::now(())
    }
}

impl HandleCall<GetNow> for PushServer {
    async fn handle_call(&mut self, m: GetNow, _: &Ctx<Self>) -> Reply<Self, GetNow> {
        Reply::now(self.now(&m.0).await)
    }
}

impl HandleCall<TurnOff> for PushServer {
    async fn handle_call(&mut self, m: TurnOff, _: &Ctx<Self>) -> Reply<Self, TurnOff> {
        Reply::now(self.turn_off(&m.0).await)
    }
}

impl HandleCall<Set> for PushServer {
    async fn handle_call(&mut self, m: Set, _: &Ctx<Self>) -> Reply<Self, Set> {
        Reply::now(self.set(&m.0, m.1).await)
    }
}

impl HandleCall<Test> for PushServer {
    async fn handle_call(&mut self, m: Test, _: &Ctx<Self>) -> Reply<Self, Test> {
        Reply::now(self.test(m.0, m.1).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::waits::sample;
    use anvil_core::local::terminal::Kind as Cli;

    #[test]
    fn what_an_agent_sees_to_is_not_the_readers() {
        let set = |decides| Contact {
            kind: Cli::Claude,
            decides,
            merges: false,
        };
        let (decides, answers) = (set(true), set(false));
        let runs = |c| Some((c, "contact".to_owned()));
        let of = |kind: &Kind, session: &str, readers| InboxItem {
            session: session.into(),
            readers,
            ..sample(kind.clone())
        };
        let on = Mode::Assistant;
        for kind in [Kind::Message, Kind::Question] {
            let asked = of(&kind, "s", false);
            assert_eq!(due(&asked, on, None, false), Due::Now);
            assert_eq!(due(&asked, on, runs(&answers), false), Due::Agents);
            // The contact's own question, Anvil's notice and a held message.
            for (session, held) in [("contact", false), ("", false), ("s", true)] {
                let item = of(&kind, session, held);
                assert_eq!(due(&item, on, runs(&decides), false), Due::Now);
            }
        }
        for kind in [Kind::Proposal(None), Kind::Step("1.1".into())] {
            let asked = of(&kind, "s", false);
            assert_eq!(due(&asked, on, runs(&decides), false), Due::Agents);
            assert_eq!(due(&asked, on, runs(&answers), false), Due::Now);
            assert_eq!(due(&asked, on, None, false), Due::Now);
            assert_eq!(due(&asked, Mode::Quiet, None, false), Due::Hidden);
            assert_eq!(
                due(&of(&kind, "s", true), on, runs(&decides), false),
                Due::Now
            );
        }
        let red = of(&Kind::PrChecks { pr: "#1".into() }, "", false);
        assert_eq!(due(&red, on, runs(&decides), false), Due::Now);
        assert_eq!(due(&red, on, None, true), Due::Agents);
    }

    #[tokio::test]
    async fn a_browser_turned_on_during_a_look_stays_on() {
        use crate::access::{Admit, At, By, Password, SetState, State, set_password, sign_in};
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        let actors = crate::start_actors(pool, Duration::from_secs(60)).await;
        let actors = actors.unwrap();
        let (push, access) = (&actors.push, &actors.access);
        let password = || Password::new("correct-horse".into());
        set_password(access, password(), By::Desktop).await.unwrap();
        let on = access.send(SetState(State::ThisMac)).await;
        on.unwrap().unwrap();
        let turn_on = async || {
            let cookie = sign_in(access, password()).await.unwrap().header();
            let cookie = cookie.split(';').next().unwrap().to_owned();
            let admit = access.send(Admit(vec![cookie], At::Loopback)).await;
            let id = admit.unwrap().signed_in.unwrap().id().to_owned();
            let key = PrivateKey::generate(&ECDH_P256).unwrap();
            let to = Subscription {
                endpoint: format!("https://push.example/{id}"),
                keys: Keys {
                    p256dh: key.compute_public_key().unwrap().as_ref().to_vec(),
                    auth: vec![1; 16],
                },
            };
            let all = Switches {
                waits: true,
                checks: true,
                goals: true,
            };
            push.turn_on(&id, to, all).await.unwrap();
        };
        turn_on().await;
        // A look reads what waits; the second browser turns them on before it says so.
        let found = push.found().await.unwrap().unwrap();
        let decide = Decide { found };
        turn_on().await;
        push.server.send(decide).await.unwrap().unwrap();
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_browsers")
            .fetch_one(&actors.pool)
            .await
            .unwrap();
        assert_eq!(left, 2);
    }
}
