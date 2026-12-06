//! Local work (G14), ported from the donor's `tests/local-work.test.ts`: the worktree list and status parsers, unpushed
//! counts, labels, activity and the list order. Not ported: hiding worktrees, `reposWithoutClone`, the service's
//! refresh coalescing, limiter and dispose (the server reads on request), fork/upstream remotes and fetch details
//! (the server tests cover what G14 keeps of the service).

use anvil_core::local::work::*;

#[test]
fn parses_git_worktree_list_porcelain_with_and_without_z() {
    let text = [
        "worktree /repo",
        &format!("HEAD {}", "1".repeat(40)),
        "branch refs/heads/main",
        "",
        "worktree /repo-wt/feature",
        &format!("HEAD {}", "2".repeat(40)),
        "branch refs/heads/feature/one",
        "locked",
        "",
        "worktree /tmp/agent",
        &format!("HEAD {}", "3".repeat(40)),
        "detached",
        "prunable gitdir file points to non-existent location",
        "",
        "worktree /bare.git",
        "bare",
        "",
    ]
    .join("\n");
    let expected = vec![
        WorktreeListEntry {
            path: "/repo".into(),
            head: Some("1".repeat(40)),
            branch: Some("main".into()),
            ..Default::default()
        },
        WorktreeListEntry {
            path: "/repo-wt/feature".into(),
            head: Some("2".repeat(40)),
            branch: Some("feature/one".into()),
            locked: Some("".into()),
            ..Default::default()
        },
        WorktreeListEntry {
            path: "/tmp/agent".into(),
            head: Some("3".repeat(40)),
            detached: true,
            prunable: Some("gitdir file points to non-existent location".into()),
            ..Default::default()
        },
        WorktreeListEntry {
            path: "/bare.git".into(),
            bare: true,
            ..Default::default()
        },
    ];
    assert_eq!(parse_worktree_list(&text), expected);
    assert_eq!(parse_worktree_list(&text.replace('\n', "\0")), expected);
}

#[test]
fn parses_git_status_porcelain_v2_branch_z() {
    let output = [
        &format!("# branch.oid {}", "4".repeat(40)),
        "# branch.head feature",
        "# branch.upstream origin/feature",
        "# branch.ab +3 -1",
        "1 .M N... 100644 100644 100644 aaaaaaa aaaaaaa src/a.ts",
        "2 R. N... 100644 100644 100644 bbbbbbb bbbbbbb R100 src/new name.ts",
        "src/old name.ts",
        "u UU N... 100644 100644 100644 100644 c c c src/conflict.ts",
        "? notes.md",
        "? scratch/",
        "! ignored.log",
        "",
    ]
    .join("\0");
    assert_eq!(
        parse_status(&output),
        WorktreeStatus {
            oid: Some("4".repeat(40)),
            branch: Some("feature".into()),
            upstream: Some("origin/feature".into()),
            ahead: Some(3),
            behind: Some(1),
            changed: 3,
            untracked: 2,
            conflicted: 1,
        }
    );
    assert_eq!(
        parse_status("# branch.oid (initial)\0# branch.head (detached)\0"),
        WorktreeStatus::default()
    );
    assert_eq!(parse_left_right("2\t5\n"), Some((2, 5)));
    assert_eq!(parse_left_right(""), None);
}

fn wt(path: &str) -> LocalWorktree {
    LocalWorktree {
        path: path.into(),
        ..Default::default()
    }
}

fn status(changed: u32, untracked: u32) -> Option<WorktreeStatus> {
    Some(WorktreeStatus {
        changed,
        untracked,
        ..Default::default()
    })
}

fn base(ahead: u32, behind: u32) -> Option<BaseCount> {
    Some(BaseCount {
        base_ref: "origin/main".into(),
        ahead,
        behind,
    })
}

