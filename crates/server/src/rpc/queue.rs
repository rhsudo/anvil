use super::*;

pub struct QueueSvc {
    pub actor: Handle<QueueActor>,
    pub bus: Handle<EventBus>,
    pub briefings: crate::ai::briefings::Briefings,
}

impl QueueService for QueueSvc {
    async fn watch(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, QueueServiceWatchRequest>,
    ) -> ServiceResult<ServiceStream<QueueServiceWatchResponse>> {
        let rx = self.bus.send(Subscribe).await.map_err(unavailable)?;
        Response::stream_ok(
            UnboundedReceiverStream::new(rx).filter_map(|event| async move {
                match event {
                    Event::Queue(snapshot) => Some(Ok(QueueServiceWatchResponse {
                        snapshot: (*snapshot).clone().into(),
                        ..Default::default()
                    })),
                    _ => None,
                }
            }),
        )
    }

    async fn refresh(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, RefreshRequest>,
    ) -> ServiceResult<RefreshResponse> {
        self.actor
            .send(crate::review::queue::RefreshAll)
            .await
            .map_err(unavailable)?;
        Response::ok(RefreshResponse::default())
    }

    async fn brief_all(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, BriefAllRequest>,
    ) -> ServiceResult<BriefAllResponse> {
        self.briefings.brief_all().await.map_err(app_error)?;
        Response::ok(BriefAllResponse::default())
    }

    async fn brief(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, BriefRequest>,
    ) -> ServiceResult<BriefResponse> {
        let r = request.to_owned_message();
        self.briefings.brief(&r.url).await.map_err(app_error)?;
        Response::ok(BriefResponse::default())
    }

    async fn cancel_briefing(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, CancelBriefingRequest>,
    ) -> ServiceResult<CancelBriefingResponse> {
        self.briefings.cancel().await.map_err(app_error)?;
        Response::ok(CancelBriefingResponse::default())
    }

    async fn brief_overview(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, BriefOverviewRequest>,
    ) -> ServiceResult<BriefOverviewResponse> {
        let r = request.to_owned_message();
        let window = crate::ai::briefings::window_of(r.window.as_known().unwrap_or_default());
        self.briefings
            .brief_overview(window)
            .await
            .map_err(app_error)?;
        Response::ok(BriefOverviewResponse::default())
    }

    async fn cancel_overview_briefing(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, CancelOverviewBriefingRequest>,
    ) -> ServiceResult<CancelOverviewBriefingResponse> {
        self.briefings.cancel_overview().await.map_err(app_error)?;
        Response::ok(CancelOverviewBriefingResponse::default())
    }

    async fn set_starred(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetStarredRequest>,
    ) -> ServiceResult<SetStarredResponse> {
        let r = request.to_owned_message();
        self.actor
            .send(SetStarred {
                urls: r.urls,
                starred: r.starred,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(SetStarredResponse::default())
    }

    async fn set_muted(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetMutedRequest>,
    ) -> ServiceResult<SetMutedResponse> {
        let r = request.to_owned_message();
        self.actor
            .send(SetMuted {
                urls: r.urls,
                muted: r.muted,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(SetMutedResponse::default())
    }

    async fn snooze(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SnoozeRequest>,
    ) -> ServiceResult<SnoozeResponse> {
        let r = request.to_owned_message();
        let on =
            r.on.iter()
                .map(|o| serde_json::from_value(serde_json::Value::String(o.clone())))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| {
                    ConnectError::invalid_argument("A snooze waits for activity or checks.")
                })?;
        let token = self
            .actor
            .send(Snooze {
                urls: r.urls,
                until: (r.until != 0).then_some(r.until),
                on,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(SnoozeResponse {
            undo_token: token,
            ..Default::default()
        })
    }

    async fn unsnooze(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UnsnoozeRequest>,
    ) -> ServiceResult<UnsnoozeResponse> {
        let r = request.to_owned_message();
        self.actor
            .send(Unsnooze {
                urls: r.urls,
                mute: r.mute,
            })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(UnsnoozeResponse::default())
    }

    async fn undo_snooze(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UndoSnoozeRequest>,
    ) -> ServiceResult<UndoSnoozeResponse> {
        self.actor
            .send(UndoSnooze(request.to_owned_message().token))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(UndoSnoozeResponse::default())
    }

    async fn snooze_presets(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SnoozePresetsRequest>,
    ) -> ServiceResult<SnoozePresetsResponse> {
        let presets = self
            .actor
            .send(Presets {
                own: request.to_owned_message().own,
            })
            .await
            .map_err(unavailable)?;
        Response::ok(SnoozePresetsResponse {
            presets,
            ..Default::default()
        })
    }

    async fn edit_view_filters(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, EditViewFiltersRequest>,
    ) -> ServiceResult<EditViewFiltersResponse> {
        let r = request.to_owned_message();
        let filters = filters_from_proto(&r.filters.as_option().cloned().unwrap_or_default());
        self.actor
            .send(EditFilters(filters))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(EditViewFiltersResponse::default())
    }

    async fn clear_queue_filter(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ClearQueueFilterRequest>,
    ) -> ServiceResult<ClearQueueFilterResponse> {
        let key = request.to_owned_message().key;
        self.actor
            .send(ClearFilter(key))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(ClearQueueFilterResponse::default())
    }

    async fn view_action(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ViewActionRequest>,
    ) -> ServiceResult<ViewActionResponse> {
        let action = request
            .to_owned_message()
            .action
            .ok_or_else(|| ConnectError::invalid_argument("Choose a view action."))?;
        let id = self
            .actor
            .send(ViewAction(action))
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(ViewActionResponse {
            id: id.unwrap_or_default(),
            ..Default::default()
        })
    }
}
