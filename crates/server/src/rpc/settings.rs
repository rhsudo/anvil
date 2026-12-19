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
            Mode::Quiet => vec![
                ("pausing the sessions", self.terminals.quiet_pause().await),
                (
                    "stopping the chats",
                    self.agent.stop_all().await.map_err(AppError::Precondition),
                ),
                (
                    "stopping the AI reviews",
                    self.ai_reviews.cancel_all().await,
                ),
                ("stopping the guides", self.guides.cancel_all().await),
                ("stopping the briefings", self.briefings.cancel().await),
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
            Some(Wire::MODE_QUIET) => crate::actors::Mode::Quiet,
            _ => {
                return Err(app_error(AppError::Invalid(
                    "Choose Assistant or Quiet mode.".into(),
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

    async fn preview_quiet(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, PreviewQuietRequest>,
    ) -> ServiceResult<PreviewQuietResponse> {
        use anvil_core::ai::model_queue::Place;
        let sessions = self.terminals.watch().borrow().sessions.clone();
        let pause = sessions
            .into_iter()
            .filter(|t| t.running && t.kind != "shell")
            .map(|t| QuietItem {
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
            .map(|c| QuietItem {
                id: match c.place {
                    Place::Chat(id) => id,
                    _ => String::new(),
                },
                label: c.label,
                ..Default::default()
            })
            .collect();
        Response::ok(PreviewQuietResponse {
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
}
