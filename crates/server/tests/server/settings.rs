//! `ChangeSetting`: one setting at a time, so a page left open elsewhere never puts an old value back.

use std::time::Duration;

use serde_json::{Value, json};

use crate::support::{Anvil, anvil, clock, idle, start};

async fn fresh() -> (Anvil, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (anvil(&dir.path().join("a.db"), clock(0).0).await, dir)
}

async fn stored(a: &Anvil) -> Value {
    a.call("SettingsService/GetSettings", json!({})).await["settings"].clone()
}

async fn change(a: &Anvil, change: Value) -> Value {
    a.call("SettingsService/ChangeSetting", change).await
}

/// Changes a setting and answers with every setting after it.
async fn saved(a: &Anvil, what: Value) -> Value {
    let r = change(a, what.clone()).await;
    assert!(r["saved"].is_object(), "{what}: {r}");
    r["saved"].clone()
}

fn agent(kind: &str, model: &str) -> Value {
    json!({ "kind": kind, "model": model })
}

#[tokio::test]
async fn each_change_leaves_every_other_setting_as_it_was() {
    let (a, _dir) = fresh().await;
    let claude = agent("AGENT_KIND_CLAUDE", "opus");
    let changes = [
        (
            json!({ "forgejoAddress": { "url": "https://forge.example/" } }),
            "/forgejoBaseUrl",
            json!("https://forge.example"),
        ),
        (
            json!({ "watchedRepos": { "repos": ["rh/anvil", " RH/Anvil ", ""] } }),
            "/watchedRepos",
            json!(["rh/anvil"]),
        ),
        (
            json!({ "prInactivityDays": 7 }),
            "/prInactivityDays",
            json!(7),
        ),
        (json!({ "jobLogDays": 8 }), "/jobLogs/maxAgeDays", json!(8)),
        (json!({ "jobLogMb": 9 }), "/jobLogs/maxTotalMb", json!(9)),
        (
            json!({ "ai": { "model": "local/fast", "thinking": "high" } }),
            "/ai",
            json!({ "model": "local/fast", "thinking": "high" }),
        ),
        (
            json!({ "briefings": { "model": "local/brief" } }),
            "/briefings",
            json!({ "model": "local/brief" }),
        ),
        (json!({ "pairSearches": 4 }), "/pair/maxSearches", json!(4)),
        (json!({ "pairFetches": 5 }), "/pair/maxFetches", json!(5)),
        (
            json!({ "pair": { "model": "local/pair", "thinking": "low" } }),
            "/pair/model",
            json!("local/pair"),
        ),
        (json!({ "modelCalls": 2 }), "/modelCalls/atOnce", json!(2)),
        (
            json!({ "reviewMinutes": 60 }),
            "/reviewLimit/minutes",
            json!(60),
        ),
        (
            json!({ "stallMinutes": 6 }),
            "/stallLimit/minutes",
            json!(6),
        ),
        (
            json!({ "reviewSession": claude }),
            "/reviewSession",
            claude.clone(),
        ),
        (
            json!({ "claudeCommand": "claude --x" }),
            "/terminals/claudeCommand",
            json!("claude --x"),
        ),
        (
            json!({ "piCommand": "pi --y" }),
            "/terminals/piCommand",
            json!("pi --y"),
        ),
        (
            json!({ "agents": { "agents": { "agents": [claude], "contact": "AGENT_KIND_PI" } } }),
            "/agents",
            json!({ "agents": [claude], "contact": "AGENT_KIND_PI" }),
        ),
        (
            json!({ "language": { "language": "rust" } }),
            "/codeIntelligence/disabledLanguages",
            json!(["rust"]),
        ),
        // proto3 JSON leaves `false` out.
        (
            json!({ "wholeFunction": false }),
            "/codeIntelligence",
            json!({ "enabled": true, "disabledLanguages": ["rust"] }),
        ),
        (
            json!({ "codeStructure": false }),
            "/codeIntelligence",
            json!({ "disabledLanguages": ["rust"] }),
        ),
        (
            json!({ "star": { "paths": ["/a"], "on": true } }),
            "/starredRepos",
            json!(["/a"]),
        ),
    ];
    // Each one's part is the only difference it makes: with it put back, the settings read as before.
    for (what, at, want) in changes {
        let mut before = stored(&a).await;
        let after = saved(&a, what.clone()).await;
        assert_eq!(after.pointer(at), Some(&want), "{what}");
        assert_eq!(stored(&a).await, after, "{what}");
        let mut rest = after;
        let part = at.split('/').nth(1).unwrap();
        for s in [&mut before, &mut rest] {
            s.as_object_mut().unwrap().remove(part);
        }
        assert_eq!(rest, before, "{what}");
    }
    let end = stored(&a).await;
    assert_eq!(end["jobLogs"], json!({ "maxAgeDays": 8, "maxTotalMb": 9 }));
    assert_eq!(
        end["pair"],
        json!({ "model": "local/pair", "thinking": "low", "maxSearches": 4, "maxFetches": 5 })
    );
    assert_eq!(
        end["terminals"],
        json!({ "claudeCommand": "claude --x", "piCommand": "pi --y" })
    );
    let on = saved(
        &a,
        json!({ "language": { "language": "rust", "on": true } }),
    )
    .await;
    assert_eq!(on["codeIntelligence"], json!({}));
}

