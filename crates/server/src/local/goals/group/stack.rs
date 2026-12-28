//! A goal's stacked pull requests, oldest first: which one goes first, which merge the ones above still have to take in,
//! and that sync, run off the actor's loop as part of the merge check. What is owed is read from the database, git and
//! the forge each time, so a sync cut short, or one that conflicts, is still owed at the next look.

use super::sync::{Landed, Stop, sync};
use super::*;
use crate::local::prs::{branch_sha, checked_out};
use crate::local::{commit_of, fetch_branch};

/// Where a branch's pull request is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stands {
    Merged,
    /// Its groups are closed and it is open.
    Waiting,
    Building,
    /// Given up: closed unmerged, or it never had one. Its commits land with the next one's.
    Without,
}

/// One branch of the goal and its pull request.
#[derive(Clone, Debug)]
pub(in crate::local::goals) struct Stacked {
    /// The last group on it.
    n: i64,
    branch: String,
    /// What it goes into: the nearest branch below that still lands, or the default branch.
    base: String,
    /// What it was cut from, and where its pull request points: a branch below that was given up, until the sync.
    on: String,
    url: String,
    number: Option<i64>,
    /// The head its last group finished at.
    finished: String,
    /// No later group joins it: the ones above are stacked on it.
    ends: bool,
    stands: Stands,
    /// Closed without a merge, and still watched: nothing above it merges and no group starts.
    closed: bool,
    /// What changed on it that the session hasn't been told, and what it reads now; empty when nothing.
    look: String,
    looking: String,
}

impl Stacked {
    /// What the session still has to look at.
    fn owes(&self) -> Option<&str> {
        [&self.looking, &self.look]
            .into_iter()
            .find(|l| !l.is_empty())
            .map(String::as_str)
    }

    /// Its pull request still points at a branch that was given up.
    fn astray(&self) -> bool {
        self.on != self.base
    }

    /// Nothing lands from its own pull request any more.
    fn over(&self) -> bool {
        self.ends && matches!(self.stands, Stands::Merged | Stands::Without)
    }

    fn name(&self) -> String {
        match self.number {
            Some(n) => format!("#{n}"),
            None => format!("`{}`", self.branch),
        }
    }
}

/// What merging the oldest open pull request needs (`GoalsServer::oldest`).
pub(in crate::local::goals) struct Oldest {
    pub(in crate::local::goals) number: i64,
    pub(in crate::local::goals) url: String,
    pub(in crate::local::goals) finished: String,
    pub(in crate::local::goals) unanswered: bool,
    pub(in crate::local::goals) held: Option<String>,
    pub(in crate::local::goals) above: Vec<(String, bool)>,
}

/// `goal`'s branches in the order they were cut.
async fn branches(pool: &SqlitePool, goal: &str) -> Result<Vec<Stacked>, sqlx::Error> {
    type Row = (
        i64,
        String,
        String,
        String,
        String,
        String,
        Option<i64>,
        String,
        bool,
        bool,
        String,
        String,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT n, branch, base, COALESCE(pr_url, ''), finished_head, state, pr_number, done_by, \
         ends_pr = 1, pr_closed, look, looking FROM goal_groups WHERE goal_id = ? AND branch != '' AND state != 'not_started' ORDER BY n",
    )
    .bind(goal)
    .fetch_all(pool)
    .await?;
    let mut all: Vec<Stacked> = vec![];
    for (n, branch, base, url, finished, state, number, done_by, ends, closed, look, looking) in
        rows
    {
        let stands = match state.as_str() {
            "running" => Stands::Building,
            "closed" if number.is_some() => Stands::Waiting,
            "done" if done_by == "merge" => Stands::Merged,
            _ => Stands::Without,
        };
        let base = match all.last() {
            Some(last) if last.branch == branch => all.pop().expect("the last").on,
            _ => base,
        };
        all.push(Stacked {
            n,
            on: base.clone(),
            branch,
            base,
            url,
            number,
            finished,
            ends,
            stands,
            closed,
            look,
            looking,
        });
    }
    // Lowest first, so one below has its own base already.
    for i in 0..all.len() {
        let given_up = below(&all, &all[i]).filter(|b| b.stands == Stands::Without);
        if let Some(base) = given_up.map(|b| b.base.clone()) {
            all[i].base = base;
        }
    }
    Ok(all)
}

/// The branch that `on` is stacked on.
fn below<'a>(all: &'a [Stacked], on: &Stacked) -> Option<&'a Stacked> {
    all.iter().find(|b| b.ends && b.branch == on.base)
}

/// Why the pull request at `url` can't merge yet: it was closed, the goal's session (`live`) has to look at it, or it
/// goes into another group's branch, and that one goes first. Anvil brings nothing of an ended goal up to date any more, so
/// it holds none of its pull requests either.
async fn stacked_on(
    pool: &SqlitePool,
    url: &str,
    live: impl AsyncFnOnce(&str) -> Result<bool, AppError>,
) -> Result<Option<String>, AppError> {
    let goal: Option<String> = sqlx::query_scalar(
        "SELECT gg.goal_id FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
         WHERE gg.pr_url = ? AND gg.pr_number IS NOT NULL AND g.progress = 'ready' LIMIT 1",
    )
    .bind(url)
    .fetch_optional(pool)
    .await?;
    let Some(goal) = goal else { return Ok(None) };
    let all = branches(pool, &goal).await?;
    let Some(b) = all.iter().find(|b| b.url == url) else {
        return Ok(None);
    };
    Ok(why_held(&all, b, live(&goal).await?))
}

