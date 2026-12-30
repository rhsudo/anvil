//! What changed since the reader read each file (`GetSinceRead`, `GetFileParts` with `since_read`), on a Forgejo PR, a
//! Local PR and a local review. The Forgejo tests mirror a real Git repository into the mock, so its diffs, texts and
//! comparisons are Git's own.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::local_prs::{self, git};
use crate::support::{self, *};

const NOW: i64 = 1_795_000_000_000;
/// Before and after every mark the tests make, which are timed by the real clock.
const LONG_AGO: &str = "2020-01-01T00:00:00Z";
const LATER: &str = "2099-01-01T00:00:00Z";

/// Thirty numbered lines, with some of them replaced.
fn text(edits: &[(usize, &str)]) -> String {
    (1..=30)
        .map(|n| match edits.iter().find(|(at, _)| *at == n) {
            Some((_, line)) => format!("{line}\n"),
            None => format!("line {n}\n"),
        })
        .collect()
}

fn commit_file(repo: &Path, path: &str, text: &str) -> String {
    std::fs::write(repo.join(path), text).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", &format!("change {path}")]);
    git(repo, &["rev-parse", "HEAD"])
}

/// `main` with a.txt, b.txt and s.txt; on `feature`, checked out, a commit that changes line 5 of a.txt and s.txt.
fn new_repo(dir: &Path) -> PathBuf {
    let r = dir.join("since");
    std::fs::create_dir(&r).unwrap();
    git(&r, &["init", "-q"]);
    git(&r, &["config", "user.name", "T"]);
    git(&r, &["config", "user.email", "t@example.com"]);
    git(&r, &["config", "core.excludesFile", "/dev/null"]);
    for p in ["a.txt", "b.txt", "s.txt"] {
        std::fs::write(r.join(p), text(&[])).unwrap();
    }
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "base"]);
    git(&r, &["checkout", "-qb", "feature"]);
    std::fs::write(r.join("s.txt"), text(&[(5, "five")])).unwrap();
    commit_file(&r, "a.txt", &text(&[(5, "five")]));
    r.canonicalize().unwrap()
}

/// Anvil signed in to a mock Forgejo whose PR `o/r#1` is the repository's `feature` into `main`.
struct OnForgejo {
    a: Anvil,
    forge: Shared,
    url: String,
    repo: PathBuf,
    db: PathBuf,
    pushes: std::cell::Cell<u32>,
    _dir: tempfile::TempDir,
}

