use super::*;

pub struct Health {
    pub bus: Handle<EventBus>,
    /// The root's reason once it gave up (`otp::Root::failed`).
    pub failed: tokio::sync::watch::Receiver<Option<String>>,
}

impl HealthService for Health {
    async fn check(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, CheckRequest>,
    ) -> ServiceResult<CheckResponse> {
        let failed = self.failed.borrow().clone();
        Response::ok(CheckResponse {
            status: if failed.is_some() { "failed" } else { "ok" }.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            failed: failed.unwrap_or_default(),
            ..Default::default()
        })
    }

    async fn watch(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchRequest>,
    ) -> ServiceResult<ServiceStream<WatchResponse>> {
        // A failed tree has no bus: the stream then carries only the reason.
        let ticks = match self.bus.send(Subscribe).await {
            Ok(rx) => UnboundedReceiverStream::new(rx).boxed(),
            Err(_) => futures::stream::empty().boxed(),
        };
        let ticks = ticks.filter_map(|event| async move {
            match event {
                Event::Tick(tick) => Some(Ok(WatchResponse {
                    tick,
                    ..Default::default()
                })),
                _ => None,
            }
        });
        let failed = tokio_stream::wrappers::WatchStream::new(self.failed.clone()).filter_map(
            |reason| async move {
                reason.map(|failed| {
                    Ok(WatchResponse {
                        failed,
                        ..Default::default()
                    })
                })
            },
        );
        Response::stream_ok(futures::stream::select(ticks, failed))
    }
}