fn why_held(all: &[Stacked], b: &Stacked, live: bool) -> Option<String> {
    if b.closed && b.stands == Stands::Waiting {
        return Some("This pull request was closed without a merge.".into());
    }
    // With no session left to look, nothing would ever end it.
    if let Some(what) = b.owes().filter(|_| live) {
        return Some(format!(
            "The goal's session looks at this pull request first: {what}."
        ));
    }
    let Some(first) = below(all, b) else {
        return b.astray().then(|| {
            format!(
                "The pull request below this one was given up: Anvil points this one at {} first.",
                b.base
            )
        });
    };
    let name = first.name();
    Some(match first.stands {
        Stands::Merged => format!(
            "This pull request is stacked on {name}, which merged: Anvil brings it up to date first."
        ),
        _ => format!("This pull request is stacked on {name}: {name} merges first."),
    })
}

/// The pull requests of a goal with one per group that wait for their merge, described, oldest first. One merged into the
/// branch below lands with that one's merge, so it waits for none of its own.
pub(in crate::local::goals) async fn waiting(
    pool: &SqlitePool,
    goal: &str,
) -> Result<Vec<String>, AppError> {
    let all = branches(pool, goal).await?;
    if !all.iter().any(|b| b.ends) {
        return Ok(vec![]);
    }
    let mut urls = vec![];
    for b in all
        .iter()
        .filter(|b| b.stands == Stands::Waiting && !b.closed)
    {
        let gate = super::super::gate::kept_for(pool, goal, b.n).await?;
        let merged: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE subject = 'goal' AND subject_id = ? AND action = 'pr_event' \
             AND json_extract(to_json, '$.kind') = 'merged' AND json_extract(to_json, '$.pr') = ?)",
        )
        .bind(goal)
        .bind(b.number)
        .fetch_one(pool)
        .await?;
        if !merged && gate.is_some_and(|g| g["described"].is_string()) {
            urls.push(b.url.clone());
        }
    }
    Ok(urls)
}

/// Whether the pull request of `on`, merged into `base`, went into the branch of an open one below it: it counts as part
/// of that one, and is done when that one merges.
pub(in crate::local::goals) async fn merged_into_open(
    pool: &SqlitePool,
    goal: &str,
    on: &str,
    base: &str,
) -> Result<bool, sqlx::Error> {
    let all = branches(pool, goal).await?;
    let on = all.iter().find(|b| b.branch == on);
    let into = on.and_then(|on| all.iter().find(|b| b.ends && b.branch == on.on));
    Ok(into.is_some_and(|b| b.branch == base && b.stands != Stands::Merged))
}

/// Whether the pull request of the goal's branch `base` merged or was given up.
pub(in crate::local::goals) async fn over(
    pool: &SqlitePool,
    goal: &str,
    base: &str,
) -> Result<bool, sqlx::Error> {
    let all = branches(pool, goal).await?;
    Ok(all.iter().any(|b| b.branch == base && b.over()))
}

/// The pull request being built, on a forge, whose one below merged or was given up: it keeps that branch as its base until
/// its group closes, so it still shows only its own group's changes. One closed keeps it too: a forge reopens none whose
/// base is gone. On Local nothing moves by itself.
pub(super) async fn held(pool: &SqlitePool, goal: &str) -> Result<Option<Stacked>, sqlx::Error> {
    let all = branches(pool, goal).await?;
    let held = all.iter().find(|b| {
        let forge = !b.url.is_empty() && crate::forge::local::parse_pr_url(&b.url).is_none();
        (b.stands == Stands::Building || b.stands == Stands::Waiting && b.closed)
            && forge
            && all.iter().any(|m| m.branch == b.on && m.over())
    });
    Ok(held.cloned())
}

/// Whether origin has `branch`, as it answers now.
pub(super) async fn on_origin(cwd: &str, branch: &str) -> Result<bool, AppError> {
    let reference = format!("refs/heads/{branch}");
    let listed = git_text(cwd, &["ls-remote", "--heads", "origin", &reference]).await?;
    Ok(!listed.is_empty())
}

/// The forge and the pull request `b`, there.
async fn on_forge(
    forges: &Handle<Forges>,
    b: &Stacked,
) -> Result<(crate::forge::RepoForge, PrHome, u64), AppError> {
    match crate::local::issues::stored_pr(forges, &b.url).await? {
        StoredPr::Found(home, number) => Ok((forge_for(forges, &home.key()).await?, home, number)),
        StoredPr::SignedOut => Err(crate::local::issues::sign_in_for(&b.url)),
    }
}

