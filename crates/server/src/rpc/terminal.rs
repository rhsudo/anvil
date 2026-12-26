use super::*;
use crate::local::goals::Driving;
use crate::local::terminals::{Purpose, SessionState, StallState, StartSession};

pub struct TerminalSvc {
    pub terminals: crate::local::terminals::Terminals,
    pub issues: crate::local::issues::Issues,
    pub goals: crate::local::goals::Goals,
    pub inbox: crate::local::inbox::Inbox,
    pub flags: tokio::sync::watch::Receiver<crate::flags::Flags>,
    pub pool: sqlx::SqlitePool,
}

impl TerminalSvc {
    /// The session's purpose and state; refused when there is no such session.
    async fn purpose_state(&self, id: &str) -> Result<(Purpose, String), ConnectError> {
        self.terminals
            .purpose_state(id)
            .await
            .map_err(app_error)?
            .ok_or_else(|| app_error(AppError::Invalid("No such session.".into())))
    }

    /// A purpose session in one of `states`, else refused with `why`.
    async fn purpose_in(
        &self,
        id: &str,
        states: &[SessionState],
        why: &str,
    ) -> Result<Purpose, ConnectError> {
        let (purpose, state) = self.purpose_state(id).await?;
        let state = SessionState::parse(&state);
        if purpose == Purpose::Ordinary || !state.is_some_and(|s| states.contains(&s)) {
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
        let state = (
            self.terminals.watch(),
            self.issues.watch(),
            self.inbox.watch(),
            self.terminals.mode(),
            self.goals.watch_work(),
            self.flags.clone(),
            None::<Vec<GoalStart>>,
        );
        let lists = futures::stream::unfold(
            state,
            |(mut rx, mut px, mut ix, mut mx, mut wx, mut fx, sent)| async move {
                if let Some(sent) = sent {
                    tokio::select! {
                        r = rx.changed() => r.ok()?,
                        r = px.changed() => r.ok()?,
                        r = ix.changed() => r.ok()?,
                        r = mx.changed() => r.ok()?,
                        r = fx.changed() => r.ok()?,
                        // The queue's list is sent again at every pass (every 2 s): only other starts are news here.
                        r = async { wx.wait_for(|w| w.starts != sent).await.map(|_| ()) } => r.ok()?,
                    }
                }
                let mut r = rx.borrow_and_update().clone();
                r.proposals = px.borrow_and_update().proposals.clone();
                r.inbox = Some(ix.borrow_and_update().clone()).into();
                r.mode = mx.borrow_and_update().wire().into();
                r.flags = fx.borrow_and_update().wire();
                r.starts = wx.borrow_and_update().starts.clone();
                let sent = Some(r.starts.clone());
                Some((Ok(r), (rx, px, ix, mx, wx, fx, sent)))
            },
        );
        Response::stream_ok(lists)
    }

    async fn start_terminal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartTerminalRequest>,
    ) -> ServiceResult<StartTerminalResponse> {
        let r = request.to_owned_message();
        let purpose = Purpose::parse(&r.purpose).ok_or_else(|| {
            app_error(AppError::Invalid(format!("Unknown purpose: {}", r.purpose)))
        })?;
        // A work session needs its worktree and goal: only Start group or Start goal (GoalService) makes one.
        if purpose == Purpose::Work {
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
            .start_session(StartSession {
                kind: r.kind,
                cwd: r.cwd,
                prompt: r.prompt,
                command,
                model: r.model,
                size,
                purpose,
                // The reader's own session.
                driver: crate::local::terminals::Driver::Steered,
                issue_type: r.issue_type,
                resume: r.resume,
            })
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
        if self.purpose_state(&id).await?.0 != Purpose::Ordinary {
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

    async fn revoke_agent_access(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, RevokeAgentAccessRequest>,
    ) -> ServiceResult<RevokeAgentAccessResponse> {
        self.terminals.revoke_access().await.map_err(app_error)?;
        Response::ok(RevokeAgentAccessResponse::default())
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
        // One at rest is paused too: a wake then waits for its Resume.
        self.purpose_in(
            &id,
            &[SessionState::Running, SessionState::Awaiting],
            "Only a running session can be paused.",
        )
        .await?;
        self.end(&id, "paused").await?;
        Response::ok(PauseSessionResponse::default())
    }

    async fn set_session_notify(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetSessionNotifyRequest>,
    ) -> ServiceResult<SetSessionNotifyResponse> {
        let r = request.to_owned_message();
        self.terminals
            .set_notify(&r.id, r.on)
            .await
            .map_err(app_error)?;
        Response::ok(SetSessionNotifyResponse::default())
    }

    async fn resume_session(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ResumeSessionRequest>,
    ) -> ServiceResult<ResumeSessionResponse> {
        let id = request.to_owned_message().id;
        let (purpose, state) = self.purpose_state(&id).await?;
        // A repository session also comes back after Cancel ended it: it's the repository's, not one piece of work's. So does
        // a goal's work session while its goal goes on, which `resume_work` checks.
        let repo = purpose == Purpose::Repo;
        let work = purpose == Purpose::Work;
        let resumable = match SessionState::parse(&state) {
            Some(SessionState::Paused | SessionState::Awaiting | SessionState::Crashing) => true,
            Some(SessionState::Cancelled) => repo || work,
            Some(SessionState::Closed) => work,
            Some(SessionState::Running | SessionState::Waiting) | None => false,
        };
        if purpose == Purpose::Ordinary || !resumable {
            return Err(app_error(AppError::Precondition(
                "Only a session that is paused, at rest or keeps exiting, or an ended repository or goal session, can be resumed.".into(),
            )));
        }
        if repo {
            // Another live session of the same CLI: one per CLI per repository.
            let live: Option<String> = sqlx::query_scalar(
                "SELECT kind FROM terminals WHERE purpose = 'repo' AND id != ?1 \
                 AND (cwd, kind) = (SELECT cwd, kind FROM terminals WHERE id = ?1) \
                 AND state IN ('running', 'paused', 'awaiting', 'crashing') LIMIT 1",
            )
            .bind(&id)
            .fetch_optional(&self.pool)
            .await
            .map_err(internal)?;
            if let Some(kind) = live {
                let cli = if kind == "pi" { "pi" } else { "Claude Code" };
                return Err(app_error(AppError::Precondition(format!(
                    "This repository already has its {cli} session (one per CLI): resume or end that one."
                ))));
            }
        }
        // A work session resumes driven as the goals actor decides: the reader's, unless the queue runs its goal.
        let resumed = if purpose == Purpose::Work {
            self.goals.resume_work(&id).await
        } else {
            self.terminals.resume_purpose(&id).await
        };
        resumed.map_err(app_error)?;
        Response::ok(ResumeSessionResponse::default())
    }

    async fn restart_session(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RestartSessionRequest>,
    ) -> ServiceResult<RestartSessionResponse> {
        let id = request.to_owned_message().id;
        self.purpose_in(
            &id,
            &[SessionState::Running],
            "Only a running session can be restarted.",
        )
        .await?;
        self.terminals.restart_cli(&id).await.map_err(app_error)?;
        // The reader's own restart ends any stall episode, as Pause does; the automatic retry keeps its count.
        self.terminals
            .set_stall(&id, StallState::default())
            .await
            .map_err(app_error)?;
        Response::ok(RestartSessionResponse::default())
    }

    async fn cancel_session(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CancelSessionRequest>,
    ) -> ServiceResult<CancelSessionResponse> {
        let CancelSessionRequest {
            id, group: asked, ..
        } = request.to_owned_message();
        let purpose = self
            .purpose_in(&id, &SessionState::LIVE, "That session has already ended.")
            .await?;
        if purpose == Purpose::Review {
            // The review's console tab: one Goals action ends the review session and its finish_group wait together
            // (or tells the group session's inbox when no wait is active).
            self.goals.stop_review(&id).await.map_err(app_error)?;
            return Response::ok(CancelSessionResponse::default());
        }
        if purpose == Purpose::Work {
            // Cancel drops the group the work session builds (the session ends with the worktree, when that goes);
            // with none, it ends, and its goal still in setup is cancelled with it.
            match crate::local::goals::driving(&self.pool, &id)
                .await
                .map_err(app_error)?
            {
                Some(Driving::Group) => self
                    .goals
                    .cancel_group(&id, asked.map(i64::from))
                    .await
                    .map_err(app_error)?,
                None if asked.is_some_and(|n| n != 0) => {
                    return Err(app_error(AppError::Precondition(
                        "This session builds no group now: nothing was cancelled.".into(),
                    )));
                }
                None => {
                    self.end(&id, "cancelled").await?;
                    self.goals.cancel_setup(&id).await.map_err(app_error)?;
                }
            }
            return Response::ok(CancelSessionResponse::default());
        }
        self.end(&id, "cancelled").await?;
        if purpose == Purpose::Issue {
            self.issues.discard(&id).await.map_err(app_error)?;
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
            .purpose_in(&id, &SessionState::LIVE, "That session has already ended.")
            .await?;
        if purpose == Purpose::Issue {
            let issue = self.issues.of_session(&id).await.map_err(app_error)?;
            let Some((issue, progress)) = issue else {
                return Err(app_error(AppError::Precondition(
                    "Approve the issue before closing.".into(),
                )));
            };
            if !matches!(progress.as_str(), "approved" | "saved") {
                return Err(app_error(AppError::Precondition(
                    "Approve the issue before closing.".into(),
                )));
            }
            // Saved before the session ends, so a failure leaves everything as it was.
            self.issues.save(&issue).await.map_err(app_error)?;
        }
        if purpose == Purpose::Repo {
            return Err(app_error(AppError::Precondition(
                "A repository session builds no group: End it instead.".into(),
            )));
        }
        if purpose == Purpose::Work {
            // Close finishes the group the work session builds, or its setup once its plan is approved; the session
            // goes on.
            match crate::local::goals::driving(&self.pool, &id)
                .await
                .map_err(app_error)?
            {
                Some(Driving::Group) => {
                    self.goals.close_group(&id).await.map_err(app_error)?;
                }
                None => self.goals.close_setup(&id).await.map_err(app_error)?,
            }
            return Response::ok(CloseSessionResponse::default());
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
