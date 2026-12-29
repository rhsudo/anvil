use super::*;
use crate::access::SignedIn;
use crate::push::{self, Subscription, Switches, crypto::Keys};

pub struct PushSvc {
    pub push: push::Push,
}

/// The browser that asks, by its sign-in.
fn browser(ctx: &RequestContext) -> Result<String, ConnectError> {
    let signed_in = ctx.extensions().get::<SignedIn>();
    signed_in.map(|s| s.id().to_owned()).ok_or_else(|| {
        ConnectError::failed_precondition("Notifications are for a signed-in browser.")
    })
}

fn switches(s: PushSwitches) -> Switches {
    Switches {
        waits: s.waits,
        checks: s.checks,
        goals: s.goals,
    }
}

impl PushSvc {
    async fn now(&self, sign_in: &str) -> Result<Push, ConnectError> {
        let now = self.push.now(sign_in).await.map_err(app_error)?;
        Ok(Push {
            switches: now
                .switches
                .map(|s| PushSwitches {
                    waits: s.waits,
                    checks: s.checks,
                    goals: s.goals,
                    ..Default::default()
                })
                .into(),
            key: now.key,
            ..Default::default()
        })
    }
}

impl PushService for PushSvc {
    async fn get_push(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, GetPushRequest>,
    ) -> ServiceResult<GetPushResponse> {
        Response::ok(GetPushResponse {
            push: self.now(&browser(&ctx)?).await?.into(),
            ..Default::default()
        })
    }

    async fn turn_on_push(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, TurnOnPushRequest>,
    ) -> ServiceResult<TurnOnPushResponse> {
        let sign_in = browser(&ctx)?;
        let r = request.to_owned_message();
        let to = Subscription {
            endpoint: r.endpoint,
            keys: Keys {
                p256dh: r.p256dh,
                auth: r.auth,
            },
        };
        let switches = switches(r.switches.into_option().unwrap_or_default());
        let on = self.push.turn_on(&sign_in, to, switches).await;
        on.map_err(app_error)?;
        Response::ok(TurnOnPushResponse {
            push: self.now(&sign_in).await?.into(),
            ..Default::default()
        })
    }

    async fn turn_off_push(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, TurnOffPushRequest>,
    ) -> ServiceResult<TurnOffPushResponse> {
        let sign_in = browser(&ctx)?;
        self.push.turn_off(&sign_in).await.map_err(app_error)?;
        Response::ok(TurnOffPushResponse {
            push: self.now(&sign_in).await?.into(),
            ..Default::default()
        })
    }

    async fn set_push_switches(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, SetPushSwitchesRequest>,
    ) -> ServiceResult<SetPushSwitchesResponse> {
        let sign_in = browser(&ctx)?;
        let Some(to) = request.to_owned_message().switches.into_option() else {
            return Err(ConnectError::invalid_argument("which switches?"));
        };
        let set = self.push.set(&sign_in, switches(to)).await;
        set.map_err(app_error)?;
        Response::ok(SetPushSwitchesResponse {
            push: self.now(&sign_in).await?.into(),
            ..Default::default()
        })
    }

    async fn test_push(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, TestPushRequest>,
    ) -> ServiceResult<TestPushResponse> {
        let sent = self.push.test(&browser(&ctx)?).await;
        sent.map_err(app_error)?;
        Response::ok(TestPushResponse::default())
    }
}
