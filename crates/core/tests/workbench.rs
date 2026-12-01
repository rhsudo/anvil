//! Ported from the donor's `tests/workbench.test.ts`: the fingerprint and attention cases (121, 247, 255, 270).
//!
//! Dropped (stacks, explanations or archives, not in G2a): 88, 98, 102, 110, 141, 155, 169, 186, 193, 204, 217, and
//! "in a stack, each PR is updated since your own latest review of it" (286). The rest of the file is G7.

use std::collections::BTreeMap;

use anvil_core::workbench::*;

fn member(n: u64) -> ReviewMember {
    let repo = "owner/repo".to_string();
    ReviewMember {
        number: n,
        url: format!("https://forgejo.example/{repo}/pulls/{n}"),
        head_repo: Some(repo.clone()),
        base_repo: Some(repo.clone()),
        repo,
        title: format!("Change {n}"),
        description: "Intent".into(),
        author: "reviewer".into(),
        role: Role::ReviewRequested,
        base_branch: "main".into(),
        head_branch: format!("branch-{n}"),
        base_sha: "base".into(),
        head_sha: format!("sha-{n}"),
        created_at: "2026-10-20".into(),
        updated_at: "2026-10-22".into(),
        mergeable: Some(true),
        requested_reviewers: vec!["reviewer".into()],
        ..Default::default()
    }
}

fn saved_at(m: ReviewMember, captured_at: &str) -> ReviewSnapshot {
    snapshot(&ReviewSubject::single(m), captured_at)
}

fn moved(m: ReviewMember, head: &str) -> ReviewMember {
    ReviewMember {
        head_sha: head.into(),
        ..m
    }
}

fn on_host(reviews: Vec<(String, OwnReview)>) -> impl Fn(&ReviewMember) -> Option<OwnReview> {
    let map: BTreeMap<_, _> = reviews.into_iter().collect();
    move |m| map.get(&m.url).cloned()
}

fn own(at: &str, head: Option<&str>, committed: Option<&str>) -> OwnReview {
    OwnReview {
        submitted_at: at.into(),
        head_sha: head.map(Into::into),
        head_committed_at: committed.map(Into::into),
    }
}

fn since(url: &str, from: Option<&str>) -> BTreeMap<String, Since> {
    [(
        url.to_string(),
        Since {
            from: from.map(Into::into),
        },
    )]
    .into()
}

#[test]
fn base_only_changes_and_descriptions_invalidate_the_snapshot() {
    let saved = saved_at(member(1), "2026-10-22T00:00:00Z");
    let with = |m: ReviewMember| ReviewSubject::single(m);
    assert_ne!(
        fingerprint(&with(ReviewMember {
            base_sha: "new-base".into(),
            ..member(1)
        })),
        saved.fingerprint
    );
    assert_ne!(
        fingerprint(&with(ReviewMember {
            description: "New intent".into(),
            ..member(1)
        })),
        saved.fingerprint
    );
    assert_eq!(
        fingerprint(&with(ReviewMember {
            updated_at: "later".into(),
            ..member(1)
        })),
        saved.fingerprint
    );
    let rebased = with(ReviewMember {
        base_sha: "new-base".into(),
        ..member(1)
    });
    let updated = updated_since_review(&rebased, Some(&saved), None);
    assert_eq!(attention_for(&rebased, &updated), Attention::Updated);
}

#[test]
fn an_approval_on_the_host_at_the_current_head_clears_updated_from_an_older_anvil_review() {
    let review = saved_at(member(1), "2026-11-10T09:00:00Z");
    let subject = ReviewSubject::single(moved(member(1), "sha-merge"));
    assert_eq!(
        updated_since_review(&subject, Some(&review), None)
            .into_keys()
            .collect::<Vec<_>>(),
        vec![member(1).url],
        "Without the host review, as before"
    );
    let host = on_host(vec![(
        member(1).url,
        own("2026-11-19T12:47:19Z", Some("sha-merge"), None),
    )]);
    let since_ = updated_since_review(&subject, Some(&review), Some(&host));
    assert!(since_.is_empty());
    assert_eq!(attention_for(&subject, &since_), Attention::Requested);
}

#[test]
fn an_approval_at_an_older_head_keeps_updated_counting_from_that_commit() {
    let subject = ReviewSubject::single(moved(member(1), "sha-new"));
    let url = member(1).url;
    let host = on_host(vec![(
        url.clone(),
        own("2026-11-19T12:47:19Z", Some("sha-approved"), None),
    )]);
    assert_eq!(
        updated_since_review(&subject, None, Some(&host)),
        since(&url, Some("sha-approved"))
    );
    // Newer than an older Anvil review too: the count starts at the approval.
    let review = saved_at(member(1), "2026-11-10T09:00:00Z");
    assert_eq!(
        updated_since_review(&subject, Some(&review), Some(&host)),
        since(&url, Some("sha-approved"))
    );
    // A review whose commit is unknown is current when submitted after the head was committed.
    let unknown = |committed: Option<&str>| {
        on_host(vec![(
            url.clone(),
            own("2026-11-19T12:47:19Z", None, committed),
        )])
    };
    assert!(
        updated_since_review(&subject, None, Some(&unknown(Some("2026-11-16T08:59:59Z"))))
            .is_empty()
    );
    assert_eq!(
        updated_since_review(&subject, None, Some(&unknown(Some("2026-11-19T13:00:00Z")))),
        since(&url, None)
    );
    assert_eq!(
        updated_since_review(&subject, None, Some(&unknown(None))),
        since(&url, None)
    );
}

#[test]
fn an_anvil_review_newer_than_the_host_review_decides_as_before() {
    let review = saved_at(member(1), "2026-11-20T09:00:00Z");
    let url = member(1).url;
    // The host's older approval was at the current head; the Anvil review still sees the description change.
    let host = on_host(vec![(
        url.clone(),
        own("2026-11-19T12:47:19Z", Some("sha-1"), None),
    )]);
    let edited = ReviewSubject::single(ReviewMember {
        description: "New intent".into(),
        ..member(1)
    });
    assert_eq!(
        updated_since_review(&edited, Some(&review), Some(&host)),
        since(&url, Some("sha-1"))
    );
    let pushed = ReviewSubject::single(moved(member(1), "sha-new"));
    assert_eq!(
        updated_since_review(&pushed, Some(&review), Some(&host)),
        since(&url, Some("sha-1"))
    );
    // Unchanged since the Anvil review: not updated, whatever the older host review was on.
    let same = ReviewSubject::single(member(1));
    let older = on_host(vec![(
        url.clone(),
        own("2026-11-19T12:47:19Z", Some("sha-0"), None),
    )]);
    assert!(updated_since_review(&same, Some(&review), Some(&older)).is_empty());
    // No host review at all: exactly the fingerprint, as before.
    for subject in [&edited, &pushed, &same] {
        assert_eq!(
            !updated_since_review(subject, Some(&review), None).is_empty(),
            review.fingerprint != fingerprint(subject)
        );
    }
}