#[tokio::test]
async fn two_stale_pages_both_stand_but_never_over_each_others_agents() {
    let (a, _dir) = fresh().await;
    // Both pages read the settings before either changed one.
    let was = stored(&a).await["agents"].clone();
    saved(&a, json!({ "watchedRepos": { "repos": ["rh/anvil"] } })).await;
    saved(&a, json!({ "prInactivityDays": 3 })).await;
    let both = stored(&a).await;
    assert_eq!(both["watchedRepos"], json!(["rh/anvil"]));
    assert_eq!(both["prInactivityDays"], 3);

    let first = json!({ "agents": [agent("AGENT_KIND_CLAUDE", "opus")], "contact": "AGENT_KIND_CLAUDE", "contactDecides": true });
    let second = json!({ "agents": [agent("AGENT_KIND_PI", "local/fast")] });
    saved(&a, json!({ "agents": { "agents": first, "was": was } })).await;
    let r = change(&a, json!({ "agents": { "agents": second, "was": was } })).await;
    assert_eq!(r, json!({ "agentsChanged": first }));
    assert_eq!(stored(&a).await["agents"], first);
    // With the list it was shown, the page's next change stands.
    let after = saved(&a, json!({ "agents": { "agents": second, "was": first } })).await;
    assert_eq!(after["agents"], second);
}

#[tokio::test]
async fn a_refused_change_says_why_and_saves_nothing() {
    let (a, _dir) = fresh().await;
    let before = stored(&a).await;
    for (what, why) in [
        (
            json!({ "forgejoAddress": { "url": "ftp://forge.example" } }),
            "must start with http",
        ),
        (
            json!({ "watchedRepos": { "repos": ["rh/anvil", "nonsense"] } }),
            "nonsense",
        ),
        (json!({ "prInactivityDays": 36501 }), "at most 36500"),
        (json!({ "modelCalls": 9 }), "at most 8"),
        (json!({ "reviewMinutes": 1441 }), "at most 1440"),
        (json!({ "stallMinutes": 1441 }), "at most 1440"),
        (json!({ "pairSearches": 21 }), "at most 20"),
        (json!({ "pairFetches": 21 }), "at most 20"),
        (json!({ "claudeCommand": "claude 'x" }), "claude 'x"),
        (json!({ "piCommand": "pi 'x" }), "pi 'x"),
        (
            json!({ "agents": { "agents": { "agents": [{ "model": "opus" }] } } }),
            "needs a CLI",
        ),
        (json!({ "language": { "language": "cobol" } }), "cobol"),
    ] {
        let r = change(&a, what.clone()).await;
        let refused = r["refused"].as_str().unwrap_or_default();
        assert!(refused.contains(why), "{what}: {r}");
        assert_eq!(stored(&a).await, before, "{what}");
    }
    a.refused("SettingsService/ChangeSetting", json!({})).await;
}

#[tokio::test]
async fn a_new_forgejo_address_is_refused_while_signed_in_unless_it_may_sign_out() {
    let (a, _dir) = fresh().await;
    let (forge, _shared) = start().await;
    a.sign_in(&forge).await;
    let has_token =
        async || a.call("AuthService/GetAuth", json!({})).await["status"]["hasToken"] == true;
    assert!(has_token().await);

    // The same address, written another way, is no change.
    saved(
        &a,
        json!({ "forgejoAddress": { "url": format!(" {forge}/ ") } }),
    )
    .await;
    assert!(has_token().await);

    let other = "https://other.example";
    let r = change(&a, json!({ "forgejoAddress": { "url": other } })).await;
    assert!(
        r["refused"].as_str().unwrap().contains("signs you out"),
        "{r}"
    );
    assert_eq!(stored(&a).await["forgejoBaseUrl"], json!(forge));
    assert!(has_token().await);

    saved(
        &a,
        json!({ "forgejoAddress": { "url": other, "signOut": true } }),
    )
    .await;
    assert_eq!(stored(&a).await["forgejoBaseUrl"], other);
    assert!(!has_token().await);
}

