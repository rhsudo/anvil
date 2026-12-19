use super::*;
use crate::local::ledger::Actor;

pub struct WorkSvc {
    pub goals: crate::local::goals::Goals,
    /// "Since you left" lists what waits on the reader as the Inbox shows it.
    pub inbox: crate::local::inbox::Inbox,
    pub issues: crate::local::issues::Issues,
    pub terminals: crate::local::terminals::Terminals,
}

/// A queue request's item: exactly one of an issue (`issue_id` non-empty) and a lane (`lane_id` above 0).
fn owner(issue_id: String, lane_id: i64) -> Result<anvil_core::local::goal::Owner, ConnectError> {
    let issue = Some(issue_id).filter(|i| !i.is_empty());
    let lane = Some(lane_id).filter(|l| *l > 0);
    anvil_core::local::goal::Owner::of(issue, lane).ok_or_else(|| {
        app_error(crate::actors::AppError::Invalid(
            "Name one queue item: an issue or a lane.".into(),
        ))
    })
}

impl WorkService for WorkSvc {
    async fn get_since_report(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetSinceReportRequest>,
    ) -> ServiceResult<GetSinceReportResponse> {
        let since = request.to_owned_message().since_ms;
        let mut report = self.goals.since_report(since).await.map_err(app_error)?;
        // An issue proposal's decision has no goal: its title is the issue's.
        if report
            .decisions
            .iter()
            .any(|d| d.title.is_empty() && !d.issue_id.is_empty())
        {
            let issues = self.issues.list().await.map_err(app_error)?;
            for d in report.decisions.iter_mut().filter(|d| d.title.is_empty()) {
                if let Some(i) = issues.iter().find(|i| i.id == d.issue_id) {
                    d.title.clone_from(&i.title);
                }
            }
        }
        let inbox = self.inbox.watch().borrow().clone();
        let proposals = self.issues.watch().borrow().proposals.clone();
        let sessions = self.terminals.watch().borrow().sessions.clone();
        let keys = self.issues.keys().await.map_err(app_error)?;
        report.waits = crate::local::mcp::inbox_items(&inbox, &proposals, &sessions, &keys)
            .into_iter()
            // An open thread the reader wrote last waits on no one.
            .filter(|i| i.waiting)
            .map(|i| SinceWait {
                repo: i.repo,
                kind: i.kind.into(),
                subject: i.subject,
                what: i.what,
                waits: i.waits,
                at: i.at,
                title: i.title,
                open: i.open,
                ..Default::default()
            })
            .collect();
        Response::ok(report)
    }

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
        let item = owner(r.issue_id, r.lane_id)?;
        self.goals
            .add_work(
                &item,
                r.next,
                r.one_shot,
                r.reader_merges,
                r.agent.as_option().cloned(),
                Actor::Reader,
            )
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
            .move_work(&owner(r.issue_id, r.lane_id)?, r.to as usize, Actor::Reader)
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
            .remove_work(&owner(r.issue_id, r.lane_id)?, Actor::Reader)
            .await
            .map_err(app_error)?;
        Response::ok(RemoveWorkResponse::default())
    }

    async fn set_work_merge(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetWorkMergeRequest>,
    ) -> ServiceResult<SetWorkMergeResponse> {
        let r = request.to_owned_message();
        self.goals
            .set_work_merge(&r.issue_id, r.reader_merges, Actor::Reader)
            .await
            .map_err(app_error)?;
        Response::ok(SetWorkMergeResponse::default())
    }

    async fn set_work_agent(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetWorkAgentRequest>,
    ) -> ServiceResult<SetWorkAgentResponse> {
        let r = request.to_owned_message();
        self.goals
            .set_work_agent(&r.issue_id, r.agent.as_option().cloned())
            .await
            .map_err(app_error)?;
        Response::ok(SetWorkAgentResponse::default())
    }

    async fn set_work_control(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetWorkControlRequest>,
    ) -> ServiceResult<SetWorkControlResponse> {
        let r = request.to_owned_message();
        let control = r.control.as_known().unwrap_or_default();
        self.goals
            .set_work_control(&r.cwd, control)
            .await
            .map_err(app_error)?;
        Response::ok(SetWorkControlResponse::default())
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
