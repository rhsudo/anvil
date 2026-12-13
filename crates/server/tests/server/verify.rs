//! A goal's verifier (goals/a-verifier-agent-per-goal-it-proves-each, new: no donor test): the last group's close
//! starts a fresh, fenced `verify` session in the goal's worktree with the goal's CLI, and the PR stays `WIP:` until it
//! approves.

use crate::goals::*;
use crate::support;

use serde_json::json;
use support::goals::*;

/// The goal's verifier rounds: number and session.
async fn rounds(a: &Anvil, goal: &str) -> Vec<(i64, String)> {
    sqlx::query_as("SELECT n, session_id FROM verify_rounds WHERE goal_id = ? ORDER BY n")
        .bind(goal)
        .fetch_all(&a.pool().await)
        .await
        .unwrap()
}

/// Both groups of a two-group goal on the fake forge, closed by their finish_group: the last answer, the session and
/// the shared worktree.
pub(crate) async fn last_close(
    a: &Anvil,
) -> (String, String, String, std::path::PathBuf, support::Shared) {
    let (goal, _, shared) = ready_groups_on_forgejo(a).await;
    let session = start_group(a, &goal, 1).await;
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "record_deviation",
        json!({ "text": "BUILDER-DEVIATION" }),
    )
    .await;
    assert!(r.starts_with("recorded"), "{r}");
    group_one_done(a, &goal, &session, "a\n").await;
    finished(a, &session).await;
    let wt = worktree(a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    let r = finish(a, &session, "Adds b.txt (BUILDER-NOTES).").await;
    (goal, session, r, wt, shared)
}

#[tokio::test]
async fn the_last_close_ends_the_group_session_and_starts_the_verifier_in_the_goals_worktree() {
    let a = setup().await;
    let (goal, session, r, wt, shared) = last_close(&a).await;
    assert!(
        r.contains("group 2 is closed") && r.contains("A verifier session now proves"),
        "{r}"
    );
    session_until(&a.base, &session, |s| s["state"] == "closed").await;
    let rounds = rounds(&a, &goal).await;
    assert_eq!(rounds.len(), 1, "{rounds:?}");
    let (n, verifier) = &rounds[0];
    assert_eq!(*n, 1);
    let s = session_until(&a.base, verifier, |s| s["state"] == "running").await;
    assert_eq!(
        (s["kind"].as_str(), s["purpose"].as_str(), s["cwd"].as_str()),
        (Some("claude"), Some("verify"), wt.to_str()),
        "{s}"
    );
    assert_eq!(s["title"], "Verify: Speed up reviews", "{s}");
    // The goal's terminal: filed under the goal's repository, as its group session was.
    assert_eq!(s["repo"].as_str(), a.work.path().to_str(), "{s}");
    // Not approved yet: the PR stays WIP.
    assert_eq!(pr_written(&shared)["title"], "WIP: Speed up reviews");
}

#[tokio::test]
async fn a_pi_goal_is_verified_by_pi() {
    let a = setup().await;
    let (goal, _, _shared) = ready_groups_on_forgejo(&a).await;
    let r = a
        .ok(
            "GoalService/StartGroup",
            json!({ "goalId": goal, "n": 1, "kind": "pi" }),
        )
        .await;
    let session = r["sessionId"].as_str().unwrap().to_owned();
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    let r = finish(&a, &session, "Adds b.txt.").await;
    assert!(r.contains("A verifier session now proves"), "{r}");
    let (_, verifier) = rounds(&a, &goal).await.remove(0);
    let s = session_until(&a.base, &verifier, |s| s["purpose"] == "verify").await;
    assert_eq!(s["kind"], "pi", "{s}");
}

/// The reader's Close of the last group (not finish_group's own close) starts the verifier too: every close path goes
/// through `close_group`.
#[tokio::test]
async fn the_readers_close_of_the_last_group_starts_the_verifier() {
    let a = setup().await;
    let (goal, _, _shared) = ready_groups_on_forgejo(&a).await;
    let session = start_group(&a, &goal, 1).await;
    group_one_done(&a, &goal, &session, "a\n").await;
    finished(&a, &session).await;
    let wt = worktree(&a, &goal, 1);
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-q", "-m", "Add b"]);
    let r = mcp(
        &a.socket(),
        &a.token(),
        &session,
        "complete_step",
        json!({ "id": "2.1" }),
    )
    .await;
    assert!(r.starts_with("passed"), "{r}");
    // finish_group passed at this head, as when its own close was refused and the reader closes instead.
    sqlx::query("UPDATE goal_groups SET finished_head = ? WHERE goal_id = ? AND n = 2")
        .bind(git(&wt, &["rev-parse", "HEAD"]))
        .bind(&goal)
        .execute(&a.pool().await)
        .await
        .unwrap();
    assert!(rounds(&a, &goal).await.is_empty());
    a.ok("TerminalService/CloseSession", json!({ "id": session }))
        .await;
    assert_eq!(group(&get_goal(&a, &goal).await, 2)["state"], "closed");
    let rounds = rounds(&a, &goal).await;
    assert_eq!(rounds.len(), 1, "{rounds:?}");
    let s = session_until(&a.base, &rounds[0].1, |s| s["state"] == "running").await;
    assert_eq!(
        (s["purpose"].as_str(), s["kind"].as_str()),
        (Some("verify"), Some("claude")),
        "{s}"
    );
}

