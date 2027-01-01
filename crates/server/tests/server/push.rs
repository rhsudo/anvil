//! Notifications (`anvil_server::push`), with a stand-in for the browsers' push services: nothing leaves the Mac.

use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anvil_server::access::{self, Admit, At, By, Password, SetState, SignOut, State};
use anvil_server::local::inbox::{Message, Question, Settles};
use anvil_server::local::ledger::Actor;
use anvil_server::push::crypto::{Keys, encrypt};
use anvil_server::push::{Https, Outcome, Post, Sender, Setup, Subscription, Switches};
use aws_lc_rs::agreement::{ECDH_P256, PrivateKey, UnparsedPublicKey, agree};
use aws_lc_rs::{aead, error::Unspecified, hkdf, signature};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use serde_json::{Value, json};

use crate::inbox::seed_step_and_ci;
use crate::support;
use support::goals::{Anvil, FAKE, proposals_until, start};

const START: i64 = 1_800_000_000_000;
const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;
const ALL: Switches = Switches {
    waits: true,
    checks: true,
    goals: true,
};

/// The push services: keeps every message, and answers each as told.
struct Service {
    posts: Mutex<Vec<Post>>,
    answer: Mutex<Outcome>,
}

impl Sender for Service {
    fn send(&self, post: Post) -> Pin<Box<dyn Future<Output = Outcome> + Send>> {
        self.posts.lock().unwrap().push(post);
        let answer = *self.answer.lock().unwrap();
        Box::pin(async move { answer })
    }
}

struct Running {
    a: Anvil,
    actors: anvil_server::Actors,
    service: Arc<Service>,
    now: Arc<AtomicI64>,
    repo: String,
}

/// A browser, as its push service sees it and as it reads what it gets.
struct Phone {
    sign_in: String,
    cookie: String,
    endpoint: String,
    key: PrivateKey,
    auth: Vec<u8>,
}

async fn open(dir: tempfile::TempDir, work: tempfile::TempDir) -> Running {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    anvil_server::startup::raise_open_files();
    let service = Arc::new(Service {
        posts: Mutex::default(),
        answer: Mutex::new(Outcome::Taken),
    });
    let (clock, now) = support::clock(START);
    let db = dir.path().join("anvil.db");
    let actors = anvil_server::start_actors_with_push(
        anvil_server::open_db(&db).await.unwrap(),
        Duration::from_secs(60),
        clock,
        Duration::from_secs(3600),
        Arc::new(anvil_server::search::engines::HttpEngines::new()),
        Arc::new(support::OfflineFetcher),
        Setup {
            sender: service.clone(),
            // Only when a test looks.
            every: Duration::from_secs(3600),
        },
    )
    .await
    .unwrap();
    let socket = anvil_server::local::mcp::socket_path(&db);
    anvil_server::local::mcp::serve(&socket, &actors).unwrap();
    actors.terminals.cli().write(&socket).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = anvil_server::app(&actors);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(work.path())
        .status();
    assert!(git.unwrap().success());
    let repo = work.path().canonicalize().unwrap().display().to_string();
    let a = Anvil {
        dir,
        base,
        work,
        notify: actors.notify.clone(),
        terminals: actors.terminals.clone(),
        inbox: actors.inbox.clone(),
    };
    a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "terminals": { "claudeCommand": FAKE, "piCommand": FAKE } } }),
    )
    .await;
    Running {
        a,
        actors,
        service,
        now,
        repo,
    }
}

async fn setup() -> Running {
    let r = open(tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()).await;
    r.password().await;
    let on = r.actors.access.send(SetState(State::ThisMac));
    on.await.unwrap().unwrap();
    r
}

impl Running {
    async fn password(&self) {
        let new = Password::new("correct-horse-7c1f".into());
        access::set_password(&self.actors.access, new, By::Desktop)
            .await
            .unwrap();
    }

