//! ConnectRPC controllers: translate requests into actor messages.

// The generated traits return `impl Encodable`; concrete message types are the documented way to implement them.
#![allow(refining_impl_trait)]

use std::time::Duration;

use crate::otp::Handle;
use connectrpc::{
    ConnectError, RequestContext, Response, ServiceRequest, ServiceResult, ServiceStream,
};
use futures::StreamExt;
use tokio_stream::wrappers::UnboundedReceiverStream;

use anvil_core::host_access::HostFailure;

use crate::actors::{
    AppError, AuthActor, ClearToken, Event, EventBus, GetAuth, GetSettings, SetToken,
    SettingsActor, Subscribe, UpdateSettings,
};
use crate::comments::{Comments, Op, Written};
use crate::host::Secret;
use crate::local;
use crate::pr::{
    GetChecks, GetCommit, GetCommits, GetFileParts, GetJobLog, GetMoves, GetPr, GetSummary,
    PrActor, SetViewed,
};
use crate::pr_actions::{self as actions, PrActions, PrCandidates};
use crate::proto::anvil::v1::*;
use crate::queue::{
    EditFilters, Presets, QueueActor, Resync, SetMuted, SetStarred, Snooze, UndoSnooze, Unsnooze,
    ViewAction, filters_from_proto,
};
use anvil_core::semantic_noise::{NO_NOISE_FILTER, NoiseFilter};

fn internal(e: impl std::fmt::Display) -> ConnectError {
    ConnectError::internal(e.to_string())
}

/// A server that is not running (restarting, or the tree gave up): the caller may try again.
fn unavailable(e: crate::otp::CallError) -> ConnectError {
    ConnectError::unavailable(e.to_string())
}

fn app_error(e: AppError) -> ConnectError {
    match e {
        AppError::Invalid(m) => ConnectError::invalid_argument(m),
        AppError::Precondition(m) => ConnectError::failed_precondition(m),
        AppError::Db(e) => internal(e),
        AppError::Host(m, f) => match f {
            HostFailure::Unauthorized => ConnectError::unauthenticated(m),
            HostFailure::Forbidden { .. } => ConnectError::permission_denied(m),
            HostFailure::NotFound => ConnectError::not_found(m),
            HostFailure::Network | HostFailure::Other(_) => ConnectError::unavailable(m),
        },
    }
}

pub struct Health {
    pub bus: Handle<EventBus>,
    /// The root's reason once it gave up (`otp::Root::failed`).
    pub failed: tokio::sync::watch::Receiver<Option<String>>,
}

impl HealthService for Health {
    async fn check(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, CheckRequest>,
    ) -> ServiceResult<CheckResponse> {
        let failed = self.failed.borrow().clone();
        Response::ok(CheckResponse {
            status: if failed.is_some() { "failed" } else { "ok" }.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            failed: failed.unwrap_or_default(),
            ..Default::default()
        })
    }

    async fn watch(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchRequest>,
    ) -> ServiceResult<ServiceStream<WatchResponse>> {
        // A failed tree has no bus: the stream then carries only the reason.
        let ticks = match self.bus.send(Subscribe).await {
            Ok(rx) => UnboundedReceiverStream::new(rx).boxed(),
            Err(_) => futures::stream::empty().boxed(),
        };
        let ticks = ticks.filter_map(|event| async move {
            match event {
                Event::Tick(tick) => Some(Ok(WatchResponse {
                    tick,
                    ..Default::default()
                })),
                _ => None,
            }
        });
        let failed = tokio_stream::wrappers::WatchStream::new(self.failed.clone()).filter_map(
            |reason| async move {
                reason.map(|failed| {
                    Ok(WatchResponse {
                        failed,
                        ..Default::default()
                    })
                })
            },
        );
        Response::stream_ok(futures::stream::select(ticks, failed))
    }
}

pub struct SettingsSvc {
    pub actor: Handle<SettingsActor>,
    pub queue: Handle<QueueActor>,
    /// Takes the model-queue limit when Settings change it.
    pub agent: crate::agent::Agent,
}

impl SettingsService for SettingsSvc {
    async fn get_settings(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetSettingsRequest>,
    ) -> ServiceResult<GetSettingsResponse> {
        let s = self
            .actor
            .send(GetSettings)
            .await
            .map_err(unavailable)?
            .map_err(internal)?;
        Response::ok(GetSettingsResponse {
            settings: s.into(),
            ..Default::default()
        })
    }

    async fn update_settings(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UpdateSettingsRequest>,
    ) -> ServiceResult<UpdateSettingsResponse> {
        let wanted = request
            .to_owned_message()
            .settings
            .as_option()
            .cloned()
            .unwrap_or_default();
        let s = self
            .actor
            .send(UpdateSettings(Box::new(wanted)))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        let _ = self.queue.cast(Resync);
        if let Some(m) = s.model_calls.as_option() {
            self.agent.set_model_calls(m.at_once);
        }
        Response::ok(UpdateSettingsResponse {
            settings: s.into(),
            ..Default::default()
        })
    }
}

pub struct AuthSvc {
    pub actor: Handle<AuthActor>,
    pub queue: Handle<QueueActor>,
}

impl AuthService for AuthSvc {
    async fn get_auth(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetAuthRequest>,
    ) -> ServiceResult<GetAuthResponse> {
        let status = self.actor.send(GetAuth).await.map_err(unavailable)?;
        Response::ok(GetAuthResponse {
            status: status.map_err(app_error)?.into(),
            ..Default::default()
        })
    }

