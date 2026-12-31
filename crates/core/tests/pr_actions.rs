//! PR actions (G11). Ported from the donor's `tests/pr-actions.test.ts` (the blocked reasons for merge, draft, update,
//! close, reopen and delete branch) and `tests/pr-metadata-write.test.ts` (the permission gate, review requests on a
//! closed PR, labels added together and removed one by one, a missing label refused, no-op edits). Not ported: stacks,
//! the merge queue, workflow-scope and token notes, request coalescing and caches, the renderer's optimistic patches
//! and palette commands; the server tests cover the head pin and never replaying a write.

use anvil_core::pr::actions::*;
use serde_json::json;

fn open() -> ActionState {
    ActionState {
        can_write: true,
        mergeable: Some(true),
        head_branch_exists: Some(true),
        methods: methods(&json!({"allow_merge_commits": true})),
        ..Default::default()
    }
}

#[test]
fn merge_needs_an_open_ready_mergeable_pr_and_write_permission() {
    assert_eq!(blocked(&open(), Kind::Merge), None);
    let cases = [
        (
            ActionState {
                archived: true,
                ..open()
            },
            "archived",
        ),
        (
            ActionState {
                lifecycle: Lifecycle::Merged,
                ..open()
            },
            "already merged",
        ),
        (
            ActionState {
                lifecycle: Lifecycle::Closed,
                ..open()
            },
            "closed",
        ),
        (
            ActionState {
                can_write: false,
                is_author: true,
                ..open()
            },
            "write permission",
        ),
        (
            ActionState {
                draft: true,
                ..open()
            },
            "ready for review",
        ),
        (
            ActionState {
                mergeable: Some(false),
                ..open()
            },
            "conflicts",
        ),
        (
            ActionState {
                mergeable: None,
                ..open()
            },
            "not confirmed",
        ),
        (
            ActionState {
                methods: vec![],
                ..open()
            },
            "no merge style",
        ),
    ];
    for (s, why) in cases {
        let r = blocked(&s, Kind::Merge).unwrap_or_default();
        assert!(r.contains(why), "{why}: {r}");
    }
}

#[test]
fn auto_merge_waits_for_running_checks_and_is_cancelled_only_when_scheduled() {
    assert!(
        blocked(&open(), Kind::AutoMerge)
            .unwrap()
            .contains("merge it now")
    );
    let running = ActionState {
        checks_pending: true,
        ..open()
    };
    assert_eq!(blocked(&running, Kind::AutoMerge), None);
    let scheduled = ActionState {
        auto_merge_scheduled: true,
        ..running
    };
    assert!(
        blocked(&scheduled, Kind::AutoMerge)
            .unwrap()
            .contains("already scheduled")
    );
    assert_eq!(blocked(&scheduled, Kind::CancelAutoMerge), None);
    assert!(blocked(&open(), Kind::CancelAutoMerge).is_some());
    assert!(auto_merge_scheduled(&[
        json!({"type": "pull_scheduled_merge"})
    ]));
    assert!(!auto_merge_scheduled(&[
        json!({"type": "pull_scheduled_merge"}),
        json!({"type": "comment"}),
        json!({"type": "pull_cancel_scheduled_merge"})
    ]));
}

#[test]
fn the_author_changes_draft_status_updates_and_closes_without_write_permission() {
    let author = ActionState {
        can_write: false,
        is_author: true,
        ..open()
    };
    for k in [
        Kind::ConvertDraft,
        Kind::UpdateMerge,
        Kind::UpdateRebase,
        Kind::Close,
    ] {
        assert_eq!(blocked(&author, k), None, "{k:?}");
    }
    assert!(
        blocked(&author, Kind::MarkReady)
            .unwrap()
            .contains("already ready")
    );
    let stranger = ActionState {
        can_write: false,
        ..open()
    };
    assert!(
        blocked(&stranger, Kind::ConvertDraft)
            .unwrap()
            .contains("author")
    );
    let conflicted = ActionState {
        mergeable: Some(false),
        ..open()
    };
    assert!(
        blocked(&conflicted, Kind::UpdateRebase)
            .unwrap()
            .contains("conflicts")
    );
}