    /// A browser signs in.
    async fn phone(&self) -> Phone {
        let typed = Password::new("correct-horse-7c1f".into());
        let cookie = access::sign_in(&self.actors.access, typed).await.unwrap();
        let cookie = cookie.header().split(';').next().unwrap().to_owned();
        let admit = Admit(vec![cookie.clone()], At::Loopback);
        let admitted = self.actors.access.send(admit).await.unwrap();
        let sign_in = admitted.signed_in.unwrap().id().to_owned();
        Phone {
            endpoint: format!("https://push.example/{sign_in}"),
            sign_in,
            cookie,
            key: PrivateKey::generate(&ECDH_P256).unwrap(),
            auth: vec![7; 16],
        }
    }

    async fn on(&self, phone: &Phone, switches: Switches) {
        let push = &self.actors.push;
        push.turn_on(&phone.sign_in, phone.subscription(), switches)
            .await
            .unwrap();
    }

    /// Looks, and what `phone` was sent then, as it reads it.
    async fn told(&self, phone: &Phone) -> Vec<Value> {
        self.actors.push.look().await.unwrap();
        self.got(phone)
    }

    /// What `phone` was sent since it was last asked.
    fn got(&self, phone: &Phone) -> Vec<Value> {
        let mut posts = self.service.posts.lock().unwrap();
        let mine = posts.extract_if(.., |p| p.to.as_str() == phone.endpoint);
        let mut got: Vec<Value> = mine
            .map(|p| serde_json::from_slice(&phone.read(&p.body).unwrap()).unwrap())
            .collect();
        got.sort_by_key(|v| v["body"].to_string());
        got
    }

    async fn notice(&self, settles: Settles, subject: &str) -> String {
        let body = "SECRET body".to_owned();
        let sent = self
            .a
            .inbox
            .notice(&self.repo, settles, true, subject, body, vec![]);
        sent.await.unwrap().thread_id
    }

    async fn says(&self, session: &str, subject: &str, body: &str, asks: Vec<Question>) -> String {
        let message = Message {
            actor: Actor::Session(session.into()),
            body: body.into(),
            tags: vec![],
            questions: asks,
            info: false,
        };
        let sent = self.a.inbox.start_thread(&self.repo, subject, message);
        sent.await.unwrap().thread_id
    }

    async fn sql(&self, text: &str) {
        sqlx::query(text).execute(&self.actors.pool).await.unwrap();
    }

    /// Red checks on the goal's pull request (`#7`): shown only while a live goal has it.
    async fn red(&self, target: &str, sha: &str) {
        self.sql(&format!(
            "UPDATE goal_groups SET pr_url = 'https://forge.example/{target}'"
        ))
        .await;
        let card = json!({
            "repo": self.repo, "target": target, "url": format!("https://forge.example/{target}"), "sha": sha,
            "result": "failed", "failures": [{ "check": "SECRET check", "error": "SECRET error" }]
        });
        sqlx::query(
            "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
             VALUES (5, 'system', 'forgejo', 'ci', ?, 'ci_card', 'null', ?)",
        )
        .bind(format!("o/r:{target}"))
        .bind(card.to_string())
        .execute(&self.actors.pool)
        .await
        .unwrap();
    }

    /// Stops Anvil, and starts it on the same database.
    async fn restart(mut self) -> Running {
        let root = Arc::get_mut(&mut self.actors.root).unwrap();
        root.shutdown().await;
        let r = open(self.a.dir, self.a.work).await;
        r.now
            .store(self.now.load(Ordering::SeqCst), Ordering::SeqCst);
        r
    }
}

impl Phone {
    fn subscription(&self) -> Subscription {
        Subscription {
            endpoint: self.endpoint.clone(),
            keys: Keys {
                p256dh: self.key.compute_public_key().unwrap().as_ref().to_vec(),
                auth: self.auth.clone(),
            },
        }
    }

