use super::*;

pub struct OverviewSvc {
    pub stats: crate::local::stats::Stats,
}

impl OverviewService for OverviewSvc {
    /// A fresh read first, then each later one, counted for the request's repository and offset.
    async fn watch_stats(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchStatsRequest>,
    ) -> ServiceResult<ServiceStream<WatchStatsResponse>> {
        let req = request.to_owned_message();
        let mut rx = self.stats.watch();
        self.stats.fresh().await.map_err(app_error)?;
        // The fresh read, or a later one published since: seen, so it isn't sent twice.
        let first = rx.borrow_and_update().clone();
        let stats = self.stats.clone();
        let lists = futures::stream::unfold((rx, Some(first)), move |(mut rx, first)| {
            let (stats, req) = (stats.clone(), req.clone());
            async move {
                let data = match first {
                    Some(d) => d,
                    None => {
                        rx.changed().await.ok()?;
                        rx.borrow_and_update().clone()
                    }
                };
                let now = stats.now().await.ok()?;
                let r = crate::local::stats::build(&data, &req.repo, req.utc_offset_minutes, now);
                Some((Ok(r), (rx, None)))
            }
        });
        Response::stream_ok(lists)
    }
}
