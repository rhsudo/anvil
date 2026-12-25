//! `commit` and `merge_main`: a goal's session can't write the repository's `.git` (cli_dirs.rs, `Sandbox`), since Anvil
//! trusts it outside any sandbox. The session writes files, and Anvil makes its commits and merges.

use super::*;
use crate::local::{commit_of, git, git_output, git_with_index};

/// How a merge of the default branch went.
pub(super) enum Merged {
    Clean,
    /// Left in the files, under way. The files, as the session reads them.
    Conflicts(String),
    /// Git didn't begin it: why.
    Refused(AppError),
}

/// Merges `start`'s commit into the worktree's branch.
pub(super) async fn merge(worktree: &str, start: &Start) -> Result<Merged, AppError> {
    let message = format!("Merge {}", start.name);
    let args = ["merge", "--quiet", "-m", &message, &start.commit];
    let Err(why) = git(worktree, &args).await else {
        return Ok(Merged::Clean);
    };
    let files = unmerged(worktree).await?;
    Ok(match files.is_empty() {
        true => Merged::Refused(why),
        false => Merged::Conflicts(named(&files)),
    })
}

/// The files a merge under way left in conflict.
async fn unmerged(worktree: &str) -> Result<Vec<String>, AppError> {
    let out = git_text(worktree, &["diff", "--name-only", "-z", "--diff-filter=U"]).await?;
    Ok(parts(&out))
}

/// Git's `-z` output, split.
fn parts(out: &str) -> Vec<String> {
    let all = out.split('\0').filter(|p| !p.is_empty());
    all.map(str::to_owned).collect()
}

fn named(files: &[String]) -> String {
    let named: Vec<String> = files.iter().map(|f| format!("`{f}`")).collect();
    named.join(", ")
}

fn refused<T>(why: impl Into<String>) -> Result<T, AppError> {
    Err(AppError::Precondition(why.into()))
}

/// The default branch merged into the group's branch.
async fn merge_main(pool: &SqlitePool, r: &Running) -> Result<String, AppError> {
    let wt = r.worktree.as_str();
    on_branch(wt, &r.branch, "merge_main").await?;
    if commit_of(wt, "MERGE_HEAD").await.is_some() {
        return refused("A merge is under way: resolve its conflicts, then call commit.");
    }
    let status = git_text(wt, &["status", "--porcelain"]).await?;
    if !status.is_empty() {
        return refused(format!("Commit or remove these first.\n\n{status}"));
    }
    let start = start_branch(pool, &r.goal, &r.cwd).await?;
    let before = git_text(wt, &["rev-parse", "HEAD"]).await?;
    let main = &start.name;
    let done = match merge(wt, &start).await? {
        Merged::Refused(why) => return Err(why),
        Merged::Conflicts(files) => format!(
            "Conflicts with {main} in {files}. Resolve them in the files, then call commit, which ends the merge. If \
             you can't, ask with inbox_send, naming the files."
        ),
        Merged::Clean if git_text(wt, &["rev-parse", "HEAD"]).await? == before => {
            format!("Already up to date with {main}.")
        }
        Merged::Clean => format!("merged {main} at {}.", start.commit),
    };
    Ok(done + start.note.as_deref().unwrap_or_default())
}

/// The worktree's changes, or those in `paths`, as one commit. It stages in a copy of the index, so a refusal leaves
/// the worktree's own as it was, a merge's conflicts included.
async fn commit(r: &Running, message: &str, paths: &[String]) -> Result<String, AppError> {
    let wt = r.worktree.as_str();
    if message.trim().is_empty() {
        return refused("Give the commit a message.");
    }
    if co_authored(message) {
        return refused("Refused: the message has a Co-Authored-By trailer. Leave it out.");
    }
    on_branch(wt, &r.branch, "commit").await?;
    let merging = commit_of(wt, "MERGE_HEAD").await.is_some();
    if merging && !paths.is_empty() {
        return refused("A merge is under way, and is committed whole: leave `paths` out.");
    }
    let marked = marked(wt, &unmerged(wt).await?).await?;
    if !marked.is_empty() {
        let files = named(&marked);
        return refused(format!("Refused: conflict markers are left in {files}."));
    }

    let args = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
    let own = PathBuf::from(git_text(wt, &args).await?);
    // Beside it, where no session writes. One is enough: the goal is busy meanwhile. A lock is a killed git's.
    let index = own.with_file_name("anvil-index");
    let _ = tokio::fs::remove_file(index.with_extension("lock")).await;
    tokio::fs::copy(&own, &index)
        .await
        .map_err(|e| AppError::Precondition(format!("Cannot copy the worktree's index: {e}")))?;
    let made = commit_from(wt, &index, message, paths, merging).await;
    let _ = tokio::fs::remove_file(&index).await;
    made?;
    // The worktree's own index follows its new commit.
    git(wt, &["reset", "--quiet"]).await?;
    let made = git_text(wt, &["log", "-1", "--format=%h %s", "--shortstat"]).await?;
    Ok(format!("committed {made}"))
}