#[test]
fn reopen_needs_a_closed_pr_with_its_branch_and_delete_branch_a_finished_one() {
    let closed = ActionState {
        lifecycle: Lifecycle::Closed,
        ..open()
    };
    assert_eq!(blocked(&closed, Kind::Reopen), None);
    assert!(
        blocked(
            &ActionState {
                head_branch_exists: Some(false),
                ..closed.clone()
            },
            Kind::Reopen
        )
        .unwrap()
        .contains("deleted")
    );
    assert!(
        blocked(
            &ActionState {
                lifecycle: Lifecycle::Merged,
                ..open()
            },
            Kind::Reopen
        )
        .unwrap()
        .contains("merged")
    );
    assert!(
        blocked(&open(), Kind::DeleteBranch)
            .unwrap()
            .contains("Merge or close")
    );
    assert_eq!(blocked(&closed, Kind::DeleteBranch), None);
    for (s, why) in [
        (
            ActionState {
                head_branch_exists: None,
                ..closed.clone()
            },
            "Refresh",
        ),
        (
            ActionState {
                head_branch_exists: Some(false),
                ..closed.clone()
            },
            "already deleted",
        ),
        (
            ActionState {
                head_is_default: true,
                ..closed.clone()
            },
            "default branch",
        ),
        (
            ActionState {
                cross_repository: true,
                ..closed.clone()
            },
            "another repository",
        ),
        (
            ActionState {
                can_write: false,
                is_author: true,
                ..closed.clone()
            },
            "write permission",
        ),
    ] {
        assert!(
            blocked(&s, Kind::DeleteBranch)
                .unwrap_or_default()
                .contains(why),
            "{why}"
        );
    }
}

#[test]
fn methods_follow_the_repository_with_its_default_first() {
    let m = methods(
        &json!({"allow_merge_commits": true, "allow_squash_merge": true, "allow_rebase": false,
        "default_merge_style": "squash"}),
    );
    assert_eq!(
        m.iter().map(|m| m.id).collect::<Vec<_>>(),
        ["squash", "merge"]
    );
    assert_eq!(m[0].label, "Squash and merge");
}

#[test]
fn a_draft_is_a_wip_title() {
    assert_eq!(wip_title("Retry uploads", true), "WIP: Retry uploads");
    assert_eq!(wip_title("WIP: Retry uploads", true), "WIP: Retry uploads");
    assert_eq!(wip_title("wip:  Retry uploads", false), "Retry uploads");
    assert_eq!(wip_title("[WIP] Retry uploads", false), "Retry uploads");
    assert_eq!(wip_title("Retry uploads", false), "Retry uploads");
    assert_eq!(
        wip_title("日本語のタイトル", true),
        "WIP: 日本語のタイトル",
        "a title of wide characters"
    );
    assert_eq!(wip_title("日本語のタイトル", false), "日本語のタイトル");
    assert_eq!(wip_title("WIP: 日本語", false), "日本語");
}

#[test]
fn a_decision_outlasts_later_comments_and_a_requested_reviewer_without_one_is_pending() {
    let r = |login: &str, state: &str, at: &str| json!({"user": {"login": login}, "state": state, "submitted_at": at});
    let v = reviewer_verdicts(
        &[
            r("ann", "APPROVED", "1"),
            r("ann", "COMMENT", "2"),
            r("bo", "REQUEST_CHANGES", "1"),
            r("bo", "APPROVED", "3"),
            r("cy", "COMMENT", "1"),
            json!({"user": {"login": "dee"}, "state": "APPROVED", "submitted_at": "1", "dismissed": true}),
        ],
        &["cy".into(), "eve".into()],
    );
    assert_eq!(
        v,
        [
            ("ann".into(), "approved"),
            ("bo".into(), "approved"),
            ("cy".into(), "pending"),
            ("dee".into(), "dismissed"),
            ("eve".into(), "pending")
        ]
    );
}

