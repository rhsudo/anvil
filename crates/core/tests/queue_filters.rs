//! Ported from the donor's `tests/queue-filters.test.ts`, and the pure cases of `tests/merge-filter.test.ts` (the
//! `merge_filter_*` tests below). Left out of merge-filter: the stack case (stacks), the state signature (a renderer
//! memo, not ported), and the batched status reads (the donor host's GraphQL; Anvil's re-read is in the server's `sync.rs`). Stacks are not in the port, so cases built on a two-PR
//! stack are translated with single-PR items where the condition still applies.
//!
//! Dropped:
//! - "briefing focus respects all filters and retains review priority…" (79): `prioritizeBriefings`, briefings group.
//! - "retired dependency filters migrate to all stacks…" (97): stacks.
//! - "briefing counts cover every state and name the reasons for paused briefings" (239): Anvil has no pauses; its
//!   states are counted in `briefing_counts_cover_every_state_anvil_has`. "briefing counts apply every other filter…"
//!   (269) is ported below with Anvil's states.
//! - "a notification digest filters the queue to its PRs…" (309): notifications are not in the port.
//! - The `prioritizeBriefings` assertions inside 108, 125, 199 and 220; the stack-only assertions of 48, 125, 140,
//!   199 and 220 (a matching member keeps its whole stack).

use anvil_core::pr::merge_conflicts::MergeStates;
use anvil_core::queue::filters::*;
use anvil_core::queue::groups::GroupBy;
use anvil_core::queue::pr_label_filter::{LabelMatch, PrLabelFilter, normalize_label_filter};
use anvil_core::queue::response_needed::ResponseNeeded;
use anvil_core::workbench::*;
use serde_json::json;

fn now() -> i64 {
    iso_ms("2026-10-22T12:00:00Z").unwrap()
}

fn member(n: u64) -> ReviewMember {
    ReviewMember {
        number: n,
        repo: "owner/repo".into(),
        base_repo: Some("owner/repo".into()),
        head_repo: Some("owner/repo".into()),
        url: format!("https://forgejo.example/owner/repo/pulls/{n}"),
        title: format!("PR {n}"),
        author: "alice".into(),
        role: Role::Watched,
        base_branch: "main".into(),
        head_branch: format!("pr-{n}"),
        base_sha: "base".into(),
        head_sha: format!("head-{n}"),
        created_at: "2026-10-21T12:00:00Z".into(),
        updated_at: "2026-10-22T10:00:00Z".into(),
        mergeable: Some(true),
        ..Default::default()
    }
}

fn item(m: ReviewMember) -> QueueItem {
    QueueItem {
        subject: ReviewSubject::single(m),
        ..Default::default()
    }
}

fn d() -> QueueFilters {
    QueueFilters::default()
}

fn matches(i: &QueueItem, f: &QueueFilters) -> bool {
    matches_queue_filters(i, f, now(), None, None)
}

fn as_login(i: &QueueItem, f: &QueueFilters, login: Option<&str>) -> bool {
    matches_queue_filters(i, f, now(), login, None)
}

fn label(name: &str) -> PrLabelFilter {
    normalize_label_filter(&json!(name))
}

#[test]
fn combined_member_filters_match_one_open_pr() {
    let bob = item(ReviewMember {
        author: "bob".into(),
        is_draft: true,
        labels: vec!["bug".into()],
        ..member(2)
    });
    assert!(!matches(
        &bob,
        &QueueFilters {
            author: "alice".into(),
            status: PrStatusFilter::Draft,
            ..d()
        }
    ));
    let f = QueueFilters {
        author: "bob".into(),
        status: PrStatusFilter::Draft,
        labels: label("bug"),
        kind: KindFilter::Pr,
        ..d()
    };
    assert!(matches(&bob, &f));
    let closed = item(ReviewMember {
        merged: true,
        state: PrState::Closed,
        ..member(1)
    });
    assert!(!matches(
        &closed,
        &QueueFilters {
            author: "alice".into(),
            ..d()
        }
    ));
}

