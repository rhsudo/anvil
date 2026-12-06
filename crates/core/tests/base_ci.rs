//! CI on the base branch after a merge (plan.md G5 "Adds", a user request; not in the donor): which merges count,
//! and the Overview's Fix row when the branch's head then fails.

use anvil_core::ai::overview::{OverviewLane, OverviewReason};
use anvil_core::pr::base_ci::{BASE_CI_WINDOW_MS, BaseCi, Merge, base_ci_rows, latest_merges};
use anvil_core::workbench::ReviewMember;

const NOW: i64 = 1_795_000_000_000;
const HOUR: i64 = 60 * 60 * 1000;

fn merge(repo: &str, number: u64, base: &str, by: &str, hours_ago: i64) -> Merge {
    Merge {
        member: ReviewMember {
            url: format!("https://forge/{repo}/pulls/{number}"),
            number,
            repo: repo.into(),
            title: format!("Change {number}"),
            base_branch: base.into(),
            merged: true,
            ..Default::default()
        },
        merged_at: NOW - hours_ago * HOUR,
        merged_by: by.into(),
        merge_sha: format!("merge{number}"),
        default_branch: "main".into(),
    }
}

fn ci(m: &Merge, head: &str, state: &str) -> BaseCi {
    BaseCi {
        repo: m.member.repo.clone(),
        branch: m.member.base_branch.clone(),
        head_sha: head.into(),
        state: state.into(),
        failing_url: if state == "failure" {
            "https://forge/o/r/actions/runs/9/jobs/0".into()
        } else {
            String::new()
        },
        merged: m.member.clone(),
        merged_at: m.merged_at,
        head_is_merge: head == m.merge_sha,
    }
}

#[test]
fn merges_by_the_user_or_into_a_watched_default_branch_count_for_seven_days() {
    let watched = vec!["team/app".to_string()];
    let kept = latest_merges(
        vec![
            merge("me/tool", 1, "main", "me", 2),     // merged by me
            merge("team/app", 2, "main", "bo", 3),    // a watched repo's default branch
            merge("team/app", 3, "release", "bo", 3), // a watched repo, not its default branch
            merge("other/lib", 4, "main", "bo", 1),   // neither
            merge("me/old", 5, "main", "me", 8 * 24), // older than the window
        ],
        "Me",
        &watched,
        NOW,
    );
    let numbers: Vec<u64> = kept.iter().map(|m| m.member.number).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(BASE_CI_WINDOW_MS, 7 * 24 * HOUR);
}

#[test]
fn only_the_latest_merge_into_a_branch_counts() {
    let kept = latest_merges(
        vec![
            merge("me/tool", 1, "main", "me", 5),
            merge("me/tool", 2, "main", "me", 1),
        ],
        "me",
        &[],
        NOW,
    );
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].member.number, 2);
}

#[test]
fn a_failing_branch_makes_a_fix_row_and_pending_or_passing_make_none() {
    let m = merge("me/tool", 12, "main", "me", 2);
    let rows = base_ci_rows(
        &[
            ci(&m, "merge12", "failure"),
            ci(&m, "merge12", "pending"),
            ci(&m, "merge12", "success"),
        ],
        NOW,
    );
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.lane, OverviewLane::Fix);
    assert_eq!(row.title, "main is failing after #12 merged");
    assert_eq!(row.reasons, [OverviewReason::BaseBranchFailing]);
    assert_eq!(row.focus.url, m.member.url);
    assert_eq!(
        row.link.as_deref(),
        Some("https://forge/o/r/actions/runs/9/jobs/0")
    );
    assert_eq!(row.since, m.merged_at);
    assert_eq!(row.id, "fix|base:me/tool:main");
}

#[test]
fn later_commits_on_the_branch_change_the_wording() {
    let m = merge("me/tool", 12, "main", "me", 2);
    let rows = base_ci_rows(&[ci(&m, "someone-elses", "failure")], NOW);
    assert_eq!(rows[0].title, "main is failing (last merge #12)");
}

#[test]
fn a_closed_unmerged_pr_is_not_a_merge() {
    let mut m = merge("me/tool", 7, "main", "me", 1);
    m.member.merged = false;
    assert!(latest_merges(vec![m], "me", &[], NOW).is_empty());
}

#[test]
fn the_combined_status_decides_the_state_and_the_failing_link() {
    use anvil_core::pr::base_ci::base_ci_of;
    use serde_json::json;
    let m = merge("me/tool", 12, "main", "me", 2);
    let of = |statuses: serde_json::Value| {
        base_ci_of(
            &m,
            "merge12",
            &json!({"statuses": statuses}),
            "https://forge",
        )
    };
    let failing = of(json!([
        {"status": "success", "target_url": "/me/tool/actions/runs/8/jobs/0"},
        {"status": "failure", "target_url": "/me/tool/actions/runs/9/jobs/1"},
    ]));
    assert_eq!(failing.state, "failure");
    assert_eq!(
        failing.failing_url,
        "https://forge/me/tool/actions/runs/9/jobs/1"
    );
    assert!(failing.head_is_merge);
    assert_eq!(
        of(json!([{"status": "error", "target_url": ""}])).state,
        "failure"
    );
    assert_eq!(
        of(json!([{"status": "pending"}, {"status": "success"}])).state,
        "pending"
    );
    assert_eq!(of(json!([])).state, "success");
}
