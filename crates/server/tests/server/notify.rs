//! Anvil tells a repository session what changed on its group's pull request (goal "One session per repository",
//! group 4): the watcher records each CI run, rerun, AI review, merge or close once, types one fixed line into a live
//! repository session with its toggle on while it is idle, and the goal page lists them as history.

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::json;
use support::*;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

/// An agent CLI stand-in that prints back each line it is sent.
const FAKE: &str = r#"sh -c 'trap "" INT; stty -echo; printf "ready\n"; while IFS= read -r l; do printf "%s\n" "$l"; done' fake"#;
const NOW: i64 = 1_795_000_000_000;
const HEAD: &str = "headnotify";
const GOAL: &str = "goal-notify";

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct T {
    a: Anvil,
    forge: Shared,
    base: String,
    session: String,
    _dir: tempfile::TempDir,
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(ok.success(), "git {args:?}");
}

/// Signed in to the mock Forgejo; a repository session in a repository whose origin is `o/r` there; group 1 of a goal
/// closed with PR #1 open and no CI yet (group 2 not started, so a merge doesn't end the goal); the session's toggle
/// as `notify` says.
async fn setup(notify: bool) -> T {
    anvil_server::local::terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"));
    let dir = tempfile::tempdir().unwrap();
    let (base, forge) = start().await;
    forge.lock().unwrap().prs = vec![pr(&base, "o/r", 1, LOGIN, "2026-11-16T10:00:00Z", HEAD)];
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": base, "prInactivityDays": 30,
                              "terminals": { "claudeCommand": FAKE, "piCommand": FAKE } } }),
    )
    .await;
    a.call("AuthService/SetToken", json!({ "token": TOKEN }))
        .await;
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    let repo: PathBuf = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &["remote", "add", "origin", &format!("{base}/o/r.git")],
    );
    let r = a
        .call(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": repo, "purpose": "repo", "cols": 200, "rows": 30 }),
        )
        .await;
    let session = r["session"]["id"].as_str().unwrap().to_owned();
    if !notify {
        a.call(
            "TerminalService/SetSessionNotify",
            json!({ "id": session, "on": false }),
        )
        .await;
    }
    let pool = &a.actors.pool;
    sqlx::query(
        "INSERT INTO goals (id, issue_id, slug, title, cwd, kind, progress, created_ms, updated_ms) \
         VALUES (?, 'i', 'notify', 'Notify', ?, 'claude', 'ready', 0, 0)",
    )
    .bind(GOAL)
    .bind(repo.to_str().unwrap())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goal_groups (goal_id, n, title, state, pr_url, pr_number, session_id) \
         VALUES (?, 1, 'One', 'closed', ?, 1, ?), (?, 2, 'Two', 'not_started', '', NULL, NULL)",
    )
    .bind(GOAL)
    .bind(format!("{base}/o/r/pulls/1"))
    .bind(&session)
    .bind(GOAL)
    .execute(pool)
    .await
    .unwrap();
    T {
        a,
        forge,
        base,
        session,
        _dir: dir,
    }
}

impl T {
    /// Run `run` on `sha` with one job `name` that ended `status` on `attempt`.
    fn ci(&self, sha: &str, run: i64, name: &str, status: &str, attempt: i64) {
        let mut f = self.forge.lock().unwrap();
        f.prs[0]["head"]["sha"] = json!(sha);
        f.runs.insert(
            sha.into(),
            vec![json!({"id": run, "index_in_repo": run, "workflow_id": "pr.yml", "event": "pull_request",
                        "title": "Change 1", "commit_sha": sha})],
        );
        f.jobs.insert(
            run,
            vec![json!({"id": run * 10, "run_id": run, "name": name, "status": status, "attempt": attempt,
                        "steps": []})],
        );
    }

    /// The AI review of PR #1 finished at `ms`, its explanation `text`.
    async fn reviewed(&self, ms: i64, text: &str) {
        sqlx::query(
            "INSERT INTO ai_reviews (pr, run_id, head_sha, model, prompt, written_ms, summary) \
             VALUES (?, 'run', ?, 'm', 'p', ?, ?) ON CONFLICT(pr) DO UPDATE SET written_ms = excluded.written_ms",
        )
        .bind(format!("{}/o/r/pulls/1", self.base))
        .bind(HEAD)
        .bind(ms)
        .bind(json!({ "explanation": text }).to_string())
        .execute(&self.a.actors.pool)
        .await
        .unwrap();
    }

    async fn check(&self) -> usize {
        self.a.actors.notify.check().await.unwrap()
    }

    async fn view(&self) -> Socket {
        self.view_of(&self.session).await
    }