#[test]
fn unpushed_counts_against_the_upstream_or_the_base_for_a_branch_never_pushed() {
    let pushed = LocalWorktree {
        status: Some(WorktreeStatus {
            upstream: Some("origin/a".into()),
            ahead: Some(2),
            behind: Some(0),
            ..Default::default()
        }),
        base: base(9, 0),
        ..wt("/a")
    };
    let local = LocalWorktree {
        status: status(0, 0),
        base: base(4, 1),
        ..wt("/b")
    };
    assert_eq!(unpushed_count(&pushed), Some(2));
    assert_eq!(unpushed_count(&local), Some(4));
    assert_eq!(
        unpushed_count(&LocalWorktree {
            status: status(0, 0),
            ..wt("/c")
        }),
        None
    );
    let d = LocalWorktree {
        status: status(1, 1),
        base: base(3, 0),
        ..wt("/d")
    };
    assert_eq!(worktree_summary(&d), "3 unpushed · 2 uncommitted");
    let e = LocalWorktree {
        status: Some(WorktreeStatus {
            upstream: Some("o/e".into()),
            ahead: Some(0),
            behind: Some(2),
            ..Default::default()
        }),
        ..wt("/e")
    };
    assert_eq!(worktree_summary(&e), "");
    assert!(is_active(&LocalWorktree {
        error: Some("Git took too long to answer.".into()),
        ..wt("/f")
    }));
    let detached = LocalWorktree {
        detached: true,
        head: Some("abcdef0123".into()),
        ..wt("/x/agent-7")
    };
    assert_eq!(worktree_label(&detached), "agent-7");
    assert_eq!(worktree_states(&detached), ["detached"]);
    assert_eq!(
        worktree_label(&LocalWorktree {
            branch: Some("feature/x".into()),
            ..wt("/x/feature")
        }),
        "feature/x"
    );
}

#[test]
fn an_upstream_deleted_on_the_remote_counts_unpushed_against_the_base() {
    let gone = LocalWorktree {
        status: Some(WorktreeStatus {
            upstream: Some("origin/g".into()),
            ..Default::default()
        }),
        base: base(4, 0),
        ..wt("/g")
    };
    assert_eq!(unpushed_count(&gone), Some(4));
}

#[test]
fn lists_worktrees_by_recent_activity_five_at_a_time_detached_folded_ignored_left_out() {
    let at = |m: i64| 1_796_000_000_000 + m * 60_000;
    let with = |path: &str,
                branch: Option<&str>,
                s: Option<WorktreeStatus>,
                activity: Option<i64>| LocalWorktree {
        branch: branch.map(Into::into),
        status: s,
        activity,
        ..wt(path)
    };
    let list = vec![
        LocalWorktree {
            main: true,
            ..with("/src/r", Some("main"), status(0, 0), Some(at(1)))
        },
        with("/src/r-wt/zeta", Some("zeta"), status(1, 0), Some(at(9))),
        LocalWorktree {
            base: base(2, 0),
            ..with("/src/r-wt/alpha", Some("alpha"), status(0, 0), Some(at(5)))
        },
        with("/src/r-wt/old", Some("old"), status(0, 0), None),
        LocalWorktree {
            prunable: Some("".into()),
            ..with("/src/r-wt/gone", Some("gone"), None, None)
        },
        LocalWorktree {
            detached: true,
            ..with("/src/r-wt/agent", None, status(0, 3), Some(at(30)))
        },
        LocalWorktree {
            ignored: true,
            ..with("/src/r/.worktrees/x", Some("x"), status(0, 0), Some(at(50)))
        },
        with("/src/r-wt/b", Some("b"), status(0, 0), Some(at(3))),
        with("/src/r-wt/c", Some("c"), status(0, 0), Some(at(2))),
        // Same time as c: work in progress first.
        with("/src/r-wt/d", Some("d"), status(1, 0), Some(at(2))),
    ];
    let paths = |ws: &[LocalWorktree]| ws.iter().map(|w| w.path.clone()).collect::<Vec<_>>();
    let r = list_worktrees(&list, "/src/r", None, false, RECENT_WORKTREES);
    assert_eq!(
        paths(&r.recent),
        [
            "/src/r-wt/zeta",
            "/src/r-wt/alpha",
            "/src/r-wt/b",
            "/src/r-wt/d",
            "/src/r-wt/c"
        ]
    );
    assert_eq!(
        paths(&r.more),
        ["/src/r-wt/agent", "/src/r", "/src/r-wt/old"],
        "detached always folds"
    );
    assert_eq!(r.ignored, 1);
    let shown = list_worktrees(&list, "/src/r", None, true, RECENT_WORKTREES);
    assert_eq!(shown.ignored, 0);
    assert_eq!(shown.recent[0].path, "/src/r/.worktrees/x");
    // The open worktree always shows, even detached or ignored.
    for open in ["/src/r-wt/agent", "/src/r/.worktrees/x"] {
        let l = list_worktrees(&list, "/src/r", Some(open), false, RECENT_WORKTREES);
        assert!(l.recent.iter().any(|w| w.path == open), "{open}");
    }
}

