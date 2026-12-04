//! G11: merge, auto-merge, branch update, draft, close, reopen, delete branch, and the PR's reviewers, assignees,
//! labels and milestone. Every request reads the PR fresh from Forgejo; a write is checked against the head the page
//! showed, sent once (never retried), and answered with the PR as Forgejo has it after. The queue then syncs so rows
//! and lanes follow.

use actix::prelude::*;
use serde_json::{Value, json};

use anvil_core::host_actors::same_login;
use anvil_core::merge_readiness::merge_readiness;
use anvil_core::pr_actions::{
    ActionState, KINDS, Kind, Lifecycle, auto_merge_scheduled, blocked, label_edit, methods,
    people_blocked, reviewer_edit, reviewer_verdicts, wip_title,
};
use anvil_core::queue_signals::{ChecksState, QueueSignals, SignalReview};
use anvil_core::workbench::{PrState, ReviewMember, Role};

use crate::actors::AppError;
use crate::host::{self, PrWrite};
use crate::pr::{PrActor, client, host_error};
use crate::proto::anvil::v1 as pb;
use crate::queue::{Account, QueueActor, Resync};

pub enum Op {
    Get,
    Run(pb::RunPrActionRequest),
    Edit(pb::EditPrPeopleRequest),
}

#[derive(Message)]
#[rtype(result = "Result<pb::PrActions, AppError>")]
pub struct PrActions {
    pub repo: String,
    pub number: u64,
    pub op: Op,
}

/// The PR now, with what the rules need.
struct Now {
    member: ReviewMember,
    state: ActionState,
    sources: host::ActionSources,
    readiness: anvil_core::merge_readiness::MergeReadiness,
    verdicts: Vec<(String, &'static str)>,
    /// Commits on the base the head lacks; `None` when Forgejo could not compare them.
    behind: Option<u32>,
}

/// A write whose effect a fresh read shows, so a write that errored can still be seen to have happened.
#[derive(Clone, Copy)]
enum Effect {
    /// The head moved and is no longer behind its base: what an update produces (a push alone leaves it behind).
    Updated,
    Merged,
}

impl Effect {
    fn of(w: &PrWrite) -> Option<Effect> {
        match w {
            PrWrite::Update { .. } => Some(Effect::Updated),
            PrWrite::Merge {
                when_checks_succeed: false,
                ..
            } => Some(Effect::Merged),
            _ => None,
        }
    }

