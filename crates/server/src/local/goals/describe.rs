//! A goal's PR description session: when its last group closes, a fresh read-only session in its worktree reads the
//! PR's whole diff and writes its title and description once, through `write_pr_description`. Anvil appends the forge
//! issue's `Closes` line and sets that title, out of `WIP:`, in the same edit.

use super::*;

/// The verdict words a verdict report gives each finding.
const VERDICTS: [&str; 4] = ["Confirmed", "Partly", "Not a bug", "Intended"];

/// The describe session's first words: its skill, the PR's whole range, the points that stand as designed and the
/// known limits. Never a group's name or number: the description is for an outside reader.
pub(super) fn brief(
    goal: &str,
    worktree: &str,
    (base, head): (&str, &str),
    kept: &[String],
    notes: &[String],
) -> String {
    let mut out = format!(
        "Use the describer skill. You write the pull request title and description of \"{goal}\" in its worktree \
         {worktree}: the whole pull request is `git diff {base}..{head}`. Call write_pr_description once, with the \
         `title` main's squash-commit subject will be and the `body`. You change nothing and run no build or test.\n\n## Points a reviewer raised that stand as designed\n\n"
    );
    if kept.is_empty() {
        out += "None.\n";
    }
    for k in kept {
        out += &format!("- {}\n", k.replace('\n', "\n  "));
    }
    out += "\n## Known limits recorded while building\n\n";
    let notes: Vec<&str> = notes
        .iter()
        .map(|n| n.trim())
        .filter(|n| !n.is_empty())
        .collect();
    if notes.is_empty() {
        out += "None.\n";
    }
    for n in notes {
        out += &format!("{n}\n\n");
    }
    out
}

/// The findings a verdict report judged Not a bug or Intended, without their list number and verdict words.
// shortcut: block-per-finding parsing of free markdown; when record_verdicts stores each verdict as an enum, read it.
pub(super) fn kept(report: &str) -> Vec<String> {
    report
        .split("\n\n")
        .map(str::trim)
        .filter(|b| b.contains("Not a bug") || b.contains("Intended"))
        .map(|b| {
            let b = match b.split_once(". ") {
                Some((n, rest)) if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => rest,
                _ => b,
            };
            let mut b = b.to_owned();
            for w in VERDICTS {
                for form in [
                    format!("{w}. "),
                    format!("{w}: "),
                    format!("{w}, "),
                    w.to_owned(),
                ] {
                    b = b.replace(&form, "");
                }
            }
            b.split(' ')
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

/// Why a describe session may not write (`None`: it may): once written, or once it ended without writing (the
/// reader was told the PR stays WIP, so a write still on its way must not un-WIP it).
fn refusal(written: bool, ended: bool) -> Option<&'static str> {
    if written {
        Some("The description is written already: stop here.")
    } else if ended {
        Some("This PR description session ended: the PR stays WIP. Stop here.")
    } else {
        None
    }
}

/// The PR's description: the session's text, `Closes` the goal's forge issue when it has one, and the Anvil key.
pub(super) fn body(description: &str, issue: &super::group::GoalIssue) -> String {
    let description = description.trim_end();
    let forge = match &issue.forge {
        Some(forge) => format!("\nCloses {forge}\n"),
        None => String::new(),
    };
    format!("{description}\n{forge}{}", issue.line())
}

/// Why a PR title the describe session gives can't be main's squash-commit subject, if it can't.
pub(super) fn title_refusal(title: &str) -> Option<&'static str> {
    let title = title.trim();
    if title.is_empty() {
        Some("The title is empty: write the commit subject in `title`.")
    } else if title.contains(['\n', '\r']) {
        Some("The title spans more than one line: write one subject line.")
    } else if title.chars().count() > 72 {
        Some("The title is longer than 72 characters: shorten it to one subject line.")
    } else if title
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("WIP:"))
    {
        Some("The title starts with `WIP:`: leave it out, Anvil takes the PR out of WIP.")
    } else {
        None
    }
}

