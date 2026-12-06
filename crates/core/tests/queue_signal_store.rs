//! Ported from the donor's `tests/queue-signal-store.test.ts`.
//!
//! Dropped: "stamp changes only for the published member" (31) tests the renderer's render stamp and event target,
//! which the port does not have (the server publishes whole snapshots). Accounts are separate caches, so "another
//! account reads nothing" holds by construction.

use anvil_core::queue::signal_store::SignalCache;
use anvil_core::queue::signals::{QueueSignalRequest, QueueSignals};

fn pr(n: u32, head: Option<&str>) -> QueueSignalRequest {
    QueueSignalRequest {
        url: format!("https://forgejo.example/owner/repo/pulls/{n}"),
        head_sha: head.map_or(format!("head-{n}"), Into::into),
    }
}

fn signal(n: u32, checked_at: i64) -> QueueSignals {
    let r = pr(n, None);
    QueueSignals {
        url: r.url,
        head_sha: r.head_sha,
        checked_at,
        checks: serde_json::from_value(serde_json::json!({"state":"success","passed":1,"total":1}))
            .unwrap(),
        ..Default::default()
    }
}

#[test]
fn published_signals_are_readable_for_the_same_head_sha() {
    let mut cache = SignalCache::default();
    cache.publish([signal(1, 100)]);
    assert_eq!(cache.values(&[pr(1, None)]), vec![&signal(1, 100)]);
}

#[test]
fn a_different_head_sha_reads_nothing() {
    let mut cache = SignalCache::default();
    cache.publish([signal(1, 100)]);
    assert!(cache.values(&[pr(1, Some("force-pushed"))]).is_empty());
    assert!(
        SignalCache::default().values(&[pr(1, None)]).is_empty(),
        "Another account reads nothing"
    );
}

#[test]
fn older_checked_at_never_replaces_newer() {
    let mut cache = SignalCache::default();
    cache.publish([signal(1, 200)]);
    cache.publish([QueueSignals {
        comments: 9,
        ..signal(1, 100)
    }]);
    assert_eq!(cache.values(&[pr(1, None)]), vec![&signal(1, 200)]);
}
