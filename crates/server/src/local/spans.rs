//! Start and end times of a goal's work (migration 0037, issue 65c23407): written as each piece runs, read by the
//! goal's stats and the `timings` tool. A failure to write one is reported, never fails the work it times.

use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::actors::AppError;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A piece of work that ran from `started_ms` until now.
pub async fn ran(
    pool: &SqlitePool,
    kind: &str,
    goal: &str,
    n: i64,
    reference: &str,
    started_ms: i64,
    outcome: &str,
) {
    let wrote = sqlx::query(
        "INSERT INTO spans (kind, goal_id, group_n, ref, started_ms, ended_ms, outcome) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(kind)
    .bind(goal)
    .bind(n)
    .bind(reference)
    .bind(started_ms)
    .bind(now_ms())
    .bind(outcome)
    .execute(pool)
    .await;
    if let Err(e) = wrote {
        eprintln!("anvil: recording a {kind} span of goal {goal} failed: {e:?}");
    }
}

/// A group's run begins: it ends with [`end_group`].
pub async fn begin_group(pool: &SqlitePool, goal: &str, n: i64) {
    let wrote = sqlx::query(
        "INSERT INTO spans (kind, goal_id, group_n, started_ms) VALUES ('group', ?, ?, ?)",
    )
    .bind(goal)
    .bind(n)
    .bind(now_ms())
    .execute(pool)
    .await;
    if let Err(e) = wrote {
        eprintln!("anvil: recording group {n}'s start of goal {goal} failed: {e:?}");
    }
}

/// A group's run ends (closed, cancelled): every run of it still open.
pub async fn end_group(pool: &SqlitePool, goal: &str, n: i64, outcome: &str) {
    let wrote = sqlx::query(
        "UPDATE spans SET ended_ms = ?, outcome = ? WHERE kind = 'group' AND goal_id = ? AND group_n = ? AND ended_ms IS NULL",
    )
    .bind(now_ms())
    .bind(outcome)
    .bind(goal)
    .bind(n)
    .execute(pool)
    .await;
    if let Err(e) = wrote {
        eprintln!("anvil: recording group {n}'s end of goal {goal} failed: {e:?}");
    }
}

/// A goal's spans, oldest first, as JSON for `timings`: kind, group, ref, started_ms, ended_ms (0 while it lasts),
/// outcome.
pub async fn of_goal(pool: &SqlitePool, goal: &str) -> Result<Vec<Value>, AppError> {
    let rows: Vec<(String, i64, String, i64, Option<i64>, String)> = sqlx::query_as(
        "SELECT kind, group_n, ref, started_ms, ended_ms, outcome FROM spans WHERE goal_id = ? ORDER BY started_ms, id",
    )
    .bind(goal)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(kind, n, reference, started, ended, outcome)| {
            json!({ "kind": kind, "group": n, "ref": reference, "started_ms": started,
                    "ended_ms": ended.unwrap_or(0), "outcome": outcome })
        })
        .collect())
}

/// A goal's time in each state: `setup` from its creation, each `group N` while it runs, `verify` while a verifier
/// round runs, `waiting` between them (for the reader, or the next start), then `done` or `ended`. From the ledger's
/// progress changes, the group spans and the verifier rounds; lead time runs from creation, cycle time from the first
/// group's start, both to done.
pub async fn goal_stats(
    pool: &SqlitePool,
    goal: &str,
    created_ms: i64,
    now_ms: i64,
) -> Result<anvil_core::stats::Stats, AppError> {
    let mut changes: Vec<(i64, u8, String)> = vec![(created_ms, 1, "setup".into())];
    let progress: Vec<(i64, String)> = sqlx::query_as(
        "SELECT at_ms, to_json FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'progress' ORDER BY at_ms, id",
    )
    .bind(goal)
    .fetch_all(pool)
    .await?;
    for (at, to) in progress {
        let to: Value = serde_json::from_str(&to).unwrap_or_default();
        match to["progress"].as_str() {
            Some("ready") => changes.push((at, 0, "waiting".into())),
            Some(p @ ("done" | "ended" | "setup_failed" | "setup_cancelled")) => {
                changes.push((at, 1, if p == "done" { "done" } else { "ended" }.into()))
            }
            _ => {}
        }
    }
    let runs: Vec<(String, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT 'group ' || group_n, group_n, started_ms, ended_ms FROM spans WHERE goal_id = ?1 AND kind = 'group' \
         UNION ALL SELECT 'verify', 0, started_ms, ended_ms FROM verify_rounds WHERE goal_id = ?1",
    )
    .bind(goal)
    .fetch_all(pool)
    .await?;
    for (state, _, started, ended) in runs {
        changes.push((started, 1, state));
        if let Some(ended) = ended {
            // An end sorts before a start at the same moment: the next run follows it.
            changes.push((ended, 0, "waiting".into()));
        }
    }
    changes.sort_by_key(|(at, order, _)| (*at, *order));
    // Nothing counts after the goal ended.
    if let Some(end) = changes
        .iter()
        .position(|(_, _, s)| s == "done" || s == "ended")
    {
        changes.truncate(end + 1);
    }
    let working: Vec<&str> = changes
        .iter()
        .map(|(_, _, s)| s.as_str())
        .filter(|s| s.starts_with("group ") || *s == "verify")
        .collect();
    let list: Vec<(i64, &str)> = changes.iter().map(|(at, _, s)| (*at, s.as_str())).collect();
    Ok(anvil_core::stats::stats(
        &list,
        now_ms,
        &working,
        &["done", "ended"],
    ))
}