#[test]
fn creation_age_hides_a_recently_updated_backlog_and_includes_the_exact_cutoff() {
    let old = item(ReviewMember {
        created_at: "2020-01-01".into(),
        ..member(1)
    });
    assert!(!matches(
        &old,
        &QueueFilters {
            created_within: 30,
            ..d()
        }
    ));
    assert!(matches(
        &old,
        &QueueFilters {
            updated_within: 7,
            ..d()
        }
    ));
    let boundary = item(ReviewMember {
        created_at: ms_iso(now() - 7 * 86_400_000),
        ..member(2)
    });
    assert!(matches(
        &boundary,
        &QueueFilters {
            created_within: 7,
            ..d()
        }
    ));
}

#[test]
fn explanation_filters_distinguish_generated_content_from_freshness() {
    let mut entry = item(member(1));
    assert!(matches(
        &entry,
        &QueueFilters {
            explanation: ExplanationFilter::None,
            ..d()
        }
    ));
    entry.review = Some(ReviewHistoryEntry {
        id: "r".into(),
        snapshot: Some(snapshot(&entry.subject, "2026-10-22T12:00:00Z")),
        status: Some(ReviewRunStatus::Completed),
        ..Default::default()
    });
    assert!(matches(
        &entry,
        &QueueFilters {
            explanation: ExplanationFilter::Ready,
            ..d()
        }
    ));
    entry.subject.members[0].head_sha = "pushed".into();
    assert!(matches(
        &entry,
        &QueueFilters {
            explanation: ExplanationFilter::Outdated,
            ..d()
        }
    ));
}

#[test]
fn invalid_or_older_saved_filters_normalize_to_supported_defaults() {
    assert_eq!(normalize_queue_filters(&json!(null)), d());
    assert_eq!(
        normalize_queue_filters(
            &json!({"createdWithin": -10, "status": "merged", "author": ["alice"]})
        ),
        d()
    );
    // Without stacks, the retired stack filters fall back to all PRs.
    assert_eq!(
        normalize_queue_filters(&json!({"kind": "stack"})).kind,
        KindFilter::All
    );
}

#[test]
fn my_prs_includes_authorship_assignments_and_review_requests_on_the_same_matching_open_member() {
    let filters = QueueFilters {
        involvement: Involvement::Mine,
        ..d()
    };
    for m in [
        ReviewMember {
            author: "Alice".into(),
            ..member(1)
        },
        ReviewMember {
            author: "bob".into(),
            assignees: Some(vec!["ALICE".into()]),
            ..member(1)
        },
        ReviewMember {
            author: "bob".into(),
            requested_reviewers: vec!["alice".into()],
            ..member(1)
        },
        ReviewMember {
            author: "bob".into(),
            role: Role::ReviewRequested,
            ..member(1)
        },
    ] {
        assert!(as_login(&item(m), &filters, Some("alice")));
    }
    assert!(!as_login(
        &item(ReviewMember {
            author: "bob".into(),
            ..member(1)
        }),
        &filters,
        Some("alice")
    ));
    assert!(!as_login(&item(member(1)), &filters, None));
    let merged = item(ReviewMember {
        merged: true,
        state: PrState::Closed,
        ..member(1)
    });
    assert!(!as_login(&merged, &filters, Some("alice")));
    let bob_bug = item(ReviewMember {
        author: "bob".into(),
        labels: vec!["bug".into()],
        ..member(2)
    });
    assert!(!as_login(
        &bob_bug,
        &QueueFilters {
            labels: label("bug"),
            ..filters.clone()
        },
        Some("alice")
    ));
}

#[test]
fn read_status_and_labels_must_match_the_same_pr_with_saved_view_migration() {
    let read = item(ReviewMember {
        labels: vec!["bug".into()],
        ..member(1)
    });
    let unread_m = ReviewMember {
        labels: vec!["feature".into()],
        ..member(2)
    };
    let unread = QueueItem {
        unread_urls: Some(vec![unread_m.url.clone()]),
        ..item(unread_m)
    };
    let filters = normalize_queue_filters(&json!({"readStatus": "read", "label": "bug"}));
    assert!(matches(&read, &filters));
    assert!(!matches(
        &read,
        &QueueFilters {
            read_status: ReadStatus::Unread,
            ..filters.clone()
        }
    ));
    assert!(matches(
        &unread,
        &QueueFilters {
            read_status: ReadStatus::Unread,
            labels: label("feature"),
            ..filters.clone()
        }
    ));
    assert!(!matches(
        &unread,
        &QueueFilters {
            labels: label("feature"),
            ..filters.clone()
        }
    ));
    assert_eq!(
        normalize_queue_filters(&json!({"unreadOnly": true})).read_status,
        ReadStatus::Unread
    );
    assert_eq!(
        normalize_queue_filters(&json!({"unreadOnly": true, "readStatus": "all"})).read_status,
        ReadStatus::All
    );
    assert_eq!(
        normalize_queue_filters(&json!({"readStatus": "invalid"})).read_status,
        ReadStatus::All
    );
    assert_eq!(
        normalize_queue_filters(&serde_json::to_value(&filters).unwrap()),
        filters
    );
}

