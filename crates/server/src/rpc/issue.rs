use super::*;

pub struct IssueSvc {
    pub issues: crate::local::issues::Issues,
}

impl IssueService for IssueSvc {
    async fn watch_proposals(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchProposalsRequest>,
    ) -> ServiceResult<ServiceStream<WatchProposalsResponse>> {
        let rx = self.issues.watch();
        let lists = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let r = rx.borrow_and_update().clone();
            Some((Ok(r), (rx, false)))
        });
        Response::stream_ok(lists)
    }

    async fn decide_proposal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DecideProposalRequest>,
    ) -> ServiceResult<DecideProposalResponse> {
        let r = request.to_owned_message();
        let decision = r.decision.as_known().unwrap_or_default();
        self.issues
            .decide(&r.session_id, decision, &r.feedback)
            .await
            .map_err(app_error)?;
        Response::ok(DecideProposalResponse::default())
    }

    async fn list_issues(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListIssuesRequest>,
    ) -> ServiceResult<ListIssuesResponse> {
        let issues = self.issues.list().await.map_err(app_error)?;
        Response::ok(ListIssuesResponse {
            issues,
            ..Default::default()
        })
    }

    async fn get_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetIssueRequest>,
    ) -> ServiceResult<GetIssueResponse> {
        let r = request.to_owned_message();
        Response::ok(self.issues.get(&r.id).await.map_err(app_error)?)
    }

    async fn save_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SaveIssueRequest>,
    ) -> ServiceResult<SaveIssueResponse> {
        let r = request.to_owned_message();
        let issue = self.issues.save(&r.id).await.map_err(app_error)?;
        Response::ok(SaveIssueResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn file_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, FileIssueRequest>,
    ) -> ServiceResult<FileIssueResponse> {
        let r = request.to_owned_message();
        let issue = self.issues.file(&r.id).await.map_err(app_error)?;
        Response::ok(FileIssueResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }
}
