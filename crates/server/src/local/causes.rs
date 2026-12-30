//! The hint a session gets when it names what caused a bug (the `bug_cause` tool, finish_group's refusal): which merged
//! changes last touched the lines its fix changes, by `git blame`, with no AI run. And the check of its answer: a pull
//! request or a commit counts only once it is on the default branch. The commits that revert a pull request are read here
//! too (`reverts`). It holds no state and runs in its caller's task,
//! never on an actor's loop; the causes themselves are the issues actor's (`local/issues/causes.rs`).

use std::collections::{BTreeMap, HashSet};

use anvil_core::host_access::HostFailure;
use anvil_core::local::cause::{self, Cause};
use anvil_core::local::pr::LocalPrState;

use crate::actors::AppError;
use crate::forge::types::ForgeError;
use crate::forge::{Forge, Forges, forge_for, forgejo_signed_in, local::pr_url};
use crate::local::issues::{PrHome, StoredPr, pr_home, sign_in_for, stored_pr};
use crate::local::prs::{self, LocalPr, LocalPrs, main_checkout};
use crate::local::{commit_of, default_branch, git, git_text};
use crate::otp::Handle;
use crate::proto::anvil::v1::HeldUpRevert;

/// At most this many candidates, the most lines first.
const CANDIDATES: usize = 10;

/// The commits of a fix.
#[derive(Clone, Debug)]
pub enum Fix {
    /// A group's own: after this base, up to HEAD.
    Since(String),
    /// One commit, on the default branch or not.
    Commit(String),
}

/// A merged change that last touched lines the fix changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// Its pull request, or the commit itself when it has none.
    pub cause: Cause,
    pub title: String,
    /// When it was committed, YYYY-MM-DD.
    pub date: String,
    /// How many of the fix's lines it last touched.
    pub lines: usize,
}

/// Candidates as a session reads them.
pub fn listed(all: &[Candidate]) -> String {
    if all.is_empty() {
        return "Git names no candidate (the fix changes no line of merged code outside tests, docs, lockfiles and \
                generated files): name the cause you found."
            .into();
    }
    let lines: Vec<String> = all
        .iter()
        .map(|c| {
            format!(
                "- {} {}: \"{}\", {}, {} line{}",
                c.cause.kind(),
                c.cause.text(),
                c.title,
                c.date,
                c.lines,
                if c.lines == 1 { "" } else { "s" }
            )
        })
        .collect();
    format!(
        "The merged changes that last touched the lines the fix changes (a hint: name another when that is the cause):\n{}",
        lines.join("\n")
    )
}

/// The default branch's heads here: the remote's, and the local one, which a Local merge moves alone. With its name.
async fn mains(cwd: &str) -> Result<(String, Vec<String>), AppError> {
    let found = default_branch(cwd)
        .await
        .ok_or_else(|| AppError::Precondition("No default branch found here.".into()))?;
    let name = found.split_once('/').map_or(found.as_str(), |s| s.1);
    let mut heads = vec![];
    for r in [&found, &format!("refs/heads/{name}")] {
        heads.extend(commit_of(cwd, r).await);
    }
    heads.dedup();
    Ok((name.to_owned(), heads))
}

async fn on_main(cwd: &str, heads: &[String], sha: &str) -> bool {
    for head in heads {
        if git(cwd, &["merge-base", "--is-ancestor", sha, head])
            .await
            .is_ok()
        {
            return true;
        }
    }
    false
}

/// A pull request on the forge.
struct ForgePr {
    /// Its page's url as the forge writes it.
    url: String,
    /// That url again once it merged into the default branch, else why it can't be a cause.
    merged: Result<String, AppError>,
}

/// Reads candidates and checks answers; a cheap handle.
#[derive(Clone)]
pub struct Causes {
    forges: Handle<Forges>,
    prs: Handle<LocalPrs>,
}

impl Causes {
    pub fn new(forges: Handle<Forges>, prs: Handle<LocalPrs>) -> Self {
        Self { forges, prs }
    }

    /// Every Local PR of the repository `cwd` is in.
    async fn local_prs(&self, cwd: &str) -> Result<Vec<LocalPr>, AppError> {
        let list = prs::List {
            repo: Some(main_checkout(cwd).await?),
            open: false,
        };
        self.prs.send(list).await.map_err(prs::down)?
    }