#[test]
fn label_tags_match_any_or_all_names_on_one_member_and_no_labels_stays_exclusive() {
    let tagged = item(ReviewMember {
        labels: vec!["bug".into(), "urgent".into()],
        ..member(1)
    });
    let filters = normalize_queue_filters(&json!({"labels": {"names": ["bug", "feature"]}}));
    assert!(matches(&tagged, &filters));
    let all = QueueFilters {
        labels: PrLabelFilter {
            match_: LabelMatch::All,
            ..filters.labels.clone()
        },
        ..filters.clone()
    };
    assert!(!matches(&tagged, &all));
    let both = normalize_label_filter(&json!({"names": ["BUG", "urgent"], "match": "all"}));
    assert!(matches(
        &tagged,
        &QueueFilters {
            labels: both,
            ..filters.clone()
        }
    ));
    let none = normalize_label_filter(&json!({"unlabelled": true}));
    assert!(!matches(
        &tagged,
        &QueueFilters {
            labels: none.clone(),
            ..filters.clone()
        }
    ));
    assert!(matches(
        &item(member(3)),
        &QueueFilters {
            labels: none,
            ..filters
        }
    ));
    assert_eq!(
        normalize_label_filter(
            &json!({"names": ["bug", "BUG", "", null, "feature"], "match": "all"})
        )
        .names,
        ["bug", "feature"]
    );
    assert!(
        normalize_label_filter(&json!({"names": ["bug"], "unlabelled": true}))
            .names
            .is_empty()
    );
    assert_eq!(
        normalize_label_filter(&json!({"names": ["all", "No labels"]})).names,
        ["all", "No labels"]
    );
}

#[test]
fn label_selections_count_as_one_filter_and_describe_any_all_and_no_labels_accurately() {
    assert_eq!(
        active_queue_filter_count(&normalize_queue_filters(&json!({}))),
        0
    );
    assert_eq!(
        active_queue_filter_count(&normalize_queue_filters(
            &json!({"labels": {"names": [], "match": "all"}})
        )),
        0
    );
    let filters =
        normalize_queue_filters(&json!({"labels": {"names": ["bug", "feature"], "match": "all"}}));
    assert_eq!(active_queue_filter_count(&filters), 1);
    assert_eq!(
        describe_queue_filters(&filters),
        [FilterChip {
            key: "labels",
            label: "Labels (all): bug, feature".into()
        }]
    );
    assert_eq!(
        describe_queue_filters(&normalize_queue_filters(
            &json!({"labels": {"unlabelled": true}})
        )),
        [FilterChip {
            key: "labels",
            label: "No labels".into()
        }]
    );
}

#[test]
fn target_branch_patterns_match_whole_case_sensitive_names_with_literal_punctuation() {
    let long_branch = "a".repeat(300);
    let long_pattern = format!("{}b", "*a".repeat(100));
    for (branch, pattern, expected) in [
        ("release/1.2", "release/*", true),
        ("release/1.2/hotfix", "release/*", true),
        ("release", "release/*", false),
        ("feature/release/1.2", "release/*", false),
        ("Release/1.2", "release/*", false),
        ("main", "main", true),
        ("main-next", "main", false),
        ("release/1.2", "release/?.?", true),
        ("release/11.2", "release/?.?", false),
        ("release/1.2", "release/1.2", true),
        ("release/1x2", "release/1.2", false),
        ("fix/(api)+", "fix/(api)+", true),
        ("fix/api", "fix/(api)+", false),
        ("release/1/hotfix", "*/*fix", true),
        ("ab", "*ab*ab", false),
        ("anything", "**", true),
        ("main", "  ", true),
        ("main", " main ", true),
        (long_branch.as_str(), long_pattern.as_str(), false),
    ] {
        assert_eq!(
            matches_target_branch(branch, pattern),
            expected,
            "{branch} / {pattern}"
        );
    }
}

