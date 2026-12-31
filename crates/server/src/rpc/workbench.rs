use super::*;
use crate::access::{At, Previews};
use crate::workbench::editor::{Editor, Token};
use crate::workbench::{user_data, vscode_models};

pub struct WorkbenchSvc {
    pub workbench: crate::workbench::Workbench,
    pub access: crate::otp::Handle<crate::access::Access>,
    pub editor: crate::otp::Handle<Editor>,
    /// Anvil's data folder, where goals' worktrees live.
    pub data: std::path::PathBuf,
}

/// A user-data failure as the code VS Code's file service needs: a missing file is NOT_FOUND (it then seeds
/// defaults), one already there ALREADY_EXISTS.
fn fs_error(e: std::io::Error) -> ConnectError {
    use std::io::ErrorKind::*;
    match e.kind() {
        NotFound => ConnectError::not_found(e.to_string()),
        AlreadyExists => ConnectError::already_exists(e.to_string()),
        InvalidInput | IsADirectory | NotADirectory | DirectoryNotEmpty => {
            ConnectError::invalid_argument(e.to_string())
        }
        _ => ConnectError::internal(e.to_string()),
    }
}

impl WorkbenchService for WorkbenchSvc {
    async fn start_workbench(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, StartWorkbenchRequest>,
    ) -> ServiceResult<StartWorkbenchResponse> {
        self.workbench
            .socket()
            .await
            .map_err(ConnectError::unavailable)?;
        // `check` let it through, so it came to one of the two; the app's window comes to loopback.
        let at = crate::access::http::at(ctx.headers()).unwrap_or(At::Loopback);
        let webview_origin = self
            .access
            .send(Previews(at))
            .await
            .map_err(unavailable)?
            .ok_or_else(|| ConnectError::unavailable("the webview host isn't running"))?;
        // By the name the page has: a sign-in's cookie is for one host name.
        let localhost = ctx.headers().get("host").is_some_and(|h| {
            h.as_bytes() == b"localhost" || h.as_bytes().starts_with(b"localhost:")
        });
        let webview_origin = match localhost {
            true => webview_origin.replace("127.0.0.1", "localhost"),
            false => webview_origin,
        };
        let folder = request.to_owned_message().folder;
        let socket = crate::local::mcp::socket_path(&self.data.join("anvil.db"));
        let tools = EditorTools {
            command: crate::local::terminals::helper_bin()
                .to_string_lossy()
                .into_owned(),
            args: vec![
                "mcp".into(),
                socket.to_string_lossy().into_owned(),
                "editor".into(),
                folder.clone(),
            ],
            token: self.editor.send(Token).await.map_err(unavailable)?.0,
            ..Default::default()
        };
        Response::ok(StartWorkbenchResponse {
            token: self.workbench.token().to_owned(),
            webview_origin,
            trusted: crate::local::goals::trusted(&self.data, std::path::Path::new(&folder)),
            tools: tools.into(),
            ..Default::default()
        })
    }

    async fn stat_user_data(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StatUserDataRequest>,
    ) -> ServiceResult<StatUserDataResponse> {
        let r = request.to_owned_message();
        let s = user_data::stat(&self.workbench.user_data_dir(), &r.path)
            .await
            .map_err(fs_error)?;
        Response::ok(StatUserDataResponse {
            folder: s.folder,
            size: i64::try_from(s.size).unwrap_or(i64::MAX),
            modified_ms: s.modified_ms,
            ..Default::default()
        })
    }

    async fn list_user_data(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ListUserDataRequest>,
    ) -> ServiceResult<ListUserDataResponse> {
        let r = request.to_owned_message();
        let entries = user_data::list(&self.workbench.user_data_dir(), &r.path)
            .await
            .map_err(fs_error)?;
        Response::ok(ListUserDataResponse {
            entries: entries
                .into_iter()
                .map(|(name, folder)| UserDataEntry {
                    name,
                    folder,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
    }

    async fn read_user_data(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ReadUserDataRequest>,
    ) -> ServiceResult<ReadUserDataResponse> {
        let r = request.to_owned_message();
        let content = user_data::read(&self.workbench.user_data_dir(), &r.path)
            .await
            .map_err(fs_error)?;
        Response::ok(ReadUserDataResponse {
            content,
            ..Default::default()
        })
    }

    async fn write_user_data(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WriteUserDataRequest>,
    ) -> ServiceResult<WriteUserDataResponse> {
        let r = request.to_owned_message();
        user_data::write(&self.workbench.user_data_dir(), &r.path, &r.content)
            .await
            .map_err(fs_error)?;
        Response::ok(WriteUserDataResponse::default())
    }

    async fn make_user_data_folder(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, MakeUserDataFolderRequest>,
    ) -> ServiceResult<MakeUserDataFolderResponse> {
        let r = request.to_owned_message();
        user_data::make_folder(&self.workbench.user_data_dir(), &r.path)
            .await
            .map_err(fs_error)?;
        Response::ok(MakeUserDataFolderResponse::default())
    }

    async fn delete_user_data(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DeleteUserDataRequest>,
    ) -> ServiceResult<DeleteUserDataResponse> {
        let r = request.to_owned_message();
        user_data::delete(&self.workbench.user_data_dir(), &r.path, r.recursive)
            .await
            .map_err(fs_error)?;
        Response::ok(DeleteUserDataResponse::default())
    }

    async fn rename_user_data(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RenameUserDataRequest>,
    ) -> ServiceResult<RenameUserDataResponse> {
        let r = request.to_owned_message();
        user_data::rename(&self.workbench.user_data_dir(), &r.from, &r.to, r.overwrite)
            .await
            .map_err(fs_error)?;
        Response::ok(RenameUserDataResponse::default())
    }

    async fn list_vs_code_models(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListVsCodeModelsRequest>,
    ) -> ServiceResult<ListVsCodeModelsResponse> {
        let config = dirs::config_dir()
            .ok_or_else(|| ConnectError::not_found("this machine has no configuration folder"))?;
        let groups = vscode_models::read(&vscode_models::file(&config))
            .await
            .map_err(fs_error)?;
        Response::ok(ListVsCodeModelsResponse {
            groups: groups
                .into_iter()
                .map(|g| VsCodeModelGroup {
                    name: g.name,
                    configuration_json: g.configuration.to_string(),
                    has_key: g.has_key,
                    has_headers: g.has_headers,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
    }
}
