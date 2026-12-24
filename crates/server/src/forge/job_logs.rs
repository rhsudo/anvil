//! Stored Actions job logs (plan.md G5): fetched once a job has completed, kept zstd-compressed in `job_logs` by
//! (repo, job, attempt), and pruned to the limits in Settings › Job logs: 30 days and 500 MB by default, 0 keeps all.
use sqlx::SqlitePool;

const MB: u64 = 1024 * 1024;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// 0: no age limit.
    pub max_age_days: u32,
    /// 0: no size limit. Measured on the logs as text, before compression.
    pub max_total_mb: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stored {
    Kept,
    /// Over the size limit on its own: nothing written.
    Refused(String),
}

/// A job's log as Forgejo wrote it, and each step's length in bytes, in order (Forgejo's step logs are consecutive
/// slices of the whole log). No lengths: not split by step (a job without steps, or an earlier attempt).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Log {
    pub text: Vec<u8>,
    pub steps: Vec<usize>,
}

impl Log {
    /// The steps' texts, in order.
    pub fn parts(&self) -> Vec<String> {
        let mut at = 0;
        self.steps
            .iter()
            .map(|len| {
                let end = (at + len).min(self.text.len());
                let part = String::from_utf8_lossy(&self.text[at..end]).into_owned();
                at = end;
                part
            })
            .collect()
    }
}

/// A stored log.
pub async fn read(
    pool: &SqlitePool,
    repo: &str,
    job_id: i64,
    attempt: u32,
) -> Result<Option<Log>, sqlx::Error> {
    let row: Option<(Vec<u8>, String)> = sqlx::query_as(
        "SELECT data, steps FROM job_logs WHERE repo = ? AND job_id = ? AND attempt = ?",
    )
    .bind(repo)
    .bind(job_id)
    .bind(attempt as i64)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(data, steps)| {
        Some(Log {
            text: zstd::decode_all(data.as_slice()).ok()?,
            steps: serde_json::from_str(&steps).unwrap_or_default(),
        })
    }))
}

/// Why a log of `bytes` is not kept under `limits`, if it is over the size limit on its own.
pub fn refusal(bytes: u64, limits: Limits) -> Option<String> {
    let cap = limits.max_total_mb as u64 * MB;
    (cap > 0 && bytes > cap).then(|| {
        format!(
            "This log is {} MB, over the {} MB kept for job logs. Open it in Forgejo.",
            bytes.div_ceil(MB),
            limits.max_total_mb
        )
    })
}

/// Stores a completed job's log, then prunes to the limits (oldest first).
pub async fn store(
    pool: &SqlitePool,
    repo: &str,
    job_id: i64,
    attempt: u32,
    log: &Log,
    limits: Limits,
    now: i64,
) -> Result<Stored, sqlx::Error> {
    let text = log.text.as_slice();
    if let Some(why) = refusal(text.len() as u64, limits) {
        return Ok(Stored::Refused(why));
    }
    let data = zstd::encode_all(text, 3).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    sqlx::query(
        "INSERT OR REPLACE INTO job_logs (repo, job_id, attempt, fetched_at, bytes, data, steps) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(repo)
    .bind(job_id)
    .bind(attempt as i64)
    .bind(now)
    .bind(text.len() as i64)
    .bind(data)
    .bind(serde_json::to_string(&log.steps).unwrap_or_else(|_| "[]".into()))
    .execute(pool)
    .await?;
    prune(pool, limits, now).await?;
    Ok(Stored::Kept)
}

/// Deletes logs older than the age limit, then the oldest until the total fits the size limit. No limits: nothing.
pub async fn prune(pool: &SqlitePool, limits: Limits, now: i64) -> Result<(), sqlx::Error> {
    if limits.max_age_days > 0 {
        sqlx::query("DELETE FROM job_logs WHERE fetched_at < ?")
            .bind(now - limits.max_age_days as i64 * DAY_MS)
            .execute(pool)
            .await?;
    }
    if limits.max_total_mb > 0 {
        let cap = (limits.max_total_mb as u64 * MB) as i64;
        let rows: Vec<(String, i64, i64, i64)> = sqlx::query_as(
            "SELECT repo, job_id, attempt, bytes FROM job_logs ORDER BY fetched_at DESC, rowid DESC",
        )
        .fetch_all(pool)
        .await?;
        let mut total = 0;
        for (repo, job_id, attempt, bytes) in rows {
            total += bytes;
            if total > cap {
                sqlx::query("DELETE FROM job_logs WHERE repo = ? AND job_id = ? AND attempt = ?")
                    .bind(repo)
                    .bind(job_id)
                    .bind(attempt)
                    .execute(pool)
                    .await?;
            }
        }
    }
    Ok(())
}
