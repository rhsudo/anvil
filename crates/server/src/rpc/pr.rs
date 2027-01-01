use super::*;
use crate::local::checks::Setup;
use crate::proto::anvil::v1::{CheckCommand, LocalChecksSource};
use anvil_core::local::checks::ChecksSource;

/// How often a stream reads again: while something runs, and otherwise.
const LIVE_EVERY: Duration = Duration::from_secs(2);
const IDLE_EVERY: Duration = Duration::from_secs(15);

fn quiet_filter(q: Option<&QuietFilter>) -> NoiseFilter {
    q.map_or(NO_NOISE_FILTER, |q| NoiseFilter {
        whitespace: q.whitespace,
        formatting: q.formatting,
        comments: q.comments,
        imports: q.imports,
        sorted_imports: q.sorted_imports,
    })
}

/// What a log stream has sent: each step's text length, the steps that finished, the whole log's length.
#[derive(Default)]
struct Following {
    checked: bool,
    sent: std::collections::HashMap<u32, usize>,
    done: Vec<u32>,
    whole: usize,
}

pub struct PrSvc {
    pub actor: Handle<PrActor>,
    pub local_checks: Handle<crate::local::checks::LocalChecks>,
}

/// What a checks read names: the repository and number, the commit (empty: the PR's head) and, for a local review,
/// whether its run is stale.
struct ChecksAt {
    repo: String,
    number: u64,
    sha: String,
    stale: bool,
}

/// A PR's checks, or a local review's (index 0): the folder's newest working-tree run, read through the Local forge.
/// None: the folder has had no run. Reading never starts one. A folder's answer also says what a run would run.
async fn checks_at(
    local_checks: &Handle<crate::local::checks::LocalChecks>,
    pr: Option<&PrRef>,
) -> Result<(Option<ChecksAt>, Option<Setup>), ConnectError> {
    let Some(l) = pr
        .filter(|p| p.index == 0)
        .and_then(|p| p.local.as_option())
    else {
        let (repo, number) = forge_ref(pr)?;
        let at = ChecksAt {
            repo,
            number,
            sha: String::new(),
            stale: false,
        };
        return Ok((Some(at), None));
    };
    local_pr_key(l)?;
    let folder = crate::local::top_level(l.path.trim_end_matches('/'))
        .await
        .map_err(app_error)?;
    let main = crate::local::prs::main_checkout(&folder)
        .await
        .map_err(app_error)?;
    let folder = local_checks
        .send(crate::local::checks::Latest {
            repo: main.clone(),
            folder,
        })
        .await
        .map_err(unavailable)?
        .map_err(app_error)?;
    let at = folder.run.map(|l| ChecksAt {
        repo: crate::forge::local::repo_key(&main),
        number: 0,
        sha: l.sha,
        stale: l.stale,
    });
    Ok((at, Some(folder.setup)))
}

/// The checks' answer with what they are here, and the saved commands.
fn with_setup(checks: GetChecksResponse, setup: Option<Setup>) -> GetChecksResponse {
    let Some(setup) = setup else { return checks };
    let source = match setup.source {
        ChecksSource::Workflows(_) => LocalChecksSource::LOCAL_CHECKS_SOURCE_WORKFLOWS,
        ChecksSource::Commands => LocalChecksSource::LOCAL_CHECKS_SOURCE_COMMANDS,
        ChecksSource::Nothing => LocalChecksSource::LOCAL_CHECKS_SOURCE_NOTHING,
    };
    GetChecksResponse {
        source: source.into(),
        commands: setup
            .commands
            .into_iter()
            .map(|c| CheckCommand {
                name: c.name,
                command: c.command,
                ..Default::default()
            })
            .collect(),
        ..checks
    }
}

