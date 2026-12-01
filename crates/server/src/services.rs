//! ConnectRPC controllers: translate requests into actor messages.

// The generated traits return `impl Encodable`; concrete message types are the documented way to implement them.
#![allow(refining_impl_trait)]

use actix::Addr;
use connectrpc::{
    ConnectError, RequestContext, Response, ServiceRequest, ServiceResult, ServiceStream,
};
use futures::StreamExt;
use tokio_stream::wrappers::UnboundedReceiverStream;

use crate::actors::{Event, EventBus, GetSettings, SettingsActor, Subscribe, UpdateSettings};
use crate::proto::anvil::v1::*;

fn internal(e: impl std::fmt::Display) -> ConnectError {
    ConnectError::internal(e.to_string())
}

pub struct Health {
    pub bus: Addr<EventBus>,
}

impl HealthService for Health {
    async fn check(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, CheckRequest>,
    ) -> ServiceResult<CheckResponse> {
        Response::ok(CheckResponse {
            status: "ok".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            ..Default::default()
        })
    }

    async fn watch(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchRequest>,
    ) -> ServiceResult<ServiceStream<WatchResponse>> {
        let rx = self.bus.send(Subscribe).await.map_err(internal)?;
        Response::stream_ok(UnboundedReceiverStream::new(rx).map(|event| match event {
            Event::Tick(tick) => Ok(WatchResponse {
                tick,
                ..Default::default()
            }),
        }))
    }
}

pub struct SettingsSvc {
    pub actor: Addr<SettingsActor>,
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
            .map_err(internal)?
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
            .send(UpdateSettings(wanted))
            .await
            .map_err(internal)?
            .map_err(internal)?;
        Response::ok(UpdateSettingsResponse {
            settings: s.into(),
            ..Default::default()
        })
    }
}
