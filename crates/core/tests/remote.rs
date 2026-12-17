use anvil_core::local::remote::{git_reason, redacted, shown_url};

#[test]
fn shown_url_drops_userinfo() {
    assert_eq!(
        shown_url("https://u:sekrit@host.example/o/r.git"),
        "https://host.example/o/r.git"
    );
    assert_eq!(
        shown_url("ssh://git@host.example:22/o/r.git"),
        "ssh://host.example:22/o/r.git"
    );
}

#[test]
fn shown_url_keeps_scp_and_paths() {
    assert_eq!(
        shown_url("git@host.example:o/r.git"),
        "git@host.example:o/r.git"
    );
    assert_eq!(shown_url("/srv/git/r.git"), "/srv/git/r.git");
    assert_eq!(
        shown_url("https://host.example/o/r.git"),
        "https://host.example/o/r.git"
    );
}

#[test]
fn redacted_drops_every_userinfo() {
    let text = "fatal: https://a:b@one.example/x and http://tok@two.example/y failed";
    assert_eq!(
        redacted(text),
        "fatal: https://one.example/x and http://two.example/y failed"
    );
}

#[test]
fn git_reason_skips_the_to_line() {
    let stderr = "To /tmp/remote.git\n ! [rejected]        main -> main (non-fast-forward)\nerror: failed to push some refs\n";
    assert_eq!(
        git_reason(stderr),
        " ! [rejected]        main -> main (non-fast-forward)"
    );
}

#[test]
fn git_reason_never_shows_a_token() {
    let stderr =
        "fatal: unable to access 'https://u:sekrit@host.example/x.git/': Could not resolve host\n";
    let reason = git_reason(stderr);
    assert!(!reason.contains("sekrit"), "{reason}");
    assert!(reason.contains("Could not resolve host"), "{reason}");
}