/// The checks at `at`, or none for a folder with no run yet.
async fn read_checks(
    actor: &Handle<PrActor>,
    local_checks: &Handle<crate::local::checks::LocalChecks>,
    (at, mut setup): (Option<ChecksAt>, Option<Setup>),
) -> Result<GetChecksResponse, ConnectError> {
    let Some(at) = at else {
        return Ok(with_setup(GetChecksResponse::default(), setup));
    };
    let local = crate::local::parse_key(&at.repo);
    let mut checks = actor
        .send(GetChecks {
            repo: at.repo,
            number: at.number,
            sha: at.sha,
        })
        .await
        .map_err(unavailable)?
        .map_err(app_error)?;
    checks.stale = at.stale;
    if let (None, Some(local)) = (&setup, local) {
        let (repo, sha) = (local.path, checks.head_sha.clone());
        let found = local_checks
            .send(crate::local::checks::SetupAt { repo, sha })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        setup = Some(found);
    }
    Ok(with_setup(checks, setup))
}

/// `owner/name` and the index, refusing what cannot name a repository.
/// A Forgejo PR named by the request; a local review is refused (Forgejo-only reads and writes).
fn forgejo_ref(pr: Option<&PrRef>) -> Result<(String, u64), ConnectError> {
    if pr.is_some_and(|p| p.local.as_option().is_some()) {
        return Err(ConnectError::failed_precondition(
            "Not available for local reviews.",
        ));
    }
    match pr {
        Some(p)
            if !p.owner.is_empty()
                && !p.repo.is_empty()
                && !p.owner.contains('/')
                && !p.repo.contains('/')
                && p.index > 0 =>
        {
            Ok((format!("{}/{}", p.owner, p.repo), p.index as u64))
        }
        _ => Err(ConnectError::invalid_argument(
            "Name a pull request: owner, repository and number.",
        )),
    }
}

/// A Local PR's repository key: its main checkout, named by the ref's folder.
fn local_pr_key(l: &crate::proto::anvil::v1::LocalRef) -> Result<String, ConnectError> {
    let path = std::path::Path::new(&l.path);
    if !path.is_absolute() || l.path.contains('\0') || !path.is_dir() {
        return Err(ConnectError::invalid_argument(format!(
            "{} is not a folder.",
            l.path
        )));
    }
    Ok(crate::forge::local::repo_key(l.path.trim_end_matches('/')))
}

/// A PR, a Local PR (a folder and a number), or a local review (its key stands for the repository, number 0): the
/// reads every source answers.
pub(super) fn pr_ref(pr: Option<&PrRef>) -> Result<(String, u64), ConnectError> {
    match (pr.and_then(|p| p.local.as_option()), pr) {
        (Some(l), Some(p)) if p.index > 0 => Ok((local_pr_key(l)?, p.index as u64)),
        (Some(l), _) => Ok((local::local_ref(l).map_err(app_error)?.key(), 0)),
        _ => forgejo_ref(pr),
    }
}

/// A PR on a forge: Forgejo's, or a Local PR. A local review is refused (summary, actions, sending comments).
fn forge_ref(pr: Option<&PrRef>) -> Result<(String, u64), ConnectError> {
    match pr {
        Some(p) if p.local.as_option().is_some() && p.index > 0 => pr_ref(pr),
        _ => forgejo_ref(pr),
    }
}

impl PrSvc {
    async fn comments(&self, pr: Option<&PrRef>, op: Op) -> Result<Written, ConnectError> {
        // A local review keeps drafts (G14b): they are read, saved, deleted, or posted to the inbox.
        let (repo, number) = match op {
            Op::Get | Op::Save(_) | Op::Delete(_) | Op::ToInbox(_) => pr_ref(pr)?,
            _ => forge_ref(pr)?,
        };
        self.actor
            .send(Comments { repo, number, op })
            .await
            .map_err(unavailable)?
            .map_err(app_error)
    }
}

impl PrSvc {
    async fn actions(
        &self,
        pr: Option<&PrRef>,
        op: actions::Op,
    ) -> Result<crate::proto::anvil::v1::PrActions, ConnectError> {
        let (repo, number) = forge_ref(pr)?;
        self.actor
            .send(PrActions { repo, number, op })
            .await
            .map_err(unavailable)?
            .map_err(app_error)
    }
}