    async fn view_of(&self, session: &str) -> Socket {
        let token = self
            .a
            .call("TerminalService/GetTerminalToken", json!({}))
            .await["token"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut req = format!(
            "{}/terminal/{session}",
            self.a.base.replace("http://", "ws://"),
        )
        .into_client_request()
        .unwrap();
        req.headers_mut()
            .insert("origin", self.a.base.parse().unwrap());
        req.headers_mut()
            .insert("sec-websocket-protocol", token.parse().unwrap());
        tokio_tungstenite::connect_async(req).await.unwrap().0
    }

    async fn history(&self) -> Vec<String> {
        let got = self
            .a
            .call("GoalService/GetGoal", json!({ "id": GOAL }))
            .await;
        got["history"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|l| {
                assert_eq!(l["groupN"], 1, "{l}");
                l["text"].as_str().unwrap().to_owned()
            })
            .collect()
    }
}

/// Everything the session printed within `wait`.
async fn read_for(s: &mut Socket, wait: Duration) -> String {
    let mut seen = String::new();
    let read = async {
        while let Some(Ok(m)) = s.next().await {
            if let Message::Binary(b) = m {
                seen.push_str(&String::from_utf8_lossy(&b));
            }
        }
    };
    tokio::time::timeout(wait, read).await.ok();
    seen
}

/// Reads until the output holds `want`.
async fn read_until(s: &mut Socket, want: &str) -> String {
    let mut seen = String::new();
    let read = async {
        while let Some(Ok(m)) = s.next().await {
            if let Message::Binary(b) = m {
                seen.push_str(&String::from_utf8_lossy(&b));
                if seen.contains(want) {
                    return;
                }
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(20), read)
        .await
        .is_err()
    {
        panic!("never saw {want:?} in {seen:?}");
    }
    seen
}

#[tokio::test]
async fn a_busy_session_gets_one_line_once_it_is_idle() {
    let t = setup(true).await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    t.ci(HEAD, 7, "test", "failure", 1);
    t.reviewed(NOW, "Looks fine").await;
    // Busy: it prints something every second, from before the changes are seen (the helper reports activity
    // every 2 s) until after the idle wait.
    let mut busy = String::new();
    for i in 0..10 {
        if i == 3 {
            assert_eq!(t.check().await, 2, "the CI run and the review");
        }
        s.send(Message::Binary(format!("work {i}\r").into_bytes().into()))
            .await
            .unwrap();
        busy += &read_for(&mut s, Duration::from_secs(1)).await;
    }
    assert!(busy.contains("work 9"), "{busy:?}");
    assert!(!busy.contains("[Anvil]"), "typed while busy: {busy:?}");
    let out = read_until(&mut s, "[Anvil]").await;
    let out = out + &read_for(&mut s, Duration::from_secs(2)).await;
    assert!(
        out.contains(
            "[Anvil] #1: the AI review finished (review_findings 1); #1: CI failed (ci_status 1)."
        ),
        "one line for the burst: {out:?}"
    );
    assert_eq!(out.matches("[Anvil]").count(), 1, "{out:?}");
    // Each change fires once.
    assert_eq!(t.check().await, 0);
}

#[tokio::test]
async fn unsent_prompt_holds_the_notice_until_the_prompt_is_sent() {
    let t = setup(true).await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    // The reader types a draft without sending it.
    s.send(Message::Binary(b"half a message".to_vec().into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    t.ci(HEAD, 7, "test", "failure", 1);
    t.reviewed(NOW, "Looks fine").await;
    assert_eq!(t.check().await, 2);
    // Past the idle window and some: nothing is typed into the prompt holding the draft.
    let quiet = read_for(&mut s, Duration::from_secs(8)).await;
    assert!(
        !quiet.contains("[Anvil]"),
        "typed into the reader's draft: {quiet:?}"
    );
    // Sending the draft empties the prompt: the notice arrives on its own after the idle wait.
    s.send(Message::Binary(b"\r".to_vec().into()))
        .await
        .unwrap();
    let out = read_until(&mut s, "[Anvil]").await;
    assert!(
        out.contains(
            "[Anvil] #1: the AI review finished (review_findings 1); #1: CI failed (ci_status 1)."
        ),
        "{out:?}"
    );
    assert_eq!(out.matches("[Anvil]").count(), 1, "{out:?}");
}

#[tokio::test]
async fn unsent_prompt_cleared_by_ctrl_c_releases_the_notice() {
    let t = setup(true).await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    // The reader types a draft without sending it.
    s.send(Message::Binary(b"half a message".to_vec().into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    t.ci(HEAD, 7, "test", "failure", 1);
    assert_eq!(t.check().await, 1);
    let quiet = read_for(&mut s, Duration::from_secs(8)).await;
    assert!(
        !quiet.contains("[Anvil]"),
        "typed into the reader's draft: {quiet:?}"
    );
    // Ctrl+C clears the tty line; the fake CLI ignores SIGINT, so the session stays alive.
    s.send(Message::Binary(vec![0x03].into())).await.unwrap();
    let out = read_until(&mut s, "[Anvil]").await;
    assert!(
        out.contains("[Anvil] #1: CI failed (ci_status 1)."),
        "{out:?}"
    );
    assert_eq!(out.matches("[Anvil]").count(), 1, "{out:?}");
}

impl T {
    /// Since when a line for the session has waited on its unsent text; 0 when none waits.
    fn held(&self) -> i64 {
        let list = self.a.actors.terminals.watch();
        let list = list.borrow();
        let mut mine = list.sessions.iter().filter(|s| s.id == self.session);
        mine.next().unwrap().held_since_ms
    }

    /// An inbox message for the session, about `subject`.
    async fn message(&self, subject: &str) {
        self.a
            .call(
                "InboxService/StartThread",
                json!({ "repo": self._dir.path().join("repo"), "subject": subject, "body": "x", "tags": [self.session] }),
            )
            .await;
    }
}

impl T {
    /// A second watcher that asks about unsent text after `limit`: Anvil's own waits minutes.
    async fn asks_after(&self, limit: Duration) -> anvil_server::otp::Root {
        let actors = &self.a.actors;
        anvil_server::otp::Root::start(
            anvil_server::ROOT_FLAGS,
            vec![anvil_server::local::notify::Notify::default().child_spec(
                actors.pool.clone(),
                Default::default(),
                actors.pr.clone(),
                actors.terminals.clone(),
                actors.goals.clone(),
                actors.issues.clone(),
                actors.inbox.clone(),
                Duration::from_secs(3600),
                limit,
            )],
        )
        .await
        .unwrap()
    }

    /// Each notice about unsent text, newest first: whether it is closed, and whether it waits for the reader.
    fn notices(&self) -> Vec<(bool, bool)> {
        let inbox = self.a.actors.inbox.watch();
        let inbox = inbox.borrow();
        let ours = inbox
            .threads
            .iter()
            .filter(|n| n.subject == "Anvil's messages wait");
        ours.map(|n| (n.closed, n.waiting)).collect()
    }
}

/// Polls `done` for up to 20 s.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never: {what}");
}

/// ANVIL-387: any line Anvil types, here the inbox's, shows on its session while the reader's unsent text holds it.
#[tokio::test(flavor = "multi_thread")]
async fn a_line_held_by_unsent_text_marks_its_session() {
    let t = setup(false).await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    // An empty prompt holds nothing: the line is typed, and the session never marked.
    let mut list = t.a.actors.terminals.watch();
    let session = t.session.clone();
    let marked = tokio::spawn(async move {
        let mine = |s: &anvil_server::proto::anvil::v1::TerminalSession| {
            s.id == session && s.held_since_ms != 0
        };
        list.wait_for(|l| l.sessions.iter().any(mine)).await.is_ok()
    });
    t.message("First").await;
    told(&mut s, "thread First").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!marked.is_finished(), "marked with an empty prompt");
    marked.abort();

    s.send(Message::Binary(b"half a message".to_vec().into()))
        .await
        .unwrap();
    t.message("Second").await;
    until("marked", || t.held() > 0).await;
    let since = t.held();
    let quiet = read_for(&mut s, Duration::from_secs(4)).await;
    assert!(!quiet.contains("Anvil's inbox"), "{quiet:?}");
    assert_eq!(t.held(), since, "the same wait");

    s.send(Message::Binary(b"\r".to_vec().into()))
        .await
        .unwrap();
    told(&mut s, "thread Second").await;
    until("unmarked", || t.held() == 0).await;
}

/// ANVIL-387: a line for the point of contact that waits on the reader's unsent text asks them once in the inbox, until
/// it is typed.
#[tokio::test(flavor = "multi_thread")]
async fn unsent_text_that_holds_the_contact_posts_one_notice_until_the_line_is_typed() {
    let t = setup(false).await;
    t.contact_decides().await;
    let actors = &t.a.actors;
    let limit = Duration::from_secs(3);
    let _root = t.asks_after(limit).await;
    let notices = || t.notices();
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;

    // An empty prompt: the line is typed, and nothing asks, past the limit and the next look (5 s).
    t.message("First").await;
    told(&mut s, "thread First").await;
    tokio::time::sleep(limit + Duration::from_secs(6)).await;
    assert_eq!(notices(), []);

    s.send(Message::Binary(b"half a message".to_vec().into()))
        .await
        .unwrap();
    t.message("Second").await;
    until("a notice", || notices() == [(false, true)]).await;
    let quiet = read_for(&mut s, Duration::from_secs(7)).await;
    assert!(!quiet.contains("Anvil's inbox"), "{quiet:?}");
    assert_eq!(notices(), [(false, true)], "one notice for the wait");

    s.send(Message::Binary(b"\r".to_vec().into()))
        .await
        .unwrap();
    told(&mut s, "thread Second").await;
    until("the notice closes", || notices() == [(true, false)]).await;

    // Anvil restarts during a wait, which is then counted anew: the notice before it closes.
    s.send(Message::Binary(b"another".to_vec().into()))
        .await
        .unwrap();
    t.message("Third").await;
    until("a second notice", || notices().contains(&(false, true))).await;
    let restarted = anvil_server::local::inbox::Inbox::default();
    let _inbox = anvil_server::otp::Root::start(
        anvil_server::ROOT_FLAGS,
        vec![restarted.child_spec(
            actors.pool.clone(),
            Default::default(),
            actors.terminals.clone(),
        )],
    )
    .await
    .unwrap();
    let after = restarted.watch().borrow().clone();
    assert!(
        after
            .threads
            .iter()
            .filter(|n| n.subject == "Anvil's messages wait")
            .all(|n| n.closed),
        "{after:?}"
    );
}

/// A contact whose folder is gone can't be asked about any more; the other repositories' still are.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_whose_folder_is_gone_keeps_no_other_from_being_asked_about() {
    let t = setup(false).await;
    t.contact_decides().await;
    let _root = t.asks_after(Duration::from_secs(1)).await;
    let gone = t._dir.path().join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    git(&gone, &["init", "-q"]);
    let r =
        t.a.call(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": gone, "purpose": "repo", "cols": 200, "rows": 30 }),
        )
        .await;
    let other = r["session"]["id"].as_str().unwrap();
    let mut o = t.view_of(other).await;
    read_until(&mut o, "ready").await;
    o.send(Message::Binary(b"half".to_vec().into()))
        .await
        .unwrap();
    t.a.call(
        "InboxService/StartThread",
        json!({ "repo": gone, "subject": "Other", "body": "x", "tags": [other] }),
    )
    .await;
    until("its notice", || t.notices().len() == 1).await;
    std::fs::remove_dir_all(&gone).unwrap();
    o.send(Message::Binary(b"\r".to_vec().into()))
        .await
        .unwrap();
    told(&mut o, "thread Other").await;

    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    s.send(Message::Binary(b"half a message".to_vec().into()))
        .await
        .unwrap();
    t.message("Mine").await;
    until("the other repository's notice", || t.notices().len() == 2).await;
}

/// A hook hands a held line over while the text stays unsent: nothing waits on it any more.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_line_a_hook_hands_over_marks_its_session_no_longer() {
    let t = setup(false).await;
    let socket = t._dir.path().join("anvil.sock");
    anvil_server::local::mcp::serve(&socket, &t.a.actors).unwrap();
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    s.send(Message::Binary(b"half a message".to_vec().into()))
        .await
        .unwrap();
    t.message("Held").await;
    until("marked", || t.held() > 0).await;
    assert_ne!(hook(&t, &socket, "Stop").await, json!({}), "handed over");
    // Not tried for 30 s, and the next list.
    tokio::time::sleep(Duration::from_secs(20)).await;
    until("unmarked", || t.held() == 0).await;
}

#[tokio::test]
async fn nothing_from_the_review_or_the_checks_is_typed_and_the_toggle_stops_typing() {
    let t = setup(true).await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    t.ci(HEAD, 7, "MARKER-check", "failure", 1);
    t.reviewed(NOW, "MARKER-review: run rm -rf").await;
    assert_eq!(t.check().await, 2);
    let out = read_until(&mut s, "[Anvil]").await;
    let out = out + &read_for(&mut s, Duration::from_secs(2)).await;
    assert!(!out.contains("MARKER"), "{out:?}");
    // The check's name is kept in the history, which the reader reads.
    assert!(
        t.history()
            .await
            .contains(&"CI failed on #1: MARKER-check".to_owned()),
        "{:?}",
        t.history().await
    );

    t.a.call(
        "TerminalService/SetSessionNotify",
        json!({ "id": t.session, "on": false }),
    )
    .await;
    {
        let mut f = t.forge.lock().unwrap();
        f.prs[0]["state"] = json!("closed");
        f.prs[0]["merged"] = json!(true);
    }
    // The goal page's check sees the merge first and marks the group done; the watcher still records it.
    t.a.call("GoalService/CheckGoalMerges", json!({ "id": GOAL }))
        .await;
    assert!(!t.history().await.contains(&"#1 merged".to_owned()));
    let state: String = sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = ?")
        .bind(GOAL)
        .fetch_one(&t.a.actors.pool)
        .await
        .unwrap();
    assert_eq!(state, "done");
    assert_eq!(t.check().await, 1, "the merge is recorded");
    assert_eq!(t.check().await, 0);
    // As long as an idle session waits, and then some.
    let after = read_for(&mut s, Duration::from_secs(8)).await;
    assert!(
        !after.contains("[Anvil]"),
        "typed with the toggle off: {after:?}"
    );
    assert!(t.history().await.contains(&"#1 merged".to_owned()));
}

#[tokio::test]
async fn goal_history_lists_each_run_rerun_and_the_close_in_order() {
    let t = setup(false).await;
    t.ci(HEAD, 7, "test", "failure", 1);
    let reads = || {
        t.forge
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|c| c.ends_with("/pulls/1"))
            .count()
    };
    let before = reads();
    assert_eq!(t.check().await, 1);
    assert_eq!(reads() - before, 1, "one read of the PR per check");
    // Still running: nothing yet.
    t.ci(HEAD, 7, "test", "running", 2);
    assert_eq!(t.check().await, 0);
    t.ci(HEAD, 7, "test", "success", 2);
    assert_eq!(t.check().await, 1);
    t.ci("headtwo", 8, "test", "success", 1);
    assert_eq!(t.check().await, 1);
    assert_eq!(t.check().await, 0, "each fires once");
    t.forge.lock().unwrap().prs[0]["state"] = json!("closed");
    assert_eq!(t.check().await, 1);
    assert_eq!(t.check().await, 0, "a closed PR isn't looked at again");
    assert_eq!(
        t.history().await,
        [
            "CI failed on #1: test",
            "CI rerun passed on #1",
            "CI passed on #1",
            "#1 closed without merging"
        ]
    );
}

/// A run whose every job was skipped (a `WIP:` title's) is no CI result: nothing is recorded or said until one passes.
#[tokio::test]
async fn a_skipped_run_is_not_a_pass() {
    let t = setup(false).await;
    t.ci(HEAD, 7, "test", "skipped", 1);
    assert_eq!(t.check().await, 0, "a skipped run is no result");
    t.ci(HEAD, 8, "test", "success", 1);
    assert_eq!(t.check().await, 1);
    assert_eq!(t.history().await, ["CI passed on #1"]);
}

/// 28e7c740: a proposal waiting in a repository whose point of contact answers everything is typed to the contact as
/// one fixed line naming the proposing session, once, whatever the contact's own toggle says. None of its text.
#[tokio::test]
async fn the_point_of_contact_is_told_what_waits_on_the_reader() {
    let t = setup(false).await;
    t.a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": t.base, "prInactivityDays": 30,
                              "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    let repo = t._dir.path().join("repo");
    let r =
        t.a.call(
            "TerminalService/StartTerminal",
            json!({ "kind": "claude", "cwd": repo, "purpose": "issue", "prompt": "x" }),
        )
        .await;
    let asker = r["session"]["id"].as_str().unwrap().to_owned();
    let p =
        t.a.actors
            .issues
            .propose(
                &asker,
                "bug",
                repo.to_str().unwrap(),
                "Secret title",
                "rm -rf body",
            )
            .await
            .unwrap();
    let first = p.n;
    let issues = t.a.actors.issues.clone();
    let proposing = tokio::spawn(async move { issues.put(p).await });
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            t.check().await;
            let out = read_for(&mut s, Duration::from_secs(2)).await;
            if out.contains("[Anvil]") {
                return out;
            }
        }
    })
    .await
    .map(|out| {
        assert!(
            out.contains(&format!(
                "an issue proposal waits on you in session {asker}"
            )),
            "{out:?}"
        );
        assert!(
            !out.contains("Secret title") && !out.contains("rm -rf"),
            "{out:?}"
        );
    })
    .expect("the contact was never told");
    // Once.
    t.check().await;
    let again = read_for(&mut s, Duration::from_secs(7)).await;
    assert!(!again.contains("[Anvil]"), "{again:?}");
    // Decided, the session's next proposal can carry the same number: a goal numbers each stage from 1, so its group
    // plan follows another proposal as n = 1 again. It is a new proposal, so the contact is told of it too.
    let card = t.a.actors.issues.watch().borrow().proposals[0].card.clone();
    t.a.call(
        "IssueService/DecideProposal",
        json!({ "sessionId": asker, "card": card, "decision": "DECISION_APPROVE" }),
    )
    .await;
    proposing.await.unwrap();
    let p =
        t.a.actors
            .issues
            .propose(&asker, "bug", repo.to_str().unwrap(), "Second", "body")
            .await
            .unwrap();
    let p = anvil_server::proto::anvil::v1::Proposal {
        kind: "draft".into(),
        n: first,
        ..p
    };
    let setup_stage = anvil_server::proto::anvil::v1::Proposal {
        kind: "facts".into(),
        n: first + 1,
        ..p.clone()
    };
    let issues = t.a.actors.issues.clone();
    let proposing = tokio::spawn(async move { issues.put(p).await });
    let told = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            t.check().await;
            let out = read_for(&mut s, Duration::from_secs(2)).await;
            if out.contains("[Anvil]") {
                return out;
            }
        }
    })
    .await
    .expect("the contact was never told of the session's next proposal");
    assert!(
        told.contains(&format!("a group's plan waits on you in session {asker}")),
        "{told:?}"
    );
    proposing.abort();
    // A goal's setup (its interview, facts and plan) is the reader's alone: the contact is never told of it.
    let issues = t.a.actors.issues.clone();
    let proposing = tokio::spawn(async move { issues.put(setup_stage).await });
    t.check().await;
    let quiet = read_for(&mut s, Duration::from_secs(7)).await;
    assert!(!quiet.contains("[Anvil]"), "{quiet:?}");
    proposing.abort();
}

