use super::*;

pub struct SettingsSvc {
    pub actor: Handle<SettingsActor>,
    pub queue: Handle<QueueActor>,
    /// Takes the model-queue limit when Settings change it.
    pub agent: crate::ai::agent::Agent,
    pub session_tools: local::session_tools::SessionTools,
    /// Going quiet pauses their agent sessions and stops their runs; Assistant mode relaunches what it paused.
    pub terminals: local::terminals::Terminals,
    pub ai_reviews: crate::ai::review::AiReviews,
    pub guides: crate::ai::guide::Guides,
    pub briefings: crate::ai::briefings::Briefings,
    /// Quiet mode also stops Pair's running answers; Pair mode keeps them running.
    pub pair: crate::ai::pair::Pair,
    /// Held across a mode write and its effects, so two switches' effects never interleave out of order.
    pub switching: tokio::sync::Mutex<()>,
}

impl SettingsSvc {
    /// The switch's effects, after the mode is set (so a start racing it is refused): going quiet pauses every agent
    /// session and stops every model call, dropping what it wrote so far; back in Assistant mode, what it paused
    /// relaunches. Each failure is reported and the others still run.
    async fn switched(&self, to: crate::actors::Mode) {
        use crate::actors::Mode;
        let failures: Vec<(&str, Result<(), AppError>)> = match to {
            Mode::Pair => vec![
                ("pausing the sessions", self.terminals.quiet_pause().await),
                (
                    "stopping the other chats",
                    self.agent
                        .stop_all(true)
                        .await
                        .map_err(AppError::Precondition),
                ),
                (
                    "stopping the AI reviews",
                    self.ai_reviews.cancel_all().await,
                ),
                ("stopping the guides", self.guides.cancel_all().await),
                ("stopping the briefings", self.briefings.cancel().await),
                (
                    "stopping the Overview briefing",
                    self.briefings.cancel_overview().await,
                ),
            ],
            Mode::Quiet => vec![
                ("pausing the sessions", self.terminals.quiet_pause().await),
                ("stopping Pair's answers", self.pair.stop_all().await),
                (
                    "stopping the chats",
                    self.agent
                        .stop_all(false)
                        .await
                        .map_err(AppError::Precondition),
                ),
                (
                    "stopping the AI reviews",
                    self.ai_reviews.cancel_all().await,
                ),
                ("stopping the guides", self.guides.cancel_all().await),
                ("stopping the briefings", self.briefings.cancel().await),
                (
                    "stopping the Overview briefing",
                    self.briefings.cancel_overview().await,
                ),
            ],
            Mode::Assistant => vec![(
                "relaunching the sessions",
                self.terminals.quiet_resume().await,
            )],
        };
        for (what, r) in failures {
            if let Err(e) = r {
                eprintln!("anvil: {what} for {} mode failed: {e:?}", to.as_str());
            }
        }
    }
}