    /// What RFC 8291 has a browser do with a message.
    fn read(&self, body: &[u8]) -> Result<Vec<u8>, Unspecified> {
        struct Len(usize);
        impl hkdf::KeyType for Len {
            fn len(&self) -> usize {
                self.0
            }
        }
        let derive = |salt: &[u8], secret: &[u8], info: &[u8], n: usize| {
            let mut out = vec![0; n];
            let key = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(secret);
            key.expand(&[info], Len(n)).unwrap().fill(&mut out).unwrap();
            out
        };
        let (salt, rest) = body.split_at(16);
        assert_eq!(rest[4], 65);
        let (theirs, sealed) = rest[5..].split_at(65);
        let mine = self.key.compute_public_key()?;
        let info = [b"WebPush: info\0", mine.as_ref(), theirs].concat();
        let theirs = UnparsedPublicKey::new(&ECDH_P256, theirs);
        let secret = agree(&self.key, theirs, Unspecified, |shared| {
            Ok(derive(&self.auth, shared, &info, 32))
        })?;
        let key = derive(salt, &secret, b"Content-Encoding: aes128gcm\0", 16);
        let nonce = derive(salt, &secret, b"Content-Encoding: nonce\0", 12);
        let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &key)?);
        let nonce = aead::Nonce::try_assume_unique_for_key(&nonce)?;
        let mut text = sealed.to_vec();
        let text = key.open_in_place(nonce, aead::Aad::empty(), &mut text)?;
        assert_eq!(text.last(), Some(&2));
        Ok(text[..text.len() - 1].to_vec())
    }
}

fn question(prompt: &str) -> Question {
    serde_json::from_value(json!({
        "id": "q", "prompt": prompt,
        "options": [{ "id": "a", "label": "SECRET option" }, { "id": "b", "label": "B" }]
    }))
    .unwrap()
}

fn bodies(got: &[Value]) -> Vec<&str> {
    got.iter().map(|v| v["body"].as_str().unwrap()).collect()
}

/// Signing out, a new password and turning access off each stop them at once, for the browsers they sign out.
#[tokio::test]
async fn a_signed_out_browser_gets_nothing() {
    let r = setup().await;
    let (out, stays) = (r.phone().await, r.phone().await);
    r.on(&out, ALL).await;
    r.on(&stays, ALL).await;
    r.notice(Settles::Tests, "First").await;
    assert_eq!(r.told(&out).await.len(), 1);
    assert_eq!(r.got(&stays).len(), 1);
    // Its cookie is not what it is known by.
    assert!(!out.cookie.contains(&out.sign_in));

    let gone = r.actors.access.send(SignOut(vec![out.cookie.clone()]));
    gone.await.unwrap().unwrap();
    r.notice(Settles::Tests, "Second").await;
    assert_eq!(r.told(&stays).await.len(), 1);
    assert_eq!(r.got(&out).len(), 0);

    r.password().await;
    let next = r.phone().await;
    r.on(&next, ALL).await;
    r.notice(Settles::Tests, "Third").await;
    assert_eq!(r.told(&next).await.len(), 1);
    let off = r.actors.access.send(SetState(State::Off));
    off.await.unwrap().unwrap();
    r.notice(Settles::Tests, "Fourth").await;
    r.actors.push.look().await.unwrap();
    assert!(r.service.posts.lock().unwrap().is_empty());
    let kept: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM push_browsers) + (SELECT COUNT(*) FROM push_sent)",
    )
    .fetch_one(&r.actors.pool)
    .await
    .unwrap();
    assert_eq!(kept, 0, "nothing of a signed-out browser is kept");
}

