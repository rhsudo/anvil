//! What a goal recorded that says how its merged work held up: its pull requests, their failed CI runs, the findings
//! its reviews had accepted and its departures from the plan. The goals actor reads only its own records; the rest
//! (the bugs traced to it, its reverts) is added by the request that shows it (`local/held_up.rs`).

use anvil_core::local::cause::pr_page;

use super::gate::Gate;
use super::*;

pub struct Merged {
    /// The repository.
    pub cwd: String,
    /// Its merged pull requests, by url.
    pub prs: Vec<String>,
    pub failed_ci: u32,
    /// `None` when a review has findings and no count of those accepted.
    pub accepted: Option<u32>,
    pub departures: u32,
}

/// How many findings of one kept review or final gate the verdicts accepted.
fn accepted(stage: &str, json: &str) -> Option<u32> {
    if stage == "final" {
        return serde_json::from_str::<Gate>(json).ok()?.judged();
    }
    let j: Value = serde_json::from_str(json).ok()?;
    match j["findings"].as_str().unwrap_or_default().is_empty() {
        true => Some(0),
        false => j["accepted"].as_u64()?.try_into().ok(),
    }
}

impl GoalsServer {
    async fn merged(&self, id: &str) -> Result<Option<Merged>, AppError> {
        let prs: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT pr_url FROM goal_groups WHERE goal_id = ? AND state = 'done' AND done_by = 'merge' \
             AND pr_url != ''",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        if prs.is_empty() {
            return Ok(None);
        }
        // A run is recorded once for each group on its pull request.
        let failed_ci: u32 = sqlx::query_scalar(
            "SELECT COUNT(DISTINCT json_extract(to_json, '$.pr') || ' ' || json_extract(to_json, '$.key')) FROM events \
             WHERE subject = 'goal' AND subject_id = ? AND action = 'pr_event' \
             AND json_extract(to_json, '$.kind') IN (?, ?) AND json_extract(to_json, '$.result') = 'failed'",
        )
        .bind(id)
        .bind(PrChange::Ci.as_str())
        .bind(PrChange::Rerun.as_str())
        .fetch_one(self.pool())
        .await?;
        let stages: Vec<(String, String)> = sqlx::query_as(
            "SELECT stage, json FROM goal_stages WHERE goal_id = ? AND stage IN ('review', 'final') \
             AND json_extract(json, '$.cancelled') IS NULL",
        )
        .bind(id)
        .fetch_all(self.pool())
        .await?;
        let departures: u32 =
            sqlx::query_scalar("SELECT COUNT(*) FROM goal_deviations WHERE goal_id = ?")
                .bind(id)
                .fetch_one(self.pool())
                .await?;
        Ok(Some(Merged {
            cwd: self.goal(id).await?.cwd,
            prs,
            failed_ci,
            accepted: stages.iter().map(|(s, j)| accepted(s, j)).sum(),
            departures,
        }))
    }

    async fn of_pr(&self, urls: &[String]) -> Result<Option<(String, String)>, AppError> {
        let pages: HashSet<&str> = urls.iter().map(|u| pr_page(u)).collect();
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT DISTINCT g.id, g.title, gg.pr_url FROM goal_groups gg JOIN goals g ON g.id = gg.goal_id \
             WHERE gg.pr_url != '' ORDER BY g.created_ms DESC",
        )
        .fetch_all(self.pool())
        .await?;
        let found = rows
            .into_iter()
            .find(|(_, _, url)| pages.contains(pr_page(url)));
        Ok(found.map(|(id, title, _)| (id, title)))
    }
}

impl HandleCall<goal::OfMerged> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::OfMerged(id): goal::OfMerged,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::OfMerged> {
        Reply::now(self.merged(&id).await)
    }
}

impl HandleCall<goal::OfPr> for GoalsServer {
    async fn handle_call(
        &mut self,
        goal::OfPr(urls): goal::OfPr,
        _: &Ctx<Self>,
    ) -> Reply<Self, goal::OfPr> {
        Reply::now(self.of_pr(&urls).await)
    }
}
