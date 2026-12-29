use super::*;

/// The files of the added repositories and their worktrees.
pub struct FilesSvc {
    pub files: local::files::Files,
}

impl FilesService for FilesSvc {
    async fn list_folder(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ListFolderRequest>,
    ) -> ServiceResult<ListFolderResponse> {
        let r = request.to_owned_message();
        Response::ok(self.files.list(&r.root, &r.path).await.map_err(app_error)?)
    }

    async fn read_file(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ReadFileRequest>,
    ) -> ServiceResult<ReadFileResponse> {
        let r = request.to_owned_message();
        Response::ok(ReadFileResponse {
            file: Some(self.files.read(&r.root, &r.path).await.map_err(app_error)?).into(),
            ..Default::default()
        })
    }

    async fn search_files(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SearchFilesRequest>,
    ) -> ServiceResult<SearchFilesResponse> {
        let r = request.to_owned_message();
        Response::ok(
            self.files
                .search(&r.root, &r.words)
                .await
                .map_err(app_error)?,
        )
    }

    async fn save_file(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SaveFileRequest>,
    ) -> ServiceResult<SaveFileResponse> {
        let r = request.to_owned_message();
        let (end, file) = self
            .files
            .save(&r.root, r.path, r.hash, r.text)
            .await
            .map_err(app_error)?;
        Response::ok(SaveFileResponse {
            end: end.into(),
            file: file.into(),
            ..Default::default()
        })
    }
}
