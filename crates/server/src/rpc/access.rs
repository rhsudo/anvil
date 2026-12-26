use super::*;
use crate::access::{
    self, By, GetStatus, Password, Refused, SetName, SetState, SignOut, SignOutEverywhere, State,
    TurnOn, Watch, tailscale,
};

pub struct AccessSvc {
    pub access: Handle<access::Access>,
}

/// Never `unauthenticated`: the caller is signed in.
fn refused(r: Refused) -> ConnectError {
    let said = r.to_string();
    match r {
        Refused::Wrong(_) => ConnectError::permission_denied(said),
        Refused::Wait(_) => ConnectError::resource_exhausted(said),
        Refused::Empty | Refused::Name => ConnectError::invalid_argument(said),
        Refused::NotOn | Refused::NoPassword | Refused::Busy | Refused::Tailscale(_) => {
            ConnectError::failed_precondition(said)
        }
        Refused::Failed(_) => ConnectError::internal(said),
    }
}

impl AccessSvc {
    async fn status(&self) -> Result<Access, ConnectError> {
        status(&self.access).await
    }
}

async fn status(access: &Handle<access::Access>) -> Result<Access, ConnectError> {
    let s = access.send(GetStatus).await.map_err(unavailable)?;
    Ok(Access {
        state: match s.state {
            State::Off => AccessState::ACCESS_STATE_OFF,
            State::ThisMac => AccessState::ACCESS_STATE_THIS_MAC,
            State::Tailscale => AccessState::ACCESS_STATE_TAILSCALE,
        }
        .into(),
        password_set: s.password_set,
        address: s.address.unwrap_or_default(),
        step: match s.step {
            None => TailscaleStep::TAILSCALE_STEP_UNSPECIFIED,
            Some(tailscale::Step::Adding) => TailscaleStep::TAILSCALE_STEP_ADDING,
            Some(tailscale::Step::Connecting) => TailscaleStep::TAILSCALE_STEP_CONNECTING,
            Some(tailscale::Step::Removing) => TailscaleStep::TAILSCALE_STEP_REMOVING,
        }
        .into(),
        problem: s.problem.unwrap_or_default(),
        name: s.name,
        browsers: u32::try_from(s.browsers).unwrap_or(u32::MAX),
        ..Default::default()
    })
}

impl AccessService for AccessSvc {
    async fn watch_access(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchAccessRequest>,
    ) -> ServiceResult<ServiceStream<WatchAccessResponse>> {
        let changes = self.access.send(Watch).await.map_err(unavailable)?;
        let access = self.access.clone();
        let stream = futures::stream::try_unfold((changes, true), move |(mut changes, first)| {
            let access = access.clone();
            async move {
                if !first && changes.changed().await.is_err() {
                    return Ok(None);
                }
                // Seen before it is read: a change meanwhile is told next.
                changes.mark_unchanged();
                let said = WatchAccessResponse {
                    access: status(&access).await?.into(),
                    ..Default::default()
                };
                Ok(Some((said, (changes, false))))
            }
        });
        Response::ok(Box::pin(stream))
    }

    async fn offer_tailscale(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, OfferTailscaleRequest>,
    ) -> ServiceResult<OfferTailscaleResponse> {
        let offer = tailscale::offer(&self.access)
            .await
            .map_err(ConnectError::failed_precondition)?;
        Response::ok(OfferTailscaleResponse {
            offer: TailscaleOffer {
                anvil: offer.anvil,
                previews: offer.previews,
                ..Default::default()
            }
            .into(),
            ..Default::default()
        })
    }

    async fn turn_on_tailscale(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, TurnOnTailscaleRequest>,
    ) -> ServiceResult<TurnOnTailscaleResponse> {
        let Some(agreed) = request.to_owned_message().agreed.into_option() else {
            return Err(ConnectError::invalid_argument("agreed to what?"));
        };
        self.access
            .send(TurnOn(tailscale::Offer {
                anvil: agreed.anvil,
                previews: agreed.previews,
            }))
            .await
            .map_err(unavailable)?
            .map_err(refused)?;
        Response::ok(TurnOnTailscaleResponse {
            access: self.status().await?.into(),
            ..Default::default()
        })
    }

    async fn get_access(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetAccessRequest>,
    ) -> ServiceResult<GetAccessResponse> {
        Response::ok(GetAccessResponse {
            access: self.status().await?.into(),
            ..Default::default()
        })
    }

    async fn set_access(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetAccessRequest>,
    ) -> ServiceResult<SetAccessResponse> {
        let state = match request.to_owned_message().state.as_known() {
            Some(AccessState::ACCESS_STATE_OFF) => State::Off,
            Some(AccessState::ACCESS_STATE_THIS_MAC) => State::ThisMac,
            _ => return Err(ConnectError::invalid_argument("on or off?")),
        };
        self.access
            .send(SetState(state))
            .await
            .map_err(unavailable)?
            .map_err(refused)?;
        Response::ok(SetAccessResponse {
            access: self.status().await?.into(),
            ..Default::default()
        })
    }

    async fn set_password(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, SetPasswordRequest>,
    ) -> ServiceResult<SetPasswordResponse> {
        let r = request.to_owned_message();
        // No mark, no exception: a caller nobody vouches for gives the current password.
        let by = match ctx.extensions().get::<crate::ipc::FromTheApp>() {
            Some(_) => By::Desktop,
            None => By::Browser {
                current: Password::new(r.current),
            },
        };
        access::set_password(&self.access, Password::new(r.password), by)
            .await
            .map_err(refused)?;
        Response::ok(SetPasswordResponse {
            access: self.status().await?.into(),
            ..Default::default()
        })
    }

    async fn sign_out(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, SignOutRequest>,
    ) -> ServiceResult<SignOutResponse> {
        self.access
            .send(SignOut(access::http::cookies(ctx.headers())))
            .await
            .map_err(unavailable)?
            .map_err(refused)?;
        Response::ok(SignOutResponse::default())
    }

    async fn sign_out_everywhere(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, SignOutEverywhereRequest>,
    ) -> ServiceResult<SignOutEverywhereResponse> {
        self.access
            .send(SignOutEverywhere)
            .await
            .map_err(unavailable)?
            .map_err(refused)?;
        Response::ok(SignOutEverywhereResponse {
            access: self.status().await?.into(),
            ..Default::default()
        })
    }

    async fn set_name(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetNameRequest>,
    ) -> ServiceResult<SetNameResponse> {
        self.access
            .send(SetName(request.to_owned_message().name))
            .await
            .map_err(unavailable)?
            .map_err(refused)?;
        Response::ok(SetNameResponse {
            access: self.status().await?.into(),
            ..Default::default()
        })
    }
}