/// No group of the goal is still to run.
async fn all_closed(pool: &SqlitePool, goal: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM goal_groups WHERE goal_id = ? AND state IN ('not_started', 'running'))",
    )
    .bind(goal)
    .fetch_one(pool)
    .await
}

/// The goal's open PR's number, from its latest group that has one.
async fn pr_number(pool: &SqlitePool, goal: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT pr_number FROM goal_groups WHERE goal_id = ? AND pr_number IS NOT NULL ORDER BY n DESC LIMIT 1",
    )
    .bind(goal)
    .fetch_optional(pool)
    .await
}

/// An inbox notice from Anvil in the goal's repository.
async fn notice(
    pool: &SqlitePool,
    inbox: &crate::local::inbox::Inbox,
    goal: &str,
    subject: &str,
    body: String,
) -> Result<(), AppError> {
    let cwd: String = sqlx::query_scalar("SELECT cwd FROM goals WHERE id = ?")
        .bind(goal)
        .fetch_one(pool)
        .await?;
    let message = crate::local::inbox::Message {
        actor: Actor::System("anvil"),
        body,
        tags: vec![],
        questions: vec![],
        info: false,
    };
    inbox.start_thread(&cwd, subject, message).await.map(|_| ())
}

/// Every close path's last step, off the Goals loop: once no group is left, a goal with a PR gets its describe
/// session (the reader hears "ready to merge" once it has written); one without a PR is ready to merge at once. A
/// describe session that can't start is the reader's to hear of, not the Close's failure.
pub(super) async fn after_close(
    pool: &SqlitePool,
    inbox: &crate::local::inbox::Inbox,
    goal: &str,
    me: Handle<GoalsServer>,
) -> Result<(), AppError> {
    if !all_closed(pool, goal).await? {
        return Ok(());
    }
    if pr_number(pool, goal).await?.is_none() {
        return super::group::ready_to_merge(pool, inbox, goal).await;
    }
    let msg = goal::StartDescribe {
        goal: goal.to_owned(),
    };
    match me.send(msg).await.map_err(down).and_then(|r| r) {
        Ok(_) => Ok(()),
        Err(e) => {
            let body = format!(
                "The PR description session didn't start: {}; the PR stays WIP:",
                super::work::reason(&e)
            );
            notice(
                pool,
                inbox,
                goal,
                "The PR description session didn't start",
                body,
            )
            .await
        }
    }
}