    async fn set_token(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetTokenRequest>,
    ) -> ServiceResult<SetTokenResponse> {
        let token = Secret(request.to_owned_message().token);
        let status = self
            .actor
            .send(SetToken(token))
            .await
            .map_err(unavailable)?;
        let _ = self.queue.cast(Resync);
        Response::ok(SetTokenResponse {
            status: status.map_err(app_error)?.into(),
            ..Default::default()
        })
    }

    async fn clear_token(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ClearTokenRequest>,
    ) -> ServiceResult<ClearTokenResponse> {
        let status = self.actor.send(ClearToken).await.map_err(unavailable)?;
        let _ = self.queue.cast(Resync);
        Response::ok(ClearTokenResponse {
            status: status.map_err(app_error)?.into(),
            ..Default::default()
        })
    }
}

pub struct QueueSvc {
    pub actor: Handle<QueueActor>,
    pub bus: Handle<EventBus>,
    pub briefings: crate::briefings::Briefings,
}

impl QueueService for QueueSvc {
    async fn watch(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, QueueServiceWatchRequest>,
    ) -> ServiceResult<ServiceStream<QueueServiceWatchResponse>> {
        let rx = self.bus.send(Subscribe).await.map_err(unavailable)?;
        Response::stream_ok(
            UnboundedReceiverStream::new(rx).filter_map(|event| async move {
                match event {
                    Event::Queue(snapshot) => Some(Ok(QueueServiceWatchResponse {
                        snapshot: (*snapshot).clone().into(),
                        ..Default::default()
                    })),
                    _ => None,
                }
            }),
        )
    }

    async fn refresh(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, RefreshRequest>,
    ) -> ServiceResult<RefreshResponse> {
        self.actor
            .send(crate::queue::RefreshAll)
            .await
            .map_err(unavailable)?;
        Response::ok(RefreshResponse::default())
    }

    async fn brief_all(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, BriefAllRequest>,
    ) -> ServiceResult<BriefAllResponse> {
        self.briefings.brief_all().await.map_err(app_error)?;
        Response::ok(BriefAllResponse::default())
    }

    async fn brief(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, BriefRequest>,
    ) -> ServiceResult<BriefResponse> {
        let r = request.to_owned_message();
        self.briefings.brief(&r.url).await.map_err(app_error)?;
        Response::ok(BriefResponse::default())
    }

    async fn cancel_briefing(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, CancelBriefingRequest>,
    ) -> ServiceResult<CancelBriefingResponse> {
        self.briefings.cancel().await.map_err(app_error)?;
        Response::ok(CancelBriefingResponse::default())
    }

