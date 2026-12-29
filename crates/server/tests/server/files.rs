//! The Files page's service: folders, files and search inside a repository or worktree Anvil has, and saves that never
//! overwrite what they didn't see.

use crate::support;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use support::{Anvil, anvil, clock};

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

struct Repo {
    anvil: Anvil,
    /// Holds the repository `repo`, its worktree `side`, and `outside` with a secret.
    dir: tempfile::TempDir,
}

impl Repo {
    /// An added repository: `src/a.rs` and `README.md` committed, `*.log` and `out/` ignored.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(repo.join("src/deep")).unwrap();
        git(&repo, &["init", "-q"]);
        // The machine's own ignore file has no say here.
        git(&repo, &["config", "core.excludesFile", ""]);
        fs::write(repo.join("src/a.rs"), "fn main() {}\n").unwrap();
        fs::write(repo.join("src/deep/b.rs"), "// Needle\n").unwrap();
        fs::write(repo.join("README.md"), "# Read me\n").unwrap();
        fs::write(repo.join(".gitignore"), "*.log\nout/\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "base"]);
        git(&repo, &["worktree", "add", "-q", "-b", "side", "../side"]);
        fs::create_dir(dir.path().join("outside")).unwrap();
        fs::write(dir.path().join("outside/secret.txt"), "needle secret\n").unwrap();
        let anvil = anvil(&dir.path().join("a.db"), clock(0).0).await;
        anvil
            .call("LocalService/AddRepo", json!({"path": repo}))
            .await;
        Self { anvil, dir }
    }
    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }
    /// A call about `root` (a folder beside the repository).
    fn body(&self, root: &str, rest: Value) -> Value {
        let mut body = json!({"root": self.at(root)});
        for (k, v) in rest.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    }
    async fn list(&self, root: &str, path: &str) -> Vec<String> {
        let body = self.body(root, json!({"path": path}));
        let r = self.anvil.call("FilesService/ListFolder", body).await;
        let entries = r["entries"].as_array().cloned().unwrap_or_default();
        entries
            .iter()
            .map(|e| {
                let state = e["state"].as_str().unwrap();
                format!(
                    "{}{} {}",
                    e["name"].as_str().unwrap(),
                    if e["folder"] == true { "/" } else { "" },
                    state.trim_start_matches("FILE_GIT_STATE_")
                )
            })
            .collect()
    }
    async fn read(&self, path: &str) -> Value {
        let body = self.body("repo", json!({"path": path}));
        self.anvil.call("FilesService/ReadFile", body).await["file"].clone()
    }
    async fn refused(&self, root: &str, path: &str) -> String {
        let body = self.body(root, json!({"path": path, "text": "x"}));
        let mut said = vec![];
        for method in ["ListFolder", "ReadFile", "SaveFile"] {
            let method = format!("FilesService/{method}");
            said.push(self.anvil.refused(&method, body.clone()).await);
        }
        said.join("\n")
    }
    async fn search(&self, words: &str) -> Value {
        let body = self.body("repo", json!({"words": words}));
        self.anvil.call("FilesService/SearchFiles", body).await
    }
    async fn save(&self, path: &str, hash: &str, text: &str) -> Value {
        let body = self.body("repo", json!({"path": path, "hash": hash, "text": text}));
        self.anvil.call("FilesService/SaveFile", body).await
    }
}

fn hash(file: &Value) -> &str {
    file["hash"].as_str().unwrap()
}

#[tokio::test]
async fn reads_folders_with_their_git_states() {
    let r = Repo::new().await;
    let repo = r.at("repo");
    fs::write(repo.join("src/a.rs"), "fn main() { }\n").unwrap();
    fs::write(repo.join("new.txt"), "new\n").unwrap();
    fs::write(repo.join("x.log"), "log\n").unwrap();
    fs::create_dir_all(repo.join("out/sub")).unwrap();
    fs::write(repo.join("out/sub/o"), "o\n").unwrap();
    fs::create_dir(repo.join("fresh")).unwrap();
    fs::write(repo.join("fresh/f.txt"), "f\n").unwrap();
    fs::write(repo.join("fresh/f.log"), "f\n").unwrap();
    assert_eq!(
        r.list("repo", "").await,
        [
            "fresh/ NEW",
            "out/ IGNORED",
            "src/ CHANGED",
            ".gitignore CLEAN",
            "new.txt NEW",
            "README.md CLEAN",
            "x.log IGNORED",
        ]
    );
    assert_eq!(r.list("repo", "src").await, ["deep/ CLEAN", "a.rs CHANGED"]);
    assert_eq!(r.list("repo", "out/sub").await, ["o IGNORED"]);
    assert_eq!(
        r.list("repo", "fresh").await,
        ["f.log IGNORED", "f.txt NEW"]
    );
    // The worktree has its own.
    assert_eq!(
        r.list("side", "").await,
        ["src/ CLEAN", ".gitignore CLEAN", "README.md CLEAN"]
    );
}

