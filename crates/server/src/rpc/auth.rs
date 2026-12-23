use super::*;

pub struct AuthSvc {
    pub actor: Handle<AuthActor>,
    pub queue: Handle<QueueActor>,
    pub terminals: crate::local::terminals::Terminals,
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
        // After the token is gone: a key that can't be written must not keep the reader signed in.
        self.terminals.revoke_access().await.map_err(|e| {
            app_error(match e {
                AppError::Precondition(m) => {
                    AppError::Precondition(format!("You are signed out. {m}"))
                }
                e => e,
            })
        })?;
        Response::ok(ClearTokenResponse {
            status: status.map_err(app_error)?.into(),
            ..Default::default()
        })
    }
}