/// Points `b`'s pull request at `base`. One its forge closed with the branch it is on is opened again first: that
/// branch is pushed back for that, since a forge takes a new base only on an open one. Whether it was pushed back.
async fn point(
    forges: &Handle<Forges>,
    cwd: &str,
    b: &Stacked,
    base: &str,
) -> Result<bool, AppError> {
    let (forge, home, number) = on_forge(forges, b).await?;
    let repo = home.key();
    let failed = crate::review::pr::host_error(&repo);
    let role = anvil_core::workbench::Role::Author;
    let pr = forge.pull(&repo, number, role).await.map_err(&failed)?;
    let closed = pr.state == anvil_core::workbench::PrState::Closed;
    if !closed && pr.base_branch == base {
        return Ok(false);
    }
    let back = matches!(home, PrHome::Forgejo(_))
        && (closed || base == b.on)
        && !on_origin(cwd, &b.on).await?;
    if closed && !back {
        // The reader's close: it stays.
        return Ok(false);
    }
    if back {
        crate::local::git(cwd, &["push", "--quiet", "origin", &b.on]).await?;
    }
    let open = crate::forge::PrEdit {
        state: Some(anvil_core::workbench::PrState::Open),
        ..Default::default()
    };
    let into = crate::forge::PrEdit {
        base: Some(base.to_owned()),
        ..Default::default()
    };
    for edit in closed.then_some(open).into_iter().chain([into]) {
        let write = crate::forge::PrWrite::Edit(edit);
        if let Err(e) = forge.write(&repo, number, write).await {
            // As it was, so the next look finds the same and tries again.
            if back {
                off_origin(cwd, &b.on).await?;
            }
            return Err(failed(e));
        }
    }
    Ok(back)
}

/// `branch` deleted on origin, when it is there.
async fn off_origin(cwd: &str, branch: &str) -> Result<(), AppError> {
    if on_origin(cwd, branch).await? {
        let gone = ["push", "--quiet", "origin", "--delete", branch];
        crate::local::git(cwd, &gone).await?;
    }
    Ok(())
}

/// How the pull request of `merged` landed, with its merge's commit here. One merged into the branch below landed with
/// that one's merge.
pub(super) async fn landing(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    (goal, cwd): (&str, &str),
    merged: &Stacked,
    main: &str,
) -> Result<Landed, AppError> {
    let all = branches(pool, goal).await?;
    let (mut at, mut head) = (merged, None);
    let (number, landed) = loop {
        let (forge, home, number) = on_forge(forges, at).await?;
        let repo = home.key();
        let landed = forge
            .merged(&repo, number)
            .await
            .map_err(crate::review::pr::host_error(&repo))?;
        let Some(landed) = landed else {
            return Err(AppError::Precondition(format!("#{number} isn't merged.")));
        };
        head.get_or_insert_with(|| landed.member.head_sha.clone());
        match below(&all, at).filter(|b| b.branch == landed.member.base_branch) {
            Some(b) => at = b,
            None => break (number, landed),
        }
    };
    if let Some(main) = main.strip_prefix("origin/") {
        fetch_branch(cwd, main).await?;
    }
    if commit_of(cwd, &landed.merge_sha).await.is_none() {
        return Err(AppError::Precondition(format!(
            "The merge of #{number} ({}) isn't on {main} here.",
            landed.merge_sha
        )));
    }
    Ok(Landed {
        commit: landed.merge_sha,
        head: head.unwrap_or(landed.member.head_sha),
    })
}

/// A sync that is owed: `landed` for the first of `chain`, and each of the others after the one before it.
pub(super) struct Sync {
    pool: SqlitePool,
    forges: Handle<Forges>,
    goal: String,
    cwd: String,
    landed: Option<Stacked>,
    chain: Vec<Stacked>,
    /// The one being built that keeps the branch below it as its base (`held`).
    held: Option<Stacked>,
    /// Anvil pushed the branch the first of `chain` is on back to origin (`branch_back`): it goes again once nothing is based on it.
    back: bool,
    /// The goal is marked busy for it: no group runs, so the session's worktree has one of these branches.
    pub(super) holds: bool,
    /// What it starts from: one that conflicts isn't tried again until this changes.
    from: String,
}

/// What a sync did, for the loop to record.
pub struct Synced {
    from: String,
    /// The branches that moved: each one's last group, and its tip before and after.
    pub(in crate::local::goals) moved: Vec<(i64, String, String)>,
    /// The branches whose pull requests go into another one now, and that one's name.
    pub(in crate::local::goals) onto: Vec<(String, String)>,
    /// The branch below that it pushed back to origin for the one being built.
    pub(in crate::local::goals) back: Option<String>,
    stop: Option<Stop>,
}