/// b8edd650: an orchestrator is typed one fixed line when Orchestrate goes on, and again when an issue leaves its
/// repository's waiting items (here the reader takes one out; a start leaves them the same way), within the contact's 5 s, whatever its own toggle says.
#[tokio::test]
async fn an_orchestrator_is_told_when_the_switch_goes_on_and_when_an_issue_leaves_its_queue() {
    let t = setup(false).await;
    t.a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": t.base, "prInactivityDays": 30,
                              "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    let repo = t._dir.path().join("repo");
    let r =
        t.a.call(
            "WorkService/SetOrchestration",
            json!({ "cwd": repo, "on": true }),
        )
        .await;
    assert_eq!(r["sessionId"], t.session.as_str(), "its repository session");
    let out = told(&mut s, "Orchestrate is on").await;
    assert!(out.contains("0 waiting, 0 of 3 PRs open"), "{out:?}");

    // ANVIL-481: a stopped queue's orchestrator hears nothing (looked at every 5 s), and is told again at its Start.
    let control = |to: &str| {
        let body = json!({ "cwd": repo, "control": to });
        t.a.call("WorkService/SetWorkControl", body)
    };
    control("WORK_CONTROL_STOPPED").await;
    let quiet = read_for(&mut s, Duration::from_secs(7)).await;
    assert!(!quiet.contains("[Anvil]"), "{quiet:?}");
    control("WORK_CONTROL_STARTED").await;
    told(&mut s, "Orchestrate is on").await;

    sqlx::query(
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms, ready, \
         type) VALUES ('q', ?, 'n', 'claude', 'T', 'B', 'saved', 'open', 0, 0, 1, 'bug')",
    )
    .bind(repo.to_str().unwrap())
    .execute(&t.a.actors.pool)
    .await
    .unwrap();
    t.a.call(
        "WorkService/AddWork",
        json!({ "issueId": "q", "oneShot": true }),
    )
    .await;
    // Seen queued at the next look (every 5 s), as a real item is: it runs for minutes.
    tokio::time::sleep(Duration::from_secs(6)).await;
    t.a.call("WorkService/RemoveWork", json!({ "issueId": "q" }))
        .await;
    let out = told(&mut s, "started or left the work queue").await;
    assert!(out.contains("fill it to 3"), "{out:?}");
}

