use super::*;

pub struct WorkbenchSvc {
    pub workbench: crate::workbench::Workbench,
}

impl WorkbenchService for WorkbenchSvc {
    async fn start_workbench(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, StartWorkbenchRequest>,
    ) -> ServiceResult<StartWorkbenchResponse> {
        self.workbench
            .socket()
            .await
            .map_err(ConnectError::unavailable)?;
        Response::ok(StartWorkbenchResponse {
            token: self.workbench.token().to_owned(),
            ..Default::default()
        })
    }
}