#[tokio::test]
async fn a_message_is_encrypted_for_its_browser() {
    // RFC 8291, section 5 and appendix A.
    let bytes = |s: &str| BASE64.decode(s).unwrap();
    let private = |s: &str| PrivateKey::from_private_key(&ECDH_P256, &bytes(s)).unwrap();
    let example = Phone {
        sign_in: String::new(),
        cookie: String::new(),
        endpoint: String::new(),
        key: private("q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94"),
        auth: bytes("BTBZMqHH6r4Tts7J_aSIgg"),
    };
    let text = b"When I grow up, I want to be a watermelon";
    let mine = private("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw");
    let salt = bytes("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
    let sealed = encrypt(&example.subscription().keys, text, &mine, salt).unwrap();
    assert_eq!(
        BASE64.encode(&sealed),
        "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru\
         3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
    );
    assert_eq!(example.read(&sealed).unwrap(), text);

    // One that Anvil sends: only its own browser reads it, and the service can tell who sent it.
    let r = setup().await;
    let (phone, other) = (r.phone().await, r.phone().await);
    // Nothing is sent while no browser has them on.
    r.notice(Settles::Tests, "Before").await;
    r.actors.push.look().await.unwrap();
    assert!(r.service.posts.lock().unwrap().is_empty());
    r.on(&phone, ALL).await;
    r.notice(Settles::Tests, "Tests can't run").await;
    r.actors.push.look().await.unwrap();
    let post = r.service.posts.lock().unwrap().pop().unwrap();
    assert_eq!(post.to.as_str(), phone.endpoint);
    let read: Value = serde_json::from_slice(&phone.read(&post.body).unwrap()).unwrap();
    assert!(read["body"].as_str().unwrap().contains("Tests can't run"));
    assert!(other.read(&post.body).is_err());
    let signed = post.authorization.strip_prefix("vapid t=").unwrap();
    let (token, key) = signed.split_once(", k=").unwrap();
    let (claims, proof) = token.rsplit_once('.').unwrap();
    let key = signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, bytes(key));
    key.verify(claims.as_bytes(), &bytes(proof)).unwrap();
    let claims = bytes(claims.split_once('.').unwrap().1);
    let claims: Value = serde_json::from_slice(&claims).unwrap();
    assert_eq!(claims["aud"], "https://push.example");
    let good_for = claims["exp"].as_i64().unwrap() - START / 1000;
    assert!((1..=24 * 60 * 60).contains(&good_for), "{claims}");
    assert!(claims["sub"].as_str().unwrap().starts_with("https://"));

    // A failed one is tried again, less and less often, and not after an hour.
    *r.service.answer.lock().unwrap() = Outcome::Failed;
    r.notice(Settles::Tests, "Again").await;
    assert_eq!(r.told(&phone).await.len(), 1);
    assert_eq!(r.told(&phone).await.len(), 0, "not at once");
    let mut tries = 1;
    for _ in 0..90 {
        r.now.fetch_add(MINUTE, Ordering::SeqCst);
        let got = r.told(&phone).await;
        assert!(got.len() <= 1);
        tries += got.len();
        if r.now.load(Ordering::SeqCst) > START + 61 * MINUTE {
            assert_eq!(got.len(), 0, "an hour is over");
        }
    }
    assert!((4..12).contains(&tries), "{tries}");
    // One that waits no longer isn't.
    let over = r.notice(Settles::Tests, "Over").await;
    assert_eq!(r.told(&phone).await.len(), 1);
    r.a.inbox.close(&over).await.unwrap();
    r.now.fetch_add(MINUTE, Ordering::SeqCst);
    assert_eq!(r.told(&phone).await.len(), 0);
    // One a service says is no browser's any more is forgotten.
    *r.service.answer.lock().unwrap() = Outcome::Gone;
    r.notice(Settles::Tests, "Gone").await;
    assert_eq!(r.told(&phone).await.len(), 1);
    r.notice(Settles::Tests, "More").await;
    assert_eq!(r.told(&phone).await.len(), 0);

    // Only over HTTPS, and never to this Mac or its network.
    for to in [
        "http://push.example/a",
        "https://127.0.0.1/a",
        "https://localhost/a",
        "https://192.168.1.4/a",
        "https://100.100.1.1/a",
        "https://mac.tail.ts.net/a",
    ] {
        let post = Post {
            to: to.parse().unwrap(),
            authorization: String::new(),
            body: vec![],
        };
        assert_eq!(Https.send(post).await, Outcome::Refused(None), "{to}");
    }
    let refused = |endpoint: &str, p256dh: Vec<u8>| {
        let to = Subscription {
            endpoint: endpoint.into(),
            keys: Keys {
                p256dh,
                auth: vec![1; 16],
            },
        };
        let push = r.actors.push.clone();
        let id = other.sign_in.clone();
        async move { push.turn_on(&id, to, ALL).await.is_err() }
    };
    let good = other.subscription().keys.p256dh;
    assert!(refused("http://push.example/a", good.clone()).await);
    assert!(refused("not an address", good).await);
    assert!(refused("https://push.example/a", vec![4; 65]).await);
}

