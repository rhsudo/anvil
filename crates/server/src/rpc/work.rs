use super::*;

pub struct WorkSvc {
    pub goals: crate::local::goals::Goals,
}

impl WorkService for WorkSvc {
    async fn watch_work(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchWorkRequest>,
    ) -> ServiceResult<ServiceStream<WatchWorkResponse>> {
        let lists = futures::stream::unfold(
            (self.goals.watch_work(), true),
            |(mut rx, first)| async move {
                if !first {
                    rx.changed().await.ok()?;
                }
                let r = rx.borrow_and_update().clone();
                Some((Ok(r), (rx, false)))
            },
        );
        Response::stream_ok(lists)
    }

    async fn add_work(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AddWorkRequest>,
    ) -> ServiceResult<AddWorkResponse> {
        let r = request.to_owned_message();
        self.goals
            .add_work(&r.issue_id, r.next, r.one_shot)
            .await
            .map_err(app_error)?;
        Response::ok(AddWorkResponse::default())
    }

    async fn move_work(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, MoveWorkRequest>,
    ) -> ServiceResult<MoveWorkResponse> {
        let r = request.to_owned_message();
        self.goals
            .move_work(&r.issue_id, r.to as usize)
            .await
            .map_err(app_error)?;
        Response::ok(MoveWorkResponse::default())
    }

    async fn follow_up(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, FollowUpRequest>,
    ) -> ServiceResult<FollowUpResponse> {
        let r = request.to_owned_message();
        let session_id = self.goals.follow_up(&r.goal_id).await.map_err(app_error)?;
        Response::ok(FollowUpResponse {
            session_id,
            ..Default::default()
        })
    }

    async fn remove_work(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RemoveWorkRequest>,
    ) -> ServiceResult<RemoveWorkResponse> {
        let r = request.to_owned_message();
        self.goals
            .remove_work(&r.issue_id)
            .await
            .map_err(app_error)?;
        Response::ok(RemoveWorkResponse::default())
    }

    async fn set_orchestration(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetOrchestrationRequest>,
    ) -> ServiceResult<SetOrchestrationResponse> {
        let r = request.to_owned_message();
        let session_id = self
            .goals
            .set_orchestration(&r.cwd, r.on)
            .await
            .map_err(app_error)?;
        Response::ok(SetOrchestrationResponse {
            session_id,
            ..Default::default()
        })
    }
}