/// The reader's Close or Cancel of a verifier session ends its round with it (`stopped`): a round never outlives its
/// session, where it would refuse the goal's next round.
#[tokio::test]
async fn closing_or_cancelling_the_verifier_session_stops_its_round() {
    for (rpc, why) in [
        (
            "TerminalService/CancelSession",
            "the reader cancelled its session",
        ),
        (
            "TerminalService/CloseSession",
            "the reader closed its session",
        ),
    ] {
        let a = setup().await;
        let (goal, ..) = last_close(&a).await;
        let (_, verifier) = rounds(&a, &goal).await.remove(0);
        session_until(&a.base, &verifier, |s| s["state"] == "running").await;
        a.ok(rpc, json!({ "id": verifier })).await;
        let got = get_goal(&a, &goal).await;
        let r = &got["verifyRounds"][0];
        assert_eq!(r["conclusion"], "stopped", "{rpc}: {got}");
        assert!(
            r["endedMs"].as_str().is_some_and(|ms| ms != "0"),
            "{rpc}: {r}"
        );
        let said: String = sqlx::query_scalar(
            "SELECT json_extract(to_json, '$.why') FROM events WHERE subject_id = ? AND action = 'verify_end'",
        )
        .bind(&goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
        assert_eq!(said, why);
    }
}

mod brief {
    use super::*;

    /// The verifier is briefed by Anvil from the goal's facts and plan steps only: never a builder's notes,
    /// deviations, brief.md or transcript.
    #[tokio::test]
    async fn has_the_facts_and_steps_and_no_builder_notes() {
        let a = setup().await;
        let (goal, _, _, wt, _) = last_close(&a).await;
        let (_, verifier) = rounds(&a, &goal).await.remove(0);
        let prompt: String = sqlx::query_scalar("SELECT prompt FROM terminals WHERE id = ?")
            .bind(&verifier)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
        for wanted in [
            "Use the verifier skill",
            wt.to_str().unwrap(),
            "- 1: The Changes tab scrolls smoothly.",
            "- 2: The reader sees a progress bar.",
            "1.1 Write a.txt — verify: `test -f a.txt`",
            "2.1",
        ] {
            assert!(prompt.contains(wanted), "{wanted:?} missing:\n{prompt}");
        }
        // What the builders wrote: their deviation, their PR notes, the group brief and its instructions.
        for builder in [
            "BUILDER-DEVIATION",
            "BUILDER-NOTES",
            "brief.md",
            "finish_group",
            "complete_step",
        ] {
            assert!(!prompt.contains(builder), "{builder:?} in:\n{prompt}");
        }
    }
}

mod round {
    use super::*;

    /// The round's ledger events of `action`, oldest first.
    async fn events(a: &Anvil, goal: &str, action: &str) -> Vec<serde_json::Value> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT to_json FROM events WHERE subject_id = ? AND action = ? ORDER BY id",
        )
        .bind(goal)
        .bind(action)
        .fetch_all(&a.pool().await)
        .await
        .unwrap();
        rows.iter()
            .map(|r| serde_json::from_str(r).unwrap())
            .collect()
    }

    /// The first verify_status runs the PR-wide review and waits for CI at the head; the verifier then records a
    /// verdict per fact and per finding, each kept with the round and in the ledger.
    #[tokio::test]
    async fn runs_the_review_and_ci_then_records_fact_and_finding_verdicts() {
        let a = setup().await;
        let (goal, _, _, wt, _) = last_close(&a).await;
        let (_, verifier) = rounds(&a, &goal).await.remove(0);
        a.review_reply(FINDING);
        let call = |name: &'static str, args: serde_json::Value| {
            let (a, v) = (&a, verifier.clone());
            async move { mcp(&a.socket(), &a.token(), &v, name, args).await }
        };
        let head = git(&wt, &["rev-parse", "HEAD"]);
        let s = call("verify_status", json!({})).await;
        assert!(s.starts_with(&format!("Round 1 at {head}.")), "{s}");
        assert!(s.contains("CI: green"), "{s}");
        assert!(s.contains("a.txt loses its first value."), "{s}");
        assert!(
            s.contains("- 1: no verdict yet") && s.contains("- 2: no verdict yet"),
            "{s}"
        );
        assert!(
            s.contains("Still to record: fact 1, fact 2, finding 1."),
            "{s}"
        );
        // A fresh review of the whole PR: the diff from the default branch, not from the last group's base.
        let main = git(&wt, &["rev-parse", "--short", "origin/main"]);
        let prompts = a.pi_prompts();
        assert_eq!(
            prompts.lines().count(),
            3,
            "one review per group, then the round's"
        );
        let last = prompts.lines().last().unwrap();
        assert!(last.contains(&format!("against base '{main}'")), "{last}");
        let review = events(&a, &goal, "verify_review").await;
        let ci = events(&a, &goal, "verify_ci").await;
        assert_eq!((review.len(), ci.len()), (1, 1), "{review:?} {ci:?}");
        assert_eq!(review[0]["head"], head.as_str());
        assert_eq!(
            (ci[0]["head"].as_str(), ci[0]["ci"]["state"].as_str()),
            (Some(head.as_str()), Some("green"))
        );
        // Recorded once: a second call reads it.
        assert!(
            call("verify_status", json!({}))
                .await
                .starts_with("Round 1")
        );
        assert_eq!(events(&a, &goal, "verify_review").await.len(), 1);
        assert_eq!(events(&a, &goal, "verify_ci").await.len(), 1);

        for (args, why) in [
            (
                json!({ "id": "9", "verdict": "APPROVE", "evidence": "x" }),
                "No fact \"9\"",
            ),
            (
                json!({ "id": "1", "verdict": "PASS", "evidence": "x" }),
                "APPROVE, REJECT or INCOMPLETE",
            ),
            (
                json!({ "id": "1", "verdict": "APPROVE", "evidence": " " }),
                "needs its evidence",
            ),
            (
                json!({ "id": "2", "verdict": "REJECT", "evidence": "x" }),
                "expected and what you got",
            ),
        ] {
            let r = call("record_fact", args).await;
            assert!(r.contains(why), "{why}: {r}");
        }
        let r = call(
            "record_fact",
            json!({ "id": "1", "verdict": "APPROVE", "evidence": "a.txt, CI green" }),
        )
        .await;
        assert_eq!(r, "recorded.");
        let r = call(
            "record_fact",
            json!({ "id": "2", "verdict": "REJECT", "evidence": "b.txt", "expected": "a bar", "got": "no bar" }),
        )
        .await;
        assert_eq!(r, "recorded.");
        let r = call(
            "record_finding_verdicts",
            json!({ "verdicts": [{ "finding": 1, "verdict": "Not a bug", "evidence": "a.txt has one value." }] }),
        )
        .await;
        assert_eq!(r, "recorded.");
        let s = call("verify_status", json!({})).await;
        assert!(
            s.contains("- 1: APPROVE — a.txt, CI green")
                && s.contains("- 2: REJECT — b.txt")
                && s.contains("1. Not a bug — a.txt has one value.")
                && s.ends_with("Every fact and finding has a verdict: call verify_conclude."),
            "{s}"
        );
        let facts = events(&a, &goal, "verify_fact").await;
        assert_eq!(facts.len(), 2);
        assert_eq!(
            (facts[1]["fact"].as_str(), facts[1]["expected"].as_str()),
            (Some("2"), Some("a bar"))
        );
        assert_eq!(events(&a, &goal, "verify_findings").await.len(), 1);
        // The goal page has the round.
        let got = get_goal(&a, &goal).await;
        let r = &got["verifyRounds"][0];
        assert_eq!(
            (r["n"].as_i64(), r["head"].as_str(), r["ci"].as_str()),
            (Some(1), Some(head.as_str()), Some("green")),
            "{got}"
        );
        assert!(
            r["review"]
                .as_str()
                .unwrap()
                .contains("a.txt loses its first value."),
            "{r}"
        );
        assert_eq!(r["facts"][1]["factId"], "2", "{r}");
        assert_eq!(
            (
                r["facts"][1]["verdict"].as_str(),
                r["facts"][1]["got"].as_str()
            ),
            (Some("REJECT"), Some("no bar"))
        );
        assert_eq!(r["findingsTotal"], 1, "{r}");
        assert_eq!(
            (
                r["findingVerdicts"][0]["finding"].as_i64(),
                r["findingVerdicts"][0]["verdict"].as_str()
            ),
            (Some(1), Some("Not a bug")),
            "{r}"
        );
    }

    /// A verify_status that ends while CI still runs (its call dropped) keeps the round's review: the next call waits
    /// for CI only, and the model is not asked again.
    #[tokio::test]
    async fn a_retry_while_ci_runs_keeps_the_review() {
        let a = setup().await;
        let (goal, _, _, wt, shared) = last_close(&a).await;
        let (_, verifier) = rounds(&a, &goal).await.remove(0);
        a.review_reply(FINDING);
        let head = git(&wt, &["rev-parse", "HEAD"]);
        shared
            .lock()
            .unwrap()
            .statuses
            .insert(head.clone(), vec![support::status(&head, "ci", "pending")]);
        let (socket, token, v) = (a.socket(), a.token(), verifier.clone());
        let first =
            tokio::spawn(async move { mcp(&socket, &token, &v, "verify_status", json!({})).await });
        let pool = a.pool().await;
        let mut waited = 0;
        loop {
            let review: String =
                sqlx::query_scalar("SELECT review FROM verify_rounds WHERE goal_id = ?")
                    .bind(&goal)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            if !review.is_empty() {
                break;
            }
            waited += 1;
            assert!(waited < 300, "the round's review was never recorded");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        first.abort();
        let asked = a.pi_prompts().lines().count();
        shared
            .lock()
            .unwrap()
            .statuses
            .insert(head.clone(), vec![support::status(&head, "ci", "success")]);
        let s = mcp(
            &a.socket(),
            &a.token(),
            &verifier,
            "verify_status",
            json!({}),
        )
        .await;
        assert!(
            s.contains("CI: green") && s.contains("a.txt loses its first value."),
            "{s}"
        );
        assert_eq!(a.pi_prompts().lines().count(), asked, "no second review");
        let reviews: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE subject_id = ? AND action = 'verify_review'",
        )
        .bind(&goal)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(reviews, 1);
    }

    /// The verifier's tools are a verify session's only, and it gets no builder's or setup's tools.
    #[tokio::test]
    async fn the_tools_are_the_verifiers_only() {
        let a = setup().await;
        let (goal, session, ..) = last_close(&a).await;
        let (_, verifier) = rounds(&a, &goal).await.remove(0);
        session_until(&a.base, &verifier, |s| s["state"] == "running").await;
        let names = tool_names(&a, &verifier).await;
        for t in [
            "verify_status",
            "record_fact",
            "record_finding_verdicts",
            "verify_conclude",
            "ci_status",
            "job_log",
        ] {
            assert!(names.contains(&t.to_owned()), "{t}: {names:?}");
        }
        for t in [
            "complete_step",
            "finish_group",
            "propose_plan",
            "propose_issue",
            "group_close",
        ] {
            assert!(!names.contains(&t.to_owned()), "{t}: {names:?}");
        }
        // A group (or ended) session is refused.
        let r = mcp(
            &a.socket(),
            &a.token(),
            &session,
            "verify_status",
            json!({}),
        )
        .await;
        assert!(r.contains("only in a verifier session"), "{r}");
    }
}