impl Sync {
    pub(super) async fn run(self) -> Result<Synced, AppError> {
        let mut back = None;
        if let Some(b) = &self.held {
            let pushed = if !b.closed {
                point(&self.forges, &self.cwd, b, &b.on).await?
            } else if !on_origin(&self.cwd, &b.on).await? {
                let push = ["push", "--quiet", "origin", &b.on];
                crate::local::git(&self.cwd, &push).await?;
                true
            } else {
                false
            };
            back = pushed.then(|| b.on.clone());
        }
        if self.chain.is_empty() {
            return Ok(Synced {
                from: self.from,
                moved: vec![],
                onto: vec![],
                back,
                stop: None,
            });
        }
        let main = base_branch(&self.pool, &self.forges, &self.goal, &self.cwd).await?;
        let landed = match &self.landed {
            Some(merged) => {
                let at = (self.goal.as_str(), self.cwd.as_str());
                Some(landing(&self.pool, &self.forges, at, merged, &main).await?)
            }
            None => None,
        };
        let mut before = vec![];
        for b in &self.chain {
            before.push(branch_sha(&self.cwd, &b.branch).await?);
        }
        let names: Vec<String> = self.chain.iter().map(|b| b.branch.clone()).collect();
        // Cut short by an error, the branches it moved are still recorded: the gate's heads follow them.
        let stop = sync(&self.cwd, landed.as_ref(), &names).await;
        let (mut moved, mut onto, mut failed) = (vec![], vec![], None);
        for (b, from) in self.chain.iter().zip(before) {
            let to = branch_sha(&self.cwd, &b.branch).await?;
            if to != from {
                moved.push((b.n, from, to));
            }
        }
        let clean = match &stop {
            Ok(None) => self.chain.len(),
            Ok(Some(stop)) => names.iter().position(|b| *b == stop.branch).unwrap_or(0),
            Err(_) => 0,
        };
        if let Err(e) = self.publish(clean, &main, &mut onto).await {
            failed = Some(e);
        }
        let stop = stop.unwrap_or_else(|e| {
            failed = Some(e);
            None
        });
        if let Some(e) = failed {
            eprintln!(
                "anvil: syncing goal {}'s branches stopped: {e:?}",
                self.goal
            );
        }
        Ok(Synced {
            from: self.from,
            moved,
            onto,
            back,
            stop,
        })
    }

    /// The first `clean` branches pushed, never by force, and after each its pull request pointed at `main`, or at the
    /// branch below once the one between was given up: in that order, so its diff is never more than its own work. `onto`:
    /// those pointed elsewhere, also when a later one fails.
    async fn publish(
        &self,
        clean: usize,
        main: &str,
        onto: &mut Vec<(String, String)>,
    ) -> Result<(), AppError> {
        for (i, b) in self.chain.iter().take(clean).enumerate() {
            let forge = crate::forge::local::parse_pr_url(&b.url).is_none();
            if forge {
                crate::local::git(&self.cwd, &["push", "--quiet", "origin", &b.branch]).await?;
            }
            let to = match i == 0 && self.landed.is_some() {
                true => main,
                false if b.astray() => &b.base,
                false => continue,
            };
            let base = to.strip_prefix("origin/").unwrap_or(to);
            let back = point(&self.forges, &self.cwd, b, base).await?;
            if (back || i == 0 && self.back) && forge {
                off_origin(&self.cwd, &b.on).await?;
            }
            onto.push((b.branch.clone(), to.to_owned()));
        }
        Ok(())
    }
}

impl GoalsServer {
    pub(in crate::local::goals) async fn stacked_on(
        &self,
        url: &str,
    ) -> Result<Option<String>, AppError> {
        let live = async |goal: &str| Ok(self.live_work_session(goal).await?.is_some());
        stacked_on(self.pool(), url, live).await
    }

    /// The oldest open pull request of a goal with one per group: the only one that merges. `None` for a goal with one
    /// pull request, or with none open.
    pub(in crate::local::goals) async fn oldest(
        &self,
        goal: &str,
    ) -> Result<Option<Oldest>, AppError> {
        let all = branches(self.pool(), goal).await?;
        if !all.iter().any(|b| b.ends) {
            return Ok(None);
        }
        let mut open = all.iter().filter(|b| b.stands == Stands::Waiting);
        let Some(first) = open.next() else {
            return Ok(None);
        };
        let mut above = vec![];
        for b in open {
            above.push((
                b.finished.clone(),
                self.unanswered(goal, Some(&b.branch)).await?,
            ));
        }
        Ok(Some(Oldest {
            number: first.number.unwrap_or_default(),
            url: first.url.clone(),
            finished: first.finished.clone(),
            unanswered: self.unanswered(goal, Some(&first.branch)).await?,
            held: why_held(&all, first, self.live_work_session(goal).await?.is_some()),
            above,
        }))
    }