impl PrService for PrSvc {
    async fn get_pr_actions(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetPrActionsRequest>,
    ) -> ServiceResult<GetPrActionsResponse> {
        let r = request.to_owned_message();
        let actions = self.actions(r.pr.as_option(), actions::Op::Get).await?;
        Response::ok(GetPrActionsResponse {
            actions: actions.into(),
            ..Default::default()
        })
    }

    async fn run_pr_action(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RunPrActionRequest>,
    ) -> ServiceResult<RunPrActionResponse> {
        let r = request.to_owned_message();
        let pr = r.pr.as_option().cloned();
        let actions = self.actions(pr.as_ref(), actions::Op::Run(r)).await?;
        Response::ok(RunPrActionResponse {
            actions: actions.into(),
            ..Default::default()
        })
    }

    async fn get_pr_candidates(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetPrCandidatesRequest>,
    ) -> ServiceResult<GetPrCandidatesResponse> {
        let (repo, _) = forgejo_ref(request.to_owned_message().pr.as_option())?;
        Response::ok(
            self.actor
                .send(PrCandidates { repo })
                .await
                .map_err(unavailable)?
                .map_err(app_error)?,
        )
    }

    async fn edit_pr_people(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, EditPrPeopleRequest>,
    ) -> ServiceResult<EditPrPeopleResponse> {
        let r = request.to_owned_message();
        let pr = r.pr.as_option().cloned();
        let actions = self.actions(pr.as_ref(), actions::Op::Edit(r)).await?;
        Response::ok(EditPrPeopleResponse {
            actions: actions.into(),
            ..Default::default()
        })
    }

    async fn get_threads(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetThreadsRequest>,
    ) -> ServiceResult<GetThreadsResponse> {
        let r = request.to_owned_message();
        let w = self.comments(r.pr.as_option(), Op::Get).await?;
        Response::ok(GetThreadsResponse {
            threads: w.threads.into(),
            ..Default::default()
        })
    }

    async fn save_draft(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SaveDraftRequest>,
    ) -> ServiceResult<SaveDraftResponse> {
        let r = request.to_owned_message();
        let draft = r.draft.as_option().cloned().unwrap_or_default();
        let w = self.comments(r.pr.as_option(), Op::Save(draft)).await?;
        Response::ok(SaveDraftResponse {
            threads: w.threads.into(),
            ..Default::default()
        })
    }

    async fn delete_draft(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DeleteDraftRequest>,
    ) -> ServiceResult<DeleteDraftResponse> {
        let r = request.to_owned_message();
        let w = self.comments(r.pr.as_option(), Op::Delete(r.id)).await?;
        Response::ok(DeleteDraftResponse {
            threads: w.threads.into(),
            ..Default::default()
        })
    }

    async fn post_draft_to_inbox(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, PostDraftToInboxRequest>,
    ) -> ServiceResult<PostDraftToInboxResponse> {
        let r = request.to_owned_message();
        let w = self.comments(r.pr.as_option(), Op::ToInbox(r.id)).await?;
        Response::ok(PostDraftToInboxResponse {
            threads: w.threads.into(),
            thread_id: w.inbox_thread,
            session_id: w.tagged,
            ..Default::default()
        })
    }

    async fn post_comment(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, PostCommentRequest>,
    ) -> ServiceResult<PostCommentResponse> {
        let r = request.to_owned_message();
        let op = Op::Post {
            path: r.path,
            side: r.side,
            start_line: r.start_line,
            line: r.line,
            body: r.body,
            head_sha: r.head_sha,
            reply_to: r.reply_to,
        };
        let w = self.comments(r.pr.as_option(), op).await?;
        Response::ok(PostCommentResponse {
            threads: w.threads.into(),
            ..Default::default()
        })
    }

    async fn submit_review(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SubmitReviewRequest>,
    ) -> ServiceResult<SubmitReviewResponse> {
        let r = request.to_owned_message();
        let op = Op::Submit {
            event: r.event,
            body: r.body,
            head_sha: r.head_sha,
        };
        let w = self.comments(r.pr.as_option(), op).await?;
        Response::ok(SubmitReviewResponse {
            threads: w.threads.into(),
            folded: w.folded,
            url: w.url,
            ..Default::default()
        })
    }