#[test]
fn target_branch_matches_the_target_not_the_source_branch() {
    let release = item(ReviewMember {
        base_branch: "release/1.2".into(),
        ..member(1)
    });
    let other = item(ReviewMember {
        head_branch: "release/1.2".into(),
        base_branch: "main".into(),
        ..member(3)
    });
    let filters = normalize_queue_filters(&json!({"targetBranch": "release/*"}));
    assert!(matches(&release, &filters));
    assert!(
        !matches(&other, &filters),
        "Match the target, not the source branch"
    );
    assert!(!matches(
        &release,
        &QueueFilters {
            author: "bob".into(),
            ..filters.clone()
        }
    ));
    let closed = item(ReviewMember {
        state: PrState::Closed,
        base_branch: "release/1.2".into(),
        ..member(1)
    });
    assert!(!matches(&closed, &filters));
}

#[test]
fn target_branch_defaults_normalization_and_removable_filter_description() {
    assert_eq!(normalize_queue_filters(&json!({})).target_branch, "");
    assert_eq!(
        normalize_queue_filters(&json!({"targetBranch": ["main"]})).target_branch,
        ""
    );
    let filters = normalize_queue_filters(&json!({"targetBranch": " release/* "}));
    assert_eq!(filters.target_branch, "release/*");
    assert_eq!(active_queue_filter_count(&filters), 1);
    assert_eq!(
        describe_queue_filters(&filters),
        [FilterChip {
            key: "targetBranch",
            label: "Target branch: release/*".into()
        }]
    );
    assert_eq!(
        active_queue_filter_count(&QueueFilters {
            target_branch: String::new(),
            ..filters
        }),
        0
    );
}

#[test]
fn needs_my_response_matches_an_authored_open_pr_and_survives_saved_filters() {
    let filters =
        normalize_queue_filters(&json!({"involvement": "response", "labels": {"names": ["bug"]}}));
    assert_eq!(filters.involvement, Involvement::Response);
    assert!(
        describe_queue_filters(&filters)
            .iter()
            .any(|c| c.label == "Needs my response")
    );
    let bob = ReviewMember {
        author: "bob".into(),
        labels: vec!["bug".into()],
        ..member(2)
    };
    let mut theirs = item(bob.clone());
    theirs.responses = Some(
        [(
            bob.url.clone(),
            ResponseNeeded {
                changes_requested: true,
                complete: true,
                ..Default::default()
            },
        )]
        .into(),
    );
    assert!(
        !as_login(&theirs, &filters, Some("alice")),
        "Cannot borrow feedback from another author"
    );
    let a = ReviewMember {
        labels: vec!["bug".into()],
        ..member(1)
    };
    let mut mine = item(a.clone());
    let response = ResponseNeeded {
        changes_requested: false,
        unresolved_threads: 2,
        awaiting_reply: 1,
        complete: true,
    };
    mine.responses = Some([(a.url.clone(), response.clone())].into());
    assert!(as_login(&mine, &filters, Some("ALICE")));
    assert!(!as_login(&mine, &filters, None));
    assert!(!as_login(
        &mine,
        &QueueFilters {
            author: "bob".into(),
            ..filters.clone()
        },
        Some("alice")
    ));
    mine.responses = Some(
        [(
            a.url.clone(),
            ResponseNeeded {
                awaiting_reply: 0,
                ..response
            },
        )]
        .into(),
    );
    assert!(
        !as_login(&mine, &filters, Some("alice")),
        "Unresolved threads you answered last need nobody"
    );
    let closed = ReviewMember {
        state: PrState::Closed,
        merged: true,
        ..a
    };
    let mut starred = item(closed.clone());
    starred.starred_urls = Some(vec![closed.url.clone()]);
    starred.responses = Some(
        [(
            closed.url,
            ResponseNeeded {
                changes_requested: true,
                complete: true,
                ..Default::default()
            },
        )]
        .into(),
    );
    assert!(!as_login(
        &starred,
        &QueueFilters {
            starred_only: true,
            ..filters
        },
        Some("alice")
    ));
}