    /// The sync `goal` owes, if any. With no group running it marks the goal busy, since the worktree has one of the
    /// branches; a goal that is busy already waits for its next look.
    pub(super) async fn owed_sync(&mut self, goal: &str) -> Result<Option<Sync>, AppError> {
        let all = branches(self.pool(), goal).await?;
        if !all.iter().any(|b| b.ends) {
            return Ok(None);
        }
        let held = held(self.pool(), goal).await?;
        let mut chain: Vec<Stacked> = vec![];
        // Not while the session looks at one: what it commits there goes up once its gate passed.
        let looks = all
            .iter()
            .any(|b| b.stands == Stands::Waiting && !b.looking.is_empty());
        for b in all
            .iter()
            .filter(|b| b.stands == Stands::Waiting && !b.closed && !looks)
        {
            if chain.is_empty()
                || chain
                    .last()
                    .is_some_and(|last| last.ends && last.branch == b.base)
            {
                chain.push(b.clone());
            }
        }
        let landed = chain.first().and_then(|first| below(&all, first));
        let landed = landed.filter(|b| b.stands == Stands::Merged);
        let cwd: Option<String> =
            sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ? AND progress = 'ready'")
                .bind(goal)
                .fetch_optional(self.pool())
                .await?;
        let Some(cwd) = cwd else {
            return Ok(None);
        };
        let mut owed = landed.is_some() || chain.iter().any(Stacked::astray);
        // On a forge, origin's copies too: a sync cut short may have moved a branch and not pushed it.
        let local = |b: &Stacked| crate::forge::local::parse_pr_url(&b.url).is_some();
        let places: &[&str] = match chain.first().is_some_and(local) {
            true => &["refs/heads/"],
            false => &["refs/heads/", "refs/remotes/origin/"],
        };
        for (low, high) in chain.iter().zip(chain.iter().skip(1)) {
            for place in places {
                let low = commit_of(&cwd, &format!("{place}{}", low.branch)).await;
                let high = commit_of(&cwd, &format!("{place}{}", high.branch)).await;
                if let (Some(low), Some(high)) = (low, high) {
                    let has = ["merge-base", "--is-ancestor", &low, &high];
                    owed |= crate::local::git(&cwd, &has).await.is_err();
                }
            }
        }
        let mut from = landed.map(|l| l.branch.clone()).unwrap_or_default();
        for b in &chain {
            from += &format!(" {}>{}", branch_sha(&cwd, &b.branch).await?, b.base);
        }
        let back: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE subject = 'goal' AND subject_id = ? \
             AND action = 'branch_back' AND json_extract(to_json, '$.branch') = ?)",
        )
        .bind(goal)
        .bind(chain.first().map(|b| b.on.as_str()))
        .fetch_one(self.pool())
        .await?;
        let holds = all.iter().all(|b| b.stands != Stands::Building);
        // Nothing that can fail comes after the busy mark: only the sync's end takes it off.
        if !owed
            || self.stuck.get(goal) == Some(&from)
            || holds && !self.busy.insert(goal.to_owned())
        {
            // The one being built is looked at all the same.
            if held.is_none() {
                return Ok(None);
            }
            chain.clear();
        }
        Ok(Some(Sync {
            pool: self.pool.clone(),
            forges: self.forges.clone(),
            goal: goal.to_owned(),
            cwd,
            landed: landed.cloned(),
            held,
            back,
            holds: holds && !chain.is_empty(),
            chain,
            from,
        }))
    }

    /// A sync, recorded: the heads it moved, and the pull request that now goes into the default branch.
    pub(super) async fn synced(&mut self, goal: &str, done: Synced) -> Result<(), AppError> {
        match &done.stop {
            Some(stop) => {
                eprintln!(
                    "anvil: goal {goal}'s branch {} conflicts with {}",
                    stop.branch, stop.with
                );
                self.stuck.insert(goal.to_owned(), done.from.clone());
                self.conflicted(goal, &stop.branch).await?;
            }
            None if !done.onto.is_empty() => drop(self.stuck.remove(goal)),
            None => {}
        }
        self.store_sync(goal, &done).await
    }

    /// The merged pull requests' branches that nothing is based on and no worktree has: to delete. One that holds commits
    /// its merge left out is kept, and said once.
    pub(super) async fn landed_branches(&self, goal: &str) -> Result<Vec<Removal>, AppError> {
        let all = branches(self.pool(), goal).await?;
        let mut free = vec![];
        for b in &all {
            let used = |o: &Stacked| {
                o.stands != Stands::Merged && [&o.base, &o.on, &o.branch].contains(&&b.branch)
            };
            if !b.ends || b.stands != Stands::Merged || all.iter().any(used) {
                continue;
            }
            let (cwd, kept): (String, bool) = sqlx::query_as(
                "SELECT cwd, EXISTS (SELECT 1 FROM events WHERE subject = 'goal' AND subject_id = ?1 \
                 AND action = 'commits_left' AND json_extract(to_json, '$.branch') = ?2) FROM goals WHERE id = ?1",
            )
            .bind(goal)
            .bind(&b.branch)
            .fetch_one(self.pool())
            .await?;
            if kept
                || branch_sha(&cwd, &b.branch).await.is_err()
                || checked_out(&cwd, &b.branch).await?.is_some()
            {
                continue;
            }
            free.push(Removal {
                goal: goal.to_owned(),
                n: b.n,
                cwd,
                worktree: String::new(),
                branch: b.branch.clone(),
                merged: b.finished.clone(),
                actor: Actor::System("anvil"),
            });
        }
        Ok(free)
    }
}

/// What the session reads and does about a pull request that owes a look.
pub struct Look {
    goal: String,
    n: i64,
    /// What changed, as the watcher said it.
    said: String,
    /// Said to the session.
    pub(in crate::local::goals) line: String,
}

/// The goal's worktree to put on a branch: one that owes a look, or the goal's last once none does.
pub(in crate::local::goals) struct Turn {
    pool: SqlitePool,
    forges: Handle<Forges>,
    data: PathBuf,
    r: Running,
    said: Option<String>,
}

