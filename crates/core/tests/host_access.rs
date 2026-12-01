//! Ported from the donor's auth test, access-message cases (tests/<host>-auth.test.ts, lines 242–245),
//! reworded for Forgejo, plus the Forgejo-only missing-scope case.

use anvil_core::host_access::{HostFailure, access_message};

#[test]
fn not_found_names_the_repository_and_both_causes() {
    let m = access_message(&HostFailure::NotFound, Some("o/private"));
    assert!(m.contains("o/private"), "{m}");
    let m = access_message(&HostFailure::NotFound, None);
    assert!(
        m.contains("no longer exist") && m.contains("may not have access"),
        "{m}"
    );
}

#[test]
fn forbidden_is_not_worded_as_not_found() {
    let m = access_message(
        &HostFailure::Forbidden {
            missing_scope: false,
        },
        None,
    );
    assert!(!m.contains("no longer exist") && !m.contains("404"), "{m}");
    assert!(m.contains("denied"), "{m}");
}

#[test]
fn unauthorized_says_expired_or_invalid() {
    let m = access_message(&HostFailure::Unauthorized, None);
    assert!(m.contains("expired") || m.contains("invalid"), "{m}");
}

#[test]
fn missing_scope_asks_for_scope_all() {
    let m = access_message(
        &HostFailure::Forbidden {
            missing_scope: true,
        },
        None,
    );
    assert!(m.contains("scope all"), "{m}");
}

#[test]
fn network_and_other_failures_ask_to_retry() {
    for f in [
        HostFailure::Network,
        HostFailure::Other(500),
        HostFailure::Other(0),
    ] {
        let m = access_message(&f, None);
        assert!(m.contains("try again"), "{m}");
    }
}