    async fn set_starred(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetStarredRequest>,
    ) -> ServiceResult<SetStarredResponse> {
        let r = request.to_owned_message();
        self.actor
            .send(SetStarred {
                urls: r.urls,
                starred: r.starred,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(SetStarredResponse::default())
    }

    async fn set_muted(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetMutedRequest>,
    ) -> ServiceResult<SetMutedResponse> {
        let r = request.to_owned_message();
        self.actor
            .send(SetMuted {
                urls: r.urls,
                muted: r.muted,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(SetMutedResponse::default())
    }

    async fn snooze(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SnoozeRequest>,
    ) -> ServiceResult<SnoozeResponse> {
        let r = request.to_owned_message();
        let on =
            r.on.iter()
                .map(|o| serde_json::from_value(serde_json::Value::String(o.clone())))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| {
                    ConnectError::invalid_argument("A snooze waits for activity or checks.")
                })?;
        let token = self
            .actor
            .send(Snooze {
                urls: r.urls,
                until: (r.until != 0).then_some(r.until),
                on,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(SnoozeResponse {
            undo_token: token,
            ..Default::default()
        })
    }

    async fn unsnooze(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UnsnoozeRequest>,
    ) -> ServiceResult<UnsnoozeResponse> {
        let r = request.to_owned_message();
        self.actor
            .send(Unsnooze {
                urls: r.urls,
                mute: r.mute,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(UnsnoozeResponse::default())
    }

    async fn undo_snooze(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UndoSnoozeRequest>,
    ) -> ServiceResult<UndoSnoozeResponse> {
        self.actor
            .send(UndoSnooze(request.to_owned_message().token))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(UndoSnoozeResponse::default())
    }

    async fn snooze_presets(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SnoozePresetsRequest>,
    ) -> ServiceResult<SnoozePresetsResponse> {
        let presets = self
            .actor
            .send(Presets {
                own: request.to_owned_message().own,
            })
            .await
            .map_err(unavailable)?;
        Response::ok(SnoozePresetsResponse {
            presets,
            ..Default::default()
        })
    }

    async fn edit_view_filters(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, EditViewFiltersRequest>,
    ) -> ServiceResult<EditViewFiltersResponse> {
        let r = request.to_owned_message();
        let filters = filters_from_proto(&r.filters.as_option().cloned().unwrap_or_default());
        self.actor
            .send(EditFilters(filters))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(EditViewFiltersResponse::default())
    }

    async fn view_action(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ViewActionRequest>,
    ) -> ServiceResult<ViewActionResponse> {
        let action = request
            .to_owned_message()
            .action
            .ok_or_else(|| ConnectError::invalid_argument("Choose a view action."))?;
        let id = self
            .actor
            .send(ViewAction(action))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(ViewActionResponse {
            id: id.unwrap_or_default(),
            ..Default::default()
        })
    }
}

/// How often a stream reads again: while something runs, and otherwise.
const LIVE_EVERY: Duration = Duration::from_secs(2);
const IDLE_EVERY: Duration = Duration::from_secs(15);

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

/// A PR, or a local review (its key stands for the repository, number 0): the reads both sources answer.
fn pr_ref(pr: Option<&PrRef>) -> Result<(String, u64), ConnectError> {
    match pr.and_then(|p| p.local.as_option()) {
        Some(l) => Ok((local::local_ref(l).map_err(app_error)?.key(), 0)),
        None => forgejo_ref(pr),
    }
}

impl PrSvc {
    async fn comments(&self, pr: Option<&PrRef>, op: Op) -> Result<Written, ConnectError> {
        // A local review keeps drafts (G14b), never sent: only reading, saving and deleting them.
        let (repo, number) = match op {
            Op::Get | Op::Save(_) | Op::Delete(_) => pr_ref(pr)?,
            _ => forgejo_ref(pr)?,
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
        let (repo, number) = forgejo_ref(pr)?;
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

    async fn post_comment(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, PostCommentRequest>,
    ) -> ServiceResult<PostCommentResponse> {
        let r = request.to_owned_message();
        let op = Op::Post {
            path: r.path,
            side: r.side,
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
        let (repo, number) = forgejo_ref(request.to_owned_message().pr.as_option())?;
        let response = self
            .actor
            .send(GetChecks { repo, number })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn get_job_log(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetJobLogRequest>,
    ) -> ServiceResult<GetJobLogResponse> {
        let r = request.to_owned_message();
        let (repo, number) = forgejo_ref(r.pr.as_option())?;
        let response = self
            .actor
            .send(GetJobLog {
                repo,
                number,
                job_id: r.job_id,
                attempt: r.attempt,
                checked: false,
                skip: vec![],
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(response)
    }

    async fn watch_checks(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchChecksRequest>,
    ) -> ServiceResult<ServiceStream<WatchChecksResponse>> {
        let (repo, number) = forgejo_ref(request.to_owned_message().pr.as_option())?;
        let actor = self.actor.clone();
        let stream = futures::stream::unfold(Some(Duration::ZERO), move |wait| {
            let (actor, repo) = (actor.clone(), repo.clone());
            async move {
                tokio::time::sleep(wait?).await;
                let read = actor.send(GetChecks { repo, number }).await;
                Some(
                    match read.map_err(unavailable).and_then(|r| r.map_err(app_error)) {
                        Ok(checks) => {
                            let next = if checks.running > 0 {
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
                    },
                )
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
        let (repo, number) = forgejo_ref(r.pr.as_option())?;
        let (job_id, attempt) = (r.job_id, r.attempt);
        let actor = self.actor.clone();
        // Sends only the steps whose log changed; a finished step is not read again.
        let stream = futures::stream::unfold(Some(Following::default()), move |state| {
            let (actor, repo) = (actor.clone(), repo.clone());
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
        let (repo, number) = forgejo_ref(request.to_owned_message().pr.as_option())?;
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
                quiet: r
                    .quiet
                    .as_option()
                    .map_or(NO_NOISE_FILTER, |q| NoiseFilter {
                        whitespace: q.whitespace,
                        formatting: q.formatting,
                        comments: q.comments,
                        imports: q.imports,
                    }),
                shown_noise: r.shown_noise,
                whole: r.whole,
                commit: Some(r.commit).filter(|c| !c.is_empty()),
            })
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

pub fn model_proto(m: &crate::agent::Model) -> Model {
    Model {
        id: m.id.clone(),
        name: m.name.clone(),
        thinking: m.thinking.clone(),
        context_window: m.context_window,
        max_tokens: m.max_tokens,
        ..Default::default()
    }
}

pub struct AgentSvc {
    pub agent: crate::agent::Agent,
    pub pool: sqlx::SqlitePool,
}

/// What a worktree's chat is told before the conversation: the review's changes.
fn review_prompt(c: &local::ReviewContext) -> String {
    format!(
        "You help a reader review code changes in Anvil, a code review tool. Answer questions about the changes \
         below; you cannot read other files or run commands, so say when a question needs more than you were \
         shown.\n\n{}",
        local::context_text(c)
    )
}

fn agent_error(m: String) -> ConnectError {
    ConnectError::failed_precondition(m)
}

fn chat_event(out: crate::agent::Out) -> ChatEvent {
    use crate::proto::anvil::v1::__buffa::oneof::chat_event::Kind;
    use anvil_core::pi_events::ChatEvent as E;
    let kind = match out {
        crate::agent::Out::TextHtml { text, html } => TextDone {
            text,
            html,
            ..Default::default()
        }
        .into(),
        crate::agent::Out::Event(e) => match e {
            E::Started => Started::default().into(),
            E::Waiting { ahead } => Waiting {
                ahead,
                ..Default::default()
            }
            .into(),
            E::UserMessage(text) => Kind::UserMessage(text),
            E::Queue {
                steering,
                follow_up,
            } => Queue {
                steering,
                follow_up,
                ..Default::default()
            }
            .into(),
            E::TextDelta(d) => Kind::TextDelta(d),
            E::ThinkingDelta(d) => Kind::ThinkingDelta(d),
            // Rendered before it reaches here; kept for completeness.
            E::TextDone(text) => TextDone {
                text,
                ..Default::default()
            }
            .into(),
            E::ToolCall {
                id,
                name,
                args_json,
            } => ToolCall {
                id,
                name,
                args_json,
                ..Default::default()
            }
            .into(),
            E::ToolResult { id, text, is_error } => ToolResult {
                id,
                text,
                is_error,
                ..Default::default()
            }
            .into(),
            E::Finished { stopped } => Finished {
                stopped,
                ..Default::default()
            }
            .into(),
            E::Error { message } => ChatError {
                message,
                ..Default::default()
            }
            .into(),
        },
    };
    ChatEvent {
        kind: Some(kind),
        ..Default::default()
    }
}

fn turn(shown: crate::agent::Shown) -> Turn {
    let t = shown.turn;
    Turn {
        user: t.user,
        text: t.text,
        html: shown.html,
        thinking: t.thinking,
        tools: t
            .tools
            .into_iter()
            .map(|x| Tool {
                id: x.id,
                name: x.name,
                args_json: x.args_json,
                done: x.result.is_some(),
                result: x.result.unwrap_or_default(),
                is_error: x.is_error,
                ..Default::default()
            })
            .collect(),
        error: t.error.unwrap_or_default(),
        ..Default::default()
    }
}

impl AgentService for AgentSvc {
    async fn list_models(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListModelsRequest>,
    ) -> ServiceResult<ListModelsResponse> {
        let response = match self.agent.models().await {
            Ok(models) => ListModelsResponse {
                models: models.into_iter().map(|m| model_proto(&m)).collect(),
                ..Default::default()
            },
            Err(unavailable) => ListModelsResponse {
                unavailable,
                ..Default::default()
            },
        };
        Response::ok(response)
    }

    async fn open_chat(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, OpenChatRequest>,
    ) -> ServiceResult<OpenChatResponse> {
        let r = request.to_owned_message();
        let Some(w) = r.workspace.as_option() else {
            let chat_id = self
                .agent
                .open_chat(&r.chat_id, &r.model, &r.thinking)
                .await
                .map_err(agent_error)?;
            return Response::ok(OpenChatResponse {
                chat_id,
                ..Default::default()
            });
        };
        // One chat per worktree, kept across restarts: pi resumes its saved session.
        let lr = local::local_ref(w).map_err(app_error)?;
        let top = local::top_level(&lr.path).await.map_err(app_error)?;
        let context = local::review_context(&lr).await.map_err(app_error)?;
        let known = local::chat_of(&self.pool, &top).await.map_err(app_error)?;
        let id = known.as_ref().map(|(id, _)| id.clone()).unwrap_or_default();
        let fresh = id.is_empty() || !self.agent.is_open(&id).await.map_err(agent_error)?;
        let chat_id = self
            .agent
            .open_chat_with(&id, &r.model, &r.thinking, Some(review_prompt(&context)))
            .await
            .map_err(agent_error)?;
        // A chat started here is told the review as it is now; one already open keeps what it was told.
        if fresh {
            local::save_chat(&self.pool, &top, &chat_id, &context.key)
                .await
                .map_err(app_error)?;
        }
        Response::ok(OpenChatResponse {
            chat_id,
            context: Some(local::context_proto(&context)).into(),
            ..Default::default()
        })
    }

    async fn watch_chat(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchChatRequest>,
    ) -> ServiceResult<ServiceStream<WatchChatResponse>> {
        let (history, running, replayed, rx) = self
            .agent
            .watch(&request.to_owned_message().chat_id)
            .await
            .map_err(agent_error)?;
        let first = WatchChatResponse {
            history: history.into_iter().map(turn).collect(),
            running,
            ..Default::default()
        };
        // A watcher that falls behind skips what it missed rather than ending.
        let live = futures::stream::unfold(rx, |mut rx| async move {
            loop {
                match rx.recv().await {
                    Ok(out) => return Some((out, rx)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        })
        .map(|out| {
            Ok(WatchChatResponse {
                event: chat_event(out).into(),
                ..Default::default()
            })
        });
        // A reply in progress: what pi sent of it so far, as if watched from the start.
        let replayed = futures::stream::iter(replayed.into_iter().map(|out| {
            Ok(WatchChatResponse {
                event: chat_event(out).into(),
                ..Default::default()
            })
        }));
        Response::stream_ok(
            futures::stream::once(async move { Ok(first) })
                .chain(replayed)
                .chain(live),
        )
    }

    async fn send(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SendRequest>,
    ) -> ServiceResult<SendResponse> {
        let r = request.to_owned_message();
        self.agent
            .send(&r.chat_id, &r.text, r.follow_up)
            .await
            .map_err(agent_error)?;
        Response::ok(SendResponse::default())
    }

    async fn stop(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StopRequest>,
    ) -> ServiceResult<StopResponse> {
        self.agent
            .stop(&request.to_owned_message().chat_id)
            .await
            .map_err(agent_error)?;
        Response::ok(StopResponse::default())
    }

    async fn update_chat_context(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UpdateChatContextRequest>,
    ) -> ServiceResult<UpdateChatContextResponse> {
        let r = request.to_owned_message();
        let w = r
            .workspace
            .as_option()
            .ok_or_else(|| ConnectError::invalid_argument("Name the local review."))?;
        let lr = local::local_ref(w).map_err(app_error)?;
        let top = local::top_level(&lr.path).await.map_err(app_error)?;
        match local::chat_of(&self.pool, &top).await.map_err(app_error)? {
            Some((id, _)) if id == r.chat_id => {}
            _ => {
                return Err(ConnectError::failed_precondition(
                    "This chat is not this worktree's.",
                ));
            }
        }
        let context = local::review_context(&lr).await.map_err(app_error)?;
        let text = format!(
            "The changes under review were updated. Read them as they are now; reply briefly that you have.\n\n{}",
            local::context_text(&context)
        );
        self.agent
            .send(&r.chat_id, &text, true)
            .await
            .map_err(agent_error)?;
        local::save_chat(&self.pool, &top, &r.chat_id, &context.key)
            .await
            .map_err(app_error)?;
        Response::ok(UpdateChatContextResponse {
            context: Some(local::context_proto(&context)).into(),
            ..Default::default()
        })
    }

    async fn get_chat_context(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetChatContextRequest>,
    ) -> ServiceResult<GetChatContextResponse> {
        let r = request.to_owned_message();
        let w = r
            .workspace
            .as_option()
            .ok_or_else(|| ConnectError::invalid_argument("Name the local review."))?;
        let lr = local::local_ref(w).map_err(app_error)?;
        let top = local::top_level(&lr.path).await.map_err(app_error)?;
        let context = local::review_context(&lr).await.map_err(app_error)?;
        let chat_key = local::chat_of(&self.pool, &top)
            .await
            .map_err(app_error)?
            .map(|(_, k)| k)
            .unwrap_or_default();
        Response::ok(GetChatContextResponse {
            context: Some(local::context_proto(&context)).into(),
            chat_key,
            ..Default::default()
        })
    }

    async fn close_chat(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CloseChatRequest>,
    ) -> ServiceResult<CloseChatResponse> {
        self.agent
            .close(&request.to_owned_message().chat_id)
            .await
            .map_err(agent_error)?;
        Response::ok(CloseChatResponse::default())
    }

    async fn watch_model_queue(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchModelQueueRequest>,
    ) -> ServiceResult<ServiceStream<WatchModelQueueResponse>> {
        let rx = self.agent.model_queue();
        let states = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let s = rx.borrow_and_update().clone();
            let r = WatchModelQueueResponse {
                limit: s.limit,
                running: s.running,
                waiting: s.waiting,
                ..Default::default()
            };
            Some((Ok(r), (rx, false)))
        });
        Response::stream_ok(states)
    }
}

pub struct GuideSvc {
    pub guides: crate::guide::Guides,
}

impl GuideService for GuideSvc {
    async fn get_setup(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetSetupRequest>,
    ) -> ServiceResult<GetSetupResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let response = self.guides.setup(&repo, number).await.map_err(app_error)?;
        Response::ok(response)
    }

    async fn watch_guide(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchGuideRequest>,
    ) -> ServiceResult<ServiceStream<WatchGuideResponse>> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let rx = self.guides.watch(&repo, number).await.map_err(app_error)?;
        // The state now, then each change (a fast run of changes arrives as its latest).
        let states = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let state = rx.borrow_and_update().clone();
            Some((Ok(state), (rx, false)))
        });
        Response::stream_ok(states)
    }

    async fn generate(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GenerateRequest>,
    ) -> ServiceResult<GenerateResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        let options =
            crate::guide::options_of(r.options.as_option().unwrap_or(&GuideOptions::default()));
        self.guides
            .generate(&repo, number, options)
            .await
            .map_err(app_error)?;
        Response::ok(GenerateResponse::default())
    }

    async fn cancel(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CancelRequest>,
    ) -> ServiceResult<CancelResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        self.guides.cancel(&repo, number).await.map_err(app_error)?;
        Response::ok(CancelResponse::default())
    }

    async fn draw_pictures(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DrawPicturesRequest>,
    ) -> ServiceResult<DrawPicturesResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        self.guides
            .draw_again(&repo, number)
            .await
            .map_err(app_error)?;
        Response::ok(DrawPicturesResponse::default())
    }

    async fn set_reviewed(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetReviewedRequest>,
    ) -> ServiceResult<SetReviewedResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        self.guides
            .set_reviewed(&repo, number, r.section as usize, r.reviewed)
            .await
            .map_err(app_error)?;
        Response::ok(SetReviewedResponse::default())
    }
}

/// Local repositories (G14): added by folder, read from Git on request.
pub struct LocalSvc {
    pub pool: sqlx::SqlitePool,
}

fn local_of(l: Option<&LocalRef>) -> Result<local::LocalRef, ConnectError> {
    local::local_ref(l.ok_or_else(|| ConnectError::invalid_argument("Name the local review."))?)
        .map_err(app_error)
}

impl LocalService for LocalSvc {
    async fn get_local(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetLocalRequest>,
    ) -> ServiceResult<GetLocalResponse> {
        Response::ok(GetLocalResponse {
            repos: local::get_local(&self.pool).await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn add_repo(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AddRepoRequest>,
    ) -> ServiceResult<AddRepoResponse> {
        let path = local::add_repo(&self.pool, request.to_owned_message().path.trim())
            .await
            .map_err(app_error)?;
        Response::ok(AddRepoResponse {
            path,
            ..Default::default()
        })
    }

    async fn remove_repo(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RemoveRepoRequest>,
    ) -> ServiceResult<RemoveRepoResponse> {
        local::remove_repo(&self.pool, &request.to_owned_message().path)
            .await
            .map_err(app_error)?;
        Response::ok(RemoveRepoResponse::default())
    }

    async fn pick_folder(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, PickFolderRequest>,
    ) -> ServiceResult<PickFolderResponse> {
        Response::ok(PickFolderResponse {
            path: local::pick_folder().await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn refresh_local(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, RefreshLocalRequest>,
    ) -> ServiceResult<RefreshLocalResponse> {
        Response::ok(RefreshLocalResponse {
            repos: local::refresh(&self.pool).await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn get_fingerprint(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetFingerprintRequest>,
    ) -> ServiceResult<GetFingerprintResponse> {
        let r = local_of(request.to_owned_message().local.as_option())?;
        Response::ok(GetFingerprintResponse {
            fingerprint: local::fingerprint(&r).await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn get_bases(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetBasesRequest>,
    ) -> ServiceResult<GetBasesResponse> {
        let r = local_of(request.to_owned_message().local.as_option())?;
        Response::ok(local::bases(&r).await.map_err(app_error)?)
    }
}

pub struct AiReviewSvc {
    pub reviews: crate::ai_review::AiReviews,
}

impl AiReviewService for AiReviewSvc {
    async fn get_ai_review_setup(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetAiReviewSetupRequest>,
    ) -> ServiceResult<GetAiReviewSetupResponse> {
        let (repo, _) = pr_ref(request.to_owned_message().pr.as_option())?;
        Response::ok(self.reviews.setup(&repo).await.map_err(app_error)?)
    }

    async fn watch_ai_review(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchAiReviewRequest>,
    ) -> ServiceResult<ServiceStream<WatchAiReviewResponse>> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let (_, rx) = self.reviews.watch(&repo, number).await.map_err(app_error)?;
        let states = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let state = rx.borrow_and_update().clone();
            Some((Ok(state), (rx, false)))
        });
        Response::stream_ok(states)
    }

    async fn start_ai_review(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartAiReviewRequest>,
    ) -> ServiceResult<StartAiReviewResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        let o = r.options.as_option().cloned().unwrap_or_default();
        let options = crate::ai_review::Options {
            model: o.model,
            thinking: o.thinking,
            prompt: o.prompt,
        };
        self.reviews
            .start(&repo, number, options)
            .await
            .map_err(app_error)?;
        Response::ok(StartAiReviewResponse::default())
    }

    async fn cancel_ai_review(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CancelAiReviewRequest>,
    ) -> ServiceResult<CancelAiReviewResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        self.reviews
            .cancel(&repo, number)
            .await
            .map_err(app_error)?;
        Response::ok(CancelAiReviewResponse::default())
    }

    async fn get_review_markdown(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetReviewMarkdownRequest>,
    ) -> ServiceResult<GetReviewMarkdownResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let text = self
            .reviews
            .markdown(&repo, number)
            .await
            .map_err(app_error)?;
        Response::ok(GetReviewMarkdownResponse {
            text,
            ..Default::default()
        })
    }
}

pub struct IssueSvc {
    pub issues: crate::issues::Issues,
}

impl IssueService for IssueSvc {
    async fn watch_proposals(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchProposalsRequest>,
    ) -> ServiceResult<ServiceStream<WatchProposalsResponse>> {
        let rx = self.issues.watch();
        let lists = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let r = rx.borrow_and_update().clone();
            Some((Ok(r), (rx, false)))
        });
        Response::stream_ok(lists)
    }

    async fn decide_proposal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DecideProposalRequest>,
    ) -> ServiceResult<DecideProposalResponse> {
        let r = request.to_owned_message();
        let decision = r.decision.as_known().unwrap_or_default();
        self.issues
            .decide(&r.session_id, decision, &r.feedback)
            .await
            .map_err(app_error)?;
        Response::ok(DecideProposalResponse::default())
    }

    async fn list_issues(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListIssuesRequest>,
    ) -> ServiceResult<ListIssuesResponse> {
        let issues = self.issues.list().await.map_err(app_error)?;
        Response::ok(ListIssuesResponse {
            issues,
            ..Default::default()
        })
    }

    async fn get_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetIssueRequest>,
    ) -> ServiceResult<GetIssueResponse> {
        let r = request.to_owned_message();
        Response::ok(self.issues.get(&r.id).await.map_err(app_error)?)
    }

    async fn save_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SaveIssueRequest>,
    ) -> ServiceResult<SaveIssueResponse> {
        let r = request.to_owned_message();
        let issue = self.issues.save(&r.id).await.map_err(app_error)?;
        Response::ok(SaveIssueResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn file_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, FileIssueRequest>,
    ) -> ServiceResult<FileIssueResponse> {
        let r = request.to_owned_message();
        let issue = self.issues.file(&r.id).await.map_err(app_error)?;
        Response::ok(FileIssueResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }
}

pub struct TerminalSvc {
    pub terminals: crate::terminals::Terminals,
    pub issues: crate::issues::Issues,
    pub goals: crate::goals::Goals,
    pub pool: sqlx::SqlitePool,
}

impl TerminalSvc {
    /// The session's purpose and state; refused when there is no such session.
    async fn purpose_state(&self, id: &str) -> Result<(String, String), ConnectError> {
        self.terminals
            .purpose_state(id)
            .await
            .map_err(internal)?
            .ok_or_else(|| app_error(AppError::Invalid("No such session.".into())))
    }

    /// A purpose session in one of `states`, else refused with `why`.
    async fn purpose_in(
        &self,
        id: &str,
        states: &[&str],
        why: &str,
    ) -> Result<String, ConnectError> {
        let (purpose, state) = self.purpose_state(id).await?;
        if purpose.is_empty() || !states.contains(&state.as_str()) {
            return Err(app_error(AppError::Precondition(why.into())));
        }
        Ok(purpose)
    }

    /// Records the session's end state, then stops its CLI if it runs (the supervisor leaves it stopped).
    async fn end(&self, id: &str, state: &str) -> Result<(), ConnectError> {
        self.terminals.end(id, state).await.map_err(app_error)
    }
}

impl TerminalService for TerminalSvc {
    async fn watch_terminals(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchTerminalsRequest>,
    ) -> ServiceResult<ServiceStream<WatchTerminalsResponse>> {
        let state = (self.terminals.watch(), self.issues.watch(), true);
        let lists = futures::stream::unfold(state, |(mut rx, mut px, first)| async move {
            if !first {
                tokio::select! {
                    r = rx.changed() => r.ok()?,
                    r = px.changed() => r.ok()?,
                }
            }
            let mut r = rx.borrow_and_update().clone();
            r.proposals = px.borrow_and_update().proposals.clone();
            Some((Ok(r), (rx, px, false)))
        });
        Response::stream_ok(lists)
    }

    async fn start_terminal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartTerminalRequest>,
    ) -> ServiceResult<StartTerminalResponse> {
        let r = request.to_owned_message();
        // A group session needs its worktree and goal: only Start group (GoalService) makes one.
        if r.purpose == crate::terminals::GROUP {
            return Err(app_error(AppError::Invalid(
                "Start a group from its goal's page.".into(),
            )));
        }
        let commands = crate::actors::terminals(&self.pool)
            .await
            .map_err(internal)?;
        let command = match r.kind.as_str() {
            "claude" => commands.claude_command,
            "pi" => commands.pi_command,
            _ => String::new(),
        };
        let size = (r.cols.min(1000) as u16, r.rows.min(1000) as u16);
        let session = self
            .terminals
            .start_session(&r.kind, &r.cwd, &r.prompt, &command, size, &r.purpose)
            .await
            .map_err(app_error)?;
        Response::ok(StartTerminalResponse {
            session: session.into(),
            ..Default::default()
        })
    }

    async fn stop_terminal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StopTerminalRequest>,
    ) -> ServiceResult<StopTerminalResponse> {
        self.terminals
            .stop(&request.to_owned_message().id)
            .await
            .map_err(app_error)?;
        Response::ok(StopTerminalResponse::default())
    }

    async fn stop_all_terminals(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, StopAllTerminalsRequest>,
    ) -> ServiceResult<StopAllTerminalsResponse> {
        self.terminals.stop_all().await.map_err(app_error)?;
        Response::ok(StopAllTerminalsResponse::default())
    }

    async fn resume_terminal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ResumeTerminalRequest>,
    ) -> ServiceResult<ResumeTerminalResponse> {
        let id = request.to_owned_message().id;
        // A purpose session is resumed with ResumeSession; this would revive a closed or cancelled one.
        if !self.purpose_state(&id).await?.0.is_empty() {
            return Err(app_error(AppError::Precondition(
                "Use Resume on the session's page.".into(),
            )));
        }
        self.terminals.resume(&id).await.map_err(app_error)?;
        Response::ok(ResumeTerminalResponse::default())
    }

    async fn restart_terminal_helper(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, RestartTerminalHelperRequest>,
    ) -> ServiceResult<RestartTerminalHelperResponse> {
        self.terminals.restart_helper().await.map_err(app_error)?;
        Response::ok(RestartTerminalHelperResponse::default())
    }

    async fn dismiss_terminal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DismissTerminalRequest>,
    ) -> ServiceResult<DismissTerminalResponse> {
        self.terminals
            .dismiss(&request.to_owned_message().id)
            .await
            .map_err(app_error)?;
        Response::ok(DismissTerminalResponse::default())
    }

    async fn mark_terminal_seen(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, MarkTerminalSeenRequest>,
    ) -> ServiceResult<MarkTerminalSeenResponse> {
        self.terminals
            .mark_seen(&request.to_owned_message().id)
            .map_err(app_error)?;
        Response::ok(MarkTerminalSeenResponse::default())
    }

    async fn pause_session(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, PauseSessionRequest>,
    ) -> ServiceResult<PauseSessionResponse> {
        let id = request.to_owned_message().id;
        self.purpose_in(&id, &["running"], "Only a running session can be paused.")
            .await?;
        self.end(&id, "paused").await?;
        Response::ok(PauseSessionResponse::default())
    }

    async fn resume_session(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ResumeSessionRequest>,
    ) -> ServiceResult<ResumeSessionResponse> {
        let id = request.to_owned_message().id;
        self.purpose_in(&id, &["paused"], "Only a paused session can be resumed.")
            .await?;
        self.terminals
            .resume_purpose(&id)
            .await
            .map_err(app_error)?;
        Response::ok(ResumeSessionResponse::default())
    }

    async fn cancel_session(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CancelSessionRequest>,
    ) -> ServiceResult<CancelSessionResponse> {
        let id = request.to_owned_message().id;
        let purpose = self
            .purpose_in(
                &id,
                &["running", "paused", "crashing"],
                "That session has already ended.",
            )
            .await?;
        self.end(&id, "cancelled").await?;
        match purpose.as_str() {
            crate::terminals::ISSUE => self.issues.discard(&id).await.map_err(app_error)?,
            crate::terminals::SETUP => self.goals.cancel_setup(&id).await.map_err(app_error)?,
            crate::terminals::GROUP => self.goals.cancel_group(&id).await.map_err(app_error)?,
            _ => {}
        }
        Response::ok(CancelSessionResponse::default())
    }

    async fn close_session(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CloseSessionRequest>,
    ) -> ServiceResult<CloseSessionResponse> {
        let id = request.to_owned_message().id;
        let purpose = self
            .purpose_in(
                &id,
                &["running", "paused", "crashing"],
                "That session has already ended.",
            )
            .await?;
        if purpose == crate::terminals::ISSUE {
            let issue = self.issues.of_session(&id).await.map_err(app_error)?;
            let Some((issue, progress)) = issue else {
                return Err(app_error(AppError::Precondition(
                    "Approve the issue before closing.".into(),
                )));
            };
            if !matches!(progress.as_str(), "approved" | "saved" | "filed") {
                return Err(app_error(AppError::Precondition(
                    "Approve the issue before closing.".into(),
                )));
            }
            // Saved before the session ends, so a failure leaves everything as it was.
            self.issues.save(&issue).await.map_err(app_error)?;
        }
        if purpose == crate::terminals::SETUP {
            self.goals.close_setup(&id).await.map_err(app_error)?;
        }
        if purpose == crate::terminals::GROUP {
            self.goals.close_group(&id).await.map_err(app_error)?;
        }
        self.end(&id, "closed").await?;
        Response::ok(CloseSessionResponse::default())
    }

    async fn get_terminal_token(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetTerminalTokenRequest>,
    ) -> ServiceResult<GetTerminalTokenResponse> {
        Response::ok(GetTerminalTokenResponse {
            token: self.terminals.token().to_owned(),
            ..Default::default()
        })
    }
}

pub struct GoalSvc {
    pub goals: crate::goals::Goals,
}

impl GoalService for GoalSvc {
    async fn start_setup(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartSetupRequest>,
    ) -> ServiceResult<StartSetupResponse> {
        let r = request.to_owned_message();
        let (goal, session_id) = self
            .goals
            .start_setup(&r.issue_id, &r.kind)
            .await
            .map_err(app_error)?;
        Response::ok(StartSetupResponse {
            goal: Some(goal).into(),
            session_id,
            ..Default::default()
        })
    }

    async fn decide_goal_proposal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DecideGoalProposalRequest>,
    ) -> ServiceResult<DecideGoalProposalResponse> {
        let r = request.to_owned_message();
        let decision = r.decision.as_known().unwrap_or_default();
        self.goals
            .decide(&r.session_id, decision, &r.feedback, &r.json)
            .await
            .map_err(app_error)?;
        Response::ok(DecideGoalProposalResponse::default())
    }

    async fn list_goals(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListGoalsRequest>,
    ) -> ServiceResult<ListGoalsResponse> {
        let goals = self.goals.list().await.map_err(app_error)?;
        Response::ok(ListGoalsResponse {
            goals,
            ..Default::default()
        })
    }

    async fn get_goal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetGoalRequest>,
    ) -> ServiceResult<GetGoalResponse> {
        let got = self
            .goals
            .get(&request.to_owned_message().id)
            .await
            .map_err(app_error)?;
        Response::ok(got)
    }

    async fn end_goal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, EndGoalRequest>,
    ) -> ServiceResult<EndGoalResponse> {
        let r = request.to_owned_message();
        let goal = self.goals.end(&r.id, &r.reason).await.map_err(app_error)?;
        Response::ok(EndGoalResponse {
            goal: Some(goal).into(),
            ..Default::default()
        })
    }

    async fn start_group(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartGroupRequest>,
    ) -> ServiceResult<StartGroupResponse> {
        let r = request.to_owned_message();
        let session_id = self
            .goals
            .start_group(&r.goal_id, i64::from(r.n), &r.kind)
            .await
            .map_err(app_error)?;
        Response::ok(StartGroupResponse {
            session_id,
            ..Default::default()
        })
    }

    async fn tick_step(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, TickStepRequest>,
    ) -> ServiceResult<TickStepResponse> {
        let r = request.to_owned_message();
        self.goals
            .tick_step(&r.goal_id, &r.step_id)
            .await
            .map_err(app_error)?;
        Response::ok(TickStepResponse::default())
    }

    async fn group_done(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GroupDoneRequest>,
    ) -> ServiceResult<GroupDoneResponse> {
        let r = request.to_owned_message();
        self.goals
            .group_done(&r.goal_id, i64::from(r.n))
            .await
            .map_err(app_error)?;
        Response::ok(GroupDoneResponse::default())
    }

    async fn continue_goal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ContinueGoalRequest>,
    ) -> ServiceResult<ContinueGoalResponse> {
        let r = request.to_owned_message();
        let (goal, session_id) = self
            .goals
            .continue_from(&r.id, &r.kind)
            .await
            .map_err(app_error)?;
        Response::ok(ContinueGoalResponse {
            goal: Some(goal).into(),
            session_id,
            ..Default::default()
        })
    }

    async fn add_correction(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AddCorrectionRequest>,
    ) -> ServiceResult<AddCorrectionResponse> {
        let r = request.to_owned_message();
        self.goals
            .add_correction(&r.id, &r.text, &r.replaces)
            .await
            .map_err(app_error)?;
        Response::ok(AddCorrectionResponse::default())
    }
}