impl Turn {
    pub(in crate::local::goals) async fn run(self) -> Result<Option<Look>, AppError> {
        let (r, wt) = (&self.r, self.r.worktree.as_str());
        let mut more = String::new();
        if git_text(wt, &["branch", "--show-current"]).await? != r.branch {
            let status = git_text(wt, &["status", "--porcelain"]).await?;
            if !status.is_empty() {
                if self.said.is_none() {
                    return Ok(None);
                }
                let left = Running {
                    base: "HEAD".into(),
                    ..r.clone()
                };
                let patch = save_patch(&left, &self.data).await?;
                more = format!(" Uncommitted changes in the worktree were saved as {patch}.");
                crate::local::git(wt, &["reset", "--quiet", "--hard"]).await?;
                crate::local::git(wt, &["clean", "-fdq"]).await?;
            }
            crate::local::git(wt, &["switch", "--quiet", &r.branch]).await?;
        }
        let Some(said) = self.said else {
            return Ok(None);
        };
        if behind(&self.pool, r).await?.is_some() {
            more += " ";
            more += &match commit::merge_main(&self.pool, &self.forges, r).await {
                Ok(merged) => merged,
                Err(AppError::Precondition(why) | AppError::Invalid(why)) => why,
                Err(e) => return Err(e),
            };
        }
        Ok(Some(Look {
            line: format!(
                "{said}. The worktree is on its branch {} now.{more} Read it, fix and commit what needs it, then call \
                 final_gate: it ends this look, with or without a commit.",
                r.branch
            ),
            goal: r.goal.clone(),
            n: r.n,
            said,
        }))
    }
}

/// What the branch of `r` was cut from and hasn't taken in yet: the pull request below that merged, or new commits on an
/// open one's branch.
pub(in crate::local::goals) enum Behind {
    Merged(Box<Stacked>),
    Moved {
        branch: String,
        commit: String,
    },
    /// Nothing to take in: the pull request below was given up, and this one is still to be pointed at the branch named.
    GivenUp(String),
}

pub(in crate::local::goals) async fn behind(
    pool: &SqlitePool,
    r: &Running,
) -> Result<Option<Behind>, AppError> {
    let all = branches(pool, &r.goal).await?;
    let Some(cut) = all.iter().find(|b| b.ends && b.branch == r.base) else {
        return Ok(None);
    };
    let given_up = cut.stands == Stands::Without;
    let b = match below(&all, cut) {
        Some(b) if given_up => b,
        None if given_up => return Ok(Some(Behind::GivenUp(cut.base.clone()))),
        _ => cut,
    };
    if b.stands == Stands::Merged {
        return Ok(Some(Behind::Merged(Box::new(b.clone()))));
    }
    let Ok(tip) = branch_sha(&r.cwd, &b.branch).await else {
        return Ok(None);
    };
    let has = [
        "merge-base",
        "--is-ancestor",
        &tip,
        &format!("refs/heads/{}", r.branch),
    ];
    if crate::local::git(&r.cwd, &has).await.is_err() {
        return Ok(Some(Behind::Moved {
            branch: b.branch.clone(),
            commit: tip,
        }));
    }
    Ok(given_up.then(|| Behind::GivenUp(b.branch.clone())))
}

/// Whether the branch of `r` was cut from another group's that hasn't merged.
pub(in crate::local::goals) async fn stacked(
    pool: &SqlitePool,
    r: &Running,
) -> Result<bool, sqlx::Error> {
    let all = branches(pool, &r.goal).await?;
    Ok(all
        .iter()
        .any(|b| b.ends && b.branch == r.base && b.stands != Stands::Merged))
}

/// What of a stack holds the goal's next group: a pull request closed without a merge, or one that owes a look.
pub(in crate::local::goals) async fn stops(
    pool: &SqlitePool,
    goal: &str,
) -> Result<Option<super::super::gate::Held>, sqlx::Error> {
    use super::super::gate::Held;
    let all = branches(pool, goal).await?;
    let open = || all.iter().filter(|b| b.stands == Stands::Waiting);
    let closed = open().find(|b| b.closed).map(|b| Held::Closed {
        pr: b.name(),
        url: b.url.clone(),
    });
    Ok(closed.or_else(|| {
        open().find(|b| b.owes().is_some()).map(|b| Held::Look {
            pr: b.name(),
            url: b.url.clone(),
        })
    }))
}

/// What a goal's last pull request is reviewed against, so that the diff is the whole goal's.
pub(in crate::local::goals) struct Whole {
    pub(in crate::local::goals) pool: SqlitePool,
    pub(in crate::local::goals) forges: Handle<Forges>,
    pub(in crate::local::goals) r: Running,
    /// Where the pull request goes.
    pub(in crate::local::goals) into: String,
}