#[test]
fn the_briefing_filter_is_a_saved_removable_queue_filter() {
    assert_eq!(
        normalize_queue_filters(&json!({})).briefing,
        BriefingFilter::All
    );
    assert_eq!(
        normalize_queue_filters(&json!({"briefing": "paused"})).briefing,
        BriefingFilter::Paused
    );
    assert_eq!(
        normalize_queue_filters(&json!({"briefing": "cancelled"})).briefing,
        BriefingFilter::All
    );
    let filters = QueueFilters {
        briefing: BriefingFilter::Ready,
        ..d()
    };
    assert_eq!(active_queue_filter_count(&filters), 1);
    assert_eq!(
        describe_queue_filters(&filters),
        [FilterChip {
            key: "briefing",
            label: "Briefing: ready".into()
        }]
    );
    // From "briefing counts apply every other filter…": cancelled and missing briefings match only All.
    let briefed = |status: Option<BriefingStatus>| QueueItem {
        briefing: status.map(|status| Briefing {
            key: "b".into(),
            status,
            pause_reason: None,
            pause_detail: None,
            manual: None,
            updated_at: "now".into(),
            stale: false,
        }),
        ..item(member(5))
    };
    assert!(!matches(
        &briefed(Some(BriefingStatus::Cancelled)),
        &QueueFilters {
            briefing: BriefingFilter::Failed,
            ..d()
        }
    ));
    assert!(matches(&briefed(None), &d()));
}

#[test]
fn merge_filter_needs_a_known_conflict_and_lists_only_candidates_matching_the_other_filters() {
    // Not a donor case: covers `mergeFilterCandidates`, which the donor tests only through the browser.
    let a = item(member(1));
    let b = item(ReviewMember {
        author: "bob".into(),
        ..member(2)
    });
    let filters = QueueFilters {
        merge: MergeFilter::Conflicts,
        author: "alice".into(),
        ..d()
    };
    assert!(merge_filter_candidates(&[a.clone(), b.clone()], &d(), now(), None).is_empty());
    let candidates = merge_filter_candidates(&[a.clone(), b], &filters, now(), None);
    assert_eq!(
        candidates
            .iter()
            .map(|c| c.url.as_str())
            .collect::<Vec<_>>(),
        [member(1).url.as_str()]
    );
    let states: MergeStates = [(
        format!("{}@head-1", member(1).url),
        anvil_core::pr::merge_conflicts::MergeConflictState::Conflicts,
    )]
    .into();
    assert!(
        !matches_queue_filters(&a, &filters, now(), None, None),
        "Unknown state does not match"
    );
    assert!(matches_queue_filters(
        &a,
        &filters,
        now(),
        None,
        Some(&states)
    ));
}

/// overview.test.ts 322: the lane filter is saved as a word and resolved to PRs by the server.
#[test]
fn the_lane_filter_is_saved_as_a_word_resolved_to_prs_and_ignored_where_unresolved() {
    use anvil_core::ai::overview::OverviewLane;
    use std::collections::BTreeMap;
    let (a, b) = (item(member(1)), item(member(2)));
    let a_url = a.subject.members[0].url.clone();
    let filters = normalize_queue_filters(&json!({"lane": "fix", "laneUrls": [a_url]}));
    assert_eq!(filters.lane, Some(OverviewLane::Fix));
    assert_eq!(filters.lane_urls, None, "resolved PRs are never saved");
    assert_eq!(
        normalize_queue_filters(&json!({"lane": "bogus"})).lane,
        None
    );
    assert_eq!(normalize_queue_filters(&json!({})).lane, None);
    assert!(
        serde_json::to_value(normalize_queue_filters(&json!({})))
            .unwrap()
            .get("lane")
            .is_none(),
        "filters saved before the Overview stay as they were"
    );
    let lanes = |fix: Vec<String>| -> BTreeMap<OverviewLane, Vec<String>> {
        BTreeMap::from([(OverviewLane::Fix, fix), (OverviewLane::Merge, vec![])])
    };
    let resolved = with_lane_urls(&filters, Some(&lanes(vec![a_url.clone()])));
    assert!(matches(&a, &resolved));
    assert!(!matches(&b, &resolved));
    let merge = QueueFilters {
        lane: Some(OverviewLane::Merge),
        ..filters.clone()
    };
    assert!(
        !matches(&b, &with_lane_urls(&merge, Some(&lanes(vec![])))),
        "an empty lane matches nothing"
    );
    assert!(
        matches(&b, &filters),
        "without lane PRs, the lane does not narrow"
    );
    assert_eq!(with_lane_urls(&d(), None), d());
    assert_eq!(
        describe_queue_filters(&filters),
        vec![FilterChip {
            key: "lane",
            label: "Overview: Fix".into()
        }]
    );
    assert_eq!(active_queue_filter_count(&filters), 1);
}

