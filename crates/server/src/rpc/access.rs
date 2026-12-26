use std::sync::{Arc, OnceLock};

use super::*;
use crate::access::{
    self, By, GetStatus, Password, Refused, SetName, SetState, SignOut, SignOutEverywhere, State,
};

pub struct AccessSvc {
    pub access: Handle<access::Access>,
    /// Where Anvil serves (`Actors::address`).
    pub address: Arc<OnceLock<String>>,
}

/// Never `unauthenticated`: the caller is signed in.
fn refused(r: Refused) -> ConnectError {
    let said = r.to_string();
    match r {
        Refused::Wrong(_) => ConnectError::permission_denied(said),
        Refused::Wait(_) => ConnectError::resource_exhausted(said),
        Refused::Empty | Refused::Name => ConnectError::invalid_argument(said),
        Refused::NotOn | Refused::NoPassword => ConnectError::failed_precondition(said),
        Refused::Failed(_) => ConnectError::internal(said),
    }
}

impl AccessSvc {
    async fn status(&self) -> Result<Access, ConnectError> {
        let s = self.access.send(GetStatus).await.map_err(unavailable)?;
        Ok(Access {
            state: match s.state {
                State::Off => AccessState::ACCESS_STATE_OFF,
                State::ThisMac => AccessState::ACCESS_STATE_THIS_MAC,
            }
            .into(),
            password_set: s.password_set,
            address: self.address.get().cloned().unwrap_or_default(),
            name: s.name,
            browsers: u32::try_from(s.browsers).unwrap_or(u32::MAX),
            ..Default::default()
        })
    }
}

impl AccessService for AccessSvc {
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