#[tokio::test]
async fn each_thing_that_waits_is_sent_once() {
    let r = setup().await;
    let only = |waits, checks, goals| Switches {
        waits,
        checks,
        goals,
    };
    let mut phones = vec![];
    for s in [
        ALL,
        only(true, false, false),
        only(false, true, false),
        only(false, false, true),
        only(false, false, false),
    ] {
        let phone = r.phone().await;
        r.on(&phone, s).await;
        phones.push(phone);
    }
    // Every kind the Inbox lists: a card to decide, a question, a step, a pull request to merge, and red checks.
    seed_step_and_ci(&r.actors.pool, "ga", &r.repo, 1_000).await;
    r.red("#7", "def").await;
    let s = start(&r.a, Path::new(&r.repo), "issue").await;
    let args = json!({ "title": "Speed up reviews", "body": "SECRET body" });
    let card = r.a.tool(&s, "propose_issue", args);
    proposals_until(&r.a.base, |p| p.len() == 1).await;
    r.says(&s, "Which way?", "SECRET", vec![question("SECRET?")])
        .await;
    r.notice(Settles::Merge("ga".into(), 12), "Goal ga").await;

    let waits = [
        "A new issue waits for you",
        "A question waits for your answer: “Which way?”",
        "Checks failed on pull request #7",
        "Pull request #12 is ready to merge",
        "Step 1.1 waits for you to check it",
    ];
    let main = "Checks failed on main at abc";
    let got = r.told(&phones[0]).await;
    let mut all = [&waits[..], &[main]].concat();
    all.sort();
    assert_eq!(bodies(&got), all);
    // The Inbox's badge: the six above.
    assert!(got.iter().all(|v| v["waiting"] == 6), "{got:?}");
    assert_eq!(bodies(&r.got(&phones[1])), waits);
    assert_eq!(bodies(&r.got(&phones[2])), [main]);
    assert_eq!(r.got(&phones[3]).len() + r.got(&phones[4]).len(), 0);

    r.sql("UPDATE goals SET progress = 'done' WHERE id = 'ga'")
        .await;
    let got = r.told(&phones[0]).await;
    assert_eq!(bodies(&got), ["Its goal is finished"]);
    assert_eq!(got[0]["url"], "/local/goal?id=ga");
    assert_eq!(r.got(&phones[3]).len(), 1);
    assert_eq!(r.got(&phones[1]).len() + r.got(&phones[2]).len(), 0);

    // Once each: nothing new, nor when a switch goes on for what came while it was off.
    for p in &phones {
        r.on(p, ALL).await;
        assert_eq!(r.told(p).await.len(), 0);
    }
    card.abort();

    // What the running point of contact answers is not the reader's, until it is gone.
    let phone = &phones[0];
    let contact = start(&r.a, Path::new(&r.repo), "repo").await;
    r.a.ok(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "agents": { "contact": "AGENT_KIND_CLAUDE" } } }),
    )
    .await;
    r.says(&s, "For the contact", "SECRET", vec![]).await;
    assert_eq!(r.told(phone).await.len(), 0);
    r.says(&contact, "For the reader", "SECRET", vec![]).await;
    let got = r.told(phone).await;
    assert_eq!(bodies(&got), ["“For the reader” waits for your answer"]);
    r.a.ok("TerminalService/PauseSession", json!({ "id": contact }))
        .await;
    support::goals::session_until(&r.a.base, &contact, |s| s["running"] != true).await;
    let got = r.told(phone).await;
    assert_eq!(bodies(&got), ["“For the contact” waits for your answer"]);

    // Quiet mode hides a step in the Inbox, and here; the badge leaves it out too.
    r.a.ok("SettingsService/SetMode", json!({ "mode": "MODE_QUIET" }))
        .await;
    r.sql("UPDATE goals SET progress = 'ready' WHERE id = 'ga'")
        .await;
    r.sql(
        "INSERT INTO goal_steps (goal_id, group_n, id, text, asked_ms, ask) VALUES ('ga', 1, '1.2', 'SECRET', 9, '')",
    )
    .await;
    r.notice(Settles::Tests, "Tests can't run").await;
    let got = r.told(phone).await;
    assert_eq!(bodies(&got), ["“Tests can't run” waits for your answer"]);
    r.a.ok(
        "SettingsService/SetMode",
        json!({ "mode": "MODE_ASSISTANT" }),
    )
    .await;
    let got = r.told(phone).await;
    assert_eq!(bodies(&got), ["Step 1.2 waits for you to check it"]);
}

