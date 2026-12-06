use super::*;

pub struct SettingsSvc {
    pub actor: Handle<SettingsActor>,
    pub queue: Handle<QueueActor>,
    /// Takes the model-queue limit when Settings change it.
    pub agent: crate::ai::agent::Agent,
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