impl HandleCall<goal::StartDescribe> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::StartDescribe,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::StartDescribe> {
        let prepared = async {
            // One that wrote is kept, and one still running is joined.
            let rows: Vec<(String, bool)> = sqlx::query_as(
                "SELECT session_id, written_ms IS NOT NULL FROM describe_sessions WHERE goal_id = ? \
                 ORDER BY started_ms DESC",
            )
            .bind(&m.goal)
            .fetch_all(self.pool())
            .await?;
            for (session, written) in rows {
                let state = self.terminals.purpose_state(&session).await?;
                let ended = matches!(
                    state.as_ref().map(|(_, s)| s.as_str()),
                    Some("cancelled" | "closed") | None
                );
                if written || !ended {
                    return Ok(Err(session));
                }
            }
            if !all_closed(self.pool(), &m.goal).await? {
                return Err(AppError::Precondition(
                    "A group of the goal is still to run: its PR is described once the last one closes.".into(),
                ));
            }
            let Some(number) = pr_number(self.pool(), &m.goal).await? else {
                return Err(AppError::Precondition(
                    "The goal has no pull request to describe.".into(),
                ));
            };
            let (worktree, group_base, head): (String, String, String) = sqlx::query_as(
                "SELECT worktree, base, finished_head FROM goal_groups WHERE goal_id = ? AND finished_head != '' \
                 ORDER BY n DESC LIMIT 1",
            )
            .bind(&m.goal)
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| AppError::Precondition("No group of the goal has finished.".into()))?;
            let got = self.get(&m.goal).await?;
            let g = got.goal.as_option().cloned().unwrap_or_default();
            // The PR's whole diff: from where its head left the branch it goes into, not the last group's base.
            let target = super::group::pr_target(self.pool(), &m.goal, &g.cwd, &group_base).await?;
            let base = super::group::git_text(&worktree, &["merge-base", &target, &head]).await?;
            let kept_findings: Vec<String> = got
                .stages
                .iter()
                .filter(|s| s.stage == "review")
                .filter_map(|s| serde_json::from_str::<Value>(&s.json).ok())
                .flat_map(|j| kept(j["report"].as_str().unwrap_or_default()))
                .collect();
            let notes: Vec<String> = got.groups.iter().map(|g| g.notes.clone()).collect();
            let prompt = brief(&g.title, &worktree, (&base, &head), &kept_findings, &notes);
            let (kind, mut model) = crate::actors::review_session(self.pool()).await?;
            if model.is_empty() && kind == Kind::Pi {
                model = crate::actors::ai(self.pool()).await?.model;
            }
            let command = self.terminals.command(kind).await?;
            Ok::<_, AppError>(Ok((
                StartSession {
                    kind: kind.as_str().to_owned(),
                    cwd: worktree,
                    prompt,
                    command,
                    model,
                    size: (0, 0),
                    purpose: Purpose::Describe,
                    issue_type: String::new(),
                    resume: String::new(),
                },
                base,
                head,
                number,
            )))
        };
        let (start, base, head, number) = match prepared.await {
            Ok(Ok(p)) => p,
            Ok(Err(joined)) => return Reply::now(Ok(joined)),
            Err(e) => return Reply::now(Err(e)),
        };
        // Started and linked in this message, as a review session is: its write_pr_description always finds its row.
        let kind = start.kind.clone();
        let session = match self.terminals.start_session(start).await {
            Ok(s) => s.id,
            Err(e) => return Reply::now(Err(e)),
        };
        let linked = async {
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query(
                "INSERT INTO describe_sessions (session_id, goal_id, base, head, pr_number, started_ms) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(&session)
            .bind(&m.goal)
            .bind(&base)
            .bind(&head)
            .bind(number)
            .bind(now_ms())
            .execute(&mut *tx)
            .await?;
            let change = Change {
                subject: Subject::Goal,
                id: &m.goal,
                action: "describe_start",
                from: Value::Null,
                to: json!({ "session": session, "kind": kind, "base": base, "head": head, "pr": number }),
            };
            ledger::record(&mut tx, &Actor::System("anvil"), change).await?;
            self.ledger.commit(tx).await
        }
        .await;
        if let Err(e) = linked {
            // A describe session no goal knows could never write: end it. The write's error is the one returned.
            if let Err(u) = self.terminals.end(&session, "cancelled").await {
                eprintln!("anvil: ending an unlinked describe session failed: {u:?}");
            }
            return Reply::now(Err(e));
        }
        Reply::now(Ok(session))
    }
}