mod conclude {
    use super::*;

    /// The verifier's tool call, as its session makes it.
    async fn call(a: &Anvil, verifier: &str, name: &str, args: serde_json::Value) -> String {
        mcp(&a.socket(), &a.token(), verifier, name, args).await
    }

    /// The goal's last round, as the goal page shows it.
    async fn round(a: &Anvil, goal: &str) -> serde_json::Value {
        let got = get_goal(a, goal).await;
        got["verifyRounds"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone()
    }

    /// verify_conclude is refused, naming what is missing, until every fact and finding has a verdict and CI is known;
    /// a verdict on a finding the review doesn't have is refused. With all APPROVE, green CI and no open finding, the
    /// round is approved.
    #[tokio::test]
    async fn the_guard_lists_what_is_missing_and_approves_only_a_clean_round() {
        let a = setup().await;
        let (goal, ..) = last_close(&a).await;
        let (_, v) = rounds(&a, &goal).await.remove(0);
        a.review_reply(FINDING);
        let r = call(&a, &v, "verify_conclude", json!({})).await;
        assert!(
            r.contains("refused") && r.contains("fact 1, fact 2, CI at the round's head"),
            "{r}"
        );
        call(&a, &v, "verify_status", json!({})).await;
        let r = call(
            &a,
            &v,
            "record_fact",
            json!({ "id": "1", "verdict": "APPROVE", "evidence": "a.txt" }),
        )
        .await;
        assert_eq!(r, "recorded.");
        let r = call(&a, &v, "verify_conclude", json!({})).await;
        assert!(r.contains("still to record: fact 2, finding 1"), "{r}");
        let r = call(
            &a,
            &v,
            "record_finding_verdicts",
            json!({ "verdicts": [{ "finding": 2, "verdict": "Not a bug", "evidence": "x" }] }),
        )
        .await;
        assert!(r.contains("No finding 2") && r.contains("1 to 1"), "{r}");
        let r = call(
            &a,
            &v,
            "record_finding_verdicts",
            json!({ "verdicts": [{ "finding": 1, "verdict": "Fine", "evidence": "x" }] }),
        )
        .await;
        assert!(
            r.contains("Confirmed, Partly, Not a bug or Intended"),
            "{r}"
        );
        call(
            &a,
            &v,
            "record_fact",
            json!({ "id": "2", "verdict": "APPROVE", "evidence": "the bar" }),
        )
        .await;
        call(
            &a,
            &v,
            "record_finding_verdicts",
            json!({ "verdicts": [{ "finding": 1, "verdict": "Intended", "evidence": "one value by design" }] }),
        )
        .await;
        assert_eq!(
            round(&a, &goal).await["conclusion"],
            serde_json::Value::Null,
            "still running"
        );
        let r = call(&a, &v, "verify_conclude", json!({})).await;
        assert!(r.starts_with("approved"), "{r}");
        assert_eq!(round(&a, &goal).await["conclusion"], "approved");
        // A concluded round takes no more verdicts.
        let r = call(
            &a,
            &v,
            "record_fact",
            json!({ "id": "1", "verdict": "REJECT", "evidence": "x" }),
        )
        .await;
        assert!(r.contains("verifies no running round"), "{r}");
    }

    /// Anything short of every fact APPROVE, CI green or none, and no Confirmed or Partly finding rejects the round,
    /// with what failed.
    #[tokio::test]
    async fn a_rejected_fact_red_ci_or_an_open_finding_rejects_the_round() {
        for case in ["fact", "ci", "finding"] {
            let a = setup().await;
            let (goal, _, _, wt, shared) = last_close(&a).await;
            let (_, v) = rounds(&a, &goal).await.remove(0);
            a.review_reply(FINDING);
            if case == "ci" {
                let head = git(&wt, &["rev-parse", "HEAD"]);
                shared
                    .lock()
                    .unwrap()
                    .statuses
                    .insert(head.clone(), vec![support::status(&head, "ci", "failure")]);
            }
            call(&a, &v, "verify_status", json!({})).await;
            let fact2 = match case {
                "fact" => {
                    json!({ "id": "2", "verdict": "REJECT", "evidence": "b.txt", "expected": "a bar", "got": "no bar" })
                }
                _ => json!({ "id": "2", "verdict": "APPROVE", "evidence": "b.txt" }),
            };
            call(
                &a,
                &v,
                "record_fact",
                json!({ "id": "1", "verdict": "APPROVE", "evidence": "a.txt" }),
            )
            .await;
            call(&a, &v, "record_fact", fact2).await;
            let finding = if case == "finding" {
                "Partly"
            } else {
                "Not a bug"
            };
            call(
                &a,
                &v,
                "record_finding_verdicts",
                json!({ "verdicts": [{ "finding": 1, "verdict": finding, "evidence": "traced it" }] }),
            )
            .await;
            let r = call(&a, &v, "verify_conclude", json!({})).await;
            let said = match case {
                "fact" => "Fact 2 is rejected: expected a bar; got no bar.",
                "ci" => "CI is red at",
                _ => "Finding 1 of the review is Partly: traced it",
            };
            assert!(r.starts_with("rejected") && r.contains(said), "{case}: {r}");
            assert_eq!(round(&a, &goal).await["conclusion"], "rejected", "{case}");
        }
    }
}

mod forward {
    use super::*;