#[tokio::test]
async fn a_restart_sends_nothing_twice() {
    let r = setup().await;
    seed_step_and_ci(&r.actors.pool, "ga", &r.repo, 1_000).await;
    r.sql("UPDATE goals SET progress = 'done' WHERE id = 'ga'")
        .await;
    r.notice(Settles::Tests, "Waited already").await;
    let phone = r.phone().await;
    r.on(&phone, ALL).await;
    assert_eq!(r.told(&phone).await.len(), 0, "it waited already");

    r.notice(Settles::Checks, "New").await;
    assert_eq!(r.told(&phone).await.len(), 1);
    // Stored first: Anvil stops while this one is on its way.
    *r.service.answer.lock().unwrap() = Outcome::Failed;
    r.notice(Settles::Checks, "On its way").await;
    assert_eq!(r.told(&phone).await.len(), 1);

    let r = r.restart().await;
    r.now.fetch_add(MINUTE, Ordering::SeqCst);
    assert_eq!(r.told(&phone).await.len(), 0);
    let thread = r.notice(Settles::Checks, "After it").await;
    assert_eq!(r.told(&phone).await.len(), 1);

    // The same while it waits, however long; its words can't be told from one that is over, so they are numbered.
    for _ in 0..40 {
        r.now.fetch_add(DAY, Ordering::SeqCst);
        // It is used, so it stays signed in.
        let admit = Admit(vec![phone.cookie.clone()], At::Loopback);
        r.actors.access.send(admit).await.unwrap();
        assert_eq!(r.told(&phone).await.len(), 0);
    }
    r.a.inbox.close(&thread).await.unwrap();
    r.notice(Settles::Checks, "After it").await;
    let got = r.told(&phone).await;
    assert_eq!(bodies(&got), ["“After it” waits for your answer (2)"]);
}