impl HandleCall<goal::WriteDescription> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::WriteDescription,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::WriteDescription> {
        let done = async {
            let row: Option<(String, i64, bool, bool)> = sqlx::query_as(
                "SELECT goal_id, pr_number, written_ms IS NOT NULL, ended_ms IS NOT NULL FROM describe_sessions \
                 WHERE session_id = ?",
            )
            .bind(&m.session)
            .fetch_optional(self.pool())
            .await?;
            let Some((goal, number, written, ended)) = row else {
                return Err(AppError::Precondition(
                    "This session describes no goal's PR: write_pr_description works only in a PR description \
                     session."
                        .into(),
                ));
            };
            if let Some(why) = refusal(written, ended) {
                return Err(AppError::Precondition(why.into()));
            }
            if m.body.trim().is_empty() {
                return Err(AppError::Invalid(
                    "The description is empty: write it in `body`.".into(),
                ));
            }
            if let Some(why) = title_refusal(&m.title) {
                return Err(AppError::Invalid(why.into()));
            }
            let got = self.get(&goal).await?;
            let g = got.goal.as_option().cloned().unwrap_or_default();
            let issue = self.goal_issue(&g).await?;
            let url: String = sqlx::query_scalar(
                "SELECT pr_url FROM goal_groups WHERE goal_id = ? AND pr_number = ? AND pr_url != '' \
                 ORDER BY n DESC LIMIT 1",
            )
            .bind(&goal)
            .bind(number)
            .fetch_optional(self.pool())
            .await?
            .unwrap_or_default();
            let repo = match crate::local::issues::stored_pr(self.pool(), &url).await? {
                crate::local::issues::StoredPr::Found(home, _) => home.key(),
                crate::local::issues::StoredPr::SignedOut => {
                    return Err(crate::local::issues::sign_in_for(&url));
                }
            };
            let forge = forge_for(&self.forges, &repo).await?;
            // One edit, body and title together; an edit starts no CI run (pr.yml has no `edited`).
            let edit = crate::forge::PrEdit {
                body: Some(body(&m.body, &issue)),
                title: Some(m.title.trim().to_owned()),
                ..Default::default()
            };
            forge
                .write(&repo, number as u64, crate::forge::PrWrite::Edit(edit))
                .await
                .map_err(|e| {
                    AppError::Precondition(format!("The forge refused the PR's description: {e}"))
                })?;
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query("UPDATE describe_sessions SET written_ms = ? WHERE session_id = ?")
                .bind(now_ms())
                .bind(&m.session)
                .execute(&mut *tx)
                .await?;
            let change = Change {
                subject: Subject::Goal,
                id: &goal,
                action: "pr_described",
                from: Value::Null,
                to: json!({ "session": m.session, "pr": number }),
            };
            ledger::record(&mut tx, &Actor::Session(m.session.clone()), change).await?;
            self.ledger.commit(tx).await?;
            // Out of WIP, so now it is ready to merge.
            super::group::ready_to_merge(self.pool(), &self.inbox, &goal).await
        };
        Reply::now(done.await)
    }
}

