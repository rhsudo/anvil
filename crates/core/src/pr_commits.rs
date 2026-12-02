//! Ported from the donor's `lib/pr-commits.ts`, the single-commit parts: the commit model, Viewed keys and
//! choosing a commit. Ranges, merge parents and stacks are not ported.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrCommit {
    pub sha: String,
    pub subject: String,
    pub body: String,
    pub author: String,
    pub authored_at: String,
    pub committer: String,
    pub committed_at: String,
    pub parents: Vec<String>,
    pub url: String,
    pub viewed: bool,
}

/// A file of a commit marked Viewed: apart from the PR's own mark for the same change (`viewed::file_mark`).
pub fn commit_mark(sha: &str, content_key: &str) -> String {
    format!("commit:{}", serde_json::json!([sha, content_key]))
}

/// Every file of the commit is marked Viewed.
pub fn commit_viewed_mark(sha: &str) -> String {
    format!("commit-viewed:{sha}")
}

/// The commit list belongs to the PR at one head: a push lists again.
pub fn commits_cache_key(pr_url: &str, head: &str) -> (String, String) {
    (pr_url.to_string(), head.to_string())
}

/// The commit to show: a full sha of one of the PR's commits.
pub fn selected_commit<'a>(list: &'a [PrCommit], sha: &str) -> Result<&'a PrCommit, String> {
    let full = sha.len() == 40
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !full {
        return Err("Choose a commit by its full sha.".into());
    }
    list.iter()
        .find(|c| c.sha == sha)
        .ok_or_else(|| "This pull request has no such commit. Reload the commit list.".into())
}

fn text<'a>(v: &'a Value, pointer: &str) -> &'a str {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn person(v: &Value, account: &str, git: &str) -> String {
    let login = text(v, account);
    if login.is_empty() {
        text(v, git)
    } else {
        login
    }
    .to_string()
}

/// Forgejo's `GET /pulls/{n}/commits` as the list Anvil shows, in Forgejo's order: newest first (git log order).
pub fn commits_from_forgejo(commits: &[Value]) -> Vec<PrCommit> {
    commits
        .iter()
        .map(|c| {
            let message = text(c, "/commit/message");
            let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
            PrCommit {
                sha: text(c, "/sha").to_string(),
                subject: subject.trim().to_string(),
                body: body.trim().to_string(),
                author: person(c, "/author/login", "/commit/author/name"),
                authored_at: text(c, "/commit/author/date").to_string(),
                committer: person(c, "/committer/login", "/commit/committer/name"),
                committed_at: text(c, "/commit/committer/date").to_string(),
                parents: c
                    .get("parents")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|p| text(p, "/sha").to_string())
                    .collect(),
                url: text(c, "/html_url").to_string(),
                viewed: false,
            }
        })
        .collect()
}