/// Stages in `index`, checks what it holds, and commits it.
async fn commit_from(
    wt: &str,
    index: &Path,
    message: &str,
    paths: &[String],
    merging: bool,
) -> Result<(), AppError> {
    if !merging {
        // What was staged before is none of this commit's.
        git_with_index(wt, index, &["reset", "--quiet"], &[]).await?;
    }
    let mut add = vec!["add", "--all", "--"];
    add.extend(paths.iter().map(String::as_str));
    git_with_index(wt, index, &add, &[]).await?;
    let nested = nested(wt, index, merging).await?;
    if !nested.is_empty() {
        return refused(format!(
            "Refused: {} is a git repository of its own. Remove its `.git`, or move it out of the worktree.",
            named(&nested)
        ));
    }
    let same = ["diff", "--cached", "--quiet", "HEAD"];
    if !merging && git_with_index(wt, index, &same, &[]).await.is_ok() {
        return refused("Nothing to commit.");
    }
    let commit = ["commit", "--quiet", "-m", message];
    git_with_index(wt, index, &commit, &[]).await?;
    Ok(())
}

/// Which of `files` still hold a line a conflict left. Git reads them, so a link is never followed.
async fn marked(worktree: &str, files: &[String]) -> Result<Vec<String>, AppError> {
    if files.is_empty() {
        return Ok(vec![]);
    }
    let markers = r"^(<<<<<<<|[|]{7}|>>>>>>>)( |$)";
    let mut args = vec!["grep", "-I", "-l", "-z", "-E", "-e", markers, "--"];
    args.extend(files.iter().map(String::as_str));
    let out = git_output(worktree, &args).await?;
    match out.status.code() {
        Some(0) => Ok(parts(&String::from_utf8_lossy(&out.stdout))),
        Some(1) => Ok(vec![]),
        _ => Err(crate::local::git_failed(&args, &out.stderr)),
    }
}

/// The git repositories staged in `index` that neither the branch nor the commit it merges has. Anvil's own `git status`
/// would run git inside one, outside the sandbox, with settings the session wrote.
async fn nested(worktree: &str, index: &Path, merging: bool) -> Result<Vec<String>, AppError> {
    let staged = git_with_index(worktree, index, &["ls-files", "--stage", "-z"], &[]).await?;
    let mut found = vec![];
    for entry in parts(&staged) {
        let Some((of, path)) = entry.split_once('\t') else {
            continue;
        };
        if !of.starts_with(REPOSITORY) {
            continue;
        }
        let mut known = false;
        for rev in ["HEAD", "MERGE_HEAD"] {
            if rev == "HEAD" || merging {
                let tree = git_text(worktree, &["ls-tree", rev, "--", path]).await?;
                known |= tree.starts_with(REPOSITORY);
            }
        }
        if !known {
            found.push(path.to_owned());
        }
    }
    Ok(found)
}

/// Git's mode for a repository inside another.
const REPOSITORY: &str = "160000 ";

impl GoalsServer {
    /// The group `session` works on, marked busy: nothing else runs in its worktree meanwhile.
    async fn hold_worktree(&mut self, session: &str) -> Result<Running, AppError> {
        let r = self.running_or_at_gate(session).await?;
        self.refuse_finished(&r.goal).await?;
        if !self.busy.insert(r.goal.clone()) {
            return refused(
                "This goal is busy (a verify, run_tests, finish_group or final_gate): wait for it.",
            );
        }
        Ok(r)
    }
}

impl HandleCall<goal::Commit> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Commit, _: &Ctx<Self>) -> Reply<Self, goal::Commit> {
        let r = match self.hold_worktree(&m.session).await {
            Ok(r) => r,
            Err(e) => return Reply::now(Err(e)),
        };
        Reply::then(async move {
            let done = commit(&r, &m.message, &m.paths).await;
            move |s: &mut GoalsServer| {
                s.busy.remove(&r.goal);
                done
            }
        })
    }
}

impl HandleCall<goal::MergeMain> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::MergeMain,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::MergeMain> {
        let r = match self.hold_worktree(&m.session).await {
            Ok(r) => r,
            Err(e) => return Reply::now(Err(e)),
        };
        let pool = self.pool.clone();
        Reply::then(async move {
            let done = merge_main(&pool, &r).await;
            move |s: &mut GoalsServer| {
                s.busy.remove(&r.goal);
                done
            }
        })
    }
}