impl HandleCall<goal::DescribeEnded> for GoalsServer {
    async fn handle_call(
        &mut self,
        m: goal::DescribeEnded,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::DescribeEnded> {
        let done = async {
            let row: Option<(String, i64)> = sqlx::query_as(
                "SELECT goal_id, pr_number FROM describe_sessions \
                 WHERE session_id = ? AND written_ms IS NULL AND ended_ms IS NULL",
            )
            .bind(&m.session)
            .fetch_optional(self.pool())
            .await?;
            let Some((goal, number)) = row else {
                return Ok(());
            };
            let mut tx = crate::begin(self.pool()).await?;
            sqlx::query("UPDATE describe_sessions SET ended_ms = ? WHERE session_id = ?")
                .bind(now_ms())
                .bind(&m.session)
                .execute(&mut *tx)
                .await?;
            let change = Change {
                subject: Subject::Goal,
                id: &goal,
                action: "describe_ended",
                from: Value::Null,
                to: json!({ "session": m.session, "pr": number }),
            };
            ledger::record(&mut tx, &Actor::Reader, change).await?;
            self.ledger.commit(tx).await?;
            let title: String = sqlx::query_scalar("SELECT title FROM goals WHERE id = ?")
                .bind(&goal)
                .fetch_one(self.pool())
                .await?;
            let url: String = sqlx::query_scalar(
                "SELECT pr_url FROM goal_groups WHERE goal_id = ? AND pr_number = ? ORDER BY n DESC LIMIT 1",
            )
            .bind(&goal)
            .bind(number)
            .fetch_optional(self.pool())
            .await?
            .unwrap_or_default();
            let body = format!(
                "The PR description session for {title} ended without writing: {url} stays WIP:"
            );
            notice(
                self.pool(),
                &self.inbox,
                &goal,
                &format!("PR description not written: {title}"),
                body,
            )
            .await
        };
        Reply::now(done.await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brief_names_the_prs_range_and_no_group_or_key() {
        let b = brief(
            "Speed up reviews",
            "/wt",
            ("abc", "def"),
            &["The line stays: the forge closes the issue.".into()],
            &["Known limit: a crash sends no notice (issue 1234abcd).".into()],
        );
        assert!(b.starts_with("Use the describer skill."), "{b}");
        assert!(b.contains("`git diff abc..def`"), "{b}");
        assert!(
            b.contains("`title`") && b.contains("squash-commit subject"),
            "{b}"
        );
        assert!(
            b.contains("## Points a reviewer raised that stand as designed\n\n- The line stays"),
            "{b}"
        );
        assert!(
            b.contains("## Known limits recorded while building\n\nKnown limit: a crash sends no notice (issue 1234abcd)."),
            "{b}"
        );
        assert!(
            !b.to_lowercase().contains("group") && !b.contains("ANV-"),
            "{b}"
        );
        let empty = brief("T", "/wt", ("a", "b"), &[], &[" ".into()]);
        assert_eq!(empty.matches("None.\n").count(), 2, "{empty}");
    }

    #[test]
    fn kept_keeps_only_the_findings_judged_not_a_bug_or_intended() {
        let report = "CI: red on a conflict.\n\n\
             1. **The kit is stale.** Confirmed, introduced by this change.\n\n\
             2. **The issue line.** Intended. The approval asked for it.\n\n\
             3. **A nit.** Not a bug: the code handles it.";
        assert_eq!(
            kept(report),
            [
                "**The issue line.** The approval asked for it.",
                "**A nit.** the code handles it."
            ]
        );
        assert!(kept("1. Confirmed.").is_empty());
    }

    #[test]
    fn a_session_writes_once_and_never_after_it_ended() {
        assert_eq!(refusal(false, false), None);
        assert!(refusal(true, false).unwrap().contains("written already"));
        assert!(refusal(false, true).unwrap().contains("ended"));
    }

    #[test]
    fn the_body_closes_the_forge_issue_only_when_there_is_one() {
        use super::super::group::GoalIssue;
        let forge = |f: Option<&str>, key: &str| GoalIssue {
            forge: f.map(str::to_owned),
            key: key.into(),
            itsaplan_key: "ANV-99".into(),
            ..Default::default()
        };
        assert_eq!(
            body("Text.\n", &forge(Some("#7"), "")),
            "Text.\n\nCloses #7\n"
        );
        assert_eq!(body("Text.", &forge(None, "")), "Text.\n");
        // The Anvil key, never itsaplan's.
        assert_eq!(
            body("Text.", &forge(Some("#7"), "ANVIL-12")),
            "Text.\n\nCloses #7\n\nAnvil issue ANVIL-12\n"
        );
    }

    #[test]
    fn a_title_is_one_short_subject_without_wip() {
        assert!(title_refusal("").unwrap().contains("empty"));
        assert!(title_refusal("  ").unwrap().contains("empty"));
        assert!(
            title_refusal("Cache diffs\nby head")
                .unwrap()
                .contains("one line")
        );
        assert!(
            title_refusal("Cache diffs\r").is_none(),
            "trailing whitespace is trimmed"
        );
        assert!(
            title_refusal(&"x".repeat(73))
                .unwrap()
                .contains("72 characters")
        );
        assert!(title_refusal("WIP: x").unwrap().contains("WIP:"));
        assert!(title_refusal("wip: x").unwrap().contains("WIP:"));
        assert_eq!(title_refusal(&"x".repeat(60)), None);
        assert_eq!(title_refusal(&"é".repeat(72)), None);
        assert_eq!(
            title_refusal("Cache diffs by head to speed up reviews"),
            None
        );
    }
}