    /// A round with every fact APPROVE, green CI and no open finding goes forward: the PR loses `WIP:`, the reader
    /// gets an inbox item that it is ready to merge, and the verifier session closes.
    #[tokio::test]
    async fn an_approved_round_makes_the_pr_ready_tells_the_reader_and_ends_the_verifier() {
        let a = setup().await;
        let (goal, _, _, _, shared) = last_close(&a).await;
        let (_, v) = rounds(&a, &goal).await.remove(0);
        let call = |name: &'static str, args: serde_json::Value| {
            let (a, v) = (&a, v.clone());
            async move { mcp(&a.socket(), &a.token(), &v, name, args).await }
        };
        let s = call("verify_status", json!({})).await;
        assert!(s.contains("It found nothing."), "{s}");
        for id in ["1", "2"] {
            call(
                "record_fact",
                json!({ "id": id, "verdict": "APPROVE", "evidence": "tested" }),
            )
            .await;
        }
        assert_eq!(pr_written(&shared)["title"], "WIP: Speed up reviews");
        let r = call("verify_conclude", json!({})).await;
        assert!(
            r.starts_with("approved")
                && r.contains("took WIP: off")
                && r.contains("this session ends"),
            "{r}"
        );
        assert_eq!(pr_written(&shared)["title"], "Speed up reviews");
        let (subject, body, author): (String, String, String) = sqlx::query_as(
            "SELECT t.subject, m.body, m.author_session FROM inbox_threads t \
             JOIN inbox_messages m ON m.thread_id = t.id ORDER BY m.at_ms DESC LIMIT 1",
        )
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
        assert_eq!(subject, "Ready to merge: Speed up reviews");
        assert!(
            body.contains("http://forge.test/rh/anvil/pulls/1 is ready to merge"),
            "{body}"
        );
        assert_eq!(author, v, "the verifier writes it");
        session_until(&a.base, &v, |s| s["state"] == "closed").await;
        let ready: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE subject_id = ? AND action = 'verify_ready'",
        )
        .bind(&goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
        assert_eq!(ready, 1);
    }