impl OnForgejo {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = new_repo(dir.path());
        let (url, forge) = start().await;
        let (now, _) = clock(NOW);
        let db = dir.path().join("a.db");
        let a = anvil(&db, now).await;
        let s = Self {
            a,
            forge,
            url,
            repo,
            db,
            pushes: 0.into(),
            _dir: dir,
        };
        s.mirror();
        s.a.sign_in(&s.url).await;
        s.a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
        s.open().await;
        s
    }

    /// The mock's PR as the repository has it now: every commit's files, and which commits one has over another.
    fn mirror(&self) {
        let r = &self.repo;
        self.pushes.set(self.pushes.get() + 1);
        let head = git(r, &["rev-parse", "feature"]);
        let fork = git(r, &["merge-base", "main", "feature"]);
        let mut f = self.forge.lock().unwrap();
        let at = format!("2026-11-16T10:{:02}:00Z", self.pushes.get());
        let mut p = pr(&self.url, "o/r", 1, "ana", &at, &head);
        p["merge_base"] = json!(fork);
        p["base"]["ref"] = json!("main");
        for k in ["additions", "deletions", "changed_files"] {
            p.as_object_mut().unwrap().remove(k);
        }
        f.prs = vec![p];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.diffs
            .insert(key("o/r", 1), git(r, &["diff", "-M", &fork, &head]) + "\n");
        let all = git(r, &["rev-list", "--all", "--reflog"]);
        let all: Vec<&str> = all.lines().collect();
        for sha in &all {
            for path in git(r, &["ls-tree", "-r", "--name-only", sha]).lines() {
                let out = std::process::Command::new("git")
                    .current_dir(r)
                    .args(["show", &format!("{sha}:{path}")])
                    .output()
                    .unwrap();
                f.files.insert(
                    format!("{sha}:{path}"),
                    String::from_utf8_lossy(&out.stdout).into_owned(),
                );
            }
            for from in all.iter().chain([&"main"]) {
                let list = git(r, &["log", "--format=%H %P", &format!("{from}..{sha}")]);
                let commits = list
                    .lines()
                    .map(|l| {
                        let mut ids = l.split(' ');
                        json!({"sha": ids.next(), "parents": ids.map(|p| json!({"sha": p})).collect::<Vec<_>>()})
                    })
                    .collect();
                f.compare_commits
                    .insert(format!("o/r:{from}...{sha}"), commits);
            }
        }
    }

    async fn open(&self) {
        self.a
            .call("PrService/GetPr", json!({"pr": self.pr()}))
            .await;
    }

    async fn push(&self) {
        self.mirror();
        self.open().await;
    }

    /// The reader's review at `sha`, as Forgejo lists one submitted on its own page.
    fn review(&self, sha: &str, at: &str) {
        let mut f = self.forge.lock().unwrap();
        let list = f.reviews.entry(key("o/r", 1)).or_default();
        list.push(json!({"id": 7000 + list.len(), "state": "COMMENT", "body": "", "user": {"login": LOGIN},
            "commit_id": sha, "submitted_at": at, "dismissed": false, "official": true, "comments_count": 0}));
        drop(f);
        self.mirror();
    }

    fn pr(&self) -> Value {
        json!({"owner": "o", "repo": "r", "index": 1})
    }

    fn api(&self) -> Api {
        Api {
            base: self.a.base.clone(),
            pr: self.pr(),
        }
    }

    async fn sql(&self, query: &str) -> Vec<(String, String)> {
        let pool = sqlx::SqlitePool::connect(&format!("sqlite:{}", self.db.display()))
            .await
            .unwrap();
        sqlx::query_as(query).fetch_all(&pool).await.unwrap()
    }

    async fn rows(&self) -> usize {
        self.sql("SELECT path, key FROM file_reads").await.len()
    }
}

/// One review's calls.
struct Api {
    base: String,
    pr: Value,
}

impl Api {
    async fn call(&self, method: &str, mut body: Value) -> Value {
        body["pr"] = self.pr.clone();
        let (status, v) = support::call(&self.base, method, body.clone()).await;
        assert_eq!(status, 200, "{method} {body}: {v}");
        v
    }

    async fn mark(&self, path: &str, viewed: bool) {
        self.call("PrService/GetPr", json!({})).await;
        let body = json!({"paths": [path], "viewed": viewed});
        self.call("PrService/SetViewed", body).await;
    }

    async fn since(&self, path: &str) -> Value {
        let r = self.call("PrService/GetSinceRead", json!({})).await;
        let files = r["files"].as_array().cloned().unwrap_or_default();
        files
            .into_iter()
            .find(|f| f["path"] == path)
            .unwrap_or_else(|| panic!("no {path}: {r}"))
    }

    async fn status(&self, path: &str) -> String {
        self.since(path).await["status"].as_str().unwrap().into()
    }

    async fn parts(&self, path: &str) -> Value {
        self.call(
            "PrService/GetFileParts",
            json!({"path": path, "sinceRead": true}),
        )
        .await
    }

    /// Each hunk's changed lines, and whether it was read before.
    async fn hunks(&self, path: &str) -> Vec<(String, bool)> {
        self.call("PrService/GetPr", json!({})).await;
        let parts = self.parts(path).await;
        hunks(&parts)
            .iter()
            .map(|h| {
                let changed: Vec<&str> = h["slices"][0]["patch"]
                    .as_str()
                    .unwrap()
                    .lines()
                    .skip_while(|l| !l.starts_with("@@"))
                    .filter(|l| l.starts_with('+') || l.starts_with('-'))
                    .collect();
                (changed.join(" "), h["readBefore"] == true)
            })
            .collect()
    }

    /// Every hunk counts as new, and the reason is `why`.
    async fn shows_in_full(&self, path: &str, why: &str) {
        let since = self.since(path).await;
        assert_eq!(since["status"], "not-known", "{why} {since}");
        assert_eq!(since["why"], why);
        let parts = self.parts(path).await;
        assert_eq!(parts["since"]["status"], "not-known", "{why}");
        assert_eq!(parts["since"]["why"], why);
        assert!(hunks(&parts).iter().all(|h| h["readBefore"] != true));
    }
}