fn briefed(n: u64, status: Option<BriefingStatus>, stale: bool, author: &str) -> QueueItem {
    QueueItem {
        briefing: status.map(|status| Briefing {
            key: "b".into(),
            status,
            pause_reason: None,
            pause_detail: None,
            manual: None,
            updated_at: "now".into(),
            stale,
        }),
        ..item(ReviewMember {
            author: author.into(),
            ..member(n)
        })
    }
}

#[test]
fn briefing_counts_cover_every_state_anvil_has() {
    use BriefingStatus::*;
    let items = [
        briefed(1, Some(Ready), false, "alice"),
        briefed(2, Some(Ready), true, "alice"),
        briefed(3, Some(Generating), false, "alice"),
        briefed(4, Some(Failed), false, "alice"),
        briefed(5, Some(Cancelled), false, "alice"),
        briefed(6, None, false, "alice"),
    ];
    assert_eq!(
        tally_briefings(&items),
        BriefingCounts {
            all: 6,
            generating: 1,
            queued: 0,
            ready: 1,
            stale: 1,
            failed: 1,
            none: 2
        }
    );
}

#[test]
fn briefing_counts_apply_every_other_filter_so_each_count_is_what_its_chip_shows() {
    use BriefingStatus::*;
    let items = [
        briefed(1, Some(Ready), false, "alice"),
        briefed(2, Some(Ready), true, "bob"),
        briefed(3, Some(Ready), true, "alice"),
        briefed(4, None, false, "alice"),
    ];
    let alice = QueueFilters {
        author: "alice".into(),
        ..d()
    };
    let counts = count_briefings(&items, &alice, now(), None, None);
    assert_eq!(
        (counts.all, counts.ready, counts.stale, counts.none),
        (3, 1, 1, 1)
    );
    // A briefing filter never changes its own counts.
    let stale_only = QueueFilters {
        briefing: BriefingFilter::Stale,
        ..alice.clone()
    };
    assert_eq!(
        count_briefings(&items, &stale_only, now(), None, None),
        counts
    );
    for (state, n) in [
        (BriefingFilter::Ready, counts.ready),
        (BriefingFilter::Stale, counts.stale),
        (BriefingFilter::None, counts.none),
    ] {
        let f = QueueFilters {
            briefing: state,
            ..alice.clone()
        };
        assert_eq!(
            items.iter().filter(|i| matches(i, &f)).count(),
            n,
            "{state:?}"
        );
    }
}

fn conflicts() -> QueueFilters {
    QueueFilters {
        merge: MergeFilter::Conflicts,
        ..d()
    }
}