    /// Nothing but an approved round takes `WIP:` off: a rejected one leaves the PR as it was.
    #[tokio::test]
    async fn a_rejected_round_leaves_the_pr_wip() {
        let a = setup().await;
        let (goal, _, _, _, shared) = last_close(&a).await;
        let (_, v) = rounds(&a, &goal).await.remove(0);
        let writes = shared.lock().unwrap().writes.len();
        mcp(&a.socket(), &a.token(), &v, "verify_status", json!({})).await;
        mcp(
            &a.socket(),
            &a.token(),
            &v,
            "record_fact",
            json!({ "id": "1", "verdict": "APPROVE", "evidence": "x" }),
        )
        .await;
        mcp(
            &a.socket(),
            &a.token(),
            &v,
            "record_fact",
            json!({ "id": "2", "verdict": "INCOMPLETE", "evidence": "no spec" }),
        )
        .await;
        let r = mcp(&a.socket(), &a.token(), &v, "verify_conclude", json!({})).await;
        assert!(r.starts_with("rejected"), "{r}");
        assert_eq!(shared.lock().unwrap().writes.len(), writes, "no PR write");
        assert_eq!(pr_written(&shared)["title"], "WIP: Speed up reviews");
    }
}

mod backward {
    use super::*;

    /// A round to its conclusion: fact 1 holds, fact 2 is rejected. The verifier's answer.
    async fn reject(a: &Anvil, v: &str) -> String {
        mcp(&a.socket(), &a.token(), v, "verify_status", json!({})).await;
        mcp(
            &a.socket(),
            &a.token(),
            v,
            "record_fact",
            json!({ "id": "1", "verdict": "APPROVE", "evidence": "x" }),
        )
        .await;
        let fact = json!({ "id": "2", "verdict": "REJECT", "evidence": "b.txt read", "expected": "b.txt holds c",
                           "got": "b.txt holds b" });
        let r = mcp(&a.socket(), &a.token(), v, "record_fact", fact).await;
        assert!(r.starts_with("recorded"), "{r}");
        mcp(&a.socket(), &a.token(), v, "verify_conclude", json!({})).await
    }

    /// The newest inbox thread: subject, body and the sessions its message tags.
    async fn last_thread(a: &Anvil) -> (String, String, Vec<String>) {
        let pool = a.pool().await;
        let (id, subject, body): (String, String, String) = sqlx::query_as(
            "SELECT m.id, t.subject, m.body FROM inbox_threads t JOIN inbox_messages m ON m.thread_id = t.id \
             ORDER BY m.at_ms DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let tags = sqlx::query_scalar("SELECT session_id FROM inbox_tags WHERE message_id = ?")
            .bind(&id)
            .fetch_all(&pool)
            .await
            .unwrap();
        (subject, body, tags)
    }

    async fn group_state(a: &Anvil, goal: &str) -> (String, String) {
        sqlx::query_as("SELECT state, finished_head FROM goal_groups WHERE goal_id = ? AND n = 2")
            .bind(goal)
            .fetch_one(&a.pool().await)
            .await
            .unwrap()
    }

    /// Backward: the last group runs again, its ended session resumed in the same conversation and handed the round's
    /// failures through the inbox; its finish_group is a retest (CI only) and its close starts the next round.
    #[tokio::test]
    async fn a_rejected_round_resumes_the_last_groups_session_with_the_failures() {
        let a = setup().await;
        let (goal, session, _, wt, _shared) = last_close(&a).await;
        session_until(&a.base, &session, |s| {
            s["state"] == "closed" && s["running"] != true
        })
        .await;
        let (_, v) = rounds(&a, &goal).await.remove(0);
        let r = reject(&a, &v).await;
        assert!(
            r.starts_with("rejected") && r.contains("reopened group 2"),
            "{r}"
        );
        assert!(
            r.contains("expected b.txt holds c; got b.txt holds b"),
            "{r}"
        );
        assert_eq!(
            group_state(&a, &goal).await,
            ("running".into(), String::new())
        );
        session_until(&a.base, &session, |s| {
            s["state"] == "running" && s["running"] == true
        })
        .await;
        let argv: String = sqlx::query_scalar("SELECT argv FROM terminals WHERE id = ?")
            .bind(&session)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
        assert!(argv.contains("--resume"), "the same conversation: {argv}");
        let (subject, body, tags) = last_thread(&a).await;
        assert_eq!(subject, "Verifier round 1 rejected: Speed up reviews");
        assert!(
            body.contains("Fact 2 is rejected: expected b.txt holds c; got b.txt holds b")
                && body.contains("finish_group"),
            "{body}"
        );
        assert_eq!(tags, vec![session.clone()], "handed to the group's session");
        session_until(&a.base, &v, |s| s["state"] == "closed").await;

        // The fix, then finish_group: CI only, and the close starts round 2.
        std::fs::write(wt.join("b.txt"), "c\n").unwrap();
        git(&wt, &["commit", "-qam", "b holds c"]);
        let r = finish(&a, &session, "").await;
        assert!(
            r.starts_with("finished") && r.contains("A verifier session now proves"),
            "{r}"
        );
        let retest: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE subject_id = ? AND action = 'finishing' \
             AND json_extract(to_json, '$.round') = 'retest' AND json_extract(to_json, '$.group') = 2",
        )
        .bind(&goal)
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
        assert_eq!(retest, 1, "the rerun is a retest");
        let rounds = rounds(&a, &goal).await;
        assert_eq!(rounds.len(), 2, "{rounds:?}");
        assert_eq!(group_state(&a, &goal).await.0, "closed");
    }