impl SettingsService for SettingsSvc {
    async fn watch_session_tools(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchSessionToolsRequest>,
    ) -> ServiceResult<ServiceStream<WatchSessionToolsResponse>> {
        let rx = self.session_tools.watch();
        let states = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let r = rx.borrow_and_update().clone();
            Some((Ok(r), (rx, false)))
        });
        Response::stream_ok(states)
    }

    async fn run_session_tools(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RunSessionToolsRequest>,
    ) -> ServiceResult<RunSessionToolsResponse> {
        let update = request.to_owned_message().update;
        self.session_tools.run(update).await.map_err(app_error)?;
        Response::ok(RunSessionToolsResponse::default())
    }

    async fn set_mode(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetModeRequest>,
    ) -> ServiceResult<SetModeResponse> {
        use crate::proto::anvil::v1::Mode as Wire;
        let to = match request.to_owned_message().mode.as_known() {
            Some(Wire::MODE_ASSISTANT) => crate::actors::Mode::Assistant,
            Some(Wire::MODE_PAIR) => crate::actors::Mode::Pair,
            Some(Wire::MODE_QUIET) => crate::actors::Mode::Quiet,
            _ => {
                return Err(app_error(AppError::Invalid(
                    "Choose Assistant, Pair or Quiet mode.".into(),
                )));
            }
        };
        let _one_at_a_time = self.switching.lock().await;
        let (s, before) = self
            .actor
            .send(crate::actors::SetMode(to))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        if before != to {
            self.switched(to).await;
        }
        Response::ok(SetModeResponse {
            settings: s.into(),
            ..Default::default()
        })
    }

    async fn set_flag(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetFlagRequest>,
    ) -> ServiceResult<SetFlagResponse> {
        let r = request.to_owned_message();
        let flag = r
            .flag
            .as_known()
            .and_then(crate::flags::Flag::from_wire)
            .ok_or_else(|| app_error(AppError::Invalid("Anvil has no such flag.".into())))?;
        let flags = self
            .actor
            .send(crate::actors::SetFlag(flag, r.on))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(SetFlagResponse {
            flags: flags.wire(),
            ..Default::default()
        })
    }

    async fn preview_mode(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, PreviewModeRequest>,
    ) -> ServiceResult<PreviewModeResponse> {
        use crate::actors::Mode;
        use crate::proto::anvil::v1::Mode as Wire;
        use anvil_core::ai::model_queue::Place;
        let target = match request.to_owned_message().mode.as_known() {
            Some(Wire::MODE_ASSISTANT) => Mode::Assistant,
            Some(Wire::MODE_PAIR) => Mode::Pair,
            Some(Wire::MODE_QUIET) => Mode::Quiet,
            _ => {
                return Err(app_error(AppError::Invalid(
                    "Choose a mode to preview.".into(),
                )));
            }
        };
        if !target.pauses_ai() {
            return Response::ok(PreviewModeResponse::default());
        }
        let sessions = self.terminals.watch().borrow().sessions.clone();
        let pause = sessions
            .into_iter()
            .filter(|t| t.running && t.kind != "shell")
            .map(|t| ModeItem {
                label: match t.title.as_str() {
                    "" => format!("{} in {}", t.kind, t.cwd),
                    title => title.to_owned(),
                },
                id: t.id,
                ..Default::default()
            })
            .collect();
        let queue = self.agent.model_queue().borrow().clone();
        let stop = queue
            .running
            .into_iter()
            .chain(queue.waiting)
            .filter(|c| target != Mode::Pair || !matches!(c.place, Place::Pair { .. }))
            .map(|c| ModeItem {
                id: match c.place {
                    Place::Chat(id) => id,
                    _ => String::new(),
                },
                label: c.label,
                ..Default::default()
            })
            .collect();
        Response::ok(PreviewModeResponse {
            pause,
            stop,
            ..Default::default()
        })
    }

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

    async fn get_repo_agent(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetRepoAgentRequest>,
    ) -> ServiceResult<GetRepoAgentResponse> {
        let agent = crate::actors::repo_agent(&self.actor, &request.to_owned_message().cwd)
            .await
            .map_err(app_error)?;
        Response::ok(GetRepoAgentResponse {
            agent: agent.into(),
            ..Default::default()
        })
    }

    async fn change_setting(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ChangeSettingRequest>,
    ) -> ServiceResult<ChangeSettingResponse> {
        use crate::proto::anvil::v1::__buffa::oneof::change_setting_request::Change;
        use crate::proto::anvil::v1::__buffa::oneof::change_setting_response::Outcome;
        let mut change = request
            .to_owned_message()
            .change
            .ok_or_else(|| app_error(AppError::Invalid("Say which setting to change.".into())))?;
        // Here, not in the actor: git answers for the folder.
        if let Change::RepoAgent(r) = &mut change
            && !r.cwd.is_empty()
        {
            r.cwd = crate::actors::main_folder(&r.cwd).await;
        }
        let forgejo = matches!(
            change,
            Change::ForgejoAddress(_) | Change::WatchedRepos(_) | Change::PrInactivityDays(_)
        );
        let calls = matches!(change, Change::ModelCalls(_));
        let outcome = match self
            .actor
            .send(ChangeSetting(change))
            .await
            .map_err(unavailable)?
        {
            Ok(Changed::Saved(s)) => {
                if forgejo {
                    let _ = self.queue.cast(Resync);
                }
                if calls && let Some(m) = s.model_calls.as_option() {
                    self.agent.set_model_calls(m.at_once);
                }
                Outcome::Saved(s)
            }
            Ok(Changed::AgentsElsewhere(a)) => Outcome::AgentsChanged(a.into()),
            Err(AppError::Invalid(why) | AppError::Precondition(why)) => Outcome::Refused(why),
            Err(e) => return Err(app_error(e)),
        };
        Response::ok(ChangeSettingResponse {
            outcome: Some(outcome),
            ..Default::default()
        })
    }
}