    async fn set_thread_resolved(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetThreadResolvedRequest>,
    ) -> ServiceResult<SetThreadResolvedResponse> {
        let r = request.to_owned_message();
        let op = Op::Resolve {
            thread: r.thread_id,
            resolved: r.resolved,
        };
        let w = self.comments(r.pr.as_option(), op).await?;
        Response::ok(SetThreadResolvedResponse {
            threads: w.threads.into(),
            ..Default::default()
        })
    }
    async fn get_checks(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetChecksRequest>,
    ) -> ServiceResult<GetChecksResponse> {
        let at = checks_at(
            &self.local_checks,
            request.to_owned_message().pr.as_option(),
        )
        .await?;
        Response::ok(read_checks(&self.actor, &self.local_checks, at).await?)
    }

    async fn get_job_log(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetJobLogRequest>,
    ) -> ServiceResult<GetJobLogResponse> {
        let r = request.to_owned_message();
        let ChecksAt {
            repo, number, sha, ..
        } = checks_at(&self.local_checks, r.pr.as_option())
            .await?
            .0
            .ok_or_else(|| ConnectError::not_found("No local checks have run here."))?;
        let response = self
            .actor
            .send(GetJobLog {
                repo,
                number,
                job_id: r.job_id,
                attempt: r.attempt,
                checked: false,
                skip: vec![],
                sha,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn rerun_check(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RerunCheckRequest>,
    ) -> ServiceResult<RerunCheckResponse> {
        let r = request.to_owned_message();
        let ChecksAt {
            repo, number, sha, ..
        } = checks_at(&self.local_checks, r.pr.as_option())
            .await?
            .0
            .ok_or_else(|| ConnectError::not_found("No local checks have run here."))?;
        self.actor
            .send(RerunCheck {
                repo,
                number,
                sha,
                job_id: r.job_id,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(RerunCheckResponse::default())
    }

    async fn ask_fix(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AskFixRequest>,
    ) -> ServiceResult<AskFixResponse> {
        let r = request.to_owned_message();
        let (repo, number) = forge_ref(r.pr.as_option())?;
        let session_id = self
            .actor
            .send(AskFix {
                repo,
                number,
                check_id: r.check_id,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(AskFixResponse {
            session_id,
            ..Default::default()
        })
    }

    async fn watch_checks(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchChecksRequest>,
    ) -> ServiceResult<ServiceStream<WatchChecksResponse>> {
        let pr = request.to_owned_message().pr.into_option();
        // Refused at once when the request names nothing readable.
        checks_at(&self.local_checks, pr.as_ref()).await?;
        let (actor, local_checks) = (self.actor.clone(), self.local_checks.clone());
        let stream = futures::stream::unfold(Some(Duration::ZERO), move |wait| {
            let (actor, local_checks, pr) = (actor.clone(), local_checks.clone(), pr.clone());
            async move {
                tokio::time::sleep(wait?).await;
                // A local review's newest run, and whether it is stale, read again on each tick.
                let read = match checks_at(&local_checks, pr.as_ref()).await {
                    Ok(at) => read_checks(&actor, &local_checks, at).await,
                    Err(e) => Err(e),
                };
                Some(match read {
                    Ok(checks) => {
                        let next = if checks.running > 0 || crate::review::pr::run_live(&checks) {
                            LIVE_EVERY
                        } else {
                            IDLE_EVERY
                        };
                        let item = WatchChecksResponse {
                            checks: checks.into(),
                            ..Default::default()
                        };
                        (Ok(item), Some(next))
                    }
                    Err(e) => (Err(e), None),
                })
            }
        });
        Response::stream_ok(stream)
    }

    async fn watch_job_log(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchJobLogRequest>,
    ) -> ServiceResult<ServiceStream<WatchJobLogResponse>> {
        let r = request.to_owned_message();
        let ChecksAt {
            repo, number, sha, ..
        } = checks_at(&self.local_checks, r.pr.as_option())
            .await?
            .0
            .ok_or_else(|| ConnectError::not_found("No local checks have run here."))?;
        let (job_id, attempt) = (r.job_id, r.attempt);
        let actor = self.actor.clone();
        // Sends only the steps whose log changed; a finished step is not read again.
        let stream = futures::stream::unfold(Some(Following::default()), move |state| {
            let (actor, repo, sha) = (actor.clone(), repo.clone(), sha.clone());
            async move {
                let mut state = state?;
                if state.checked {
                    tokio::time::sleep(LIVE_EVERY).await;
                }
                let read = actor
                    .send(GetJobLog {
                        repo,
                        number,
                        job_id,
                        attempt,
                        checked: state.checked,
                        skip: state.done.clone(),
                        sha,
                    })
                    .await;
                let log = match read.map_err(unavailable).and_then(|r| r.map_err(app_error)) {
                    Ok(log) => log,
                    Err(e) => return Some((Some(Err(e)), None)),
                };
                let first = !state.checked;
                state.checked = true;
                if !log.live {
                    let item = WatchJobLogResponse {
                        log: log.into(),
                        ..Default::default()
                    };
                    return Some((Some(Ok(item)), None));
                }
                let whole_changed = log.text.len() != state.whole;
                state.whole = log.text.len();
                let steps: Vec<StepLog> = log
                    .steps
                    .into_iter()
                    .filter(|s| {
                        let changed =
                            state.sent.insert(s.number, s.text.len()) != Some(s.text.len());
                        if s.done {
                            state.done.push(s.number);
                        }
                        changed || s.done
                    })
                    .collect();
                let item = (first || whole_changed || !steps.is_empty()).then(|| {
                    Ok(WatchJobLogResponse {
                        log: GetJobLogResponse { steps, ..log }.into(),
                        ..Default::default()
                    })
                });
                Some((item, Some(state)))
            }
        })
        .filter_map(|item| async move { item });
        Response::stream_ok(stream)
    }

    async fn get_commits(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetCommitsRequest>,
    ) -> ServiceResult<GetCommitsResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let response = self
            .actor
            .send(GetCommits { repo, number })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn get_commit(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetCommitRequest>,
    ) -> ServiceResult<GetCommitResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        let response = self
            .actor
            .send(GetCommit {
                repo,
                number,
                sha: r.sha,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn get_summary(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetSummaryRequest>,
    ) -> ServiceResult<GetSummaryResponse> {
        let (repo, number) = forge_ref(request.to_owned_message().pr.as_option())?;
        let response = self
            .actor
            .send(GetSummary { repo, number })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn get_pr(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetPrRequest>,
    ) -> ServiceResult<GetPrResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        let response = self
            .actor
            .send(GetPr { repo, number })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn get_file_parts(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetFilePartsRequest>,
    ) -> ServiceResult<GetFilePartsResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        let response = self
            .actor
            .send(GetFileParts {
                repo,
                number,
                path: r.path,
                reveals: r.reveals,
                shows: r.shows,
                collapsed: r.collapsed,
                structure: r.structure,
                moves: r.moves,
                quiet: quiet_filter(r.quiet.as_option()),
                shown_noise: r.shown_noise,
                whole: r.whole,
                commit: Some(r.commit).filter(|c| !c.is_empty()),
                since_read: r.since_read,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn get_since_read(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetSinceReadRequest>,
    ) -> ServiceResult<GetSinceReadResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let response = self
            .actor
            .send(GetSinceRead { repo, number })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn get_hidden(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetHiddenRequest>,
    ) -> ServiceResult<GetHiddenResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        let quiet = quiet_filter(r.quiet.as_option());
        let response = hidden(&self.actor, repo, number, quiet, &r.came_back)
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn get_moves(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetMovesRequest>,
    ) -> ServiceResult<GetMovesResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let response = self
            .actor
            .send(GetMoves { repo, number })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn set_viewed(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetViewedRequest>,
    ) -> ServiceResult<SetViewedResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        let response = self
            .actor
            .send(SetViewed {
                repo,
                number,
                paths: r.paths,
                ids: r.ids,
                viewed: r.viewed,
                commit: Some(r.commit).filter(|c| !c.is_empty()),
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }
}