    /// A PR merged or closed meanwhile has nothing to go back to: no group reopens, no session resumes, and the reader
    /// is told the failures.
    #[tokio::test]
    async fn a_merged_or_closed_pr_is_not_reopened() {
        for merged in [true, false] {
            let a = setup().await;
            let (goal, session, _, _, shared) = last_close(&a).await;
            session_until(&a.base, &session, |s| {
                s["state"] == "closed" && s["running"] != true
            })
            .await;
            for p in shared.lock().unwrap().prs.iter_mut() {
                p["merged"] = json!(merged);
                p["state"] = json!("closed");
            }
            let (_, v) = rounds(&a, &goal).await.remove(0);
            let r = reject(&a, &v).await;
            let why = if merged {
                "has merged"
            } else {
                "was closed without a merge"
            };
            assert!(
                r.starts_with("rejected") && r.contains("No group was reopened") && r.contains(why),
                "{r}"
            );
            let (subject, body, tags) = last_thread(&a).await;
            assert_eq!(subject, "Verifier round 1 rejected: Speed up reviews");
            assert!(
                body.contains(why) && body.contains("Fact 2 is rejected"),
                "{body}"
            );
            assert!(tags.is_empty(), "{tags:?}");
            assert_ne!(group_state(&a, &goal).await.0, "running");
            let state: String = sqlx::query_scalar("SELECT state FROM terminals WHERE id = ?")
                .bind(&session)
                .fetch_one(&a.pool().await)
                .await
                .unwrap();
            assert_eq!(state, "closed", "the group's session stays ended");
        }
    }
}

mod new_head {
    use super::*;

    /// Round 1 at the PR's head, approved.
    async fn approved(a: &Anvil, goal: &str) {
        let (_, v) = rounds(a, goal).await.remove(0);
        mcp(&a.socket(), &a.token(), &v, "verify_status", json!({})).await;
        for id in ["1", "2"] {
            let fact = json!({ "id": id, "verdict": "APPROVE", "evidence": "tested" });
            mcp(&a.socket(), &a.token(), &v, "record_fact", fact).await;
        }
        let r = mcp(&a.socket(), &a.token(), &v, "verify_conclude", json!({})).await;
        assert!(r.starts_with("approved"), "{r}");
    }

    /// The fake forge's PR follows the branch, as Forgejo's does after a push.
    fn pr_at(shared: &support::Shared, sha: &str) {
        for p in shared.lock().unwrap().prs.iter_mut() {
            p["head"]["sha"] = json!(sha);
        }
    }

    async fn check(a: &Anvil) {
        a.notify.check().await.unwrap();
    }

    /// The PR watcher seeing CI at the head round 1 verified starts nothing, nor does it while a round runs; a new
    /// head on the PR starts round 2, in the goal's CLI.
    #[tokio::test]
    async fn a_new_head_on_the_goals_pr_starts_a_fresh_round() {
        let a = setup().await;
        let (goal, _, _, wt, shared) = last_close(&a).await;
        pr_at(&shared, &git(&wt, &["rev-parse", "HEAD"]));
        check(&a).await;
        assert_eq!(rounds(&a, &goal).await.len(), 1, "round 1 still runs");
        approved(&a, &goal).await;
        check(&a).await;
        assert_eq!(
            rounds(&a, &goal).await.len(),
            1,
            "the head round 1 verified"
        );
        pr_at(&shared, "0123456789abcdef0123456789abcdef01234567");
        check(&a).await;
        let rounds = rounds(&a, &goal).await;
        assert_eq!(rounds.len(), 2, "{rounds:?}");
        let s = session_until(&a.base, &rounds[1].1, |s| s["state"] == "running").await;
        assert_eq!(
            (s["kind"].as_str(), s["purpose"].as_str()),
            (Some("claude"), Some("verify")),
            "{s}"
        );
    }

