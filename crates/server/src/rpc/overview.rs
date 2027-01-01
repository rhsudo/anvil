use super::*;
use crate::local::stats::{DAY, day_of};

/// The longest wait before the clock is read again: a timer may stand still while the machine sleeps.
const LOOK_EVERY_MS: i64 = 60_000;

pub struct OverviewSvc {
    pub stats: crate::local::stats::Stats,
}

impl OverviewService for OverviewSvc {
    /// A fresh read first, then each later one, counted for the request's repository and offset; and the last one
    /// counted anew when the reader's day changes.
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
        let off = i64::from(req.utc_offset_minutes) * 60 * 1000;
        let lists = futures::stream::unfold((rx, Some(first), 0), move |(mut rx, first, day)| {
            let (stats, req) = (stats.clone(), req.clone());
            async move {
                let data = match first {
                    Some(d) => d,
                    None => loop {
                        let now = stats.now().await.ok()?;
                        let today = day_of(now, off);
                        if today != day {
                            break rx.borrow_and_update().clone();
                        }
                        let left = ((today + 1) * DAY - off - now).min(LOOK_EVERY_MS);
                        let wait = std::time::Duration::from_millis(left as u64);
                        if let Ok(changed) = tokio::time::timeout(wait, rx.changed()).await {
                            changed.ok()?;
                            break rx.borrow_and_update().clone();
                        }
                    },
                };
                let now = stats.now().await.ok()?;
                let r = crate::local::stats::build(&data, &req.repo, req.utc_offset_minutes, now);
                Some((Ok(r), (rx, None, day_of(now, off))))
            }
        });
        Response::stream_ok(lists)
    }
}
