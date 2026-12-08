use super::*;

/// Local repositories (G14): added by folder, read from Git on request.
pub struct LocalSvc {
    pub pool: sqlx::SqlitePool,
}

fn local_of(l: Option<&LocalRef>) -> Result<local::LocalRef, ConnectError> {
    local::local_ref(l.ok_or_else(|| ConnectError::invalid_argument("Name the local review."))?)
        .map_err(app_error)
}

impl LocalService for LocalSvc {
    async fn get_local(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetLocalRequest>,
    ) -> ServiceResult<GetLocalResponse> {
        Response::ok(GetLocalResponse {
            repos: local::get_local(&self.pool).await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn add_repo(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AddRepoRequest>,
    ) -> ServiceResult<AddRepoResponse> {
        let path = local::add_repo(&self.pool, request.to_owned_message().path.trim())
            .await
            .map_err(app_error)?;
        Response::ok(AddRepoResponse {
            path,
            ..Default::default()
        })
    }

    async fn resolve_repository(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ResolveRepositoryRequest>,
    ) -> ServiceResult<ResolveRepositoryResponse> {
        let r = request.to_owned_message();
        Response::ok(ResolveRepositoryResponse {
            path: local::resolve_repo(
                &self.pool,
                r.path.trim(),
                &r.issue_id,
                &r.goal_id,
                r.repo.trim(),
            )
            .await
            .map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn remove_repo(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RemoveRepoRequest>,
    ) -> ServiceResult<RemoveRepoResponse> {
        local::remove_repo(&self.pool, &request.to_owned_message().path)
            .await
            .map_err(app_error)?;
        Response::ok(RemoveRepoResponse::default())
    }

    async fn pick_folder(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, PickFolderRequest>,
    ) -> ServiceResult<PickFolderResponse> {
        Response::ok(PickFolderResponse {
            path: local::pick_folder().await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn refresh_local(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, RefreshLocalRequest>,
    ) -> ServiceResult<RefreshLocalResponse> {
        Response::ok(RefreshLocalResponse {
            repos: local::refresh(&self.pool).await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn get_fingerprint(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetFingerprintRequest>,
    ) -> ServiceResult<GetFingerprintResponse> {
        let r = local_of(request.to_owned_message().local.as_option())?;
        Response::ok(GetFingerprintResponse {
            fingerprint: local::fingerprint(&r).await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn get_bases(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetBasesRequest>,
    ) -> ServiceResult<GetBasesResponse> {
        let r = local_of(request.to_owned_message().local.as_option())?;
        Response::ok(local::bases(&r).await.map_err(app_error)?)
    }
}
