use super::*;

pub struct SettingsSvc {
    pub actor: Handle<SettingsActor>,
    pub queue: Handle<QueueActor>,
    /// Takes the model-queue limit when Settings change it.
    pub agent: crate::ai::agent::Agent,
    pub session_tools: local::session_tools::SessionTools,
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