fn hunks(parts: &Value) -> Vec<Value> {
    let parts = parts["parts"].as_array().cloned().unwrap_or_default();
    parts
        .into_iter()
        .filter_map(|p| p.get("hunk").cloned())
        .collect()
}

fn read(line: &str) -> (String, bool) {
    (line.into(), true)
}
fn new(line: &str) -> (String, bool) {
    (line.into(), false)
}

/// A Local PR of the repository's `feature` into `main`, beside Anvil's own test setup.
async fn local_pr() -> (local_prs::Setup, PathBuf, Api) {
    let s = local_prs::setup().await;
    let repo = new_repo(s.dir.path());
    let made = s
        .prs()
        .send(anvil_server::local::prs::Create {
            repo: repo.display().to_string(),
            head: "feature".into(),
            base: "main".into(),
            title: "Feature".into(),
            body: String::new(),
        })
        .await
        .unwrap()
        .unwrap();
    let api = Api {
        base: s.base.clone(),
        pr: json!({"local": {"path": repo.display().to_string()}, "index": made.number}),
    };
    (s, repo, api)
}

/// The same repository as a local review of `mode`.
fn local_review(s: &local_prs::Setup, repo: &Path, mode: &str) -> Api {
    Api {
        base: s.base.clone(),
        pr: json!({"local": {"path": repo.display().to_string(), "mode": mode, "base": ""}}),
    }
}

#[tokio::test]
async fn marking_viewed_keeps_what_was_read_and_unmarking_forgets_it() {
    let s = OnForgejo::new().await;
    let api = s.api();
    assert_eq!(api.status("a.txt").await, "never-read");
    api.mark("a.txt", true).await;
    assert_eq!(api.status("a.txt").await, "unchanged");
    let head = git(&s.repo, &["rev-parse", "HEAD"]);
    let fork = git(&s.repo, &["rev-parse", "main"]);
    assert_eq!(
        s.sql("SELECT base_sha, head_sha FROM file_reads WHERE text IS NULL AND base_text IS NULL")
            .await,
        [(fork, head)],
        "a committed version is its two commits, without its text"
    );

    commit_file(&s.repo, "a.txt", &text(&[(5, "five"), (20, "twenty")]));
    s.push().await;
    assert_eq!(api.status("a.txt").await, "changed");
    api.mark("a.txt", true).await;
    assert_eq!(api.status("a.txt").await, "unchanged");
    // Unmarked: the version read before counts again.
    api.mark("a.txt", false).await;
    let since = api.since("a.txt").await;
    assert_eq!(
        (&since["status"], &since["added"], &since["deleted"]),
        (&json!("changed"), &json!(1), &json!(1))
    );

    // The two newest are kept.
    api.mark("a.txt", true).await;
    commit_file(&s.repo, "a.txt", &text(&[(5, "five"), (20, "20")]));
    s.push().await;
    api.mark("a.txt", true).await;
    assert_eq!(s.rows().await, 2);
    // With both gone, nothing of the pull request was read, and no file is new.
    api.mark("a.txt", false).await;
    s.sql("DELETE FROM file_reads RETURNING path, key").await;
    api.mark("s.txt", false).await;
    assert_eq!(api.status("a.txt").await, "never-read");
}