    fn shown(self, before: &Now, after: &Now) -> bool {
        match self {
            Effect::Updated => {
                after.member.head_sha != before.member.head_sha && after.behind == Some(0)
            }
            Effect::Merged => after.member.merged,
        }
    }
}

async fn read(
    f: &forgejo_api::Forgejo,
    repo: &str,
    number: u64,
    account: &str,
) -> Result<Now, AppError> {
    let err = host_error(repo);
    let member = host::pull(f, repo, number, Role::Watched)
        .await
        .map_err(&err)?;
    let (sources, checks, rules, behind) = futures::try_join!(
        host::action_sources(f, repo, number),
        host::combined_status(f, repo, &member.head_sha),
        host::base_rules(f, repo, &member.base_branch),
        async { Ok(host::behind_by(f, &member).await) },
    )
    .map_err(&err)?;
    let lifecycle = match (member.merged, member.state) {
        (true, _) => Lifecycle::Merged,
        (false, PrState::Closed) => Lifecycle::Closed,
        _ => Lifecycle::Open,
    };
    let head_repo = member.head_repo.clone().unwrap_or_else(|| repo.to_string());
    let cross_repository = !head_repo.eq_ignore_ascii_case(repo);
    // The branch only matters once the PR is finished (reopen, delete branch).
    let head_branch_exists = if lifecycle == Lifecycle::Open {
        Some(true)
    } else {
        Some(
            host::branch_exists(f, &head_repo, &member.head_branch)
                .await
                .map_err(&err)?,
        )
    };
    let verdicts = reviewer_verdicts(&sources.reviews, &member.requested_reviewers);
    let r = &sources.repo;
    let state = ActionState {
        lifecycle,
        draft: member.is_draft,
        archived: r["archived"] == true,
        can_write: r["permissions"]["push"] == true,
        is_author: same_login(Some(&member.author), Some(account)),
        mergeable: member.mergeable,
        checks_pending: checks.state == ChecksState::Pending,
        // A schedule that ran leaves no cancel event behind: only an open PR can still have one.
        auto_merge_scheduled: lifecycle == Lifecycle::Open
            && auto_merge_scheduled(&sources.timeline),
        head_branch_exists,
        cross_repository,
        head_is_default: !cross_repository && r["default_branch"] == member.head_branch.as_str(),
        methods: methods(r),
    };
    // Readiness from what was just read: opinions are each reviewer's standing decision.
    let opinions: Vec<SignalReview> = verdicts
        .iter()
        .filter_map(|(login, v)| {
            let state = match *v {
                "approved" => "APPROVED",
                "changes-requested" => "CHANGES_REQUESTED",
                _ => return None,
            };
            Some(SignalReview {
                url: member.url.clone(),
                author: login.clone(),
                state: state.into(),
                ..Default::default()
            })
        })
        .collect();
    let now = crate::guide::now_ms();
    let signals = QueueSignals {
        url: member.url.clone(),
        head_sha: member.head_sha.clone(),
        checked_at: now,
        readiness: Some(host::readiness(
            &member,
            &opinions,
            checks.state,
            rules,
            behind,
        )),
        checks,
        ..Default::default()
    };
    let readiness = merge_readiness(&member, Some(&signals), now);
    Ok(Now {
        member,
        state,
        sources,
        readiness,
        verdicts,
        behind,
    })
}

fn answer(now: &Now, repo: &str) -> pb::PrActions {
    let (m, s, pull) = (&now.member, &now.state, &now.sources.pull);
    let tone = serde_json::to_value(now.readiness.tone)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default();
    let milestone = &pull["milestone"];
    pb::PrActions {
        state: match s.lifecycle {
            Lifecycle::Open => "open",
            Lifecycle::Closed => "closed",
            Lifecycle::Merged => "merged",
        }
        .into(),
        draft: s.draft,
        title: m.title.clone(),
        head_sha: m.head_sha.clone(),
        head_branch: m.head_branch.clone(),
        base_branch: m.base_branch.clone(),
        readiness_label: now.readiness.label.clone(),
        readiness_tone: tone,
        readiness_details: now.readiness.details.clone(),
        methods: s
            .methods
            .iter()
            .map(|x| pb::MergeMethod {
                id: x.id.into(),
                label: x.label.into(),
                ..Default::default()
            })
            .collect(),
        delete_branch_default: now.sources.repo["default_delete_branch_after_merge"] == true,
        auto_merge_scheduled: s.auto_merge_scheduled,
        blocked: KINDS
            .iter()
            .filter_map(|k| Some((k.name().to_string(), blocked(s, *k)?)))
            .collect(),
        reviewers: now
            .verdicts
            .iter()
            .map(|(login, verdict)| pb::ReviewerVerdict {
                login: login.clone(),
                verdict: (*verdict).into(),
                ..Default::default()
            })
            .collect(),
        assignees: m.assignees.clone().unwrap_or_default(),
        labels: pull["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .map(label)
            .collect(),
        milestone: (milestone["id"].as_i64().unwrap_or(0) > 0)
            .then(|| pb::PrMilestone {
                id: milestone["id"].as_i64().unwrap_or(0),
                title: milestone["title"].as_str().unwrap_or_default().into(),
                ..Default::default()
            })
            .into(),
        edit_blocked: ["reviewers", "assignees", "labels", "milestone"]
            .iter()
            .filter_map(|f| Some((f.to_string(), people_blocked(s, f, repo)?)))
            .collect(),
        ..Default::default()
    }
}

pub fn label(l: &Value) -> pb::PrLabel {
    pb::PrLabel {
        id: l["id"].as_i64().unwrap_or(0),
        name: l["name"].as_str().unwrap_or_default().into(),
        color: l["color"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches('#')
            .into(),
        ..Default::default()
    }
}

fn edit(body: Value) -> PrWrite {
    PrWrite::Edit(Box::new(
        serde_json::from_value(body).expect("an EditPullRequestOption"),
    ))
}

/// The writes one action needs, after its rule allows it.
fn plan_action(now: &Now, r: pb::RunPrActionRequest) -> Result<Vec<PrWrite>, AppError> {
    let kind = Kind::parse(&r.kind).ok_or_else(|| AppError::Invalid("Unknown action.".into()))?;
    if let Some(why) = blocked(&now.state, kind) {
        return Err(AppError::Precondition(why));
    }
    let m = &now.member;
    // The page acted on what it showed: a PR that moved since is shown again first.
    if !r.head_sha.is_empty() && r.head_sha != m.head_sha {
        return Err(AppError::Precondition(
            "This PR has new commits since the page loaded. Look at them, then try again.".into(),
        ));
    }
    Ok(match kind {
        Kind::Merge | Kind::AutoMerge => {
            if !now.state.methods.iter().any(|x| x.id == r.method) {
                return Err(AppError::Precondition(
                    "This repository does not allow that merge style.".into(),
                ));
            }
            vec![PrWrite::Merge {
                method: r.method,
                title: r.title,
                message: r.message,
                head_sha: m.head_sha.clone(),
                delete_branch: r.delete_branch,
                when_checks_succeed: kind == Kind::AutoMerge,
            }]
        }
        Kind::CancelAutoMerge => vec![PrWrite::CancelAutoMerge],
        Kind::UpdateMerge => vec![PrWrite::Update { rebase: false }],
        Kind::UpdateRebase => vec![PrWrite::Update { rebase: true }],
        Kind::MarkReady | Kind::ConvertDraft => {
            vec![edit(
                json!({"title": wip_title(&m.title, kind == Kind::ConvertDraft)}),
            )]
        }
        Kind::Close => {
            let mut w = vec![];
            if !r.comment.trim().is_empty() {
                w.push(PrWrite::Comment(r.comment));
            }
            w.push(edit(json!({"state": "closed"})));
            w
        }
        Kind::Reopen => vec![edit(json!({"state": "open"}))],
        Kind::DeleteBranch => vec![PrWrite::DeleteBranch {
            repo: m.head_repo.clone().unwrap_or_else(|| m.repo.clone()),
            branch: m.head_branch.clone(),
        }],
    })
}

async fn plan_edit(
    f: &forgejo_api::Forgejo,
    now: &Now,
    repo: &str,
    r: pb::EditPrPeopleRequest,
) -> Result<Vec<PrWrite>, AppError> {
    if let Some(why) = people_blocked(&now.state, &r.field, repo) {
        return Err(AppError::Precondition(why));
    }
    let m = &now.member;
    Ok(match r.field.as_str() {
        "reviewers" => {
            let (add, remove) = reviewer_edit(&m.requested_reviewers, &m.author, &r.add, &r.remove)
                .map_err(AppError::Precondition)?;
            let mut w = vec![];
            if !add.is_empty() {
                w.push(PrWrite::RequestReviewers(add));
            }
            if !remove.is_empty() {
                w.push(PrWrite::RemoveReviewers(remove));
            }
            w
        }
        "assignees" => {
            let current = m.assignees.clone().unwrap_or_default();
            let mut next: Vec<String> = current
                .iter()
                .filter(|a| !r.remove.iter().any(|x| same_login(Some(x), Some(a))))
                .cloned()
                .collect();
            for a in &r.add {
                if !next.iter().any(|x| same_login(Some(x), Some(a))) {
                    next.push(a.clone());
                }
            }
            if next == current {
                vec![]
            } else {
                vec![edit(json!({"assignees": next}))]
            }
        }
        "labels" => {
            let ids = |v: &[String]| -> Result<Vec<i64>, AppError> {
                v.iter()
                    .map(|s| {
                        s.parse()
                            .map_err(|_| AppError::Invalid("A label is its id.".into()))
                    })
                    .collect()
            };
            let on_pr: Vec<i64> = now.sources.pull["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["id"].as_i64())
                .collect();
            let in_repo: Vec<(i64, String)> = host::candidates(f, repo)
                .await
                .map_err(host_error(repo))?
                .labels
                .iter()
                .map(|l| {
                    (
                        l["id"].as_i64().unwrap_or(0),
                        l["name"].as_str().unwrap_or_default().into(),
                    )
                })
                .collect();
            let (add, remove) = label_edit(&on_pr, &in_repo, &ids(&r.add)?, &ids(&r.remove)?)
                .map_err(AppError::Precondition)?;
            let mut w = vec![];
            if !add.is_empty() {
                w.push(PrWrite::AddLabels(add));
            }
            w.extend(remove.into_iter().map(PrWrite::RemoveLabel));
            w
        }
        "milestone" => {
            let current = now.sources.pull["milestone"]["id"].as_i64().unwrap_or(0);
            if current == r.milestone_id {
                vec![]
            } else {
                vec![edit(json!({"milestone": r.milestone_id}))]
            }
        }
        _ => return Err(AppError::Invalid("Unknown field.".into())),
    })
}

impl Handler<PrActions> for PrActor {
    type Result = ResponseFuture<Result<pb::PrActions, AppError>>;

    fn handle(&mut self, msg: PrActions, _: &mut Context<Self>) -> Self::Result {
        let (pool, queue) = (self.pool.clone(), self.queue.clone());
        Box::pin(async move {
            let PrActions { repo, number, op } = msg;
            let account = account(&queue).await?;
            let f = client(&pool).await?;
            let now = read(&f, &repo, number, &account).await?;
            let writes = match op {
                Op::Get => return Ok(answer(&now, &repo)),
                Op::Run(r) => plan_action(&now, r)?,
                Op::Edit(r) => plan_edit(&f, &now, &repo, r).await?,
            };
            let wrote = !writes.is_empty();
            let mut failed = None;
            for w in writes {
                let effect = Effect::of(&w);
                // Never retried: a write that failed may still have happened.
                if let Err(e) = host::write_pull(&f, &repo, number, w).await {
                    failed = Some((e, effect));
                    break;
                }
            }
            if wrote {
                queue.do_send(Resync);
            }
            // The PR as it is now. Forgejo may still be finishing a write (its answer can come before its work, as
            // with a proxy's timeout), so a read that fails, or that doesn't yet show a failed write's effect, is
            // tried once more a second later.
            let pause = || tokio::time::sleep(std::time::Duration::from_secs(1));
            let mut after = read(&f, &repo, number, &account).await;
            let shown = |a: &Result<Now, AppError>| match (&failed, a) {
                (Some((_, Some(effect))), Ok(a)) => effect.shown(&now, a),
                _ => false,
            };
            let unseen = matches!(&failed, Some((_, Some(_)))) && !shown(&after);
            if after.is_err() || unseen {
                pause().await;
                after = read(&f, &repo, number, &account).await;
            }
            if let Some((e, _)) = &failed
                && !shown(&after)
            {
                return Err(AppError::Precondition(e.clone()));
            }
            let after = after.map_err(|e| {
                AppError::Precondition(format!(
                    "Done on Forgejo, but Anvil could not read the PR again: {} Reload to see it.",
                    crate::guide::message(e)
                ))
            })?;
            Ok(answer(&after, &repo))
        })
    }
}

async fn account(queue: &Addr<QueueActor>) -> Result<String, AppError> {
    queue
        .send(Account)
        .await
        .map_err(|_| AppError::Precondition("Sign in to Forgejo first.".into()))?
}

/// What the pickers offer for a repository.
#[derive(Message)]
#[rtype(result = "Result<pb::GetPrCandidatesResponse, AppError>")]
pub struct PrCandidates {
    pub repo: String,
}

impl Handler<PrCandidates> for PrActor {
    type Result = ResponseFuture<Result<pb::GetPrCandidatesResponse, AppError>>;

    fn handle(&mut self, msg: PrCandidates, _: &mut Context<Self>) -> Self::Result {
        let pool = self.pool.clone();
        Box::pin(async move {
            let f = client(&pool).await?;
            let c = host::candidates(&f, &msg.repo)
                .await
                .map_err(host_error(&msg.repo))?;
            Ok(pb::GetPrCandidatesResponse {
                reviewers: c.reviewers,
                assignees: c.assignees,
                labels: c.labels.iter().map(label).collect(),
                milestones: c
                    .milestones
                    .iter()
                    .map(|m| pb::PrMilestone {
                        id: m["id"].as_i64().unwrap_or(0),
                        title: m["title"].as_str().unwrap_or_default().into(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            })
        })
    }
}