    /// `cwd`'s repository's page on the signed-in Forgejo (`<base>/<repo>`), if it is there.
    async fn forge_page(&self, cwd: &str) -> Result<Option<String>, AppError> {
        let PrHome::Forgejo(repo) = pr_home(&self.forges, cwd).await? else {
            return Ok(None);
        };
        let base = forgejo_signed_in(&self.forges).await?;
        Ok(base.map(|b| format!("{}/{repo}", b.trim_end_matches('/'))))
    }

    /// The start of the pages of its pull requests there.
    async fn forge_pages(&self, cwd: &str) -> Result<Option<String>, AppError> {
        Ok(self.forge_page(cwd).await?.map(|p| format!("{p}/pulls/")))
    }

    /// Commit `sha`'s page on the forge; empty without one.
    pub async fn commit_page(&self, cwd: &str, sha: &str) -> Result<String, AppError> {
        let page = self.forge_page(cwd).await?;
        Ok(page.map_or_else(String::new, |p| format!("{p}/commit/{sha}")))
    }

    /// The commits on the default branch of the repository at `cwd` that revert one of these pull requests, newest
    /// first. Each links the Local PR it came through, else its page on the forge.
    pub async fn reverts(&self, cwd: &str, prs: &[String]) -> Result<Vec<HeldUpRevert>, AppError> {
        let prs: HashSet<&str> = prs.iter().map(|u| cause::pr_page(u)).collect();
        let (_, heads) = mains(cwd).await?;
        let mut args = vec![
            "log",
            "--format=%H%x00%cs%x00%B%x01",
            "--grep=^Revert \"",
            "--grep=This reverts commit",
        ];
        args.extend(heads.iter().map(String::as_str));
        let log = git_text(cwd, &args).await?;
        if log.is_empty() {
            return Ok(vec![]);
        }
        let (local, page) = (self.local_prs(cwd).await?, self.forge_page(cwd).await?);
        let pages = page.as_ref().map(|p| format!("{p}/pulls/"));
        let mut out = vec![];
        for entry in log.split('\u{1}') {
            let mut parts = entry.trim_start().splitn(3, '\0');
            let (Some(sha), Some(date), Some(message)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let Some(reverted) = cause::reverted(message) else {
                continue;
            };
            let mut of = vec![];
            for named in &reverted.shas {
                let Some(found) = commit_of(cwd, named).await else {
                    continue;
                };
                let title = git_text(cwd, &["show", "-s", "--format=%s", &found]).await?;
                of.extend(pr_of(&found, &title, &local, pages.as_deref()));
            }
            if of.is_empty()
                && let (Some(pages), Some(n)) = (&pages, reverted.number)
            {
                of.push(format!("{pages}{n}"));
            }
            if !of.iter().any(|u| prs.contains(cause::pr_page(u))) {
                continue;
            }
            let own = pr_of(sha, "", &local, None);
            let page = page.as_ref().map(|p| format!("{p}/commit/{sha}"));
            out.push(HeldUpRevert {
                sha: sha.to_owned(),
                title: message.lines().next().unwrap_or_default().to_owned(),
                date: date.to_owned(),
                url: own.or(page).unwrap_or_default(),
                ..Default::default()
            });
        }
        Ok(out)
    }

    /// The merged changes that last touched the lines `fix` changes, in the repository at `cwd`.
    pub async fn candidates(&self, cwd: &str, fix: &Fix) -> Result<Vec<Candidate>, AppError> {
        let (_, heads) = mains(cwd).await?;
        let commits =
            match fix {
                Fix::Commit(named) => vec![commit_of(cwd, named).await.ok_or_else(|| {
                    AppError::Invalid(format!("There is no commit {named} here."))
                })?],
                Fix::Since(base) => {
                    // The group's own commits: a merge of the default branch brings in others'.
                    let range = format!("{base}..HEAD");
                    let mut args = vec!["rev-list", "--no-merges", &range, "--not"];
                    args.extend(heads.iter().map(String::as_str));
                    let list = git_text(cwd, &args).await?;
                    list.lines().map(str::to_owned).collect()
                }
            };
        let mut lines: BTreeMap<String, usize> = BTreeMap::new();
        for commit in &commits {
            // The first commit of a repository has no lines before it.
            let Some(parent) = commit_of(cwd, &format!("{commit}^")).await else {
                continue;
            };
            let args = [
                "diff",
                "-U0",
                "-M",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                &parent,
                commit,
            ];
            for (path, ranges) in cause::old_lines(&git_text(cwd, &args).await?) {
                let ranges: Vec<String> =
                    ranges.iter().map(|(a, b)| format!("-L{a},{b}")).collect();
                let mut args = vec!["blame", "--porcelain", "-w"];
                args.extend(ranges.iter().map(String::as_str));
                args.extend([parent.as_str(), "--", &path]);
                // A file Git can't blame there (it was empty) names nobody: the list is only a hint.
                let Ok(blame) = git_text(cwd, &args).await else {
                    continue;
                };
                for (sha, n) in cause::blamed(&blame) {
                    *lines.entry(sha).or_default() += n;
                }
            }
        }
        if lines.is_empty() {
            return Ok(vec![]);
        }
        let mut ranked: Vec<(String, usize)> = lines.into_iter().collect();
        ranked.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        // Far more than can be shown, few enough for a command line.
        ranked.truncate(500);
        // What isn't on the default branch is the fix's own earlier work, or another branch's.
        let mut args = vec!["rev-list"];
        args.extend(ranked.iter().map(|(s, _)| s.as_str()));
        args.push("--not");
        args.extend(heads.iter().map(String::as_str));
        let off = git_text(cwd, &args).await?;
        let off: HashSet<&str> = off.lines().collect();
        ranked.retain(|(s, _)| !off.contains(s.as_str()));
        if ranked.is_empty() {
            return Ok(vec![]);
        }
        let mut args = vec!["show", "-s", "--format=%H%x00%cs%x00%s"];
        args.extend(ranked.iter().map(|(s, _)| s.as_str()));
        let said = git_text(cwd, &args).await?;
        let said: BTreeMap<&str, (&str, &str)> = said
            .lines()
            .filter_map(|l| {
                let (sha, rest) = l.split_once('\0')?;
                Some((sha, rest.split_once('\0')?))
            })
            .collect();
        let (local, pages) = (self.local_prs(cwd).await?, self.forge_pages(cwd).await?);
        let mut out: Vec<Candidate> = vec![];
        for (sha, lines) in &ranked {
            let (date, title) = said.get(sha.as_str()).copied().unwrap_or_default();
            let cause = pr_of(sha, title, &local, pages.as_deref())
                .map_or_else(|| Cause::Commit(sha.clone()), Cause::Pr);
            match out.iter_mut().find(|c| c.cause == cause) {
                Some(c) => c.lines += lines,
                None => out.push(Candidate {
                    cause,
                    title: title.to_owned(),
                    date: date.to_owned(),
                    lines: *lines,
                }),
            }
        }
        out.sort_by_key(|c| std::cmp::Reverse(c.lines));
        out.truncate(CANDIDATES);
        Ok(out)
    }

    /// A session's answer, checked in the repository at `cwd`: its pull request by its page's url, its commit by its
    /// whole sha. Refused when it isn't merged on the default branch. A squash commit is its pull request.
    pub async fn check(&self, cwd: &str, named: Cause) -> Result<Cause, AppError> {
        match named {
            Cause::None(why) => Ok(Cause::None(why)),
            Cause::Pr(named) => Ok(Cause::Pr(self.merged_pr(cwd, &named).await?)),
            Cause::Commit(named) => {
                let (main, heads) = mains(cwd).await?;
                let sha = commit_of(cwd, &named).await.ok_or_else(|| {
                    AppError::Invalid(format!("There is no commit {named} here."))
                })?;
                if !on_main(cwd, &heads, &sha).await {
                    return Err(AppError::Invalid(format!(
                        "{sha} is not on {main}: a cause is a change that merged."
                    )));
                }
                let title = git_text(cwd, &["show", "-s", "--format=%s", &sha]).await?;
                let (local, pages) = (self.local_prs(cwd).await?, self.forge_pages(cwd).await?);
                if let Some(url) = pr_of(&sha, &title, &local, pages.as_deref())
                    && let Ok(url) = self.merged_pr(cwd, &url).await
                {
                    return Ok(Cause::Pr(url));
                }
                Ok(Cause::Commit(sha))
            }
        }
    }

    /// The url of the merged pull request `named` (its url, or its number when only one has it).
    async fn merged_pr(&self, cwd: &str, named: &str) -> Result<String, AppError> {
        if let Ok(n) = named.trim_start_matches('#').parse::<u64>() {
            let local = self.local_prs(cwd).await?;
            let local = local.iter().find(|p| p.number == n);
            let forge = match pr_home(&self.forges, cwd).await? {
                PrHome::Forgejo(repo) => self.forge_pr(cwd, &repo, n).await?,
                PrHome::Local(_) => None,
            };
            return match (local, forge) {
                (Some(l), Some(f)) => Err(AppError::Invalid(format!(
                    "Two pull requests here are number {n}: name one by its url, {} or {}.",
                    pr_url(&l.repo, n),
                    f.url
                ))),
                (Some(l), None) => local_merged(cwd, l).await,
                (None, Some(f)) => f.merged,
                (None, None) => Err(AppError::Invalid(format!(
                    "There is no pull request #{n} in this repository."
                ))),
            };
        }
        let elsewhere =
            || AppError::Invalid(format!("{named} is not a pull request of this repository."));
        match stored_pr(&self.forges, named).await? {
            StoredPr::SignedOut => Err(sign_in_for(named)),
            StoredPr::Found(PrHome::Local(_), n) => {
                let all = self.local_prs(cwd).await?;
                let pr = all
                    .iter()
                    .find(|p| p.number == n && pr_url(&p.repo, n) == named);
                local_merged(cwd, pr.ok_or_else(elsewhere)?).await
            }
            StoredPr::Found(PrHome::Forgejo(repo), n) => {
                if pr_home(&self.forges, cwd).await? != PrHome::Forgejo(repo.clone()) {
                    return Err(elsewhere());
                }
                let found = self.forge_pr(cwd, &repo, n).await?;
                found.ok_or_else(elsewhere)?.merged
            }
        }
    }

    /// Pull request `n` on the forge, if there is one.
    async fn forge_pr(&self, cwd: &str, repo: &str, n: u64) -> Result<Option<ForgePr>, AppError> {
        let forge = forge_for(&self.forges, repo).await?;
        let role = anvil_core::workbench::Role::Author;
        let pr = match forge.pull(repo, n, role).await {
            Ok(pr) => pr,
            Err(ForgeError::Host(HostFailure::NotFound)) => return Ok(None),
            Err(e) => {
                return Err(AppError::Precondition(format!(
                    "Whether #{n} merged couldn't be read: {e}"
                )));
            }
        };
        let (main, _) = mains(cwd).await?;
        let merged = match pr.merged && pr.base_branch == main {
            true => Ok(pr.url.clone()),
            false => Err(not_merged(&pr.url, &main)),
        };
        Ok(Some(ForgePr {
            url: pr.url,
            merged,
        }))
    }
}

fn not_merged(url: &str, main: &str) -> AppError {
    AppError::Invalid(format!(
        "{url} has not merged into {main}: a cause is a change that merged."
    ))
}

async fn local_merged(cwd: &str, pr: &LocalPr) -> Result<String, AppError> {
    let url = pr_url(&pr.repo, pr.number);
    let (main, heads) = mains(cwd).await?;
    if pr.state == LocalPrState::Merged && on_main(cwd, &heads, &pr.merged_sha).await {
        return Ok(url);
    }
    Err(not_merged(&url, &main))
}

/// The pull request whose squash commit is `sha`: the Local PR that recorded it, else the number a forge's subject
/// ends with, on the forge's pages.
fn pr_of(sha: &str, title: &str, local: &[LocalPr], pages: Option<&str>) -> Option<String> {
    if let Some(p) = local.iter().find(|p| p.merged_sha == sha) {
        return Some(pr_url(&p.repo, p.number));
    }
    Some(format!("{}{}", pages?, cause::squash_number(title)?))
}