#[tokio::test]
async fn reads_nothing_outside_its_root() {
    let r = Repo::new().await;
    let repo = r.at("repo");
    symlink(r.at("outside"), repo.join("folder")).unwrap();
    symlink(r.at("outside/secret.txt"), repo.join("file.txt")).unwrap();
    symlink(repo.join(".git"), repo.join("inner")).unwrap();
    symlink("src", repo.join("within")).unwrap();
    for path in [
        "../outside",
        "../outside/secret.txt",
        "src/../../outside",
        "/etc",
        "folder",
        "folder/secret.txt",
        "file.txt",
        ".git",
        ".git/config",
        ".GIT/config",
        "src/.git",
        "inner",
        "inner/config",
    ] {
        let said = r.refused("repo", path).await;
        assert_eq!(said.matches("this folder.").count(), 3, "{path} → {said}");
    }
    // Neither repository nor worktree: not a folder of one either.
    for root in ["outside", "repo/src", "gone", ""] {
        let said = r.refused(root, "a").await;
        assert_eq!(said.matches("Anvil has").count(), 3, "{root} → {said}");
    }
    assert_eq!(
        fs::read_to_string(r.at("outside/secret.txt")).unwrap(),
        "needle secret\n"
    );
    // A link to a folder inside is one; those that lead outside are named and lead nowhere.
    let listed = r.list("repo", "").await;
    assert!(listed.contains(&"within/ NEW".to_string()), "{listed:?}");
    assert!(listed.contains(&"folder NEW".to_string()), "{listed:?}");
    assert!(listed.contains(&"inner NEW".to_string()), "{listed:?}");
    assert_eq!(r.list("repo", "within").await.len(), 2);
    let found = r.search("secret").await;
    assert_eq!(
        (&found["names"], &found["lines"]),
        (&Value::Null, &Value::Null)
    );
}

#[tokio::test]
async fn reads_a_text_and_says_what_else_a_file_is() {
    let r = Repo::new().await;
    let repo = r.at("repo");
    let text = r.read("src/a.rs").await;
    assert_eq!(text["kind"], "FILE_KIND_TEXT");
    assert_eq!(text["text"], "fn main() {}\n");
    fs::write(repo.join("mixed.txt"), "\u{feff}a\r\nb\n").unwrap();
    assert_eq!(r.read("mixed.txt").await["text"], "a\nb\n");
    fs::write(repo.join("empty"), "").unwrap();
    assert_eq!(r.read("empty").await["kind"], "FILE_KIND_TEXT");

    let is = async |name: &str, bytes: &[u8]| {
        fs::write(repo.join(name), bytes).unwrap();
        let f = r.read(name).await;
        assert_eq!((&f["text"], &f["hash"]), (&Value::Null, &Value::Null));
        (
            f["kind"].as_str().unwrap().to_owned(),
            f["size"].as_str().unwrap().to_owned(),
        )
    };
    let was = |kind: &str, size: &str| (kind.to_owned(), size.to_owned());
    assert_eq!(
        is("p.PNG", b"\x89PNG\0").await,
        was("FILE_KIND_PICTURE", "5")
    );
    assert_eq!(is("b.bin", b"a\0b").await, was("FILE_KIND_BINARY", "3"));
    assert_eq!(
        is("latin.txt", b"\xe9t\xe9").await,
        was("FILE_KIND_BINARY", "3")
    );
    let big = vec![b'a'; 1_000_001];
    assert_eq!(
        is("big.txt", &big).await,
        was("FILE_KIND_TOO_LARGE", "1000001")
    );
    assert_eq!(
        is("big.jpg", &big).await,
        was("FILE_KIND_PICTURE", "1000001")
    );
    fs::write(repo.join("just.txt"), &big[1..]).unwrap();
    assert_eq!(r.read("just.txt").await["kind"], "FILE_KIND_TEXT");

    let body = r.body("repo", json!({"path": "src"}));
    let said = r.anvil.refused("FilesService/ReadFile", body).await;
    assert!(said.contains("not a file"), "{said}");
    let body = r.body("repo", json!({"path": "gone.txt"}));
    let said = r.anvil.refused("FilesService/ReadFile", body).await;
    assert!(said.contains("isn't there any more"), "{said}");
}