#[test]
fn people_edits_need_write_access_and_review_requests_an_open_pr() {
    assert_eq!(people_blocked(&open(), "labels", "o/r"), None);
    let reader = ActionState {
        can_write: false,
        is_author: true,
        ..open()
    };
    assert!(
        people_blocked(&reader, "labels", "o/r")
            .unwrap()
            .contains("write access to o/r")
    );
    assert!(
        people_blocked(
            &ActionState {
                archived: true,
                ..open()
            },
            "labels",
            "o/r"
        )
        .unwrap()
        .contains("archived")
    );
    let closed = ActionState {
        lifecycle: Lifecycle::Merged,
        ..open()
    };
    assert_eq!(
        people_blocked(&closed, "labels", "o/r"),
        None,
        "a closed PR still takes labels"
    );
    assert!(
        people_blocked(&closed, "reviewers", "o/r")
            .unwrap()
            .contains("open PR")
    );
}

#[test]
fn review_requests_skip_the_author_bots_and_no_op_changes() {
    assert!(reviewer_edit(&[], "ana", &["ana".into()], &[]).is_err());
    assert!(reviewer_edit(&[], "ana", &["renovate[bot]".into()], &[]).is_err());
    let (add, remove) = reviewer_edit(
        &["bo".into()],
        "ana",
        &["bo".into(), "cy".into()],
        &["dee".into(), "bo".into()],
    )
    .unwrap();
    assert_eq!(
        (add, remove),
        (vec!["cy".to_string()], vec!["bo".to_string()])
    );
}

#[test]
fn labels_are_added_together_removed_one_by_one_and_never_created() {
    let repo = [(1, "bug".to_string()), (2, "docs".to_string())];
    assert_eq!(
        label_edit(&[1], &repo, &[2, 1], &[1, 9]).unwrap(),
        (vec![2], vec![1])
    );
    assert!(
        label_edit(&[], &repo, &[7], &[]).is_err(),
        "a label the repository lacks"
    );
    assert_eq!(
        label_edit(&[1], &repo, &[1], &[]).unwrap(),
        (vec![], vec![]),
        "nothing to do"
    );
}

#[test]
fn merge_anyway_passes_only_what_the_checks_hold() {
    let held = |held: Option<&str>, skips: Option<&str>| ActionState {
        held: held.map(Into::into),
        skips: skips.map(Into::into),
        ..open()
    };
    let checks = held(Some("Not merged: checks failed."), Some("checks failed"));
    assert_eq!(blocked(&checks, Kind::MergeAnyway), None);
    assert!(blocked(&checks, Kind::Merge).is_some());
    let other = held(Some("Not merged: the PR is WIP."), None);
    assert!(
        blocked(&other, Kind::MergeAnyway)
            .unwrap()
            .contains("is WIP")
    );
    assert!(
        blocked(&open(), Kind::MergeAnyway).is_some(),
        "nothing to skip"
    );
    let draft = ActionState {
        draft: true,
        ..checks
    };
    assert!(blocked(&draft, Kind::MergeAnyway).is_some());
}

/// Every action in every state a Local PR can have.
#[test]
fn a_local_pr_is_never_refused_in_forgejos_name() {
    let yes_no = [false, true];
    for lifecycle in [Lifecycle::Open, Lifecycle::Closed, Lifecycle::Merged] {
        for draft in yes_no {
            for mergeable in [None, Some(false), Some(true)] {
                for head_branch_exists in [None, Some(false), Some(true)] {
                    for (checks_pending, is_author) in
                        yes_no.into_iter().flat_map(|c| yes_no.map(|a| (c, a)))
                    {
                        for held in [None, Some("Not merged: a gate holds it.".to_string())] {
                            for skips in [None, Some("Only the checks hold it.".to_string())] {
                                let s = ActionState {
                                    local: true,
                                    lifecycle,
                                    draft,
                                    mergeable,
                                    head_branch_exists,
                                    checks_pending,
                                    is_author,
                                    held: held.clone(),
                                    skips,
                                    ..open()
                                };
                                for kind in KINDS {
                                    let why = blocked(&s, kind).unwrap_or_default();
                                    assert!(!why.contains("Forgejo"), "{kind:?} {s:?}: {why}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let gone = ActionState {
        local: true,
        lifecycle: Lifecycle::Closed,
        head_branch_exists: Some(false),
        ..open()
    };
    assert_eq!(
        blocked(&gone, Kind::Reopen).as_deref(),
        Some("Its branch is deleted. Restore the branch in Git first.")
    );
}
