use super::*;

use crate::itsaplan::{Itsaplan, MAX_SCOPES};

pub struct ItsaplanSvc {
    pub itsaplan: Itsaplan,
}

impl ItsaplanService for ItsaplanSvc {
    async fn get_status(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetStatusRequest>,
    ) -> ServiceResult<GetStatusResponse> {
        Response::ok(GetStatusResponse {
            status: self.itsaplan.status().await.map_err(app_error)?.into(),
            ..Default::default()
        })
    }

    async fn sign_in(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SignInRequest>,
    ) -> ServiceResult<SignInResponse> {
        let r = request.to_owned_message();
        let status = self.itsaplan.sign_in(&r.url, Secret(r.key)).await;
        Response::ok(SignInResponse {
            status: status.map_err(app_error)?.into(),
            ..Default::default()
        })
    }

    async fn sign_out(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, SignOutRequest>,
    ) -> ServiceResult<SignOutResponse> {
        Response::ok(SignOutResponse {
            status: self.itsaplan.sign_out().await.map_err(app_error)?.into(),
            ..Default::default()
        })
    }

    async fn list_projects(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListProjectsRequest>,
    ) -> ServiceResult<ListProjectsResponse> {
        Response::ok(ListProjectsResponse {
            projects: self.itsaplan.projects().await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn get_project(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetProjectRequest>,
    ) -> ServiceResult<GetProjectResponse> {
        let key = request.to_owned_message().key;
        Response::ok(self.itsaplan.project(&key).await.map_err(app_error)?)
    }

    async fn get_itsaplan_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetItsaplanIssueRequest>,
    ) -> ServiceResult<GetItsaplanIssueResponse> {
        let id = request.to_owned_message().id;
        Response::ok(self.itsaplan.issue(id).await.map_err(app_error)?)
    }

    async fn get_document(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetDocumentRequest>,
    ) -> ServiceResult<GetDocumentResponse> {
        let r = request.to_owned_message();
        let (title, html, version) = self
            .itsaplan
            .document(&r.project, r.id)
            .await
            .map_err(app_error)?;
        Response::ok(GetDocumentResponse {
            title,
            html,
            version,
            ..Default::default()
        })
    }

    async fn suggest_link(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SuggestLinkRequest>,
    ) -> ServiceResult<SuggestLinkResponse> {
        let path = request.to_owned_message().path;
        let (projects, matched) = self.itsaplan.suggest(&path).await.map_err(app_error)?;
        Response::ok(SuggestLinkResponse {
            projects,
            matched,
            ..Default::default()
        })
    }

    async fn link_repository(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, LinkRepositoryRequest>,
    ) -> ServiceResult<LinkRepositoryResponse> {
        let r = request.to_owned_message();
        Response::ok(LinkRepositoryResponse {
            link: self
                .itsaplan
                .link(&r.path, &r.project)
                .await
                .map_err(app_error)?
                .into(),
            ..Default::default()
        })
    }

    async fn unlink_repository(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UnlinkRepositoryRequest>,
    ) -> ServiceResult<UnlinkRepositoryResponse> {
        let path = request.to_owned_message().path;
        self.itsaplan.unlink(&path).await.map_err(app_error)?;
        Response::ok(UnlinkRepositoryResponse::default())
    }

    async fn list_links(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListLinksRequest>,
    ) -> ServiceResult<ListLinksResponse> {
        Response::ok(ListLinksResponse {
            links: self.itsaplan.links().await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn watch_itsaplan(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchItsaplanRequest>,
    ) -> ServiceResult<ServiceStream<WatchItsaplanResponse>> {
        let scopes = request.to_owned_message().scopes;
        if scopes.is_empty() || scopes.len() > MAX_SCOPES {
            return Err(ConnectError::invalid_argument(format!(
                "Watch 1 to {MAX_SCOPES} scopes."
            )));
        }
        // Signed out, a refusal (not a stream that just ends), so the page stops asking.
        self.itsaplan.ready().await.map_err(app_error)?;
        let changes = self.itsaplan.watch(scopes).map(|changed| {
            Ok(WatchItsaplanResponse {
                changed,
                ..Default::default()
            })
        });
        Response::stream_ok(changes)
    }
}