fn readiness_signals(
    m: &ReviewMember,
    mergeable: &str,
    merge_state: &str,
) -> anvil_core::queue::signals::QueueSignals {
    anvil_core::queue::signals::QueueSignals {
        url: m.url.clone(),
        head_sha: m.head_sha.clone(),
        checked_at: now(),
        readiness: Some(anvil_core::queue::signals::Readiness {
            state: "OPEN".into(),
            mergeable: mergeable.into(),
            merge_state: merge_state.into(),
            base_branch: "main".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn states(
    entries: &[(
        &ReviewMember,
        anvil_core::pr::merge_conflicts::MergeConflictState,
    )],
) -> MergeStates {
    entries
        .iter()
        .map(|(m, s)| (format!("{}@{}", m.url, m.head_sha), *s))
        .collect()
}

fn request(m: &ReviewMember) -> anvil_core::queue::signals::QueueSignalRequest {
    anvil_core::queue::signals::QueueSignalRequest {
        url: m.url.clone(),
        head_sha: m.head_sha.clone(),
    }
}

/// merge-filter.test.ts: "merge filter parses, defaults to any, counts as active and has a removable chip".
#[test]
fn merge_filter_parses_defaults_to_all_counts_as_active_and_has_a_chip() {
    assert_eq!(d().merge, MergeFilter::All);
    assert_eq!(
        normalize_queue_filters(&json!(null)).merge,
        MergeFilter::All
    );
    assert_eq!(
        normalize_queue_filters(&json!({"merge": "conflicts"})).merge,
        MergeFilter::Conflicts
    );
    assert_eq!(
        normalize_queue_filters(&json!({"merge": "CONFLICTING"})).merge,
        MergeFilter::All,
        "Unknown values fall back to all"
    );
    assert_eq!(
        normalize_queue_filters(&json!({"merge": true})).merge,
        MergeFilter::All
    );
    assert_eq!(active_queue_filter_count(&d()), 0);
    assert_eq!(active_queue_filter_count(&conflicts()), 1);
    assert_eq!(
        describe_queue_filters(&conflicts()),
        [FilterChip {
            key: "merge",
            label: "Merge conflicts".into()
        }]
    );
    assert!(describe_queue_filters(&d()).is_empty());
}

/// merge-filter.test.ts: "merge fields map to conflict states, including DIRTY while mergeable is UNKNOWN".
#[test]
fn merge_filter_states_come_from_readiness_and_only_for_the_current_head() {
    use anvil_core::pr::merge_conflicts::{
        MergeConflictState as S, merge_conflict_state, merge_states,
    };
    let m = member(1);
    let state = |mergeable: &str, merge_state: &str| {
        merge_conflict_state(Some(&readiness_signals(&m, mergeable, merge_state)))
    };
    assert_eq!(state("CONFLICTING", "DIRTY"), S::Conflicts);
    assert_eq!(state("UNKNOWN", "DIRTY"), S::Conflicts);
    assert_eq!(state("CONFLICTING", "UNKNOWN"), S::Conflicts);
    assert_eq!(state("UNKNOWN", "UNKNOWN"), S::Computing);
    assert_eq!(state("MERGEABLE", "BLOCKED"), S::Clear);
    assert_eq!(state("MERGEABLE", "BEHIND"), S::Clear);
    assert_eq!(merge_conflict_state(None), S::Unchecked);
    let older = anvil_core::queue::signals::QueueSignals {
        readiness: None,
        ..readiness_signals(&m, "MERGEABLE", "CLEAN")
    };
    assert_eq!(
        merge_conflict_state(Some(&older)),
        S::Unchecked,
        "Older cache entries have no readiness"
    );
    let other = member(2);
    let stale = ReviewMember {
        head_sha: "old".into(),
        ..other.clone()
    };
    let (a, b) = (
        readiness_signals(&m, "UNKNOWN", "DIRTY"),
        readiness_signals(&stale, "CONFLICTING", "DIRTY"),
    );
    let map = merge_states(&[request(&m), request(&other)], &[&a, &b]);
    assert_eq!(map[&format!("{}@{}", m.url, m.head_sha)], S::Conflicts);
    assert_eq!(
        map[&format!("{}@{}", other.url, other.head_sha)],
        S::Unchecked,
        "A previous revision never decides the current one"
    );
}

/// merge-filter.test.ts: "a PR matches only when it reports conflicts for its current revision".
#[test]
fn merge_filter_matches_only_a_known_conflict_on_an_open_pr() {
    use anvil_core::pr::merge_conflicts::MergeConflictState as S;
    let m = member(1);
    let pr = item(m.clone());
    let at =
        |s: S| matches_queue_filters(&pr, &conflicts(), now(), None, Some(&states(&[(&m, s)])));
    assert!(at(S::Conflicts));
    assert!(!at(S::Clear));
    assert!(!at(S::Computing), "Unknown is not listed");
    assert!(!at(S::Unchecked));
    assert!(
        !matches_queue_filters(&pr, &conflicts(), now(), None, None),
        "Without loaded states nothing is known to conflict"
    );
    assert!(matches(&pr, &d()), "Off, merge state is ignored");
    let closed = ReviewMember {
        state: PrState::Closed,
        ..member(3)
    };
    let filters = QueueFilters {
        starred_only: true,
        ..conflicts()
    };
    let mut closed_item = item(closed.clone());
    // Starred, so the starred-only filter lists it and the merge clause is what decides.
    closed_item.starred_urls = Some(vec![closed.url.clone()]);
    assert!(
        !matches_queue_filters(
            &closed_item,
            &filters,
            now(),
            None,
            Some(&states(&[(&closed, S::Conflicts)]))
        ),
        "A closed PR has nothing to merge"
    );
}

/// merge-filter.test.ts: "unknown PRs are counted, not listed, and briefing counts use the same states as the list".
#[test]
fn merge_filter_counts_unknown_prs_without_listing_them() {
    use anvil_core::pr::merge_conflicts::{MergeConflictState as S, count_unsettled};
    let (a, b, c, e) = (member(1), member(2), member(3), member(4));
    let items: Vec<QueueItem> = [&a, &b, &c, &e]
        .iter()
        .map(|m| item((*m).clone()))
        .collect();
    let merge = states(&[(&a, S::Conflicts), (&b, S::Conflicts), (&c, S::Computing)]);
    let requests: Vec<_> = [&a, &b, &c, &e].iter().map(|m| request(m)).collect();
    assert_eq!(count_unsettled(&requests, Some(&merge)), (1, 1));
    let listed = items
        .iter()
        .filter(|i| matches_queue_filters(i, &conflicts(), now(), None, Some(&merge)))
        .count();
    assert_eq!(listed, 2);
    assert_eq!(
        count_briefings(&items, &conflicts(), now(), None, Some(&merge)).all,
        2,
        "Briefing counts use the same states as the list"
    );
}

/// merge-filter.test.ts: "saved views keep the merge filter through storage".
#[test]
fn merge_filter_is_kept_by_a_saved_view() {
    use anvil_core::queue::saved_views::*;
    let mut id = 0;
    let mut next = || {
        id += 1;
        id.to_string()
    };
    let state = normalize_views(
        &json!(null),
        Some(&json!({"merge": "conflicts", "author": "alice"})),
    );
    let state = apply_view_action(
        &state,
        &QueueViewAction::Create {
            name: "Conflicts".into(),
        },
        &mut next,
    )
    .unwrap();
    let restored = normalize_views(&serde_json::to_value(&state).unwrap(), None);
    assert_eq!(active_view_filters(&restored).merge, MergeFilter::Conflicts);
    assert_eq!(restored.views[0].filters.merge, MergeFilter::Conflicts);
    assert!(!view_is_modified(&restored.views[0], None));
    let legacy = normalize_views(
        &json!({"views": [{"id": "old", "name": "Old", "filters": {"author": "bob"}}], "activeId": "old"}),
        None,
    );
    assert_eq!(
        active_view_filters(&legacy).merge,
        MergeFilter::All,
        "Views saved before the filter existed keep showing every PR"
    );
}

/// Every filter set, with a sort and grouping that are not filters.
fn every_filter() -> QueueFilters {
    use anvil_core::ai::overview::OverviewLane;
    QueueFilters {
        group_by: GroupBy::Repository,
        starred_only: true,
        read_status: ReadStatus::Unread,
        involvement: Involvement::Review,
        query: "retry".into(),
        repo: "owner/repo".into(),
        repos: Some(vec!["owner/repo".into()]),
        author: "ana".into(),
        target_branch: "main".into(),
        status: PrStatusFilter::Draft,
        created_within: 7,
        updated_within: 14,
        labels: PrLabelFilter {
            names: vec!["bug".into()],
            ..Default::default()
        },
        kind: KindFilter::Pr,
        explanation: ExplanationFilter::Ready,
        attention: AttentionFilter::Requested,
        briefing: BriefingFilter::Ready,
        merge: MergeFilter::Conflicts,
        lane: Some(OverviewLane::Fix),
        ..Default::default()
    }
}

#[test]
fn clearing_a_chip_clears_only_its_filter() {
    let f = every_filter();
    let chips = describe_queue_filters(&f);
    assert_eq!(chips.len(), active_queue_filter_count(&f));
    for chip in &chips {
        let left: Vec<_> = describe_queue_filters(&clear_queue_filter(&f, chip.key))
            .into_iter()
            .map(|c| c.key)
            .collect();
        let expected: Vec<_> = chips
            .iter()
            .map(|c| c.key)
            .filter(|k| k != &chip.key)
            .collect();
        assert_eq!(left, expected, "clearing {}", chip.key);
    }
}

#[test]
fn clearing_every_filter_keeps_the_sort_and_grouping() {
    let cleared = clear_queue_filter(&every_filter(), "");
    assert_eq!(active_queue_filter_count(&cleared), 0);
    assert_eq!(cleared.group_by, GroupBy::Repository);
    assert_eq!(clear_queue_filter(&every_filter(), "nope"), every_filter());
}
