//! `commit` and `merge_main`: a goal's session can't write the repository's `.git` (cli_dirs.rs, `Sandbox`), since Anvil
//! trusts it outside any sandbox. The session writes files, and Anvil makes its commits and merges.

use super::*;
use crate::local::{REPOSITORY, add_all, commit_of, git, git_output, git_with_index};
use anvil_core::diff::size;

/// How a merge of the default branch went.
pub(super) enum Merged {
    Clean,
    /// Left in the files, under way. The files, as the session reads them.
    Conflicts(String),
    /// Git didn't begin it: why.
    Refused(AppError),
}

/// Merges `start`'s commit into the worktree's branch. Never with `git merge`, but for a fast-forward: it stashes first,
/// which runs git inside a nested repository, with the programs its own config names, when `.gitmodules` asks for it.
pub(super) async fn merge(worktree: &str, start: &Start) -> Result<Merged, AppError> {
    let theirs = start.commit.as_str();
    let forward = ["merge", "--ff-only", "--quiet", theirs];
    if git(worktree, &forward).await.is_ok() {
        return Ok(Merged::Clean);
    }
    let bases = match git_text(worktree, &["merge-base", "--all", "HEAD", theirs]).await {
        Ok(bases) => bases,
        Err(why) => return Ok(Merged::Refused(why)),
    };
    let mut args = vec!["merge-recursive"];
    args.extend(bases.lines());
    args.extend(["--", "HEAD", theirs]);
    let out = git_output(worktree, &args).await?;
    let files = unmerged(worktree).await?;
    // 0 is clean and 1 a conflict, which lists its files. Anything else didn't merge, and is never committed as if it had.
    if !matches!(
        (out.status.code(), files.is_empty()),
        (Some(0), true) | (Some(1), false)
    ) {
        let why = crate::local::git_failed(&args, &out.stderr);
        return Ok(Merged::Refused(why));
    }
    // What makes it a merge under way, as `git merge` writes it (`update-ref` refuses the name).
    let path = ["rev-parse", "--path-format=absolute", "--git-path"];
    let head = git_text(worktree, &[&path[..], &["MERGE_HEAD"]].concat()).await?;
    tokio::fs::write(&head, format!("{theirs}\n"))
        .await
        .map_err(|e| AppError::Precondition(format!("Cannot write {head}: {e}")))?;
    if !files.is_empty() {
        return Ok(Merged::Conflicts(named(&files)));
    }
    let message = format!("Merge {}", start.name);
    Ok(
        match git(worktree, &["commit", "--quiet", "-m", &message]).await {
            Ok(_) => Merged::Clean,
            Err(why) => Merged::Refused(why),
        },
    )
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

/// The default branch merged into the group's branch; into one stacked on another group's, that branch, or only up to its
/// merge once its pull request merged.
pub(super) async fn merge_main(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    r: &Running,
) -> Result<String, AppError> {
    let wt = r.worktree.as_str();
    on_branch(wt, &r.branch, "merge_main").await?;
    if commit_of(wt, "MERGE_HEAD").await.is_some() {
        return refused("A merge is under way: resolve its conflicts, then call commit.");
    }
    let status = git_text(wt, &["status", "--porcelain"]).await?;
    if !status.is_empty() {
        return refused(format!("Commit or remove these first.\n\n{status}"));
    }
    let below = stack::behind(pool, r).await?;
    let mut start = match &below {
        // Its own diff would show the default branch's changes.
        Some(stack::Behind::Moved { branch, commit }) => Start {
            name: branch.clone(),
            commit: commit.clone(),
            note: None,
        },
        None | Some(stack::Behind::GivenUp(_)) if stack::stacked(pool, r).await? => {
            return Ok(format!("Already up to date with {}.", r.base));
        }
        _ => start_branch(pool, forges, &r.goal, &r.cwd).await?,
    };
    // The pull request below merged: its merge is taken in as the sync takes it, so only what truly conflicts is left.
    if let Some(stack::Behind::Merged(merged)) = below {
        let landed = stack::landing(pool, forges, (&r.goal, &r.cwd), &merged, &start.name).await?;
        let branch = [r.branch.clone()];
        match sync::sync(&r.cwd, Some(&landed), &branch).await? {
            None => {
                return Ok(format!(
                    "This branch has the merge of the pull request below, and {} up to it.",
                    start.name
                ));
            }
            Some(stop) => start.commit = stop.with,
        }
    }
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

    let own = own_index(wt).await?;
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

/// The changed lines of `r`'s pull request as committed. None when git can't say: it only feeds a warning.
async fn changed_lines(pool: &SqlitePool, forges: &Handle<Forges>, r: &Running) -> Option<u64> {
    let on = (r.branch.as_str(), r.base.as_str());
    let into = pr_target(pool, forges, &r.goal, &r.cwd, on).await.ok()?;
    let range = format!("{into}...HEAD");
    let out = git_text(&r.worktree, &["diff", "--numstat", "-z", &range, "--"]).await;
    Some(size::changed_lines(&out.ok()?))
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
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    add_all(wt, index, &[], &paths, &[]).await?;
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

/// The git repositories staged in `index` that neither the branch nor the commit it merges has. A commit would hold only
/// such a repository's commit id, never its files.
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
        let (pool, forges) = (self.pool.clone(), self.forges.clone());
        Reply::then(async move {
            let done = commit(&r, &m.message, &m.paths).await;
            let lines = match &done {
                Ok(_) => changed_lines(&pool, &forges, &r).await,
                Err(_) => None,
            };
            move |s: &mut GoalsServer| {
                s.busy.remove(&r.goal);
                let (goal, branch) = (r.goal, r.branch);
                done.map(|said| goal::Committed {
                    said,
                    size: lines.map(|lines| goal::Counted {
                        goal,
                        branch,
                        lines,
                    }),
                })
            }
        })
    }
}

impl HandleCall<goal::Counted> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Counted, _: &Ctx<Self>) -> Reply<Self, goal::Counted> {
        Reply::now(self.store_lines(&m.goal, &m.branch, m.lines).await)
    }
}

impl HandleCall<goal::LargePr> for GoalsServer {
    async fn handle_call(&mut self, m: goal::LargePr, _: &Ctx<Self>) -> Reply<Self, goal::LargePr> {
        let lines: Result<Option<i64>, sqlx::Error> = sqlx::query_scalar(
            "SELECT MAX(o.lines) FROM goal_groups gg JOIN goal_groups o ON o.goal_id = gg.goal_id \
             AND o.branch = gg.branch WHERE gg.session_id = ? AND gg.state = 'running'",
        )
        .bind(&m.session)
        .fetch_one(self.pool())
        .await;
        Reply::now(
            lines
                .map(|n| size::large_pr(n.unwrap_or_default() as u64))
                .map_err(Into::into),
        )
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
        let (pool, forges) = (self.pool.clone(), self.forges.clone());
        Reply::then(async move {
            let done = merge_main(&pool, &forges, &r).await;
            move |s: &mut GoalsServer| {
                s.busy.remove(&r.goal);
                done
            }
        })
    }
}