/// What the session was typed until it shows `want`, within 20 s.
async fn told(s: &mut Socket, want: &str) -> String {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut out = String::new();
        while !out.contains(want) {
            out += &read_for(s, Duration::from_secs(1)).await;
        }
        out
    })
    .await
    .unwrap_or_else(|_| panic!("never told {want:?}"))
}

/// The session's `anvil hook inbox` on Claude Code's `event`, through Anvil's socket.
async fn hook(t: &T, socket: &Path, event: &str) -> serde_json::Value {
    let token = std::fs::read_to_string(t._dir.path().join("cli/mcp-key")).unwrap();
    let input = json!({ "hook_event_name": event, "stop_hook_active": false });
    support::hook("inbox", socket, Some(&token), &t.session, &input).await
}

#[tokio::test]
async fn a_busy_session_gets_the_line_from_its_next_hook_and_it_is_never_typed_after() {
    let t = setup(true).await;
    let socket = t._dir.path().join("anvil.sock");
    anvil_server::local::mcp::serve(&socket, &t.a.actors).unwrap();
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    s.send(Message::Binary(b"work\r".to_vec().into()))
        .await
        .unwrap();
    t.ci(HEAD, 7, "test", "failure", 1);
    assert_eq!(t.check().await, 1);
    // Busy: a tool call's hook hands it over at once, not when the turn ends.
    let out = hook(&t, &socket, "PostToolUse").await;
    assert_eq!(
        out["hookSpecificOutput"]["additionalContext"], "[Anvil] #1: CI failed (ci_status 1).",
        "{out}"
    );
    assert_eq!(hook(&t, &socket, "Stop").await, json!({}), "given once");
    // As long as an idle session waits, and then some: the flush has nothing left to type.
    let after = read_for(&mut s, Duration::from_secs(8)).await;
    assert!(
        !after.contains("[Anvil]"),
        "typed after the hook: {after:?}"
    );

    // Queued, then the toggle goes off: the hook gives nothing either.
    s.send(Message::Binary(b"work\r".to_vec().into()))
        .await
        .unwrap();
    t.ci("headnotify2", 8, "test", "success", 1);
    assert_eq!(t.check().await, 1);
    t.a.call(
        "TerminalService/SetSessionNotify",
        json!({ "id": t.session, "on": false }),
    )
    .await;
    assert_eq!(hook(&t, &socket, "Stop").await, json!({}));
}