#[tokio::test]
async fn a_notification_names_its_item_and_never_its_text() {
    let r = setup().await;
    let phone = r.phone().await;
    r.on(&phone, ALL).await;
    seed_step_and_ci(&r.actors.pool, "ga", &r.repo, 1_000).await;
    r.sql("UPDATE goal_steps SET text = 'SECRET step', ask = 'SECRET ask'")
        .await;
    r.sql("INSERT INTO projects (id, name, prefix, next_n, created_ms) VALUES (1, 'Anvil', 'ANVI', 2, 0)")
        .await;
    let s = start(&r.a, Path::new(&r.repo), "issue").await;
    let args = json!({ "title": "Speed up reviews", "body": "SECRET body" });
    let card = r.a.tool(&s, "propose_issue", args);
    let p = proposals_until(&r.a.base, |p| p.len() == 1).await;
    let issue = p[0]["issueId"].as_str().unwrap();
    // The goal is this issue's.
    r.sql(&format!(
        "UPDATE issues SET project_id = 1, key_n = 1 WHERE id = '{issue}'"
    ))
    .await;
    r.sql(&format!("UPDATE goals SET issue_id = '{issue}'"))
        .await;
    r.red("#7", "def").await;
    // Without a subject, a thread's is its message's first line.
    r.says(&s, "", "SECRET first line\nmore", vec![]).await;
    r.says(&s, "", "SECRET one\nmore", vec![question("SECRET?")])
        .await;
    r.says(&s, "Which way?", "SECRET", vec![question("SECRET?")])
        .await;
    r.says(&s, "Which way?", "SECRET", vec![question("SECRET?")])
        .await;
    r.notice(Settles::Merge("ga".into(), 12), "SECRET").await;

    let got = r.told(&phone).await;
    let folder = r.repo.rsplit('/').next().unwrap();
    let mut said: Vec<String> = got
        .iter()
        .map(|v| {
            format!(
                "{}: {}",
                v["title"].as_str().unwrap(),
                v["body"].as_str().unwrap()
            )
        })
        .collect();
    said.sort();
    let mut want = vec![
        "ANVI-1 Goal ga: Pull request #12 is ready to merge".to_owned(),
        "ANVI-1 Goal ga: Step 1.1 waits for you to check it".into(),
        "ANVI-1 Speed up reviews: A new issue waits for you".into(),
        format!("{folder}: A message waits for your answer"),
        format!("{folder}: A question waits for your answer"),
        format!("{folder}: A question waits for your answer: “Which way?”"),
        format!("{folder}: A question waits for your answer: “Which way?” (2)"),
        format!("{folder}: Checks failed on main at abc"),
        format!("{folder}: Checks failed on pull request #7"),
    ];
    want.sort();
    assert_eq!(said, want);
    assert!(!json!(got).to_string().contains("SECRET"), "{got:?}");
    // Each opens its own place.
    let mut links: Vec<&str> = got.iter().map(|v| v["url"].as_str().unwrap()).collect();
    links.sort();
    links.dedup();
    assert_eq!(links.len(), got.len());
    assert!(links.contains(&"/inbox?step=ga+1.1"), "{links:?}");
    assert!(links.contains(&"/inbox?ci=o%2Fr%3A%237"), "{links:?}");
    card.abort();
}