#[tokio::test]
async fn a_symbols_tick_counts_once_it_marks_the_whole_file() {
    let s = OnForgejo::new().await;
    let api = s.api();
    let code = |a: u8, b: u8| {
        format!("fn one() -> u8 {{\n    {a}\n}}\n\nfn two() -> u8 {{\n    {b}\n}}\n")
    };
    git(&s.repo, &["checkout", "-q", "main"]);
    commit_file(&s.repo, "c.rs", &code(1, 2));
    git(&s.repo, &["checkout", "-q", "feature"]);
    git(&s.repo, &["merge", "-q", "main"]);
    commit_file(&s.repo, "c.rs", &code(3, 4));
    s.push().await;
    let parts = api
        .call(
            "PrService/GetFileParts",
            json!({"path": "c.rs", "structure": true}),
        )
        .await;
    let ids: Vec<&Value> = parts["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["item"] == true)
        .map(|s| &s["id"])
        .collect();
    assert_eq!(ids.len(), 2, "{parts}");
    let tick = async |ids: &[&Value]| {
        let body = json!({"paths": ["c.rs"], "ids": ids, "viewed": true});
        api.call("PrService/SetViewed", body).await
    };
    tick(&ids[..1]).await;
    assert_eq!(
        (s.rows().await, api.status("c.rs").await),
        (0, "never-read".into())
    );
    tick(&ids[1..]).await;
    assert_eq!(
        (s.rows().await, api.status("c.rs").await),
        (1, "unchanged".into())
    );
}

#[tokio::test]
async fn a_tick_inside_one_commit_does_not_count_as_reading_the_file() {
    let s = OnForgejo::new().await;
    let api = s.api();
    let sha = git(&s.repo, &["rev-parse", "HEAD"]);
    {
        let mut f = s.forge.lock().unwrap();
        let mut c = commit(&s.url, "o/r", &sha, "change a.txt");
        c["parents"] = json!([{"sha": git(&s.repo, &["rev-parse", "main"])}]);
        f.commits.insert(key("o/r", 1), vec![c]);
        let diff = git(&s.repo, &["diff", "main", "feature"]) + "\n";
        f.commit_diffs.insert(sha.clone(), diff);
    }
    let body = json!({"paths": ["a.txt", "s.txt"], "viewed": true, "commit": sha});
    let r = api.call("PrService/SetViewed", body).await;
    assert_eq!(
        r["files"][0]["viewed"], true,
        "the commit's own tick is made"
    );
    assert_eq!(s.rows().await, 0);
    assert_eq!(api.status("a.txt").await, "never-read");
}

#[tokio::test]
async fn a_file_counts_from_its_last_viewed_mark_or_submitted_review() {
    // Forgejo: a review submitted on its own page, before and after a mark.
    let s = OnForgejo::new().await;
    let api = s.api();
    let first = git(&s.repo, &["rev-parse", "HEAD"]);
    let five = "-line 5 +five";
    s.review(&first, LONG_AGO);
    commit_file(&s.repo, "a.txt", &text(&[(5, "five"), (15, "fifteen")]));
    s.push().await;
    assert_eq!(
        api.hunks("a.txt").await,
        [read(five), new("-line 15 +fifteen")]
    );
    assert_eq!(
        api.status("s.txt").await,
        "unchanged",
        "a review reads every file"
    );
    api.mark("a.txt", true).await;
    commit_file(
        &s.repo,
        "a.txt",
        &text(&[(5, "five"), (15, "fifteen"), (25, "twenty-five")]),
    );
    s.push().await;
    let last = new("-line 25 +twenty-five");
    assert_eq!(
        api.hunks("a.txt").await,
        [read(five), read("-line 15 +fifteen"), last.clone()],
        "the mark is later"
    );
    s.review(&first, LATER);
    s.open().await;
    assert_eq!(
        api.hunks("a.txt").await,
        [read(five), new("-line 15 +fifteen"), last],
        "the review is later"
    );
    // Someone else's review, a pending one and a dismissed one are not the reader's.
    {
        let mut f = s.forge.lock().unwrap();
        let list = f.reviews.get_mut(&key("o/r", 1)).unwrap();
        list[0]["user"]["login"] = json!("ana");
        list[1]["dismissed"] = json!(true);
        let mut pending = list[1].clone();
        pending["dismissed"] = json!(false);
        pending["state"] = json!("PENDING");
        list.push(pending);
    }
    s.push().await;
    assert_eq!(api.status("s.txt").await, "never-read");

    // A Local PR: a review submitted in Anvil.
    let (l, repo, api) = local_pr().await;
    api.call("PrService/GetPr", json!({})).await;
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let body = json!({"event": "comment", "body": "Read it.", "headSha": head});
    api.call("PrService/SubmitReview", body).await;
    commit_file(&repo, "a.txt", &text(&[(5, "five"), (15, "fifteen")]));
    assert_eq!(api.status("s.txt").await, "unchanged");
    assert_eq!(
        api.hunks("a.txt").await,
        [read(five), new("-line 15 +fifteen")]
    );
    api.mark("a.txt", true).await;
    assert_eq!(api.status("a.txt").await, "unchanged");

    // A local review: uncommitted edits, in the worktree and in the index.
    let edited = text(&[(5, "five"), (15, "fifteen"), (25, "twenty-five")]);
    let again = text(&[(5, "V"), (15, "fifteen"), (25, "twenty-five")]);
    for mode in ["all", "unstaged"] {
        git(&repo, &["checkout", "-q", "--", "."]);
        std::fs::write(repo.join("a.txt"), &edited).unwrap();
        let api = local_review(&l, &repo, mode);
        api.mark("a.txt", true).await;
        assert_eq!(api.status("a.txt").await, "unchanged", "{mode}");
        std::fs::write(repo.join("a.txt"), &again).unwrap();
        let since = api.since("a.txt").await;
        assert_eq!(
            (&since["status"], &since["added"], &since["deleted"]),
            (&json!("changed"), &json!(1), &json!(1)),
            "{mode} {since}"
        );
        let hunks = api.hunks("a.txt").await;
        assert_eq!(hunks.last(), Some(&read("-line 25 +twenty-five")), "{mode}");
        assert!(!hunks[0].1, "{mode} {hunks:?}");
        api.mark("a.txt", false).await;
    }
}

#[tokio::test]
async fn each_file_is_never_read_new_unchanged_changed_or_not_known() {
    let s = OnForgejo::new().await;
    let api = s.api();
    commit_file(
        &s.repo,
        "a.txt",
        &text(&[(5, "five"), (15, "fifteen\nand more"), (25, "twenty-five")]),
    );
    commit_file(&s.repo, "b.txt", &text(&[(5, "five")]));
    s.push().await;
    api.mark("a.txt", true).await;
    api.mark("s.txt", true).await;
    // Line 5 is taken back, a line added at 16 goes, line 25 stays, and n.txt is added.
    commit_file(
        &s.repo,
        "a.txt",
        &text(&[(15, "fifteen"), (25, "twenty-five")]),
    );
    commit_file(&s.repo, "n.txt", "new\n");
    s.push().await;
    let r = api.call("PrService/GetSinceRead", json!({})).await;
    let statuses: Vec<(&str, &str)> = r["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["path"].as_str().unwrap(), f["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        statuses,
        [
            ("a.txt", "changed"),
            ("b.txt", "never-read"),
            ("n.txt", "new"),
            ("s.txt", "unchanged")
        ]
    );
    // Another file read meanwhile doesn't make the new one old.
    api.mark("b.txt", true).await;
    let r = api.call("PrService/GetSinceRead", json!({})).await;
    assert_eq!(r["files"][2]["status"], "new", "{r}");
    api.mark("b.txt", false).await;
    let parts = api.parts("a.txt").await;
    let since = &parts["since"];
    assert_eq!((&since["added"], &since["deleted"]), (&json!(1), &json!(2)));
    assert_eq!(
        since["takenBack"],
        json!([{"line": 5, "restored": 1, "lines": ["five"]}]),
        "no hunk shows line 5 any more"
    );
    let hunks = hunks(&parts);
    assert_eq!(hunks.len(), 2);
    assert_eq!(
        hunks[0]["takenBack"],
        json!([{"line": 16, "lines": ["and more"]}])
    );
    assert!(hunks[0]["readBefore"].is_null(), "{}", hunks[0]);
    assert_eq!(hunks[1]["readBefore"], true);
    // A file never read, or new, has no hunk read before; without the field nothing is compared.
    for path in ["b.txt", "n.txt"] {
        assert!(api.hunks(path).await.iter().all(|h| !h.1), "{path}");
    }
    let plain = json!({"path": "a.txt"});
    let plain = api.call("PrService/GetFileParts", plain).await;
    assert!(plain["since"].is_null());

    // Worked out once: nothing is read again until something moves.
    let reads = || s.forge.lock().unwrap().reads.len();
    let before = reads();
    assert_eq!(api.status("a.txt").await, "changed");
    assert_eq!(reads(), before);
    commit_file(&s.repo, "a.txt", &text(&[(5, "five"), (25, "twenty-five")]));
    s.push().await;
    assert_eq!(api.since("a.txt").await["deleted"], 2);
    assert!(reads() > before);

    // What was read survives a restart.
    let (now, _) = clock(NOW);
    let b = anvil(&s.db, now).await;
    b.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    let api = Api {
        base: b.base.clone(),
        pr: s.pr(),
    };
    assert_eq!(api.status("a.txt").await, "changed");
}

#[tokio::test]
async fn changes_from_the_base_are_not_new_after_a_rebase_or_a_merge() {
    let (five, fifteen) = ("-line 5 +five", "-line 15 +fifteen");
    // main changes line 25 of a.txt and adds a line on top; the author changes line 15.
    let from_main = || format!("top\n{}", text(&[(25, "MAIN")]));
    let author = || {
        format!(
            "top\n{}",
            text(&[(5, "five"), (15, "fifteen"), (25, "MAIN")])
        )
    };
    let move_main = |repo: &Path| {
        git(repo, &["checkout", "-q", "main"]);
        commit_file(repo, "a.txt", &from_main());
        commit_file(repo, "other.txt", "main's own\n");
        git(repo, &["checkout", "-q", "feature"]);
    };
    for how in ["rebase", "merge"] {
        for by in ["mark", "review"] {
            let s = OnForgejo::new().await;
            let api = s.api();
            match by {
                "mark" => {
                    api.mark("a.txt", true).await;
                    api.mark("s.txt", true).await;
                }
                _ => s.review(&git(&s.repo, &["rev-parse", "HEAD"]), LONG_AGO),
            }
            move_main(&s.repo);
            git(&s.repo, &[how, "-q", "main"]);
            s.push().await;
            assert_eq!(api.status("a.txt").await, "unchanged", "{how} {by}");
            assert_eq!(api.status("s.txt").await, "unchanged", "{how} {by}");
            assert_eq!(api.hunks("a.txt").await, [read(five)], "{how} {by}");
            // Read again on the new base, then main moves once more: a merge's fork point is where main came in.
            if by == "review" {
                s.review(&git(&s.repo, &["rev-parse", "HEAD"]), LATER);
                git(&s.repo, &["checkout", "-q", "main"]);
                commit_file(&s.repo, "s.txt", &text(&[(25, "MAIN")]));
                git(&s.repo, &["checkout", "-q", "feature"]);
                git(&s.repo, &[how, "-q", "main"]);
            }
            commit_file(&s.repo, "a.txt", &author());
            s.push().await;
            assert_eq!(
                api.hunks("a.txt").await,
                [read(five), new(fifteen)],
                "{how} {by}"
            );
            assert_eq!(api.status("s.txt").await, "unchanged", "{how} {by}");
        }

        let (l, repo, api) = local_pr().await;
        api.mark("a.txt", true).await;
        // The same in a local review, with the read version uncommitted.
        std::fs::write(repo.join("s.txt"), text(&[(5, "V")])).unwrap();
        let review = local_review(&l, &repo, "all");
        review.mark("s.txt", true).await;
        review.mark("a.txt", true).await;
        git(&repo, &["commit", "-qam", "keep it"]);
        move_main(&repo);
        git(&repo, &[how, "-q", "main"]);
        assert_eq!(api.status("a.txt").await, "unchanged", "{how}");
        assert_eq!(review.status("s.txt").await, "unchanged", "{how}");
        commit_file(&repo, "a.txt", &author());
        for api in [&api, &review] {
            let hunks = api.hunks("a.txt").await;
            assert_eq!(hunks, [read(five), new(fifteen)], "{how}");
        }
    }
}

#[tokio::test]
async fn what_cannot_be_compared_shows_in_full_and_says_why() {
    let more = text(&[(5, "five"), (15, "fifteen")]);

    // A commit that is gone: the one marked, then the one reviewed.
    let s = OnForgejo::new().await;
    let api = s.api();
    let first = git(&s.repo, &["rev-parse", "HEAD"]);
    api.mark("a.txt", true).await;
    commit_file(&s.repo, "a.txt", &more);
    s.push().await;
    let forget = |s: &OnForgejo| {
        let mut f = s.forge.lock().unwrap();
        f.files.retain(|k, _| !k.starts_with(&first));
        f.compare_commits.retain(|k, _| !k.contains(&first));
    };
    forget(&s);
    let gone = "The commit you read is gone.";
    api.shows_in_full("a.txt", gone).await;
    s.review(&first, LATER);
    forget(&s);
    s.open().await;
    let fork = "Where the commit you reviewed left its base can't be read.";
    api.shows_in_full("a.txt", fork).await;
    // A list of commits cut short would name the wrong one.
    s.mirror();
    {
        let mut f = s.forge.lock().unwrap();
        let k = format!("o/r:main...{first}");
        f.compare_commits.remove(&k);
        f.compares.insert(k, 1);
    }
    s.open().await;
    api.shows_in_full("a.txt", fork).await;

    // Reviews that can't be read now: every file says so, and the next call tries again.
    let s = OnForgejo::new().await;
    let api = s.api();
    api.mark("a.txt", true).await;
    let broken = json!([{"id": "not a number"}]);
    let reviews = broken.as_array().unwrap().clone();
    s.forge
        .lock()
        .unwrap()
        .reviews
        .insert(key("o/r", 1), reviews);
    s.push().await;
    api.shows_in_full("a.txt", "The file couldn't be read.")
        .await;
    s.forge.lock().unwrap().reviews.clear();
    assert_eq!(api.status("a.txt").await, "unchanged");

    // A replay that conflicts: main changes the very line that was read.
    let s = OnForgejo::new().await;
    let api = s.api();
    api.mark("a.txt", true).await;
    api.mark("s.txt", true).await;
    git(&s.repo, &["checkout", "-q", "main"]);
    commit_file(&s.repo, "a.txt", &text(&[(5, "MAIN")]));
    git(&s.repo, &["checkout", "-q", "feature"]);
    git(&s.repo, &["merge", "-q", "-X", "ours", "main"]);
    s.push().await;
    let conflict = "The base changed the same lines as the change you read.";
    api.shows_in_full("a.txt", conflict).await;

    // Marked before this existed: the migration's own row, which names no path.
    s.sql("UPDATE file_reads SET path = '', lost = 'marked-before' RETURNING path, key")
        .await;
    let before = "You marked files Viewed before Anvil kept what was read.";
    s.sql("DELETE FROM pr_files_read RETURNING pr_url, paths")
        .await;
    api.shows_in_full("a.txt", before).await;
    assert_eq!(
        api.status("s.txt").await,
        "unchanged",
        "its mark still stands"
    );

    // Not text, too large, and renamed.
    let (l, repo, api) = local_pr().await;
    commit_file(&repo, "bin", "a\0b\n");
    api.mark("bin", true).await;
    commit_file(&repo, "bin", "a\0c\n");
    api.shows_in_full("bin", "The file is not text.").await;
    let large = "The file, or what changed in it, is too large to compare.";
    let big = |line: &str| format!("{line}\n").repeat(300_000 / (line.len() + 1));
    commit_file(&repo, "big.txt", &big("0123456789"));
    api.mark("big.txt", true).await;
    commit_file(&repo, "big.txt", &(big("0123456789") + "more\n"));
    api.shows_in_full("big.txt", large).await;
    api.mark("a.txt", true).await;
    git(&repo, &["mv", "a.txt", "z.txt"]);
    git(&repo, &["commit", "-qm", "rename"]);
    api.shows_in_full("z.txt", "The file was renamed since you read it.")
        .await;

    // Uncommitted: too large to keep, and changed on disk between being shown and being marked.
    let review = local_review(&l, &repo, "all");
    std::fs::write(repo.join("huge.txt"), big("0123456789")).unwrap();
    review.mark("huge.txt", true).await;
    std::fs::write(repo.join("huge.txt"), "small now\n").unwrap();
    review.shows_in_full("huge.txt", large).await;
    std::fs::write(repo.join("b.txt"), &more).unwrap();
    review.call("PrService/GetPr", json!({})).await;
    std::fs::write(repo.join("b.txt"), text(&[(9, "never shown")])).unwrap();
    let body = json!({"paths": ["b.txt"], "viewed": true});
    review.call("PrService/SetViewed", body).await;
    review
        .shows_in_full("b.txt", "The file had changed on disk when you marked it.")
        .await;
}

/// 0104 gives a mark made before it a row that names no path, so the file still marked is read and another says why.
#[tokio::test]
async fn the_migration_keeps_the_marks_made_before_it() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    for sql in [
        include_str!("../../migrations/0004_viewed.sql"),
        "INSERT INTO viewed VALUES ('ben', 'u', 'file:k1', 5), ('ben', 'u', 'symbol:[\"k2\",\"x\"]', 6)",
        include_str!("../../migrations/0104_file_reads.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    let rows: Vec<(String, String, i64, String)> =
        sqlx::query_as("SELECT path, key, read_at, lost FROM file_reads")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [(String::new(), "k1".into(), 5, "marked-before".into())]
    );
}