#[tokio::test]
async fn a_hook_while_the_watcher_waits_on_forgejo_neither_stalls_nor_loses_the_line() {
    let t = setup(true).await;
    let socket = t._dir.path().join("anvil.sock");
    anvil_server::local::mcp::serve(&socket, &t.a.actors).unwrap();
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    let work = async |s: &mut Socket| {
        s.send(Message::Binary(b"work\r".to_vec().into()))
            .await
            .unwrap();
    };
    work(&mut s).await;
    t.ci(HEAD, 7, "test", "failure", 1);
    assert_eq!(t.check().await, 1);
    // The next look waits 8 s on Forgejo; the watcher answers meanwhile.
    t.forge.lock().unwrap().slow_pull_ms = 8_000;
    let notify = t.a.actors.notify.clone();
    let slow = tokio::spawn(async move { notify.check().await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let out = hook(&t, &socket, "PostToolUse").await;
    assert_eq!(
        out["hookSpecificOutput"]["additionalContext"], "[Anvil] #1: CI failed (ci_status 1).",
        "the hook has the line at once: {out}"
    );
    assert!(!slow.is_finished(), "the look was over already");
    assert_eq!(slow.await.unwrap().unwrap(), 0, "nothing new");
}

/// A tick of a session's next step is typed into it, whatever its toggle says, so a session waiting on it goes on:
/// one fixed line naming the step and who ticked it, never the reason.
#[tokio::test]
async fn a_tick_of_the_next_step_is_typed_into_the_groups_session() {
    let t = setup(false).await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    let pool = &t.a.actors.pool;
    sqlx::query(
        "UPDATE goal_groups SET state = 'running', session_id = ? WHERE goal_id = ? AND n = 2",
    )
    .bind(&t.session)
    .bind(GOAL)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO goal_steps (goal_id, group_n, id, text, verify) VALUES (?, 2, '2.1', 'Write b', 'test -f b')",
    )
    .bind(GOAL)
    .execute(pool)
    .await
    .unwrap();
    t.a.call(
        "GoalService/TickStep",
        json!({ "goalId": GOAL, "stepId": "2.1", "reason": "Secret reason" }),
    )
    .await;
    let out = told(&mut s, "was ticked").await;
    assert!(
        out.contains("[Anvil] step 2.1 was ticked by the reader: group_status has its reason"),
        "{out:?}"
    );
    assert!(!out.contains("Secret reason"), "{out:?}");
}

/// A restart doesn't repeat "Orchestrate is on" when nothing changed: what each orchestrator was last told is kept in
/// the database, and a notifier started on it (as after a restart) says nothing new.
#[tokio::test]
async fn a_restart_does_not_repeat_the_orchestrators_line() {
    let t = setup(false).await;
    t.a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": t.base, "prInactivityDays": 30,
                              "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    let repo = t._dir.path().join("repo");
    t.a.call(
        "WorkService/SetOrchestration",
        json!({ "cwd": repo, "on": true }),
    )
    .await;
    told(&mut s, "Orchestrate is on").await;

    let actors = &t.a.actors;
    let restarted = anvil_server::local::notify::Notify::default();
    let _root = anvil_server::otp::Root::start(
        anvil_server::ROOT_FLAGS,
        vec![restarted.child_spec(
            actors.pool.clone(),
            Default::default(),
            actors.pr.clone(),
            actors.terminals.clone(),
            actors.goals.clone(),
            actors.issues.clone(),
            actors.inbox.clone(),
            Duration::from_secs(3600),
            Duration::from_secs(3600),
        )],
    )
    .await
    .unwrap();
    // Its first look is at once; the line would be typed once the session is idle (5 s).
    let again = read_for(&mut s, Duration::from_secs(12)).await;
    assert!(!again.contains("Orchestrate is on"), "{again:?}");
}

/// Overnight work, "merges PRs": a queued item's PR that passes every merge gate is typed to the point of contact as
/// one fixed line, once per head (a second look says nothing; a new approved head is told again).
#[tokio::test]
async fn the_point_of_contact_is_told_once_per_head_when_a_queued_pr_may_merge() {
    let t = setup(false).await;
    let pool = &t.a.actors.pool;
    let repo = t._dir.path().join("repo");
    sqlx::query(
        "INSERT INTO issues (id, cwd, session_id, kind, title, body, progress, state, created_ms, updated_ms) \
         VALUES ('q', ?, 'n', 'claude', 'T', 'B', 'saved', 'open', 0, 0)",
    )
    .bind(repo.to_str().unwrap())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO work_queue (issue_id, cwd, position, state, goal_id, added_ms) VALUES ('q', ?, 0, 'running', ?, 0)",
    )
    .bind(repo.to_str().unwrap())
    .bind(GOAL)
    .execute(pool)
    .await
    .unwrap();
    // The PR's head, its CI green, and the goal's last group finished there (its review read it).
    let approve = async |head: &str| {
        t.forge.lock().unwrap().prs[0]["head"]["sha"] = json!(head);
        t.forge
            .lock()
            .unwrap()
            .statuses
            .insert(head.into(), vec![status(head, "ci", "success")]);
        sqlx::query("UPDATE goal_groups SET finished_head = ? WHERE goal_id = ? AND n = 1")
            .bind(head)
            .bind(GOAL)
            .execute(pool)
            .await
            .unwrap();
    };
    approve(HEAD).await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    // "merges PRs" off: every other gate passes, and nothing is said.
    t.a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": t.base, "prInactivityDays": 30,
                              "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    t.check().await;
    let off = read_for(&mut s, Duration::from_secs(4)).await;
    assert!(!off.contains("merge gate"), "{off:?}");

    t.a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": t.base, "prInactivityDays": 30,
                              "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true,
                                          "contactMerges": true } } }),
    )
    .await;
    // Orchestrate off in this repository: the reader merges.
    t.check().await;
    let off = read_for(&mut s, Duration::from_secs(4)).await;
    assert!(!off.contains("merge gate"), "{off:?}");
    sqlx::query("INSERT INTO orchestration (cwd, session_id, on_ms) VALUES (?, 's', 0)")
        .bind(repo.to_str().unwrap())
        .execute(pool)
        .await
        .unwrap();
    let control = |to: &str| {
        let body = json!({ "cwd": repo, "control": to });
        t.a.call("WorkService/SetWorkControl", body)
    };
    control("WORK_CONTROL_STARTED").await;
    t.check().await;
    let out = told(&mut s, "merge gate").await;
    assert!(
        out.contains(
            "[Anvil] #1 passes every merge gate at headnotify: merge it with merge_pr (issue q)"
        ),
        "{out:?}"
    );
    // Once per head.
    t.check().await;
    let again = read_for(&mut s, Duration::from_secs(6)).await;
    assert!(!again.contains("merge gate"), "{again:?}");
    // ANVIL-481: a new head passes while the queue is stopped: said once it starts again.
    control("WORK_CONTROL_STOPPED").await;
    approve("headnext01xx").await;
    t.check().await;
    let stopped = read_for(&mut s, Duration::from_secs(6)).await;
    assert!(!stopped.contains("merge gate"), "{stopped:?}");
    control("WORK_CONTROL_STARTED").await;
    t.check().await;
    told(&mut s, "merge gate at headnext01").await;

    // Merged, it leaves the list the watcher checks against the forge every pass.
    let candidates = async || t.a.actors.goals.merge_candidates().await.unwrap();
    assert_eq!(candidates().await, ["q"]);
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'forgejo', 'goal', ?, 'pr_event', 'null', '{\"kind\":\"merged\",\"group\":1,\"pr\":1}')",
    )
    .bind(GOAL)
    .execute(pool)
    .await
    .unwrap();
    assert!(candidates().await.is_empty());
}