/// Every call is about the browser that makes it: off until it turns them on, each switch by itself, and one test.
#[tokio::test]
async fn a_signed_in_browser_turns_its_own_on_and_off() {
    let r = setup().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let served = anvil_server::serving(&r.actors, &listener).await.unwrap();
    tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });
    let client = reqwest::Client::new();
    let call = async |base: &str, cookie: &str, method: &str, body: Value| {
        let url = format!("{base}/api/anvil.v1.PushService/{method}");
        let sent = client.post(url).header("cookie", cookie).json(&body);
        let answer = sent.send().await.unwrap();
        let status = answer.status().as_u16();
        (status, answer.json::<Value>().await.unwrap())
    };
    let (phone, other) = (r.phone().await, r.phone().await);
    let (mine, others) = (phone.cookie.as_str(), other.cookie.as_str());

    // Off, and nothing but turning them on works.
    let (status, got) = call(&base, mine, "GetPush", json!({})).await;
    assert_eq!((status, &got["push"]["switches"]), (200, &Value::Null));
    let key = base64::prelude::BASE64_STANDARD
        .decode(got["push"]["key"].as_str().unwrap())
        .unwrap();
    assert_eq!((key.len(), key[0]), (65, 4));
    for (method, body) in [
        ("TestPush", json!({})),
        ("SetPushSwitches", json!({ "switches": { "waits": true } })),
    ] {
        let (status, got) = call(&base, mine, method, body).await;
        assert_eq!(status, 400, "{method}");
        assert_eq!(got["message"], "Notifications are off in this browser.");
    }

    // On, for this one alone. The address and the keys don't come back.
    let to = phone.subscription();
    let std = base64::prelude::BASE64_STANDARD;
    let on = json!({
        "endpoint": to.endpoint, "p256dh": std.encode(&to.keys.p256dh), "auth": std.encode(&to.keys.auth),
        "switches": { "waits": true, "checks": true, "goals": true }
    });
    let (status, got) = call(&base, mine, "TurnOnPush", on.clone()).await;
    assert_eq!(status, 200, "{got}");
    assert_eq!(
        got["push"]["switches"],
        json!({ "waits": true, "checks": true, "goals": true })
    );
    assert_eq!(got["push"].as_object().unwrap().len(), 2, "{got}");
    let (_, got) = call(&base, others, "GetPush", json!({})).await;
    assert_eq!(got["push"]["switches"], Value::Null);

    // The test goes to it, whatever its switches say, with the count and signed by the key the browser was given.
    let none = json!({ "switches": {} });
    let (_, got) = call(&base, mine, "SetPushSwitches", none).await;
    assert_eq!(got["push"]["switches"], json!({}), "on, with no switch on");
    r.notice(Settles::Tests, "First").await;
    assert_eq!(call(&base, mine, "TestPush", json!({})).await.0, 200);
    let signed = r.service.posts.lock().unwrap()[0].authorization.clone();
    assert!(signed.ends_with(&format!("k={}", BASE64.encode(&key))));
    let got = r.got(&phone);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["waiting"], 1);
    assert_eq!(got[0]["url"], "/settings?section=notifications");
    assert_eq!(call(&base, others, "TestPush", json!({})).await.0, 400);

    // One that failed says so, and isn't tried again by itself.
    *r.service.answer.lock().unwrap() = Outcome::Failed;
    let (status, got) = call(&base, mine, "TestPush", json!({})).await;
    assert_eq!(status, 400);
    assert!(got["message"].as_str().unwrap().contains("didn't answer"));
    *r.service.answer.lock().unwrap() = Outcome::Taken;
    r.got(&phone);
    r.now.fetch_add(2 * MINUTE, Ordering::SeqCst);
    assert_eq!(r.told(&phone).await.len(), 0);

    // An address the service says is gone turns them off.
    *r.service.answer.lock().unwrap() = Outcome::Gone;
    let (_, got) = call(&base, mine, "TestPush", json!({})).await;
    assert!(got["message"].as_str().unwrap().contains("on again"));
    let (_, got) = call(&base, mine, "GetPush", json!({})).await;
    assert_eq!(got["push"]["switches"], Value::Null);
    *r.service.answer.lock().unwrap() = Outcome::Taken;
    r.got(&phone);

    // Off: nothing is sent.
    assert_eq!(call(&base, mine, "TurnOnPush", on).await.0, 200);
    let (status, got) = call(&base, mine, "TurnOffPush", json!({})).await;
    assert_eq!((status, &got["push"]["switches"]), (200, &Value::Null));
    r.notice(Settles::Tests, "Second").await;
    assert_eq!(r.told(&phone).await.len(), 0);

    // The app's own window has no sign-in: there is no browser to tell.
    let (status, got) = call(&r.a.base, "", "GetPush", json!({})).await;
    assert_eq!(status, 400);
    assert_eq!(got["message"], "Notifications are for a signed-in browser.");
}
