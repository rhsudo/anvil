//! Goal state's one owner: every write to `goals` and `goal_groups` is a GoalsServer method here, run in its loop.

use super::group::finish::Finishing;
use super::group::stack::Synced;
use super::group::{
    Cancelled, Closed, MergeRead, PrRead, Removal, Removed, Running, Started, close_group_issues,
    close_issue, goal_continues, group_change, to_build,
};
use super::*;
use crate::local::spans;

impl GoalsServer {
    /// The one way a goal reaches an end state: `to`, from the progress read in this transaction. `Ok(None)` when the
    /// goal can't take `to` from there: finished already, a setup end once past setup, or Done with groups left.
    /// Ended: running groups are carried (`carry`) or not started again (a closed issue's end, which leaves its other
    /// groups as they are); with `carry`, every group not done is carried. A setup's issue is open again. `after_end` follows its commit.
    pub(super) async fn transition(
        &self,
        goal: &str,
        to: GoalEnd,
        actor: &Actor,
    ) -> Result<Option<Progress>, AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let Some((from, session)) = self.transition_in(&mut tx, goal, &to, actor).await? else {
            return Ok(None);
        };
        self.ledger.commit(tx).await?;
        self.after_end(goal, &to, &session).await?;
        Ok(Some(from))
    }

    /// What follows every end of a goal, once it is committed: its live work session ends (closed when the goal is done,
    /// else cancelled) and its waiting proposal is withdrawn. Before any worktree goes: a live CLI never loses its
    /// folder. An end but Done also ends its plan council and removes the worktree made at its start when no group owns
    /// it; a done goal's worktrees are its caller's to remove.
    pub(super) async fn after_end(
        &self,
        goal: &str,
        to: &GoalEnd,
        session: &str,
    ) -> Result<(), AppError> {
        let done = matches!(to, GoalEnd::Done);
        if !session.is_empty() {
            let state = if done {
                SessionState::Closed
            } else {
                SessionState::Cancelled
            };
            if let Err(e) = end_live_work_session(&self.terminals, session, state).await {
                eprintln!("anvil: ending goal {goal}'s work session failed: {e:?}");
            }
        }
        // By goal, not by its session: a repository session proposes for the goals it sets up, one card at a time.
        let list = self.board.watch();
        let proposers: Vec<String> = list
            .borrow()
            .proposals
            .iter()
            .filter(|p| p.goal_id == goal)
            .map(|p| p.session_id.clone())
            .collect();
        for proposer in proposers {
            self.board.withdraw(&proposer).await;
        }
        if done {
            return Ok(());
        }
        if let Err(e) = self.end_council(goal).await {
            eprintln!("anvil: ending goal {goal}'s plan council failed: {e:?}");
        }
        let cwd: String = sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
            .bind(goal)
            .fetch_one(self.pool())
            .await?;
        self.drop_setup_worktree(goal, &cwd).await;
        Ok(())
    }

    /// `transition`'s decision and writes in the caller's transaction, so a group's done and its goal's done commit
    /// together. The progress it came from and the goal's setup session; the caller commits, then
    /// calls `after_end`.
    pub(super) async fn transition_in(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        goal: &str,
        to: &GoalEnd,
        actor: &Actor,
    ) -> Result<Option<(Progress, String)>, AppError> {
        if let GoalEnd::Ended { reason, .. } = to
            && reason.trim().is_empty()
        {
            return Err(AppError::Invalid("Say why the goal ends here.".into()));
        }
        let row: Option<(String, Option<String>, String)> = sqlx::query_as(
            "SELECT progress, issue_id, COALESCE(session_id, '') FROM goals WHERE id = ?",
        )
        .bind(goal)
        .fetch_optional(&mut **tx)
        .await?;
        let (from, issue, session) =
            row.ok_or_else(|| AppError::Invalid("No such goal.".into()))?;
        let Some(from) = Progress::parse(&from) else {
            return Ok(None);
        };
        let setup = from == Progress::Setup;
        let allowed = match &to {
            GoalEnd::Done => {
                let open: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state != 'done')",
                )
                .bind(goal)
                .fetch_one(&mut **tx)
                .await?;
                from == Progress::Ready && !open
            }
            GoalEnd::Ended { .. } => from.unfinished(),
            GoalEnd::SetupCancelled => setup,
            // A one-shot is ready from the start: its first session never started while no group ever ran.
            GoalEnd::SetupFailed { .. } => {
                setup
                    || (from == Progress::Ready
                        && !sqlx::query_scalar::<_, bool>(
                            "SELECT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state != 'not_started')",
                        )
                        .bind(goal)
                        .fetch_one(&mut **tx)
                        .await?)
            }
        };
        if !allowed {
            return Ok(None);
        }
        let (progress, detail) = match &to {
            GoalEnd::Done => (Progress::Done, json!({ "progress": "done" })),
            GoalEnd::Ended { reason, .. } => (
                Progress::Ended,
                json!({ "progress": "ended", "reason": reason.trim() }),
            ),
            GoalEnd::SetupCancelled => (
                Progress::SetupCancelled,
                json!({ "progress": "setup_cancelled" }),
            ),
            GoalEnd::SetupFailed { why } => (
                Progress::SetupFailed,
                json!({ "progress": "setup_failed", "why": why }),
            ),
        };
        match &to {
            GoalEnd::Done => {
                close_issue(tx, actor, goal).await?;
                crate::local::inbox::close_goal_threads(tx, actor, goal).await?;
            }
            GoalEnd::Ended { carry, .. } => {
                sqlx::query(
                    "UPDATE goal_groups SET state = CASE WHEN ? THEN 'carried' ELSE 'not_started' END \
                     WHERE goal_id = ? AND state != 'done' AND (? OR state = 'running')",
                )
                .bind(carry)
                .bind(goal)
                .bind(carry)
                .execute(&mut **tx)
                .await?;
                crate::local::inbox::close_goal_threads(tx, actor, goal).await?;
            }
            GoalEnd::SetupCancelled | GoalEnd::SetupFailed { .. } => {}
        }
        if (setup || progress == Progress::SetupFailed)
            && progress != Progress::Done
            && let Some(issue) = &issue
        {
            reopen_setup_issue(tx, goal, issue).await?;
        }
        sqlx::query(
            "UPDATE goals SET progress = ?, ended_reason = CASE WHEN ? THEN ? ELSE ended_reason END, \
             updated_ms = ? WHERE id = ?",
        )
        .bind(progress.as_str())
        .bind(progress == Progress::Ended)
        .bind(detail["reason"].as_str().unwrap_or_default())
        .bind(now_ms())
        .bind(goal)
        .execute(&mut **tx)
        .await?;
        let change = Change {
            subject: Subject::Goal,
            id: goal,
            action: "progress",
            from: json!({ "progress": from.as_str() }),
            to: detail,
        };
        ledger::record(tx, actor, change).await?;
        Ok(Some((from, session)))
    }

    /// A group's start, made off the loop, recorded: the group running in its session, worktree and branch, with the
    /// goal's PR it shares or opened. Only a group not started of a goal still ready: one that ended while the start
    /// ran (its issue closed) is refused, and the caller ends the session. A PR it kept from another branch stays with that
    /// branch.
    pub(super) async fn start_running(&self, goal: &str, s: &Started) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let started = sqlx::query(
            "UPDATE goal_groups SET state = 'running', session_id = ?1, plan_session_id = '', \
             planned_ms = NULL, \
             pr_number = CASE WHEN branch IN ('', ?2) THEN pr_number END, \
             pr_url = CASE WHEN branch IN ('', ?2) THEN pr_url ELSE '' END, branch = ?2, worktree = ?3, base = ?4, patch_path = '', finished_head = '', \
             finishing = '' WHERE goal_id = ?5 AND n = ?6 \
             AND state = 'not_started' AND EXISTS (SELECT 1 FROM goals WHERE id = ?5 AND progress = ?7)",
        )
        .bind(&s.session)
        .bind(&s.branch)
        .bind(&s.worktree)
        .bind(&s.base)
        .bind(goal)
        .bind(s.n)
        .bind(Progress::Ready.as_str())
        .execute(&mut *tx)
        .await?;
        if started.rows_affected() == 0 {
            return Err(AppError::Precondition(
                "The goal ended or the group moved on while it started: the start is undone."
                    .into(),
            ));
        }
        // The goal's one work session: one started for this group (a one-shot's, or a restart's after the last one
        // ended with its worktree) is the goal's from now on.
        sqlx::query(
            "UPDATE goals SET session_id = ?1 WHERE id = ?2 AND (?3 OR COALESCE(session_id, '') = '')",
        )
        .bind(&s.session)
        .bind(goal)
        .bind(s.fresh)
        .execute(&mut *tx)
        .await?;
        if let Some((kind, model)) = &s.agent {
            sqlx::query("UPDATE goals SET kind = ?, model = ? WHERE id = ?")
                .bind(kind.as_str())
                .bind(model)
                .bind(goal)
                .execute(&mut *tx)
                .await?;
        }
        if let Some((number, url)) = &s.pr {
            sqlx::query(
                "UPDATE goal_groups SET pr_number = ?, pr_url = ? WHERE goal_id = ? AND n = ?",
            )
            .bind(number)
            .bind(url)
            .bind(goal)
            .bind(s.n)
            .execute(&mut *tx)
            .await?;
        }
        let change = group_change(
            goal,
            s.n,
            "group",
            json!({ "state": "not_started" }),
            json!({ "state": "running", "session": s.session, "branch": s.branch }),
        );
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        if let Some((repo, number, url)) = &s.opened {
            self.store_pr(&mut tx, &Actor::Reader, goal, s.n, (repo, *number, url))
                .await?;
        }
        self.ledger.commit(tx).await?;
        // The session list names a session's goal: send it now, so the link shows at once.
        if let Err(e) = self.terminals.relist() {
            eprintln!("anvil: listing sessions after a goal link failed: {e:?}");
        }
        Ok(())
    }

    /// A group's Close, made off the loop, recorded: its PR when Close opened one, then the group closed, only from
    /// running (an ended goal's carried group stays carried, and says so).
    pub(super) async fn close_running(&self, r: &Running, c: &Closed) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        if let Some((repo, number, url)) = &c.opened {
            self.store_pr(&mut tx, &Actor::Reader, &r.goal, r.n, (repo, *number, url))
                .await?;
        }
        let closed = sqlx::query(
            "UPDATE goal_groups SET state = 'closed', \
             ends_pr = (SELECT prs = ? FROM goals WHERE id = goal_id) \
             WHERE goal_id = ? AND n = ? AND state = 'running'",
        )
        .bind(Prs::PerGroup.as_str())
        .bind(&r.goal)
        .bind(r.n)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        if closed {
            let change = group_change(
                &r.goal,
                r.n,
                "group",
                json!({ "state": "running" }),
                json!({ "state": "closed", "pushed": c.pushed }),
            );
            ledger::record(&mut tx, &Actor::Reader, change).await?;
        }
        // The PR it opened is kept either way.
        self.ledger.commit(tx).await?;
        if !closed {
            return Err(AppError::Precondition(
                "The group stopped running while it closed (its goal ended): it stays as it is."
                    .into(),
            ));
        }
        Ok(())
    }

    /// Marks `step` as the group's step whose verify runs now ('' when none), in the caller's transaction.
    pub(super) async fn verifying(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        goal: &str,
        n: i64,
        step: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE goal_groups SET verifying = ? WHERE goal_id = ? AND n = ?")
            .bind(step)
            .bind(goal)
            .bind(n)
            .execute(&mut **tx)
            .await
            .map(|_| ())
    }

    /// The page says "Checking…" on `step` while its verify runs, and the reader can't tick it: recorded.
    pub(super) async fn mark_verifying(
        &self,
        goal: &str,
        n: i64,
        step: &str,
        actor: &Actor,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        self.verifying(&mut tx, goal, n, step).await?;
        let change = group_change(goal, n, "verifying", Value::Null, json!({ "step": step }));
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await
    }

    /// A verify that stopped (its task panicked): "Checking…" ends, with no result.
    pub(super) async fn clear_verifying(
        &self,
        goal: &str,
        n: i64,
        actor: &Actor,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        self.verifying(&mut tx, goal, n, "").await?;
        let change = group_change(goal, n, "verifying", Value::Null, json!({ "step": "" }));
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await
    }

    /// A group's PR, opened: kept on the group, and linked to the goal's issue (never its text). The goal's done
    /// closes the issue: an earlier group's merge must not. `pr`: its repository, number and url.
    pub(super) async fn store_pr(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        actor: &Actor,
        goal: &str,
        n: i64,
        (repo, number, url): (&str, i64, &str),
    ) -> Result<(), AppError> {
        sqlx::query("UPDATE goal_groups SET pr_number = ?, pr_url = ? WHERE goal_id = ? AND n = ?")
            .bind(number)
            .bind(url)
            .bind(goal)
            .bind(n)
            .execute(&mut **tx)
            .await?;
        let change = group_change(
            goal,
            n,
            "pr",
            Value::Null,
            json!({ "pr": number, "url": url }),
        );
        ledger::record(tx, actor, change).await?;
        let issue: Option<String> = sqlx::query_scalar("SELECT issue_id FROM goals WHERE id = ?")
            .bind(goal)
            .fetch_one(&mut **tx)
            .await?;
        // A lane's goal has no issue of its own: its groups' issues close with their PRs.
        if let Some(issue) = issue {
            sqlx::query(
                "INSERT INTO issue_links (issue_id, repo, number, url, added_ms, by_goal) VALUES (?, ?, ?, ?, ?, 1) \
                 ON CONFLICT DO UPDATE SET by_goal = 1",
            )
            .bind(&issue)
            .bind(repo)
            .bind(number)
            .bind(url)
            .bind(now_ms())
            .execute(&mut **tx)
            .await?;
            let linked = Change {
                subject: Subject::Issue,
                id: &issue,
                action: "linked",
                from: Value::Null,
                to: json!({ "repo": repo, "pr": number, "url": url, "goal": goal, "group": n }),
            };
            ledger::record(tx, actor, linked).await?;
        }
        Ok(())
    }

    /// A group's cancel, done off the loop, recorded: the group's work and worktree as the cancel left them, its steps
    /// open again, and a group still running not started again (an ended goal's group stays carried). What went wrong
    /// off the loop comes back as an error once it is recorded.
    pub(super) async fn apply_cancel(&self, c: Cancelled) -> Result<(), AppError> {
        let Cancelled {
            r,
            patch,
            kept,
            shared,
            problems,
        } = c;
        let mut tx = crate::begin(self.pool()).await?;
        let state: String =
            sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(&r.goal)
                .bind(r.n)
                .fetch_one(&mut *tx)
                .await?;
        let state = if state == "running" {
            "not_started".to_owned()
        } else {
            state
        };
        sqlx::query(
            "UPDATE goal_groups SET state = ?, patch_path = ?, worktree = ?, notes = '', \
             pr_number = CASE WHEN ? THEN pr_number END, pr_url = CASE WHEN ? THEN pr_url ELSE '' END, \
             finished_head = '', finishing = '' WHERE goal_id = ? AND n = ?",
        )
        .bind(&state)
        .bind(&patch)
        .bind(&kept)
        .bind(shared)
        .bind(shared)
        .bind(&r.goal)
        .bind(r.n)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE goal_steps SET done_ms = NULL, output = '', ticked_reason = '', ticked_by = '', \
             ticked_command = '', run_command = '', run_passed = 0, run_output = '', waits_pr = NULL, waits_ref = '', \
             waits_red = '' \
             WHERE goal_id = ? AND group_n = ? AND replaced_ms IS NULL",
        )
        .bind(&r.goal)
        .bind(r.n)
        .execute(&mut *tx)
        .await?;
        // This run's plans and review are over: a restart's plan is a new proposal, even word for word in the same
        // session, and its code gets a review of its own.
        sqlx::query(
            "UPDATE goal_stages SET json = json_set(json, '$.cancelled', 1) WHERE goal_id = ?1 AND (\
               stage = 'draft' AND json_extract(json, '$.proposal.group') = ?2 \
               OR stage = 'review' AND json_extract(json, '$.group') = ?2)",
        )
        .bind(&r.goal)
        .bind(r.n)
        .execute(&mut *tx)
        .await?;
        let change = group_change(
            &r.goal,
            r.n,
            "group",
            json!({ "state": "running" }),
            json!({ "state": state, "cancelled": true, "patch": patch, "kept": kept }),
        );
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        self.ledger.commit(tx).await?;
        spans::end_group(self.pool(), &r.goal, r.n, spans::GroupEnd::Cancelled).await;
        if !problems.is_empty() {
            return Err(AppError::Precondition(format!(
                "The group is cancelled, but {}.",
                problems.join("; ")
            )));
        }
        Ok(())
    }

    /// A merge check's reads (`group::read_merges`), applied: a merged PR marks its closed group done (`done_by =
    /// merge`) and the goal done once its last group is; a PR closed without a merge is no longer watched, but in a goal
    /// with one per group, where the ones above wait for it. Only a
    /// group this changed frees its worktree, so a second check of the same merge removes nothing. The worktrees to
    /// remove off the loop, and how many PRs couldn't be read.
    pub(super) async fn apply_merges(
        &self,
        goal: &str,
        reads: Vec<MergeRead>,
    ) -> Result<(Vec<Removal>, usize), AppError> {
        let (mut removals, mut unread) = (vec![], 0);
        for MergeRead { w, by, read } in reads {
            let head = match read {
                PrRead::Unread => {
                    unread += 1;
                    continue;
                }
                PrRead::Open => {
                    if w.pr_closed {
                        self.pr_stands(goal, w.n, w.pr_number, false, &by).await?;
                    }
                    continue;
                }
                PrRead::Closed(_) if self.stays_watched(goal, w.pr_number).await? => {
                    self.pr_stands(goal, w.n, w.pr_number, true, &by).await?;
                    continue;
                }
                // Done with the one below, whose merge brings it to the default branch.
                PrRead::Merged(_, base)
                    if super::group::stack::merged_into_open(
                        self.pool(),
                        goal,
                        &w.branch,
                        &base,
                    )
                    .await? =>
                {
                    continue;
                }
                PrRead::Merged(head, _) => Some(head),
                PrRead::Closed(_) => None,
            };
            let merged = head.is_some();
            let changed = if merged {
                self.group_merged(goal, w.n, w.pr_number, &w.pr_url, &by)
                    .await?
            } else {
                self.pr_closed(goal, w.n, w.pr_number, &by).await?
            };
            // The goal's worktree and branch stay until its last group is done; closed unmerged, until none is left to build.
            let goes_on = if merged {
                goal_continues(self.pool(), goal, w.n).await?
            } else {
                to_build(self.pool(), goal).await?
            };
            if !changed || goes_on {
                continue;
            }
            // The goal goes on without its folder: its session rests first, so no live CLI loses it.
            if !merged {
                let session: Option<String> =
                    sqlx::query_scalar("SELECT session_id FROM goals WHERE id = ?")
                        .bind(goal)
                        .fetch_optional(self.pool())
                        .await?;
                // Not `rest`, which leaves one a wake waits for running: the wake has no folder to go to either.
                let session = session.unwrap_or_default();
                if let Ok(Some((Purpose::Work, SessionState::Running))) =
                    self.terminals.purpose_session_state(&session).await
                    && let Err(e) = self
                        .terminals
                        .end(&session, SessionState::Awaiting.as_str())
                        .await
                {
                    eprintln!("anvil: resting goal {goal}'s work session failed: {e:?}");
                }
            }
            removals.push(Removal {
                goal: goal.to_owned(),
                n: w.n,
                cwd: w.cwd,
                worktree: w.worktree,
                branch: if merged { w.branch } else { String::new() },
                merged: head.unwrap_or_default(),
                actor: by,
            });
        }
        Ok((removals, unread))
    }

    /// The branches a sync moved: each one's finished and gated heads follow, where they were its tip. The pull requests
    /// of `onto`'s branches go into the ones named from now on.
    pub(super) async fn store_sync(&self, goal: &str, done: &Synced) -> Result<(), AppError> {
        let by = Actor::System("anvil");
        let mut tx = crate::begin(self.pool()).await?;
        for (n, from, to) in &done.moved {
            let gate = self.gate(goal, *n).await?;
            let finished: String = sqlx::query_scalar(
                "SELECT finished_head FROM goal_groups WHERE goal_id = ? AND n = ?",
            )
            .bind(goal)
            .bind(n)
            .fetch_one(&mut *tx)
            .await?;
            if finished == *from {
                self.ready(&mut tx, &by, goal, *n, to).await?;
            }
            if let Some(gate) = gate {
                self.gate_moved(&mut tx, goal, gate, (from, to)).await?;
            }
            let tips = (json!({ "head": from }), json!({ "head": to }));
            let change = group_change(goal, *n, "synced", tips.0, tips.1);
            ledger::record(&mut tx, &by, change).await?;
        }
        if let Some(branch) = &done.back {
            let change = Change {
                subject: Subject::Goal,
                id: goal,
                action: "branch_back",
                from: Value::Null,
                to: json!({ "branch": branch }),
            };
            ledger::record(&mut tx, &by, change).await?;
        }
        for (branch, base) in &done.onto {
            sqlx::query("UPDATE goal_groups SET base = ? WHERE goal_id = ? AND branch = ?")
                .bind(base)
                .bind(goal)
                .bind(branch)
                .execute(&mut *tx)
                .await?;
            let change = Change {
                subject: Subject::Goal,
                id: goal,
                action: "pr_base",
                from: Value::Null,
                to: json!({ "branch": branch, "base": base }),
            };
            ledger::record(&mut tx, &by, change).await?;
        }
        self.ledger.commit(tx).await
    }

    /// The changed lines of the pull request on `branch`, on each of its groups.
    pub(super) async fn store_lines(
        &self,
        goal: &str,
        branch: &str,
        lines: u64,
    ) -> Result<(), AppError> {
        let lines = lines as i64;
        let mut tx = crate::begin(self.pool()).await?;
        let last: Option<(i64, i64)> = sqlx::query_as(
            "SELECT n, lines FROM goal_groups WHERE goal_id = ? AND branch = ? ORDER BY n DESC LIMIT 1",
        )
        .bind(goal)
        .bind(branch)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((n, was)) = last.filter(|(_, was)| *was != lines) else {
            return Ok(());
        };
        sqlx::query("UPDATE goal_groups SET lines = ? WHERE goal_id = ? AND branch = ?")
            .bind(lines)
            .bind(goal)
            .bind(branch)
            .execute(&mut *tx)
            .await?;
        let (from, to) = (json!({ "lines": was }), json!({ "lines": lines }));
        let change = group_change(goal, n, "size", from, to);
        ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        self.ledger.commit(tx).await
    }

    /// What changed on group `n`'s PR, kept until the session can look.
    pub(super) async fn store_look(&self, goal: &str, n: i64, said: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let new = sqlx::query(
            "UPDATE goal_groups SET look = CASE look WHEN '' THEN ?3 ELSE look || '; ' || ?3 END \
             WHERE goal_id = ?1 AND n = ?2 AND instr(look, ?3) = 0",
        )
        .bind(goal)
        .bind(n)
        .bind(said)
        .execute(&mut *tx)
        .await?;
        if new.rows_affected() > 0 {
            let change = group_change(goal, n, "look_owed", Value::Null, json!({ "said": said }));
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        }
        self.ledger.commit(tx).await
    }

    /// The session looks at group `n`'s PR for `said` now, or, with nothing said, has looked. What came since stays owed.
    /// Whether that is news.
    pub(super) async fn store_looking(
        &self,
        goal: &str,
        n: i64,
        said: &str,
    ) -> Result<bool, AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let new = sqlx::query(
            "UPDATE goal_groups SET looking = ?3, \
             look = CASE WHEN ?3 != '' AND instr(look, ?3) = 1 THEN ltrim(substr(look, length(?3) + 1), '; ') ELSE look END \
             WHERE goal_id = ?1 AND n = ?2 AND looking != ?3",
        )
        .bind(goal)
        .bind(n)
        .bind(said)
        .execute(&mut *tx)
        .await?;
        if new.rows_affected() > 0 {
            let change = group_change(goal, n, "looking", Value::Null, json!({ "said": said }));
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        }
        self.ledger.commit(tx).await?;
        Ok(new.rows_affected() > 0)
    }

    /// PR `number` of a goal with one per group was closed without a merge, or is open again: still watched either way.
    async fn pr_stands(
        &self,
        goal: &str,
        n: i64,
        number: i64,
        closed: bool,
        by: &Actor,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let new = sqlx::query(
            "UPDATE goal_groups SET pr_closed = ?3 WHERE goal_id = ?1 AND pr_number = ?2 AND state = 'closed' \
             AND pr_closed != ?3",
        )
        .bind(goal)
        .bind(number)
        .bind(closed)
        .execute(&mut *tx)
        .await?;
        if new.rows_affected() > 0 {
            let action = if closed { "pr_closed" } else { "pr_reopened" };
            let change = group_change(goal, n, action, Value::Null, json!({ "pr": number }));
            ledger::record(&mut tx, by, change).await?;
        }
        self.ledger.commit(tx).await
    }

    /// Group `n`'s PR `number` merged: the group, still closed, is done, and the goal once its last group is. Whether
    /// this changed the group.
    async fn group_merged(
        &self,
        goal: &str,
        n: i64,
        number: i64,
        url: &str,
        by: &Actor,
    ) -> Result<bool, AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let done = sqlx::query(
            "UPDATE goal_groups SET state = 'done', done_by = 'merge' WHERE goal_id = ? AND n = ? \
             AND state = 'closed'",
        )
        .bind(goal)
        .bind(n)
        .execute(&mut *tx)
        .await?;
        // A group still on the goal's branch had this PR too: merged, it is finished, so that group's Close opens a
        // new one.
        sqlx::query(
            "UPDATE goal_groups SET pr_number = NULL, pr_url = '' WHERE goal_id = ? AND pr_number = ? \
             AND state IN ('running', 'not_started')",
        )
        .bind(goal)
        .bind(number)
        .execute(&mut *tx)
        .await?;
        let changed = done.rows_affected() > 0;
        // Carried by an End goal while this read was under way: it merged all the same. The end's cleanup has its worktree.
        let carried = !changed
            && sqlx::query(
                "UPDATE goal_groups SET state = 'done', done_by = 'merge' WHERE goal_id = ? AND n = ? \
                 AND state = 'carried' AND pr_number = ?",
            )
            .bind(goal)
            .bind(n)
            .bind(number)
            .execute(&mut *tx)
            .await?
            .rows_affected()
                > 0;
        let mut ended = None;
        if changed || carried {
            let change = group_change(
                goal,
                n,
                "group",
                json!({ "state": if carried { "carried" } else { "closed" } }),
                json!({ "state": "done", "by": "merge", "pr": number }),
            );
            ledger::record(&mut tx, by, change).await?;
            close_group_issues(&mut tx, by, goal, n, url).await?;
            ended = self
                .transition_in(&mut tx, goal, &GoalEnd::Done, by)
                .await?;
        }
        self.ledger.commit(tx).await?;
        if let Some((_, session)) = ended {
            self.after_end(goal, &GoalEnd::Done, &session).await?;
        }
        Ok(changed)
    }

    /// PR `number` closed without a merge: no later group commits to it (one still running drops it, so its Close
    /// opens a new PR), and it is no longer watched; the group keeps its link. Whether this changed the closed group
    /// `n` (its worktree goes once no group of the goal needs it; the branch stays, as the group does, for the reader).
    async fn pr_closed(
        &self,
        goal: &str,
        n: i64,
        number: i64,
        by: &Actor,
    ) -> Result<bool, AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let groups: Vec<i64> =
            sqlx::query_scalar("SELECT n FROM goal_groups WHERE goal_id = ? AND pr_number = ?")
                .bind(goal)
                .bind(number)
                .fetch_all(&mut *tx)
                .await?;
        let mine = sqlx::query(
            "UPDATE goal_groups SET pr_number = NULL WHERE goal_id = ? AND n = ? AND pr_number = ? \
             AND state = 'closed'",
        )
        .bind(goal)
        .bind(n)
        .bind(number)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE goal_groups SET pr_number = NULL, \
             pr_url = CASE WHEN state IN ('running', 'not_started') THEN '' ELSE pr_url END \
             WHERE goal_id = ? AND pr_number = ?",
        )
        .bind(goal)
        .bind(number)
        .execute(&mut *tx)
        .await?;
        for g in groups {
            let change = group_change(goal, g, "pr_closed", json!({ "pr": number }), Value::Null);
            ledger::record(&mut tx, by, change).await?;
        }
        self.ledger.commit(tx).await?;
        Ok(mine.rows_affected() > 0)
    }

    /// A worktree removed off the loop (`group::remove_worktree`), forgotten: the group no longer names it, its patch
    /// of uncommitted work is recorded and commented on the goal's issue. A worktree the group no longer names
    /// (removed by another path first) records nothing.
    pub(super) async fn forget_worktree(&self, r: &Removed) -> Result<(), AppError> {
        if let Some((branch, commits)) = &r.left {
            let body = format!(
                "The pull request merged without these commits, so Anvil kept branch `{branch}`:\n\n{commits}\n\n\
                 They were never pushed. Put them on a new branch (`git cherry-pick`), or delete this one."
            );
            super::gate::notice(
                self.pool(),
                &self.inbox,
                &r.goal,
                // Work left over after the merge: the goal's done must not close it unread.
                Settles::Reader,
                "Commits missed the merge",
                body,
            )
            .await?;
        }
        let mut tx = crate::begin(self.pool()).await?;
        if let Some((branch, _)) = &r.left {
            let change = Change {
                subject: Subject::Goal,
                id: &r.goal,
                action: "commits_left",
                from: Value::Null,
                to: json!({ "branch": branch }),
            };
            ledger::record(&mut tx, &r.actor, change).await?;
        }
        let cleared = sqlx::query(
            "UPDATE goal_groups SET worktree = '', patch_path = COALESCE(NULLIF(?, ''), patch_path) \
             WHERE goal_id = ? AND n = ? AND worktree = ?",
        )
        .bind(&r.patch)
        .bind(&r.goal)
        .bind(r.n)
        .bind(&r.worktree)
        .execute(&mut *tx)
        .await?;
        if cleared.rows_affected() == 0 {
            return self.ledger.commit(tx).await;
        }
        let change = group_change(
            &r.goal,
            r.n,
            "worktree",
            json!({ "worktree": r.worktree }),
            json!({ "worktree": "", "removed": true, "patch": r.patch }),
        );
        ledger::record(&mut tx, &r.actor, change).await?;
        let issue: Option<String> = sqlx::query_scalar(
            "SELECT issue_id FROM goals WHERE id = ? AND issue_id IS NOT NULL AND issue_id != ''",
        )
        .bind(&r.goal)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(issue) = issue.filter(|_| !r.patch.is_empty()) {
            let body = format!(
                "Group {}'s worktree had uncommitted work when it was removed. It is saved as `{}`; apply it with \
                 `git apply`. Its PR holds only the committed work.",
                r.n, r.patch
            );
            let comment = Change {
                subject: Subject::Issue,
                id: &issue,
                action: "comment",
                from: Value::Null,
                to: json!({ "body": body }),
            };
            ledger::record(&mut tx, &r.actor, comment).await?;
        }
        self.ledger.commit(tx).await
    }

    /// group_adopt, its PR (`repo`#`number`) read and merged: a group of a ready goal, not started or this session's
    /// own running group whose work merged outside its Close (no finish running), is done; its PR is linked as Close's
    /// would be, and the goal may be done, closing its issue with the PR as evidence: its work session then, for the
    /// caller to `after_end` once this call is answered.
    pub(super) async fn adopt_group(
        &self,
        m: &goal::AdoptGroup,
        repo: &str,
        number: i64,
    ) -> Result<Option<String>, AppError> {
        let actor = Actor::Session(m.session.clone());
        let mut tx = crate::begin(self.pool()).await?;
        let was: Option<String> =
            sqlx::query_scalar("SELECT state FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(&m.goal_id)
                .bind(m.n)
                .fetch_optional(&mut *tx)
                .await?;
        let done = sqlx::query(
            "UPDATE goal_groups SET state = 'done', done_by = 'merge' \
             WHERE goal_id = ? AND n = ? \
             AND (state = 'not_started' OR (state = 'running' AND session_id = ? AND finishing = '')) \
             AND EXISTS (SELECT 1 FROM goals WHERE id = ? AND progress = 'ready')",
        )
        .bind(&m.goal_id)
        .bind(m.n)
        .bind(&m.session)
        .bind(&m.goal_id)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 0 {
            return Err(AppError::Precondition(format!(
                "Group {} of this goal can't be adopted: the goal must be ready (its plan approved and closed) and \
                 the group not started, or running in this session with no finish_group in flight.",
                m.n
            )));
        }
        let change = group_change(
            &m.goal_id,
            m.n,
            "group",
            json!({ "state": was }),
            json!({ "state": "done", "by": "adopted", "pr": number }),
        );
        ledger::record(&mut tx, &actor, change).await?;
        close_group_issues(&mut tx, &actor, &m.goal_id, m.n, &m.pr_url).await?;
        self.store_pr(&mut tx, &actor, &m.goal_id, m.n, (repo, number, &m.pr_url))
            .await?;
        let ended = self
            .transition_in(&mut tx, &m.goal_id, &GoalEnd::Done, &actor)
            .await?;
        self.ledger.commit(tx).await?;
        Ok(ended.map(|(_, session)| session))
    }

    /// A one-shot's single group and its groups stage, in the transaction whose goal "created" event (`oneShot`, one
    /// group) records them.
    pub(super) async fn insert_one_group(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: &str,
        title: &str,
        plan: &Plan,
    ) -> Result<(), AppError> {
        let summary = plan.groups.first().map_or("", |g| g.summary.as_str());
        sqlx::query("INSERT INTO goal_groups (goal_id, n, title, summary) VALUES (?, 1, ?, ?)")
            .bind(id)
            .bind(title)
            .bind(summary)
            .execute(&mut **tx)
            .await?;
        sqlx::query(
            "INSERT INTO goal_stages (goal_id, stage, n, markdown, json, created_ms) VALUES (?, 'groups', 1, ?, ?, ?)",
        )
        .bind(id)
        .bind(format!("# Groups\n\n1. {title} (one-shot)\n"))
        .bind(serde_json::to_string(plan).expect("serializes"))
        .bind(now_ms())
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Inserts the goal, with its `created` event; an open issue moves to in progress with it. Its id, and whether the
    /// issue moved.
    pub(super) async fn insert_goal(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        g: NewGoal<'_>,
    ) -> Result<String, AppError> {
        let id = new_id();
        let now = now_ms();
        sqlx::query(
            "INSERT INTO goals (id, issue_id, lane_id, continues_id, slug, title, cwd, kind, model, progress, \
             created_ms, updated_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(g.owner.issue())
        .bind(g.owner.lane())
        .bind(g.continues)
        .bind(g.slug)
        .bind(g.title)
        .bind(g.cwd)
        .bind(g.kind)
        .bind(g.model.trim())
        .bind(g.progress.as_str())
        .bind(now)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        let mut to = json!({ "title": g.title, "slug": g.slug, "issue": g.owner.issue(), "continues": g.continues,
                             "kind": g.kind });
        if let Some(lane) = g.owner.lane() {
            to["lane"] = json!(lane);
        }
        if g.progress == Progress::Ready {
            to["oneShot"] = json!(true);
            to["groups"] = json!(1);
        }
        let created = Change {
            subject: Subject::Goal,
            id: &id,
            action: "created",
            from: Value::Null,
            to,
        };
        ledger::record(tx, &Actor::Reader, created).await?;
        // A lane's goal moves no issue: its groups close theirs.
        let Owner::Issue(issue_id) = g.owner else {
            return Ok(id);
        };
        let started = sqlx::query(
            "UPDATE issues SET state = 'in_progress', updated_ms = ? WHERE id = ? AND state = 'open'",
        )
        .bind(now)
        .bind(issue_id)
        .execute(&mut **tx)
        .await?
        .rows_affected()
            > 0;
        if started {
            ledger::record(
                tx,
                &Actor::Reader,
                issue_state(issue_id, "open", "in_progress", &id),
            )
            .await?;
        }
        Ok(id)
    }

    /// The goal's worktree is there and no session was started: its repository session sets it up from now on. Only a
    /// goal still in setup.
    pub(super) async fn set_up_by_repository(&self, id: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let marked = sqlx::query("UPDATE goals SET setup_by = ? WHERE id = ? AND progress = ?")
            .bind(SetupBy::Repository.as_str())
            .bind(id)
            .bind(Progress::Setup.as_str())
            .execute(&mut *tx)
            .await?;
        if marked.rows_affected() == 0 {
            return Err(AppError::Precondition(
                "The goal ended while it started.".into(),
            ));
        }
        let change = Change {
            subject: Subject::Goal,
            id,
            action: "setup_by",
            from: json!({ "setup_by": SetupBy::WorkSession.as_str() }),
            to: json!({ "setup_by": SetupBy::Repository.as_str() }),
        };
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        self.ledger.commit(tx).await
    }

    pub(super) async fn link_session(&self, id: &str, session: &str) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        // Only a goal still in setup: one that ended while it started keeps no session.
        let linked = sqlx::query("UPDATE goals SET session_id = ? WHERE id = ? AND progress = ?")
            .bind(session)
            .bind(id)
            .bind(Progress::Setup.as_str())
            .execute(&mut *tx)
            .await?;
        if linked.rows_affected() == 0 {
            return Err(AppError::Precondition(
                "The goal ended while it started: its work session is ended.".into(),
            ));
        }
        let change = Change {
            subject: Subject::Goal,
            id,
            action: "setup_session",
            from: Value::Null,
            to: json!({ "session": session }),
        };
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        self.ledger.commit(tx).await?;
        // The session list names a session's goal: send it now, so the link shows at once.
        if let Err(e) = self.terminals.relist() {
            eprintln!("anvil: listing sessions after a goal link failed: {e:?}");
        }
        Ok(())
    }

    /// Each unfinished goal takes its issue's title once the reader changed it. Its slug (branches, worktree) and open
    /// pull requests keep their names.
    pub(super) async fn follow_titles(&self) {
        match self.retitle().await {
            Ok(false) => {}
            Ok(true) => {
                // The session list names a session by its goal.
                if let Err(e) = self.terminals.relist() {
                    eprintln!("anvil: listing sessions after a goal's new title failed: {e:?}");
                }
            }
            Err(e) => eprintln!("anvil: giving goals their issues' new titles failed: {e:?}"),
        }
    }

    /// Whether any goal had a title to change. An issue proposed again (no state) counts once it is saved.
    async fn retitle(&self) -> Result<bool, AppError> {
        let stale: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT g.id, g.title, i.title FROM goals g JOIN issues i ON i.id = g.issue_id \
             WHERE g.progress IN (?, ?) AND g.title != i.title AND i.state IS NOT NULL",
        )
        .bind(Progress::Setup.as_str())
        .bind(Progress::Ready.as_str())
        .fetch_all(self.pool())
        .await?;
        if stale.is_empty() {
            return Ok(false);
        }
        let mut tx = crate::begin(self.pool()).await?;
        for (goal, old, new) in &stale {
            sqlx::query("UPDATE goals SET title = ?, updated_ms = ? WHERE id = ?")
                .bind(new)
                .bind(now_ms())
                .bind(goal)
                .execute(&mut *tx)
                .await?;
            // A one-shot's group is named by its issue too.
            sqlx::query("UPDATE goal_groups SET title = ? WHERE goal_id = ? AND title = ?")
                .bind(new)
                .bind(goal)
                .bind(old)
                .execute(&mut *tx)
                .await?;
            let change = Change {
                subject: Subject::Goal,
                id: goal,
                action: "retitled",
                from: json!({ "title": old }),
                to: json!({ "title": new }),
            };
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        }
        self.ledger.commit(tx).await?;
        Ok(true)
    }

    /// An approved plan's groups and their steps, and the goal ready, in the caller's transaction.
    pub(super) async fn plan_ready(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        goal: &str,
        parsed: &Plan,
    ) -> Result<(), AppError> {
        for g in &parsed.groups {
            sqlx::query("INSERT INTO goal_groups (goal_id, n, title, summary) VALUES (?, ?, ?, ?)")
                .bind(goal)
                .bind(g.n)
                .bind(&g.title)
                .bind(&g.summary)
                .execute(&mut **tx)
                .await?;
            for s in &g.steps {
                sqlx::query(
                    "INSERT INTO goal_steps (goal_id, group_n, id, text, verify) VALUES (?, ?, ?, ?, ?)",
                )
                .bind(goal)
                .bind(g.n)
                .bind(&s.id)
                .bind(&s.text)
                .bind(&s.verify)
                .execute(&mut **tx)
                .await?;
            }
        }
        sqlx::query("UPDATE goals SET progress = 'ready', updated_ms = ? WHERE id = ?")
            .bind(now_ms())
            .bind(goal)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// Stores the reader's choice of how many pull requests `goal` opens, with its event.
    pub(super) async fn store_prs(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        goal: &str,
        prs: Prs,
    ) -> Result<(), AppError> {
        let old: String = sqlx::query_scalar("SELECT prs FROM goals WHERE id = ?")
            .bind(goal)
            .fetch_one(&mut **tx)
            .await?;
        sqlx::query("UPDATE goals SET prs = ?, updated_ms = ? WHERE id = ?")
            .bind(prs.as_str())
            .bind(now_ms())
            .bind(goal)
            .execute(&mut **tx)
            .await?;
        let change = Change {
            subject: Subject::Goal,
            id: goal,
            action: "prs",
            from: json!({ "prs": old }),
            to: json!({ "prs": prs.as_str() }),
        };
        ledger::record(tx, &Actor::Reader, change).await?;
        Ok(())
    }

    /// The pull request that the closed groups share takes no more: false when it had ended, or no group waits on one.
    pub(super) async fn end_shared_pr(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        goal: &str,
    ) -> Result<bool, AppError> {
        let ended: Option<i64> = sqlx::query_scalar(
            "UPDATE goal_groups SET ends_pr = 1 WHERE goal_id = ?1 AND ends_pr = 0 \
             AND n = (SELECT MAX(n) FROM goal_groups WHERE goal_id = ?1 AND state = 'closed') RETURNING n",
        )
        .bind(goal)
        .fetch_optional(&mut **tx)
        .await?;
        let Some(n) = ended else {
            return Ok(false);
        };
        let change = group_change(goal, n, "ends_pr", Value::Null, json!({ "ends_pr": true }));
        ledger::record(tx, &Actor::Reader, change).await?;
        Ok(true)
    }

    /// A finish_group or a verify that was running when this server stopped ended with it.
    pub(super) async fn clear_interrupted(&self) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let rows: Vec<(String, i64)> =
            sqlx::query_as("SELECT goal_id, n FROM goal_groups WHERE finishing != ''")
                .fetch_all(&mut *tx)
                .await?;
        for (goal, n) in &rows {
            sqlx::query("UPDATE goal_groups SET finishing = '' WHERE goal_id = ? AND n = ?")
                .bind(goal)
                .bind(n)
                .execute(&mut *tx)
                .await?;
            let change = Change {
                subject: Subject::Goal,
                id: goal,
                action: "finishing",
                from: Value::Null,
                to: json!({ "phase": "", "group": n, "why": "Anvil restarted" }),
            };
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
        }
        sqlx::query("UPDATE goal_groups SET verifying = '' WHERE verifying != ''")
            .execute(&mut *tx)
            .await?;
        self.ledger.commit(tx).await
    }

    /// A group's plan was approved (`by` decided it): its session may build it now.
    pub(super) async fn planned(
        &self,
        goal: &str,
        n: i64,
        session: &str,
        by: &Actor,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query("UPDATE goal_groups SET planned_ms = ? WHERE goal_id = ? AND n = ?")
            .bind(now_ms())
            .bind(goal)
            .bind(n)
            .execute(&mut *tx)
            .await?;
        let change = group_change(
            goal,
            n,
            "group",
            json!({ "stage": "plan", "session": session }),
            json!({ "stage": "act", "session": session }),
        );
        ledger::record(&mut tx, by, change).await?;
        self.ledger.commit(tx).await?;
        Ok(())
    }

    /// Group done, by the reader: the group's state before and its session, or None when it was done or carried
    /// already. Only from the state read here, so one call changes it and removes its worktree.
    /// The last group done makes the goal done in the same transaction (no change while groups remain).
    pub(super) async fn mark_group_done(
        &self,
        goal: &str,
        n: i64,
    ) -> Result<Option<(String, Option<String>)>, AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let was: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT state, session_id FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(goal)
                .bind(n)
                .fetch_optional(&mut *tx)
                .await?;
        let Some((state, session)) = was.filter(|(s, _)| !matches!(s.as_str(), "done" | "carried"))
        else {
            return Ok(None);
        };
        let moved = sqlx::query(
            "UPDATE goal_groups SET state = 'done', done_by = 'reader' WHERE goal_id = ? AND n = ? AND state = ?",
        )
        .bind(goal)
        .bind(n)
        .bind(&state)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if moved == 0 {
            return Ok(None);
        }
        let change = group_change(
            goal,
            n,
            "group",
            json!({ "state": state }),
            json!({ "state": "done", "by": "reader" }),
        );
        ledger::record(&mut tx, &Actor::Reader, change).await?;
        let ended = self
            .transition_in(&mut tx, goal, &GoalEnd::Done, &Actor::Reader)
            .await?;
        self.ledger.commit(tx).await?;
        if let Some((_, work)) = ended {
            self.after_end(goal, &GoalEnd::Done, &work).await?;
        }
        Ok(Some((state, session)))
    }

    /// What finish_group or run_tests runs now, for the session page.
    pub(super) async fn set_finishing(
        &self,
        actor: &Actor,
        goal: &str,
        n: i64,
        phase: Finishing,
    ) -> Result<(), AppError> {
        let phase = phase.as_str();
        let mut tx = crate::begin(self.pool()).await?;
        sqlx::query("UPDATE goal_groups SET finishing = ? WHERE goal_id = ? AND n = ?")
            .bind(phase)
            .bind(goal)
            .bind(n)
            .execute(&mut *tx)
            .await?;
        let change = group_change(goal, n, "finishing", Value::Null, json!({ "phase": phase }));
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await
    }

    /// The group may Close at `head`, in the caller's transaction.
    pub(super) async fn ready(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        actor: &Actor,
        goal: &str,
        n: i64,
        head: &str,
    ) -> Result<(), AppError> {
        sqlx::query("UPDATE goal_groups SET finished_head = ? WHERE goal_id = ? AND n = ?")
            .bind(head)
            .bind(goal)
            .bind(n)
            .execute(&mut **tx)
            .await?;
        let notes: String =
            sqlx::query_scalar("SELECT notes FROM goal_groups WHERE goal_id = ? AND n = ?")
                .bind(goal)
                .bind(n)
                .fetch_one(&mut **tx)
                .await?;
        let change = group_change(
            goal,
            n,
            "finished",
            Value::Null,
            json!({ "notes": notes, "head": head }),
        );
        ledger::record(tx, actor, change).await
    }

    /// finish_group begins on `r`: the touched tests' phase, the round's notes (after the review the first round's are kept when
    /// it had any; bug f0746de4) and a fresh run (no finished head), with the group's base moved to
    /// `moved` when the session's merge of the default branch moved it. One event records it.
    pub(super) async fn finish_began(
        &self,
        r: &Running,
        moved: Option<&str>,
        notes: &str,
        reviews: bool,
        actor: &Actor,
    ) -> Result<(), AppError> {
        let mut tx = crate::begin(self.pool()).await?;
        let stored: String = sqlx::query_scalar(
            "UPDATE goal_groups SET finishing = ?, finished_head = '', base = COALESCE(?, base), \
             notes = CASE WHEN ? = '' OR (? AND notes != '') THEN notes ELSE ? END WHERE goal_id = ? AND n = ? \
             RETURNING notes",
        )
        .bind(Finishing::Touched.as_str())
        .bind(moved)
        .bind(notes.trim())
        .bind(!reviews)
        .bind(notes.trim())
        .bind(&r.goal)
        .bind(r.n)
        .fetch_one(&mut *tx)
        .await?;
        let mut to =
            json!({ "phase": Finishing::Touched.as_str(), "reviews": reviews, "notes": stored });
        if let Some(base) = moved {
            to["base"] = json!(base);
        }
        let change = group_change(&r.goal, r.n, "finishing", Value::Null, to);
        ledger::record(&mut tx, actor, change).await?;
        self.ledger.commit(tx).await
    }
}