impl Whole {
    /// A commit with the head's files, but for each one the goal changed: that one as it was before group 1. So what
    /// merged already is in the diff, and what others changed on the default branch meanwhile isn't. No branch has it.
    pub(in crate::local::goals) async fn base(&self) -> Result<String, AppError> {
        let (r, wt) = (&self.r, self.r.worktree.as_str());
        let all = branches(&self.pool, &r.goal).await?;
        let main = base_branch(&self.pool, &self.forges, &r.goal, &r.cwd).await?;
        let mut before = None;
        let mut files: Vec<String> = vec![];
        for b in &all {
            // Each pull request's own diff: its merge's, or its branch's since the one below.
            let (from, to) = if b.stands == Stands::Merged {
                let at = (r.goal.as_str(), r.cwd.as_str());
                let landed = landing(&self.pool, &self.forges, at, b, &main).await?;
                (format!("{}^1", landed.commit), landed.commit)
            } else if commit_of(wt, &format!("refs/heads/{}", b.branch))
                .await
                .is_some()
            {
                let base = if b.branch == r.branch {
                    &self.into
                } else {
                    &b.base
                };
                let from = git_text(wt, &["merge-base", base, &b.branch]).await?;
                (from, b.branch.clone())
            } else {
                continue;
            };
            before.get_or_insert_with(|| from.clone());
            let args = ["diff", "--name-only", "--no-renames", "-z", &from, &to];
            let out = git_text(wt, &args).await?;
            files.extend(out.split('\0').filter(|f| !f.is_empty()).map(str::to_owned));
        }
        let before =
            before.ok_or_else(|| AppError::Precondition("none of its branches is here".into()))?;
        files.sort();
        files.dedup();
        let index = own_index(wt).await?.with_file_name("anvil-whole-index");
        let made = async {
            crate::local::git_with_index(wt, &index, &["read-tree", "HEAD"], &[]).await?;
            // In parts: a command line has a longest length.
            for part in files.chunks(200) {
                let mut args = vec!["--literal-pathspecs", "reset", "--quiet", &before, "--"];
                args.extend(part.iter().map(String::as_str));
                crate::local::git_with_index(wt, &index, &args, &[]).await?;
            }
            crate::local::git_with_index(wt, &index, &["write-tree"], &[]).await
        }
        .await;
        if let Err(e) = tokio::fs::remove_file(&index).await {
            eprintln!("anvil: removing {} failed: {e}", index.display());
        }
        let message = "What the goal changed, as it was before it";
        git_text(wt, &["commit-tree", &made?, "-p", &before, "-m", message]).await
    }
}

impl GoalsServer {
    /// The last group on the finished pull request `is` picks, in a goal with one per group: no group joins it any more.
    async fn finished_pr(
        &self,
        goal: &str,
        is: impl Fn(&Stacked) -> bool,
    ) -> Result<Option<i64>, AppError> {
        let all = branches(self.pool(), goal).await?;
        let over = !to_build(self.pool(), goal).await?;
        Ok(all
            .iter()
            .find(|b| b.stands == Stands::Waiting && (b.ends || over) && is(b))
            .filter(|_| all.iter().any(|b| b.ends))
            .map(|b| b.n))
    }

    /// Whether PR `number` stays watched once it is closed without a merge.
    pub(in crate::local::goals) async fn stays_watched(
        &self,
        goal: &str,
        number: i64,
    ) -> Result<bool, AppError> {
        let is = |b: &Stacked| b.number == Some(number);
        Ok(self.finished_pr(goal, is).await?.is_some())
    }

    /// Something changed on PR `number` that the goal's session must act on. Kept until the session can look, when the pull
    /// request is a finished one of a goal with one per group and the session is live; else false, and the caller tells it.
    pub(in crate::local::goals) async fn owes_look(
        &self,
        m: &goal::OwesLook,
    ) -> Result<bool, AppError> {
        let is = |b: &Stacked| b.number == Some(m.number);
        let Some(n) = self.finished_pr(&m.goal, is).await? else {
            return Ok(false);
        };
        if self.live_work_session(&m.goal).await?.is_none() {
            return Ok(false);
        }
        self.store_look(&m.goal, n, &m.said).await?;
        Ok(true)
    }

    /// The goal whose pull request is at `url`, and its work session while that is live.
    async fn made_by(&self, url: &str) -> Result<Option<(String, String)>, AppError> {
        let goals: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT goal_id FROM goal_groups WHERE pr_url = ?")
                .bind(url)
                .fetch_all(self.pool())
                .await?;
        for goal in goals {
            if let Some((session, _)) = self.live_work_session(&goal).await? {
                return Ok(Some((goal, session)));
            }
        }
        Ok(None)
    }

    /// A sync stopped at `branch`: its pull request owes a look, unless its own gate is still to come, which takes it in.
    async fn conflicted(&self, goal: &str, branch: &str) -> Result<(), AppError> {
        let all = branches(self.pool(), goal).await?;
        let n = self.finished_pr(goal, |b| b.branch == branch).await?;
        let Some(b) = all.iter().find(|b| Some(b.n) == n) else {
            return Ok(());
        };
        if super::super::gate::unpassed(self.pool(), goal).await? == Some(b.n) {
            return Ok(());
        }
        let said = format!("{} conflicts with the pull request below it", b.name());
        self.store_look(goal, b.n, &said).await
    }