#[tokio::test]
async fn a_markdown_file_has_its_html_too() {
    let r = Repo::new().await;
    let text = "# Notes\n\n[more](docs/more.md) <script>bad()</script>\n";
    for name in ["notes.md", "NOTES2.Markdown"] {
        fs::write(r.at("repo").join(name), text).unwrap();
        let file = r.read(name).await;
        assert_eq!(file["text"], text);
        let html = file["html"].as_str().unwrap();
        assert!(html.contains("<h2"), "{html}");
        assert!(html.contains("href=\"docs/more.md\""), "{html}");
        assert!(!html.contains("bad()"), "{html}");
    }
    // A save answers with the new one.
    let hash = r.read("notes.md").await["hash"].clone();
    let saved = r
        .save("notes.md", hash.as_str().unwrap(), "**new**\n")
        .await;
    let html = saved["file"]["html"].as_str().unwrap();
    assert!(html.contains("<strong>new</strong>"), "{html}");
    assert_eq!(r.read("src/a.rs").await["html"], Value::Null);
}

#[tokio::test]
async fn reads_names_and_text_that_have_the_words() {
    let r = Repo::new().await;
    let repo = r.at("repo");
    fs::write(repo.join("needle.txt"), "one\n  a NEEDLE here\n").unwrap();
    fs::write(repo.join("needle.log"), "needle\n").unwrap();
    fs::create_dir(repo.join("needles")).unwrap();
    fs::write(repo.join("needles/x.txt"), "-e .* (x\n").unwrap();
    fs::write(repo.join("needles/gone.txt"), "").unwrap();
    git(&repo, &["add", "needles"]);
    fs::remove_file(repo.join("needles/gone.txt")).unwrap();

    let found = r.search("Needle").await;
    assert_eq!(found["names"], json!(["needle.txt", "needles/x.txt"]));
    assert_eq!(
        found["lines"],
        json!([
            {"path": "needle.txt", "line": 2, "text": "  a NEEDLE here"},
            {"path": "src/deep/b.rs", "line": 1, "text": "// Needle"},
        ])
    );
    // As typed: no pattern, and no flag.
    for words in ["-e", ".* (", "-e .* (x"] {
        let found = r.search(words).await;
        assert_eq!(found["lines"].as_array().unwrap().len(), 1, "{words}");
    }
    for words in ["", "  ", "nothing has this"] {
        assert_eq!(r.search(words).await, json!({}), "{words}");
    }

    // Only so many, and it says there is more.
    fs::write(repo.join("many.txt"), "crowd\n".repeat(200)).unwrap();
    let found = r.search("crowd").await;
    assert_eq!(found["lines"].as_array().unwrap().len(), 200);
    assert_eq!(found["moreLines"], Value::Null);
    fs::write(repo.join("many.txt"), "crowd\n".repeat(201)).unwrap();
    for n in 0..51 {
        fs::write(repo.join(format!("crowd{n}")), "").unwrap();
    }
    let found = r.search("crowd").await;
    assert_eq!(found["lines"].as_array().unwrap().len(), 200);
    assert_eq!(found["names"].as_array().unwrap().len(), 50);
    assert_eq!(
        (&found["moreLines"], &found["moreNames"]),
        (&json!(true), &json!(true))
    );
}

#[tokio::test]
async fn saves_keep_line_ends_mark_and_permissions() {
    let r = Repo::new().await;
    let file = r.at("repo/run.sh");
    fs::write(&file, "\u{feff}one\r\ntwo\nthree\r\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o751)).unwrap();
    let was = r.read("run.sh").await;
    let saved = r.save("run.sh", hash(&was), "one\nnew\ntwo\nthree\n").await;
    assert_eq!(saved["end"], "SAVE_END_SAVED");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "\u{feff}one\r\nnew\r\ntwo\nthree\r\n"
    );
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o751
    );
    // What it answers is what a read does, so the next edit starts from it.
    assert_eq!(saved["file"], r.read("run.sh").await);
    // Nothing is left beside it.
    assert_eq!(
        r.list("repo", "").await,
        [
            "src/ CLEAN",
            ".gitignore CLEAN",
            "README.md CLEAN",
            "run.sh NEW"
        ]
    );
}