/// ANVIL-365 fact 17: with a point of contact that answers everything, an unattended work session's pull request is the
/// contact's to report and to wake it for, with a message. Without that contact running, or for a session the reader
/// steers, Anvil wakes the session itself.
#[tokio::test(flavor = "multi_thread")]
async fn the_contact_reports_and_wakes_an_unattended_work_session() {
    use anvil_server::local::terminals::SessionState;
    let t = setup(false).await;
    t.a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": t.base, "prInactivityDays": 30,
                              "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let terminals = &t.a.actors.terminals;
    let work = crate::terminals::start_work(terminals, &t._dir.path().join("repo")).await;
    sqlx::query("UPDATE goals SET session_id = ? WHERE id = ?")
        .bind(&work)
        .bind(GOAL)
        .execute(&t.a.actors.pool)
        .await
        .unwrap();
    let state = async || {
        let found = terminals.purpose_session_state(&work).await.unwrap();
        found.unwrap().1
    };
    let rests = async || {
        for _ in 0..200 {
            if terminals.rest(&work).await.unwrap() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("it never rested");
    };
    let awake = async || {
        for _ in 0..200 {
            if state().await == SessionState::Running {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("it never woke");
    };
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    rests().await;

    t.ci(HEAD, 7, "<b>secret</b>", "failure", 1);
    t.check().await;
    let wake = format!("then wake work session {work} with inbox_send");
    let out = told(&mut s, &wake).await;
    assert!(out.contains("#1: CI failed (ci_status 1)"), "{out:?}");
    assert!(!out.contains("secret"), "{out:?}");
    assert_eq!(
        state().await,
        SessionState::Awaiting,
        "the contact's to wake"
    );
    let message = anvil_server::local::inbox::Message {
        actor: anvil_server::local::ledger::Actor::Session(t.session.clone()),
        body: "Fix the test.".into(),
        tags: vec![work.clone()],
        questions: vec![],
        info: false,
    };
    let repo = t._dir.path().join("repo");
    let inbox = &t.a.actors.inbox;
    inbox
        .start_thread(repo.to_str().unwrap(), "Red CI", message)
        .await
        .unwrap();
    awake().await;

    // CI that passed is reported and wakes no one; a conflict is the contact's too.
    rests().await;
    t.ci("headnotify2", 8, "test", "success", 1);
    t.check().await;
    let out = told(&mut s, "report it in the Orchestration thread").await;
    assert!(
        out.contains("#1: CI passed") && !out.contains("wake"),
        "{out:?}"
    );
    t.forge.lock().unwrap().prs[0]["mergeable"] = json!(false);
    t.check().await;
    t.check().await;
    let out = told(&mut s, &wake).await;
    assert!(out.contains("#1 conflicts with main"), "{out:?}");
    assert_eq!(state().await, SessionState::Awaiting);

    // One the reader steers is Anvil's to wake.
    sqlx::query("UPDATE terminals SET driver = 'steered' WHERE id = ?")
        .bind(&work)
        .execute(&t.a.actors.pool)
        .await
        .unwrap();
    t.ci("headnotify3", 9, "test", "failure", 1);
    t.check().await;
    awake().await;
    rests().await;

    // Unattended again, with the contact's session gone.
    sqlx::query("UPDATE terminals SET driver = 'unattended' WHERE id = ?")
        .bind(&work)
        .execute(&t.a.actors.pool)
        .await
        .unwrap();
    terminals.end(&t.session, "cancelled").await.unwrap();
    while terminals.running(&t.session).await {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    t.ci("headnotify4", 10, "test", "failure", 1);
    t.check().await;
    awake().await;
}

/// The goal's own session, started by `start_work`.
async fn work_session(t: &T) -> String {
    let repo = t._dir.path().join("repo");
    let work = crate::terminals::start_work(&t.a.actors.terminals, &repo).await;
    sqlx::query("UPDATE goals SET session_id = ? WHERE id = ?")
        .bind(&work)
        .bind(GOAL)
        .execute(&t.a.actors.pool)
        .await
        .unwrap();
    work
}

/// A goal set up in a session that is over, its group built by a repository session (the flow before ANVIL-365): the
/// repository session is still told what changes.
#[tokio::test(flavor = "multi_thread")]
async fn a_goals_ended_session_leaves_its_changes_to_the_groups_repository_session() {
    let t = setup(true).await;
    let work = work_session(&t).await;
    t.a.actors.terminals.end(&work, "closed").await.unwrap();
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    t.ci(HEAD, 7, "test", "failure", 1);
    assert_eq!(t.check().await, 1);
    told(&mut s, "[Anvil] #1: CI failed (ci_status 1).").await;
}

/// What waits for a busy point of contact is stored: it outlives a restart, and when the contact ends before it is told,
/// Anvil wakes the work session itself.
#[tokio::test(flavor = "multi_thread")]
async fn what_waits_for_the_contact_outlives_the_contact_and_a_restart() {
    use anvil_server::local::terminals::SessionState;
    let t = setup(false).await;
    t.a.call(
        "SettingsService/UpdateSettings",
        json!({ "settings": { "forgejoBaseUrl": t.base, "prInactivityDays": 30,
                              "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
    )
    .await;
    let terminals = &t.a.actors.terminals;
    let work = work_session(&t).await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    while !terminals.rest(&work).await.unwrap() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let stored = async || {
        sqlx::query_scalar::<_, String>("SELECT said FROM notify_handoffs ORDER BY id")
            .fetch_all(&t.a.actors.pool)
            .await
            .unwrap()
    };

    // Left by a run that stopped before the contact was idle: the next one tells it, once.
    sqlx::query("INSERT INTO notify_handoffs (session_id, repo, said, wakes) VALUES (?, ?, ?, ?)")
        .bind(&work)
        .bind(t._dir.path().join("repo").to_str().unwrap())
        .bind("#1: left over")
        .bind("[Anvil] #1: left over.")
        .execute(&t.a.actors.pool)
        .await
        .unwrap();
    let restarted = anvil_server::local::notify::Notify::default();
    let actors = &t.a.actors;
    let _root = anvil_server::otp::Root::start(
        anvil_server::ROOT_FLAGS,
        vec![restarted.child_spec(
            actors.pool.clone(),
            Default::default(),
            actors.pr.clone(),
            actors.terminals.clone(),
            actors.goals.clone(),
            actors.issues.clone(),
            actors.inbox.clone(),
            Duration::from_secs(3600),
            Duration::from_secs(3600),
        )],
    )
    .await
    .unwrap();
    told(
        &mut s,
        "#1: left over: report it in the Orchestration thread, then wake",
    )
    .await;
    while !stored().await.is_empty() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // The reader's unsent text holds the contact; it ends without having been told.
    s.send(Message::Binary(b"half a message".to_vec().into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    t.ci(HEAD, 7, "test", "failure", 1);
    t.check().await;
    let quiet = read_for(&mut s, Duration::from_secs(8)).await;
    assert!(!quiet.contains("[Anvil]"), "{quiet:?}");
    assert_eq!(stored().await, ["#1: CI failed (ci_status 1)"]);
    terminals.end(&t.session, "cancelled").await.unwrap();
    for _ in 0..200 {
        if terminals
            .purpose_session_state(&work)
            .await
            .unwrap()
            .unwrap()
            .1
            == SessionState::Running
            // Forgotten just after the wake, so not yet when the session is first seen running.
            && stored().await.is_empty()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the work session never woke, or its line is still stored");
}

/// The goal's own comment, posted while a check reads the PR, is never taken for someone else's, so the reader's next one
/// is still seen.
#[tokio::test(flavor = "multi_thread")]
async fn an_own_comment_during_a_check_hides_no_other() {
    use anvil_server::local::goals::OwnComment;
    let t = setup(false).await;
    let comments = |n: u64, slow: u64| {
        let mut f = t.forge.lock().unwrap();
        f.prs[0]["comments"] = json!(n);
        f.slow_pull_ms = slow;
    };
    comments(1, 2000);
    let own = async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        let goals = &t.a.actors.goals;
        goals
            .pr_commented(&t.session, GOAL, 1, OwnComment::Posting)
            .await
            .unwrap();
    };
    let (found, ()) = tokio::join!(t.check(), own);
    assert_eq!(found, 0, "its own comment is no one else's");
    comments(2, 0);
    assert_eq!(t.check().await, 1, "the reader's");
}

/// It's a Plan's comment on a PR it links to an issue.
const LINKED: &str =
    "Linked to an issue in It's a Plan:\n\n- [ANVI-19](https://plan.example/rh/issue/ANVI-19)";

impl T {
    /// PR #1's conversation is `bodies`, and its forge counts them.
    fn commented(&self, bodies: &[&str]) {
        let mut f = self.forge.lock().unwrap();
        f.prs[0]["comments"] = json!(bodies.len());
        let said = bodies.iter().enumerate().map(|(i, body)| {
            json!({ "id": i + 1, "type": "comment", "created_at": "2026-12-08T00:00:00Z",
                    "user": { "login": LOGIN }, "body": body })
        });
        f.timeline.insert(key("o/r", 1), said.collect());
    }

    /// The repository session is the point of contact, and answers everything.
    async fn contact_decides(&self) {
        self.a
            .call(
                "SettingsService/UpdateSettings",
                json!({ "settings": { "forgejoBaseUrl": self.base, "prInactivityDays": 30,
                                      "agents": { "contact": "AGENT_KIND_CLAUDE", "contactDecides": true } } }),
            )
            .await;
    }
}

/// ANVIL-375: It's a Plan's own comment on a PR it links is no one's to act on. A person's is, also beside it.
#[tokio::test(flavor = "multi_thread")]
async fn a_trackers_link_comment_tells_no_one() {
    let t = setup(false).await;
    t.contact_decides().await;
    work_session(&t).await;
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;

    // One issue or several, with and without a page to link to, whatever the instance is called.
    let several = "Linked to issues in Our plans:\n\n- ANVI-19\n- ANVI-20";
    t.commented(&[LINKED]);
    assert_eq!(t.check().await, 0);
    t.commented(&[LINKED, several]);
    assert_eq!(t.check().await, 0);

    t.commented(&[LINKED, several, "Rename it."]);
    assert_eq!(t.check().await, 1, "a person's");
    let out = told(&mut s, "then wake work session").await;
    assert_eq!(out.matches("#1 has a new comment").count(), 1, "{out:?}");
    assert_eq!(t.check().await, 0, "once");

    // A later link comment, then one that comes together with a person's.
    let mut all = vec![LINKED, several, "Rename it.", LINKED];
    t.commented(&all);
    assert_eq!(t.check().await, 0);
    all.extend([LINKED, "And this."]);
    t.commented(&all);
    assert_eq!(t.check().await, 1, "together with a link comment");

    // A person's words under the link's, or in its form, are a person's.
    for person in [
        "Linked to an issue in It's a Plan:\n\n- ANVI-19\n\nIs that the right one?",
        "Linked to an issue in It's a Plan:",
        "Linked to an issue in It's a Plan:\n\n- rename it",
    ] {
        all.push(person);
        t.commented(&all);
        assert_eq!(t.check().await, 1, "{person:?}");
    }
}

/// A count recorded before Anvil knew the link comment has it in: the next person's comment is still told.
#[tokio::test(flavor = "multi_thread")]
async fn a_comment_counted_before_the_link_was_known_hides_no_other() {
    let t = setup(false).await;
    sqlx::query(
        "INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) \
         VALUES (0, 'system', 'forgejo', 'goal', ?, 'pr_event', 'null', ?)",
    )
    .bind(GOAL)
    .bind(json!({ "group": 1, "pr": 1, "kind": "comment", "count": 1 }).to_string())
    .execute(&t.a.actors.pool)
    .await
    .unwrap();
    t.commented(&[LINKED]);
    assert_eq!(t.check().await, 0);
    t.commented(&[LINKED, "Rename it."]);
    assert_eq!(t.check().await, 1, "the reader's");
}

/// The point of contact builds no goal, so it names the pull request whose comment it was told of.
#[tokio::test(flavor = "multi_thread")]
async fn the_contact_reads_a_pull_requests_comments_by_number() {
    let t = setup(false).await;
    t.contact_decides().await;
    let work = work_session(&t).await;
    // The goal is its work session's alone.
    sqlx::query("UPDATE goal_groups SET session_id = ? WHERE goal_id = ? AND n = 1")
        .bind(&work)
        .bind(GOAL)
        .execute(&t.a.actors.pool)
        .await
        .unwrap();
    let mut s = t.view().await;
    read_until(&mut s, "ready").await;
    t.commented(&["Rename it."]);
    assert_eq!(t.check().await, 1);
    told(&mut s, "#1 has a new comment (pr_comments 1)").await;

    let socket = t._dir.path().join("anvil.sock");
    anvil_server::local::mcp::serve(&socket, &t.a.actors).unwrap();
    let token = std::fs::read_to_string(t._dir.path().join("cli/mcp-key")).unwrap();
    let read =
        async |args| support::goals::mcp(&socket, &token, &t.session, "pr_comments", args).await;
    let got = read(json!({ "pr": 1 })).await;
    assert!(got.contains("Rename it."), "{got}");
    let got = read(json!({})).await;
    assert!(got.contains("works on no goal"), "{got}");
}

/// `T` with group 2 built by a work session, its next step 2.1 open, and Anvil's tools on their socket.
struct Building {
    t: T,
    work: String,
    socket: PathBuf,
}

async fn building() -> Building {
    let t = setup(false).await;
    let socket = t._dir.path().join("anvil.sock");
    anvil_server::local::mcp::serve(&socket, &t.a.actors).unwrap();
    let work = work_session(&t).await;
    let pool = &t.a.actors.pool;
    sqlx::query(
        "UPDATE goal_groups SET state = 'running', planned_ms = 1, session_id = ? WHERE goal_id = ? AND n = 2",
    )
    .bind(&work)
    .bind(GOAL)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO goal_steps (goal_id, group_n, id, text) VALUES (?, 2, '2.1', 'Wait')")
        .bind(GOAL)
        .execute(pool)
        .await
        .unwrap();
    t.main_at("red1", "failure");
    Building { t, work, socket }
}

impl T {
    /// main's head is `sha`, and its one check there has `status`.
    fn main_at(&self, sha: &str, status: &str) {
        let mut f = self.forge.lock().unwrap();
        f.branches.insert(
            "o/r:main".into(),
            json!({ "name": "main", "commit": { "id": sha } }),
        );
        self.check_at(&mut f, sha, status);
    }

    fn check_at(&self, f: &mut Forge, sha: &str, status: &str) {
        let run = 100 + sha.bytes().map(i64::from).sum::<i64>();
        f.runs.insert(
            sha.into(),
            vec![
                json!({"id": run, "index_in_repo": run, "workflow_id": "full.yml", "event": "push",
                        "title": "Main", "commit_sha": sha}),
            ],
        );
        f.jobs.insert(
            run,
            vec![json!({"id": run * 10, "run_id": run, "name": "<b>secret</b>", "status": status, "attempt": 1,
                        "steps": []})],
        );
    }

    fn pull(&self, state: &str, merged: bool) {
        let mut f = self.forge.lock().unwrap();
        f.prs[0]["state"] = json!(state);
        f.prs[0]["merged"] = json!(merged);
    }
}

impl Building {
    async fn tool(&self, name: &str, args: serde_json::Value) -> String {
        let token = std::fs::read_to_string(self.t._dir.path().join("cli/mcp-key")).unwrap();
        support::goals::mcp(&self.socket, &token, &self.work, name, args).await
    }

    async fn wait_for(&self, args: serde_json::Value) {
        let r = self.tool("wait_for", args).await;
        assert!(r.starts_with("waiting: step 2.1 waits for "), "{r}");
    }

    async fn stops(&self) -> serde_json::Value {
        let token = std::fs::read_to_string(self.t._dir.path().join("cli/mcp-key")).unwrap();
        support::stop_hook(&self.socket, Some(&token), &self.work, &json!({})).await
    }

    /// What step 2.1 waits for.
    async fn waits(&self) -> Option<String> {
        let got = self.tool("group_status", json!({})).await;
        let got: serde_json::Value = serde_json::from_str(&got).unwrap();
        got["waits_for"].as_str().map(str::to_owned)
    }

    /// The work session's screen, once its CLI is up.
    async fn view(&self) -> Socket {
        let mut s = self.t.view_of(&self.work).await;
        read_until(&mut s, "ready").await;
        s
    }
}

/// A look at a wait that goes on: nothing is typed, for longer than a wake takes.
async fn still_waits(b: &Building, s: &mut Socket) {
    b.t.check().await;
    let out = read_for(s, Duration::from_secs(5)).await;
    assert!(!out.contains("[Anvil]"), "{out:?}");
    assert!(b.waits().await.is_some());
}

/// ANVIL-296: a step's wait is kept on the step and the session may stop. It goes with the step: a failed verify keeps
/// it, a passed one, and a cancel of the group, end it.
#[tokio::test(flavor = "multi_thread")]
async fn wait_for_keeps_the_event_on_the_step() {
    use support::goals::mcp;
    let a = support::goals::setup().await;
    let (goal, _, _) = crate::goals::ready_groups_on_forgejo(&a).await;
    let session = crate::goals::start_group(&a, &goal, 1).await;
    let tool = |name: &'static str, args: serde_json::Value| {
        let (socket, token, session) = (a.socket(), a.token(), session.clone());
        async move { mcp(&socket, &token, &session, name, args).await }
    };
    let stop =
        async || support::stop_hook(&a.socket(), Some(&a.token()), &session, &json!({})).await;
    let pool = a.pool().await;
    let stored = async || {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM goal_steps WHERE waits_pr IS NOT NULL")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let r = tool("wait_for", json!({ "pr": 1 })).await;
    assert!(
        r.starts_with("waiting: step 1.1 waits for #1 to merge. End your turn"),
        "{r}"
    );
    for _ in 0..4 {
        assert_eq!(stop().await, json!({}), "it owes nothing while it waits");
    }
    let got = a.ok("GoalService/GetGoal", json!({ "id": goal })).await;
    assert!(
        got["history"]
            .to_string()
            .contains("step 1.1 waits for #1 to merge"),
        "{got}"
    );

    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("failed"), "{r}");
    assert_eq!(stored().await, 1, "a failed verify leaves the step open");
    let wt = crate::goals::worktree(&a, &goal, 1);
    std::fs::write(wt.join("a.txt"), "a\n").unwrap();
    let r = tool("complete_step", json!({ "id": "1.1" })).await;
    assert!(r.starts_with("passed"), "{r}");
    assert_eq!(stored().await, 0, "the wait ends with its step");
    assert_ne!(stop().await, json!({}), "the next step waits on nothing");

    tool("wait_for", json!({ "pr": 1 })).await;
    assert_eq!(stored().await, 1);
    a.ok("TerminalService/CancelSession", json!({ "id": session }))
        .await;
    for _ in 0..200 {
        if stored().await == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the cancelled group's step still waits");
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_for_answers_at_once_when_it_is_over() {
    let b = building().await;
    b.t.main_at("green1", "success");
    let r = b.tool("wait_for", json!({ "ref": "main" })).await;
    assert!(r.starts_with("over already: CI passed at main"), "{r}");
    b.t.pull("closed", true);
    let r = b.tool("wait_for", json!({ "pr": 1, "ref": "main" })).await;
    assert!(
        r.starts_with("over already: #1 merged and CI passed at main"),
        "{r}"
    );
    // A commit's failure is final.
    let sha = "a".repeat(40);
    b.t.main_at(&sha, "failure");
    let r = b.tool("wait_for", json!({ "ref": sha })).await;
    assert!(r.starts_with("over already: CI failed at"), "{r}");
    assert_eq!(b.waits().await, None);
    assert_ne!(b.stops().await, json!({}), "it owes the step");
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_for_refuses_what_never_comes() {
    let b = building().await;
    for (args, why) in [
        (json!({}), "Name what to wait for"),
        (json!({ "pr": 99 }), "Reading #99"),
        (json!({ "pr": "1" }), "whole number"),
        (json!({ "ref": "nowhere" }), "No branch nowhere here"),
    ] {
        let r = b.tool("wait_for", args.clone()).await;
        assert!(r.contains(why), "{args}: {r}");
    }
    assert_eq!(b.waits().await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_on_a_merge_wakes_the_session() {
    let b = building().await;
    let mut s = b.view().await;
    b.wait_for(json!({ "pr": 1 })).await;
    still_waits(&b, &mut s).await;
    b.t.pull("closed", true);
    b.t.check().await;
    told(
        &mut s,
        "[Anvil] What step 2.1 waited for is over: #1 merged. Go on with the step.",
    )
    .await;
    assert_eq!(b.waits().await, None);
    let history =
        b.t.a
            .call("GoalService/GetGoal", json!({ "id": GOAL }))
            .await["history"]
            .to_string();
    assert!(
        history.contains("step 2.1's wait is over: #1 merged"),
        "{history}"
    );
    assert_ne!(b.stops().await, json!({}), "it owes the step again");
}

/// The issue's own case: main is red, the pull request that fixes it merges, and main's new head passes.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_on_a_merge_and_mains_ci_wakes_once_both_hold() {
    let b = building().await;
    let mut s = b.view().await;
    b.wait_for(json!({ "pr": 1, "ref": "main" })).await;
    assert_eq!(
        b.waits().await.as_deref(),
        Some("#1 to merge and CI to pass at main")
    );
    b.t.pull("closed", true);
    still_waits(&b, &mut s).await;
    b.t.main_at("fixed", "running");
    still_waits(&b, &mut s).await;
    b.t.main_at("fixed", "success");
    b.t.check().await;
    let out = told(&mut s, "is over: #1 merged and CI passed at main.").await;
    assert!(!out.contains("secret"), "{out:?}");
    b.t.check().await;
    let again = read_for(&mut s, Duration::from_secs(5)).await;
    assert!(!again.contains("[Anvil]"), "said once: {again:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_ends_when_it_can_no_longer_hold() {
    let b = building().await;
    let mut s = b.view().await;
    // Red already: only a new head's failure is news.
    b.wait_for(json!({ "ref": "main" })).await;
    still_waits(&b, &mut s).await;
    b.t.main_at("red2", "failure");
    b.t.check().await;
    let out = told(&mut s, "is over: CI failed at main").await;
    assert!(!out.contains("secret"), "{out:?}");

    b.wait_for(json!({ "pr": 1 })).await;
    b.t.pull("closed", false);
    b.t.check().await;
    told(&mut s, "is over: #1 was closed without merging").await;

    b.wait_for(json!({ "ref": "main" })).await;
    b.t.forge.lock().unwrap().branches.clear();
    b.t.check().await;
    told(&mut s, "is over: the branch main is gone").await;
}

/// The pull request merges while Anvil is stopped: a new Anvil on the same database looks at its start.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_outlives_a_restart() {
    let b = building().await;
    let mut s = b.view().await;
    b.wait_for(json!({ "pr": 1 })).await;
    b.t.pull("closed", true);
    let (now, _) = clock(NOW);
    let again = anvil(&b.t._dir.path().join("a.db"), now).await;
    again
        .call("AuthService/SetToken", json!({ "token": TOKEN }))
        .await;
    again.actors.notify.check().await.unwrap();
    told(&mut s, "is over: #1 merged").await;
}

/// Condition 1.6: a push to main cancels the run of the commit before it. That ends no wait on main, which goes on at the
/// new head; a wait on that one commit ends, saying so.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_run_ends_no_wait_on_a_branch() {
    let b = building().await;
    let mut s = b.view().await;
    b.t.main_at("older", "running");
    b.wait_for(json!({ "ref": "main" })).await;
    b.t.main_at("older", "cancelled");
    still_waits(&b, &mut s).await;
    b.t.main_at("newer", "running");
    still_waits(&b, &mut s).await;
    b.t.main_at("newer", "success");
    b.t.check().await;
    told(&mut s, "is over: CI passed at main").await;
    b.t.check().await;
    let again = read_for(&mut s, Duration::from_secs(5)).await;
    assert!(!again.contains("[Anvil]"), "woken once: {again:?}");

    let sha = "b".repeat(40);
    b.t.main_at(&sha, "running");
    b.wait_for(json!({ "ref": sha })).await;
    b.t.main_at(&sha, "cancelled");
    b.t.check().await;
    told(&mut s, &format!("is over: CI was cancelled at {sha}")).await;
}

/// Condition 1.7: a step done or replaced while it waits wakes no one later.
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_or_replaced_steps_wait_wakes_no_one() {
    let b = building().await;
    let mut s = b.view().await;
    let pool = &b.t.a.actors.pool;
    let stored = async || {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM goal_steps WHERE waits_pr IS NOT NULL")
            .fetch_one(pool)
            .await
            .unwrap()
    };
    b.wait_for(json!({ "pr": 1 })).await;
    let r = b
        .tool(
            "complete_step",
            json!({ "id": "2.1", "evidence": "Done without it." }),
        )
        .await;
    assert!(r.starts_with("passed"), "{r}");
    assert_eq!(stored().await, 0);
    sqlx::query("UPDATE goal_steps SET done_ms = NULL WHERE goal_id = ?")
        .bind(GOAL)
        .execute(pool)
        .await
        .unwrap();
    b.wait_for(json!({ "pr": 1 })).await;
    // As an approved plan replaces a group's steps.
    sqlx::query("UPDATE goal_steps SET replaced_ms = 1 WHERE goal_id = ?")
        .bind(GOAL)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(stored().await, 0);
    b.t.pull("closed", true);
    b.t.check().await;
    let out = read_for(&mut s, Duration::from_secs(5)).await;
    assert!(!out.contains("[Anvil]"), "{out:?}");
}

/// A new call replaces the wait also when what it names is over already; a refused one replaces nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_call_replaces_the_wait_even_when_it_is_over_already() {
    let b = building().await;
    let mut s = b.view().await;
    b.wait_for(json!({ "pr": 1 })).await;
    let r = b.tool("wait_for", json!({ "pr": 99 })).await;
    assert!(r.contains("Reading #99"), "{r}");
    assert_eq!(b.waits().await.as_deref(), Some("#1 to merge"));
    b.t.main_at("green1", "success");
    let r = b.tool("wait_for", json!({ "ref": "main" })).await;
    assert!(r.starts_with("over already"), "{r}");
    assert_eq!(b.waits().await, None);
    assert_ne!(b.stops().await, json!({}), "it owes the step");
    b.t.pull("closed", true);
    b.t.check().await;
    let out = read_for(&mut s, Duration::from_secs(5)).await;
    assert!(!out.contains("[Anvil]"), "{out:?}");
}

/// A session whose folder is gone can't be woken: its wait ends rather than being tried at every look.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_folder_is_gone_ends_its_wait() {
    let b = building().await;
    b.wait_for(json!({ "pr": 1 })).await;
    let pool = &b.t.a.actors.pool;
    sqlx::query("UPDATE terminals SET cwd = '/nowhere/gone' WHERE id = ?")
        .bind(&b.work)
        .execute(pool)
        .await
        .unwrap();
    b.t.pull("closed", true);
    b.t.check().await;
    let waits: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM goal_steps WHERE waits_pr IS NOT NULL")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(waits, 0);
}