    /// Puts the worktree on the oldest branch that owes a look, once no group runs and the last closed one's own gate is
    /// done. `wake`: only for a session at rest, also when it was never told of the look it has. Without one, the
    /// worktree goes back to the goal's last branch.
    pub(in crate::local::goals) async fn next_look(
        &self,
        goal: &str,
        wake: bool,
    ) -> Result<Option<Turn>, AppError> {
        let all = branches(self.pool(), goal).await?;
        if !all.iter().any(|b| b.ends)
            || all.iter().any(|b| b.stands == Stands::Building)
            || self.busy.contains(goal)
            || super::super::gate::unpassed(self.pool(), goal)
                .await?
                .is_some()
        {
            return Ok(None);
        }
        let rests = matches!(
            self.live_work_session(goal).await?,
            Some((_, SessionState::Awaiting))
        );
        if wake && !rests {
            return Ok(None);
        }
        let mut open = all
            .iter()
            .filter(|b| b.stands == Stands::Waiting && !b.closed);
        let now = open.clone().find(|b| !b.looking.is_empty());
        let (b, said) = match (now, open.find(|b| !b.look.is_empty()), all.last()) {
            (Some(now), ..) if wake => (now, Some(now.looking.clone())),
            (Some(_), ..) => return Ok(None),
            (None, Some(next), _) => (next, Some(next.look.clone())),
            (None, None, Some(last)) if !wake => (last, None),
            _ => return Ok(None),
        };
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT gg.worktree, g.cwd FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE g.id = ? AND g.progress = 'ready' AND gg.worktree != '' ORDER BY gg.n DESC LIMIT 1",
        )
        .bind(goal)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|(worktree, cwd)| Turn {
            pool: self.pool.clone(),
            forges: self.forges.clone(),
            data: self.data_dir(),
            r: Running {
                goal: goal.to_owned(),
                n: b.n,
                worktree,
                base: b.base.clone(),
                branch: b.branch.clone(),
                cwd,
            },
            said,
        }))
    }

    /// The group whose pull request the goal's session looks at now.
    pub(in crate::local::goals) async fn looking(
        &self,
        goal: &str,
    ) -> Result<Option<i64>, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT n FROM goal_groups WHERE goal_id = ? AND state = 'closed' AND looking != ''",
        )
        .bind(goal)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Reads the goal's pull requests again while one is closed without a merge: it may be open by now.
    async fn reads_closed(&mut self, goal: &str, me: &Ctx<Self>) -> Result<(), AppError> {
        let closed: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state = 'closed' AND pr_closed)",
        )
        .bind(goal)
        .fetch_one(self.pool())
        .await?;
        if closed && !self.merges.contains_key(goal) {
            self.check_merges(goal, me).await?;
        }
        Ok(())
    }

    /// A pull request closed without a merge is open again: the goal's next group starts, when nothing else holds it.
    pub(super) async fn go_on(&mut self, goal: &str, me: &Ctx<Self>) -> Result<(), AppError> {
        let next: Option<(i64, String)> = sqlx::query_as(
            "SELECT gg.n, g.kind FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id WHERE g.id = ?1 \
             AND g.progress = 'ready' AND gg.state = 'not_started' AND NOT EXISTS \
             (SELECT 1 FROM goal_groups WHERE goal_id = ?1 AND state = 'running') ORDER BY gg.n LIMIT 1",
        )
        .bind(goal)
        .fetch_optional(self.pool())
        .await?;
        let Some((n, kind)) = next else {
            return Ok(());
        };
        if super::super::gate::holds(self.pool(), goal)
            .await?
            .is_none()
            && self.live_work_session(goal).await?.is_some()
            && self.next_group_waits(goal).await.is_ok()
        {
            self.send_start(goal, n, kind, me);
        }
        Ok(())
    }
}

impl HandleCall<goal::OwesLook> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::OwesLook,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::OwesLook> {
        Reply::now(self.owes_look(&m).await)
    }
}

impl HandleCall<goal::MadeBy> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::MadeBy(url): goal::MadeBy,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::MadeBy> {
        Reply::now(self.made_by(&url).await)
    }
}

impl HandleCall<goal::NextLook> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::NextLook,
        me: &Ctx<Self>,
    ) -> Reply<Self, goal::NextLook> {
        // Nothing else reads a reopened one while no page shows the goal.
        if m.wake
            && let Err(e) = self.reads_closed(&m.goal, me).await
        {
            return Reply::now(Err(e));
        }
        let turn = match self.next_look(&m.goal, m.wake).await {
            Ok(Some(turn)) => turn,
            Ok(None) => return Reply::now(Ok(None)),
            Err(e) => return Reply::now(Err(e)),
        };
        self.busy.insert(m.goal.clone());
        Reply::then(async move {
            let done = turn.run().await;
            move |s: &mut GoalsServer| {
                s.busy.remove(&m.goal);
                done
            }
        })
    }
}

impl HandleCall<goal::Looks> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Looks, _: &Ctx<Self>) -> Reply<Self, goal::Looks> {
        Reply::now(self.store_looking(&m.0.goal, m.0.n, &m.0.said).await)
    }
}

impl HandleCall<goal::Looked> for GoalsServer {
    async fn handle_call(&mut self, m: goal::Looked, _: &Ctx<Self>) -> Reply<Self, goal::Looked> {
        Reply::now(self.store_looking(&m.goal, m.n, "").await)
    }
}