#[tokio::test]
async fn saves_through_a_link_and_not_a_file_it_may_not_write() {
    let r = Repo::new().await;
    let repo = r.at("repo");
    symlink("src/a.rs", repo.join("link.rs")).unwrap();
    let was = r.read("link.rs").await;
    let saved = r.save("link.rs", hash(&was), "changed\n").await;
    assert_eq!(saved["end"], "SAVE_END_SAVED");
    assert!(
        fs::symlink_metadata(repo.join("link.rs"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(repo.join("src/a.rs")).unwrap(),
        "changed\n"
    );

    let was = r.read("README.md").await;
    let body = |text: &str| {
        r.body(
            "repo",
            json!({"path": "README.md", "hash": hash(&was), "text": text}),
        )
    };
    let said = r
        .anvil
        .refused("FilesService/SaveFile", body(&"a".repeat(1_000_001)))
        .await;
    assert!(said.contains("over 1 MB"), "{said}");
    let file = repo.join("README.md");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    // Root may write any file: then there is nothing to refuse.
    if fs::OpenOptions::new().write(true).open(&file).is_err() {
        r.anvil.refused("FilesService/SaveFile", body("x")).await;
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "# Read me\n");
}

#[tokio::test]
async fn saves_never_overwrite_a_version_they_did_not_see() {
    let r = Repo::new().await;
    let file = r.at("repo/README.md");
    let was = r.read("README.md").await;
    fs::write(&file, "theirs\n").unwrap();
    let said = r.save("README.md", hash(&was), "mine\n").await;
    assert_eq!(said["end"], "SAVE_END_CHANGED");
    assert_eq!(said["file"]["text"], "theirs\n");
    // Changed once more, while the reader looked at that one.
    fs::write(&file, "theirs again\n").unwrap();
    let again = r.save("README.md", hash(&said["file"]), "mine\n").await;
    assert_eq!(again["end"], "SAVE_END_CHANGED");
    assert_eq!(fs::read_to_string(&file).unwrap(), "theirs again\n");
    let kept = r.save("README.md", hash(&again["file"]), "mine\n").await;
    assert_eq!(kept["end"], "SAVE_END_SAVED");
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");

    // Not text any more.
    fs::write(&file, b"\0").unwrap();
    let said = r.save("README.md", hash(&kept["file"]), "mine\n").await;
    assert_eq!(said["end"], "SAVE_END_CHANGED");
    assert_eq!(said["file"]["kind"], "FILE_KIND_BINARY");

    // Deleted: said, and written only by a save that knows it.
    fs::remove_file(&file).unwrap();
    let said = r.save("README.md", hash(&kept["file"]), "mine\n").await;
    assert_eq!(said, json!({"end": "SAVE_END_DELETED"}));
    assert!(!file.exists());
    let said = r.save("README.md", "", "mine\n").await;
    assert_eq!(said["end"], "SAVE_END_SAVED");
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
    // There again: that save doesn't know this one.
    let said = r.save("README.md", "", "other\n").await;
    assert_eq!(said["end"], "SAVE_END_CHANGED");
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
}

#[tokio::test]
async fn saves_of_one_version_at_once_write_one() {
    let r = Repo::new().await;
    let was = r.read("README.md").await;
    let texts: Vec<String> = (0..8).map(|n| format!("writer {n}\n")).collect();
    let ends =
        futures::future::join_all(texts.iter().map(|t| r.save("README.md", hash(&was), t))).await;
    let saved: Vec<usize> = (0..8)
        .filter(|&n| ends[n]["end"] == "SAVE_END_SAVED")
        .collect();
    assert_eq!(saved.len(), 1, "{ends:?}");
    let on_disk = fs::read_to_string(r.at("repo/README.md")).unwrap();
    assert_eq!(on_disk, texts[saved[0]]);
    for (n, end) in ends.iter().enumerate().filter(|(n, _)| *n != saved[0]) {
        assert_eq!(end["end"], "SAVE_END_CHANGED", "{n}");
        assert_eq!(end["file"]["text"], on_disk);
    }
}