#[tokio::test]
async fn only_a_forgejo_setting_syncs_the_queue_again() {
    let (a, _dir) = fresh().await;
    let (forge, shared) = start().await;
    a.sign_in(&forge).await;
    a.snapshot(idle).await;
    // Every sync asks Forgejo for the open PRs. The ones the sign-in started end first.
    let asked = || shared.lock().unwrap().calls.len();
    let settled = async || {
        tokio::time::sleep(Duration::from_millis(500)).await;
        asked()
    };
    let before = settled().await;
    assert!(before > 0, "the forge records what it is asked");
    saved(&a, json!({ "stallMinutes": 6 })).await;
    saved(&a, json!({ "claudeCommand": "claude --x" })).await;
    assert_eq!(settled().await, before);
    saved(&a, json!({ "prInactivityDays": 9 })).await;
    assert!(settled().await > before);
}

#[tokio::test]
async fn a_star_is_every_devices_and_changes_no_other_star() {
    let (a, dir) = fresh().await;
    let star = |paths: Value, on: bool| json!({ "star": { "paths": paths, "on": on } });
    // One browser hands over the stars it kept, another one stars a third, and a star given twice is one.
    saved(&a, star(json!(["/b", "/a"]), true)).await;
    saved(&a, star(json!(["/c"]), true)).await;
    let all = saved(&a, star(json!(["/a", "/c"]), true)).await;
    assert_eq!(all["starredRepos"], json!(["/b", "/a", "/c"]));
    saved(&a, star(json!(["/a", "/unknown"]), false)).await;

    // A page that saves every setting it read before leaves the stars as they are.
    a.call("SettingsService/UpdateSettings", json!({ "settings": all }))
        .await;
    assert_eq!(stored(&a).await["starredRepos"], json!(["/b", "/c"]));

    // They outlive Anvil.
    drop(a);
    let again = anvil(&dir.path().join("a.db"), clock(0).0).await;
    assert_eq!(stored(&again).await["starredRepos"], json!(["/b", "/c"]));
}

#[tokio::test]
async fn repo_agent_is_kept_by_repository_until_it_is_cleared() {
    let (a, dir) = fresh().await;
    let git = |cwd: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=T", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    let [one, two] = ["one", "two"].map(|name| {
        let path = dir.path().canonicalize().unwrap().join(name);
        std::fs::create_dir(&path).unwrap();
        git(&path, &["init", "-q"]);
        git(&path, &["commit", "-q", "--allow-empty", "-m", "first"]);
        path
    });
    let tree = one.with_file_name("tree");
    git(
        &one,
        &["worktree", "add", "-q", "-b", "b", tree.to_str().unwrap()],
    );
    let set = |cwd: &std::path::Path, agent: Value| json!({ "repoAgent": { "cwd": cwd, "agent": agent } });
    let of = async |a: &Anvil, cwd: &std::path::Path| {
        a.call("SettingsService/GetRepoAgent", json!({ "cwd": cwd }))
            .await["agent"]
            .clone()
    };
    let opus = agent("AGENT_KIND_CLAUDE", "opus");
    let qwen = agent("AGENT_KIND_PI", "qwen");
    assert_eq!(of(&a, &one).await, Value::Null);

    // Set from a worktree, it is the repository's: every folder of it answers with it, and no other repository does.
    let all = saved(&a, set(&tree, agent("AGENT_KIND_CLAUDE", " opus "))).await;
    assert_eq!(all["repoAgents"], json!([{ "cwd": one, "agent": opus }]));
    assert_eq!(of(&a, &one).await, opus);
    assert_eq!(of(&a, &tree).await, opus);
    assert_eq!(of(&a, &two).await, Value::Null);

    // Changing or clearing one leaves the other's, and so does a page that saves every setting it read before.
    saved(&a, set(&two, opus.clone())).await;
    saved(&a, set(&one, qwen.clone())).await;
    a.call("SettingsService/UpdateSettings", json!({ "settings": all }))
        .await;
    assert_eq!(of(&a, &one).await, qwen);
    saved(&a, json!({ "repoAgent": { "cwd": two } })).await;
    assert_eq!(of(&a, &two).await, Value::Null);

    for (what, why) in [
        (set(&one, json!({ "model": "opus" })), "needs a CLI"),
        (json!({ "repoAgent": { "agent": opus } }), "folder"),
    ] {
        let r = change(&a, what).await;
        assert!(r["refused"].as_str().unwrap().contains(why), "{r}");
    }

    // It outlives Anvil.
    drop(a);
    let again = anvil(&dir.path().join("a.db"), clock(0).0).await;
    assert_eq!(of(&again, &one).await, qwen);
    assert_eq!(
        stored(&again).await["repoAgents"],
        json!([{ "cwd": one, "agent": qwen }])
    );
}