    /// A PR the watcher sees merged or closed in the same look as CI at a new head starts no round: there is nothing
    /// left to verify.
    #[tokio::test]
    async fn ci_seen_with_the_prs_merge_or_close_starts_no_round() {
        for merged in [true, false] {
            let a = setup().await;
            let (goal, _, _, wt, shared) = last_close(&a).await;
            pr_at(&shared, &git(&wt, &["rev-parse", "HEAD"]));
            approved(&a, &goal).await;
            pr_at(&shared, "0123456789abcdef0123456789abcdef01234567");
            for p in shared.lock().unwrap().prs.iter_mut() {
                p["merged"] = json!(merged);
                p["state"] = json!("closed");
            }
            check(&a).await;
            assert_eq!(rounds(&a, &goal).await.len(), 1, "merged: {merged}");
        }
    }

    /// Red CI on the ready PR, at the head round 1 approved, starts round 2.
    #[tokio::test]
    async fn red_ci_on_the_ready_pr_starts_a_fresh_round() {
        let a = setup().await;
        let (goal, _, _, wt, shared) = last_close(&a).await;
        pr_at(&shared, &git(&wt, &["rev-parse", "HEAD"]));
        approved(&a, &goal).await;
        check(&a).await;
        assert_eq!(rounds(&a, &goal).await.len(), 1);
        let head = git(&wt, &["rev-parse", "HEAD"]);
        shared
            .lock()
            .unwrap()
            .statuses
            .insert(head.clone(), vec![support::status(&head, "ci", "failure")]);
        check(&a).await;
        assert_eq!(rounds(&a, &goal).await.len(), 2);
    }

    /// A reopened group starts the next round at its own close: CI on its new head starts none meanwhile.
    #[tokio::test]
    async fn a_reopened_group_is_left_to_its_close() {
        let a = setup().await;
        let (goal, session, _, wt, shared) = last_close(&a).await;
        session_until(&a.base, &session, |s| {
            s["state"] == "closed" && s["running"] != true
        })
        .await;
        let (_, v) = rounds(&a, &goal).await.remove(0);
        mcp(&a.socket(), &a.token(), &v, "verify_status", json!({})).await;
        mcp(
            &a.socket(),
            &a.token(),
            &v,
            "record_fact",
            json!({ "id": "1", "verdict": "APPROVE", "evidence": "x" }),
        )
        .await;
        let fact = json!({ "id": "2", "verdict": "INCOMPLETE", "evidence": "no test" });
        mcp(&a.socket(), &a.token(), &v, "record_fact", fact).await;
        let r = mcp(&a.socket(), &a.token(), &v, "verify_conclude", json!({})).await;
        assert!(r.contains("reopened group 2"), "{r}");
        std::fs::write(wt.join("b.txt"), "c\n").unwrap();
        git(&wt, &["commit", "-qam", "b holds c"]);
        pr_at(&shared, &git(&wt, &["rev-parse", "HEAD"]));
        check(&a).await;
        assert_eq!(rounds(&a, &goal).await.len(), 1);
    }
}

mod limit {
    use super::*;

    /// The current round to its conclusion, fact 1 APPROVE and fact 2 as `fact2` says: the verifier's answer.
    async fn conclude_with(a: &Anvil, goal: &str, fact2: serde_json::Value) -> (String, String) {
        let (_, v) = rounds(a, goal).await.pop().unwrap();
        session_until(&a.base, &v, |s| s["running"] == true).await;
        mcp(&a.socket(), &a.token(), &v, "verify_status", json!({})).await;
        mcp(
            &a.socket(),
            &a.token(),
            &v,
            "record_fact",
            json!({ "id": "1", "verdict": "APPROVE", "evidence": "x" }),
        )
        .await;
        let r = mcp(&a.socket(), &a.token(), &v, "record_fact", fact2).await;
        assert!(r.starts_with("recorded"), "{r}");
        (
            v.clone(),
            mcp(&a.socket(), &a.token(), &v, "verify_conclude", json!({})).await,
        )
    }

    /// The reopened group's fix, `text` in b.txt, and its finish_group: the close starts the next round.
    async fn fix(a: &Anvil, session: &str, wt: &std::path::Path, text: &str) {
        std::fs::write(wt.join("b.txt"), text).unwrap();
        git(wt, &["commit", "-qam", "fix"]);
        let r = finish(a, session, "").await;
        assert!(r.contains("A verifier session now proves"), "{r}");
        session_until(&a.base, session, |s| {
            s["state"] == "closed" && s["running"] != true
        })
        .await;
    }

    async fn conclusion(a: &Anvil, goal: &str) -> Vec<String> {
        sqlx::query_scalar("SELECT conclusion FROM verify_rounds WHERE goal_id = ? ORDER BY n")
            .bind(goal)
            .fetch_all(&a.pool().await)
            .await
            .unwrap()
    }

    /// What a stop leaves: the last group closed, its session ended, the verifier ended, and one inbox thread asking
    /// the reader, tagging no one.
    async fn stopped(a: &Anvil, goal: &str, session: &str, v: &str, r: &str, why: &str) {
        assert!(
            r.starts_with("rejected") && r.contains("the loop stops") && r.contains(why),
            "{r}"
        );
        let state: String =
            sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = ? AND n = 2")
                .bind(goal)
                .fetch_one(&a.pool().await)
                .await
                .unwrap();
        assert_eq!(state, "closed", "nothing reopened");
        let (subject, body, tags): (String, String, Option<String>) = sqlx::query_as(
            "SELECT t.subject, m.body, (SELECT session_id FROM inbox_tags WHERE message_id = m.id) \
             FROM inbox_threads t JOIN inbox_messages m ON m.thread_id = t.id ORDER BY m.at_ms DESC LIMIT 1",
        )
        .fetch_one(&a.pool().await)
        .await
        .unwrap();
        assert_eq!(subject, "Verifier stopped: Speed up reviews");
        assert!(
            body.contains(why) && body.contains("What should happen next"),
            "{body}"
        );
        assert_eq!(tags, None);
        session_until(&a.base, v, |s| s["state"] == "closed").await;
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let state: String = sqlx::query_scalar("SELECT state FROM terminals WHERE id = ?")
            .bind(session)
            .fetch_one(&a.pool().await)
            .await
            .unwrap();
        assert_eq!(state, "closed", "no session starts");
    }