#[test]
fn activity_is_the_latest_known_time_from_status_paths_capped_at_50() {
    assert_eq!(
        last_activity(Some(10), Some(30), &[Some(20), None]),
        Some(30)
    );
    assert_eq!(last_activity(Some(10), None, &[Some(50)]), Some(50));
    assert_eq!(last_activity(None, None, &[None]), None);
    let b = "b".repeat(40);
    let c = "c".repeat(40);
    let s = [
        format!("# branch.oid {}", "a".repeat(40)),
        format!("1 .M N... 100644 100644 100644 {b} {b} src/a b.ts"),
        format!("2 R. N... 100644 100644 100644 {c} {c} R100 new.ts"),
        "old.ts".into(),
        "? notes/".into(),
        "".into(),
    ]
    .join("\0");
    assert_eq!(status_paths(&s, 50), ["src/a b.ts", "new.ts", "notes/"]);
    let many: Vec<String> = (0..80).map(|i| format!("? f{i}")).collect();
    assert_eq!(status_paths(&many.join("\0"), 50).len(), 50);
}

#[test]
fn an_ai_reviews_checkout_says_so() {
    assert_eq!(
        worktree_folder_label(
            "/private/var/folders/nn/T/anvil-review-anvil-32-1a2b3c/checkout",
            "/Users/me/anvil"
        ),
        "AI review of anvil-32 (removed when the review ends)"
    );
}

#[test]
fn rows_go_by_folder_relative_to_the_checkouts_parent_folder() {
    assert_eq!(
        worktree_folder_label("/Users/me/anvil", "/Users/me/anvil"),
        "anvil"
    );
    assert_eq!(
        worktree_folder_label("/Users/me/anvil-wt/local-work", "/Users/me/anvil"),
        "anvil-wt/local-work"
    );
    assert_eq!(
        worktree_folder_label("/Users/me/anvil/.worktrees/a", "/Users/me/anvil/"),
        "anvil/.worktrees/a"
    );
    assert_eq!(
        worktree_folder_label("/private/tmp/agent-7f3a", "/Users/me/anvil"),
        "/private/tmp/agent-7f3a"
    );
}

#[test]
fn a_remote_url_names_its_host_and_repository() {
    // G14b: a Forgejo PR is reviewed in a checkout whose remote points at its repository.
    use anvil_core::local::work::remote_repo;
    let r = |u: &str| remote_repo(u).map(|(h, p)| format!("{h} {p}"));
    assert_eq!(
        r("git@git.example.ts.net:rh/anvil.git").as_deref(),
        Some("git.example.ts.net rh/anvil")
    );
    assert_eq!(
        r("ssh://git@git.example.ts.net:2222/rh/anvil.git").as_deref(),
        Some("git.example.ts.net rh/anvil")
    );
    assert_eq!(
        r("https://git.example.ts.net/rh/anvil").as_deref(),
        Some("git.example.ts.net rh/anvil")
    );
    assert_eq!(
        r("https://user@forge.example:3000/sub/rh/anvil.git/").as_deref(),
        Some("forge.example sub/rh/anvil")
    );
    assert_eq!(r("/srv/git/anvil.git"), None, "a local path has no host");
    assert_eq!(r(""), None);
}