    /// An INCOMPLETE that comes back on the fresh rerun after its backward round stops the loop.
    #[tokio::test]
    async fn an_incomplete_that_comes_back_stops_the_loop() {
        let a = setup().await;
        let (goal, session, _, wt, _) = last_close(&a).await;
        session_until(&a.base, &session, |s| {
            s["state"] == "closed" && s["running"] != true
        })
        .await;
        let incomplete =
            json!({ "id": "2", "verdict": "INCOMPLETE", "evidence": "no test proves it" });
        let (_, r) = conclude_with(&a, &goal, incomplete.clone()).await;
        assert!(r.contains("reopened group 2"), "{r}");
        fix(&a, &session, &wt, "c\n").await;
        let (v, r) = conclude_with(&a, &goal, incomplete).await;
        stopped(
            &a,
            &goal,
            &session,
            &v,
            &r,
            "fact 2 came back INCOMPLETE on a fresh rerun",
        )
        .await;
        assert_eq!(conclusion(&a, &goal).await, ["rejected", "held"]);
    }

    /// The third rejected round in a row stops the loop; two go backward.
    #[tokio::test]
    async fn a_third_backward_round_stops_the_loop() {
        let a = setup().await;
        let (goal, session, _, wt, _) = last_close(&a).await;
        session_until(&a.base, &session, |s| {
            s["state"] == "closed" && s["running"] != true
        })
        .await;
        let reject = json!({ "id": "2", "verdict": "REJECT", "evidence": "b.txt", "expected": "z", "got": "b" });
        for text in ["c\n", "d\n"] {
            let (_, r) = conclude_with(&a, &goal, reject.clone()).await;
            assert!(r.contains("reopened group 2"), "{r}");
            fix(&a, &session, &wt, text).await;
        }
        let (v, r) = conclude_with(&a, &goal, reject).await;
        stopped(
            &a,
            &goal,
            &session,
            &v,
            &r,
            "this is rejected round 3 in a row",
        )
        .await;
        assert_eq!(
            conclusion(&a, &goal).await,
            ["rejected", "rejected", "held"]
        );
    }
}

/// The verifier's review is the AI run's: a draft of the reader's own on the same local review is neither listed nor
/// numbered as a finding, so each verdict lands on the finding it names.
#[tokio::test]
async fn a_readers_own_draft_on_the_review_is_not_a_finding() {
    let a = setup().await;
    let (goal, _, _, wt, _) = last_close(&a).await;
    let (_, v) = rounds(&a, &goal).await.remove(0);
    a.review_reply(FINDING);
    let base = git(&wt, &["merge-base", "origin/main", "HEAD"]);
    let local = json!({ "local": { "path": wt, "mode": "committed", "base": base } });
    a.ok(
        "PrService/SaveDraft",
        json!({ "pr": local, "draft": { "path": "b.txt", "side": "after", "line": 1, "body": "READER-NOTE" } }),
    )
    .await;
    let s = mcp(&a.socket(), &a.token(), &v, "verify_status", json!({})).await;
    assert!(
        s.contains("numbered 1 to 1") && !s.contains("READER-NOTE"),
        "{s}"
    );
}

mod again {
    use super::*;

    /// Verify again is refused while a group runs (its close starts the verifier) and while a round runs; Stop ends
    /// the running round `stopped` and cancels its session, and Verify again then starts the next round in the goal's
    /// CLI.
    #[tokio::test]
    async fn verify_again_and_stop_follow_the_rounds() {
        let a = setup().await;
        let (goal, _, _) = ready_groups_on_forgejo(&a).await;
        start_group(&a, &goal, 1).await;
        let why = a
            .refused("GoalService/VerifyAgain", json!({ "goalId": goal }))
            .await;
        // Group 1 of two: its close starts group 2, not the verifier, and the refusal promises only what holds.
        assert!(
            why.contains("Group 1 is running: verify again once it closes"),
            "{why}"
        );
        let why = a
            .refused("GoalService/StopVerify", json!({ "goalId": goal }))
            .await;
        assert!(why.contains("No verifier round"), "{why}");

        let a = setup().await;
        let (goal, _, _, _, _) = last_close(&a).await;
        let (_, v) = rounds(&a, &goal).await.remove(0);
        session_until(&a.base, &v, |s| s["running"] == true).await;
        let why = a
            .refused("GoalService/VerifyAgain", json!({ "goalId": goal }))
            .await;
        assert!(why.contains("running already"), "{why}");
        a.ok("GoalService/StopVerify", json!({ "goalId": goal }))
            .await;
        session_until(&a.base, &v, |s| s["state"] == "cancelled").await;
        let got = a.ok("GoalService/GetGoal", json!({ "id": goal })).await;
        assert_eq!(got["verifyRounds"][0]["conclusion"], "stopped", "{got}");
        let r = a
            .ok("GoalService/VerifyAgain", json!({ "goalId": goal }))
            .await;
        let rounds = rounds(&a, &goal).await;
        assert_eq!(rounds.len(), 2, "{rounds:?}");
        assert_eq!(r["sessionId"], rounds[1].1.as_str());
        let s = session_until(&a.base, &rounds[1].1, |s| s["state"] == "running").await;
        assert_eq!(
            (s["kind"].as_str(), s["purpose"].as_str()),
            (Some("claude"), Some("verify")),
            "{s}"
        );
    }
}
