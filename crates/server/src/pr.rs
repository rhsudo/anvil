//! One pull request: its metadata, its diff split into files, and each file's hunks and context gaps.
//!
//! The diff is read whole from Forgejo (`.diff`) and kept per PR until its head moves. A file's text at the head is
//! read only when the user first reveals a gap in it, as the donor does, and kept per commit.

use std::collections::HashMap;
use std::sync::Arc;

use actix::prelude::*;
use forgejo_api::Forgejo;
use sqlx::SqlitePool;

use anvil_core::diff_files::{ChangedFile, FileStatus, files_of_unified_diff};
use anvil_core::diff_gaps::{
    GAP_STEP, GapDirection, GapPart, GapReveals, HUNK_SLICE_LIMIT, HUNK_SLICE_SIZE, RowKind,
    SMALL_GAP, after_lines, diff_gaps, hunk_counts, hunk_range, hunk_slices, matches_after,
    parse_patch, reveal_gap, revealed_parts,
};
use anvil_core::host_access::access_message;
use anvil_core::workbench::{ReviewMember, Role};

use crate::actors::{self, AppError};
use crate::host::{self, Secret};
use crate::proto::anvil::v1 as pb;
use crate::queue::{MarkRead, QueueActor, convert};

/// A PR with its diff, at one head commit.
struct Loaded {
    member: ReviewMember,
    files: Vec<ChangedFile>,
}

pub struct PrActor {
    pool: SqlitePool,
    queue: Addr<QueueActor>,
    /// By `owner/name#index`.
    diffs: HashMap<String, Arc<Loaded>>,
    /// After-side lines by (repo, head sha, path).
    afters: HashMap<(String, String, String), Arc<Vec<String>>>,
}

impl PrActor {
    pub fn new(pool: SqlitePool, queue: Addr<QueueActor>) -> Self {
        Self {
            pool,
            queue,
            diffs: HashMap::new(),
            afters: HashMap::new(),
        }
    }
}

impl Actor for PrActor {
    type Context = Context<Self>;
}

fn host_error(repo: &str) -> impl Fn(anvil_core::host_access::HostFailure) -> AppError + '_ {
    move |f| AppError::Host(access_message(&f, Some(repo).filter(|r| !r.is_empty())), f)
}

async fn client(pool: &SqlitePool) -> Result<Forgejo, AppError> {
    let (Some(base), Some(token)) = (
        actors::base(pool).await?,
        actors::get(pool, "forgejo_token").await?,
    ) else {
        return Err(AppError::Precondition(
            "Sign in to Forgejo to open pull requests.".into(),
        ));
    };
    host::client(&base, &Secret(token)).map_err(host_error(""))
}

async fn read_after(
    f: &Forgejo,
    repo: &str,
    path: &str,
    sha: &str,
) -> Result<Arc<Vec<String>>, AppError> {
    let text = host::raw_file(f, repo, path, sha)
        .await
        .map_err(host_error(repo))?;
    Ok(Arc::new(after_lines(&text)))
}

/// The PR as Forgejo has it now. Its diff is read again only when the head moved since `cached`.
async fn load(
    f: &Forgejo,
    repo: &str,
    number: u64,
    cached: Option<Arc<Loaded>>,
) -> Result<Arc<Loaded>, AppError> {
    let member = host::pull(f, repo, number, Role::Watched)
        .await
        .map_err(host_error(repo))?;
    if let Some(c) = cached.filter(|c| c.member.head_sha == member.head_sha) {
        return Ok(Arc::new(Loaded {
            member,
            files: c.files.clone(),
        }));
    }
    let diff = host::pull_diff(f, repo, number)
        .await
        .map_err(host_error(repo))?;
    Ok(Arc::new(Loaded {
        member,
        files: files_of_unified_diff(&diff),
    }))
}

fn file_proto(f: &ChangedFile) -> pb::PrFile {
    pb::PrFile {
        path: f.filename.clone(),
        previous_path: f.previous_filename.clone().unwrap_or_default(),
        status: f.status.as_str().into(),
        additions: f.additions,
        deletions: f.deletions,
        binary: f.binary,
        has_patch: f.patch.is_some(),
        ..Default::default()
    }
}

/// The donor checks each file's patch against the host's counts; Forgejo's diff is never truncated per file, so the
/// PR's totals are the one check left.
fn diff_warning(l: &Loaded) -> String {
    let (adds, dels) = l.files.iter().fold((0u64, 0u64), |(a, d), f| {
        (a + f.additions as u64, d + f.deletions as u64)
    });
    match (l.member.additions, l.member.deletions) {
        (Some(a), Some(d)) if (a, d) != (adds, dels) => format!(
            "Forgejo reports +{a} −{d} for this PR, but its diff shows +{adds} −{dels}. Some changes may be missing."
        ),
        _ => String::new(),
    }
}

fn direction(d: &str) -> GapDirection {
    match d {
        "up" => GapDirection::Up,
        "down" => GapDirection::Down,
        _ => GapDirection::All,
    }
}

/// One file's hunks and gaps, after the clicks. Without `lines`, reveals wait and the patch shows as it is.
pub fn file_parts(
    file: &ChangedFile,
    lines: Option<&[String]>,
    clicks: &[pb::GapReveal],
) -> Vec<pb::DiffPart> {
    let hunks = parse_patch(file.patch.as_deref().unwrap_or_default());
    let parts = match diff_gaps(&hunks, lines.map(|l| l.len() as i64)) {
        Some(gaps) => {
            let reveals =
                clicks
                    .iter()
                    .fold(GapReveals::new(), |r, c| match gaps.get(c.gap as usize) {
                        Some(gap) => {
                            reveal_gap(&r, gap, hunks.len(), direction(&c.direction), GAP_STEP)
                        }
                        None => r,
                    });
            revealed_parts(&hunks, &gaps, &reveals, lines, SMALL_GAP)
        }
        // A patch whose gaps disagree on their sides' lengths reveals nothing: its hunks show as they are.
        None => hunks
            .into_iter()
            .enumerate()
            .map(|(i, hunk)| GapPart::Hunk {
                key: format!("h{i}"),
                hunk,
            })
            .collect(),
    };
    let line = |n: i64| u32::try_from(n).unwrap_or(0);
    parts
        .into_iter()
        .map(|part| {
            let part = match part {
                GapPart::Hunk { key, hunk } => {
                    let range = hunk_range(hunk.old_start, hunk.new_start, &hunk.rows);
                    let counts = hunk_counts(&hunk.rows);
                    let slices =
                        hunk_slices(&key, &hunk, file.status, HUNK_SLICE_LIMIT, HUNK_SLICE_SIZE)
                            .into_iter()
                            .map(|s| pb::DiffSlice {
                                key: s.key,
                                patch: s.patch,
                                unified_rows: s.unified_rows,
                                split_rows: s.split_rows,
                                ..Default::default()
                            })
                            .collect();
                    pb::diff_part::Part::Hunk(Box::new(pb::DiffHunk {
                        key,
                        range_label: range.label,
                        range_spoken: range.spoken,
                        added: counts.added,
                        deleted: counts.deleted,
                        slices,
                        ..Default::default()
                    }))
                }
                GapPart::Gap {
                    gap,
                    start,
                    end,
                    hidden,
                    above,
                    below,
                    ..
                } => pb::diff_part::Part::Gap(Box::new(pb::DiffGapBar {
                    gap: gap.index as u32,
                    start: line(start),
                    end: end.map(line),
                    hidden: hidden.map(line),
                    above,
                    below,
                    ..Default::default()
                })),
            };
            pb::DiffPart {
                part: Some(part),
                ..Default::default()
            }
        })
        .collect()
}

#[derive(Message)]
#[rtype(result = "Result<pb::GetPrResponse, AppError>")]
pub struct GetPr {
    /// `owner/name`
    pub repo: String,
    pub number: u64,
}

impl Handler<GetPr> for PrActor {
    type Result = ResponseActFuture<Self, Result<pb::GetPrResponse, AppError>>;

    fn handle(&mut self, msg: GetPr, _: &mut Context<Self>) -> Self::Result {
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
        let pool = self.pool.clone();
        let job = async move {
            let f = client(&pool).await?;
            load(&f, &msg.repo, msg.number, cached).await
        };
        Box::pin(job.into_actor(self).map(move |loaded, act, _| {
            let loaded = loaded?;
            act.diffs.insert(key, loaded.clone());
            act.queue.do_send(MarkRead {
                url: loaded.member.url.clone(),
            });
            Ok(pb::GetPrResponse {
                pr: convert::<pb::PullRequest>(&loaded.member).into(),
                description: loaded.member.description.clone(),
                files: loaded.files.iter().map(file_proto).collect(),
                diff_warning: diff_warning(&loaded),
                ..Default::default()
            })
        }))
    }
}

#[derive(Message)]
#[rtype(result = "Result<pb::GetFilePartsResponse, AppError>")]
pub struct GetFileParts {
    pub repo: String,
    pub number: u64,
    pub path: String,
    pub reveals: Vec<pb::GapReveal>,
}

impl Handler<GetFileParts> for PrActor {
    type Result = ResponseActFuture<Self, Result<pb::GetFilePartsResponse, AppError>>;

    fn handle(&mut self, msg: GetFileParts, _: &mut Context<Self>) -> Self::Result {
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
        let after = cached.as_ref().and_then(|c| {
            self.afters
                .get(&(
                    msg.repo.clone(),
                    c.member.head_sha.clone(),
                    msg.path.clone(),
                ))
                .cloned()
        });
        let pool = self.pool.clone();
        let GetFileParts {
            repo,
            number,
            path,
            reveals,
        } = msg;
        let wants_text = !reveals.is_empty();
        let job = async move {
            let find = |l: &Loaded| {
                l.files
                    .iter()
                    .find(|f| f.filename == path)
                    .cloned()
                    .ok_or_else(|| {
                        AppError::Invalid(format!("This pull request does not change {path}."))
                    })
            };
            let mut loaded = match cached {
                Some(c) => c,
                None => load(&client(&pool).await?, &repo, number, None).await?,
            };
            let mut file = find(&loaded)?;
            // A deleted file has no text at the head (the donor reads none), and an added file's patch is its whole
            // text: both are known without a read, and neither has unchanged lines to reveal.
            match file.status {
                FileStatus::Deleted => return Ok((loaded, file, Some(Arc::new(Vec::new())), "")),
                FileStatus::Added => {
                    let rows = parse_patch(file.patch.as_deref().unwrap_or_default());
                    let lines = rows
                        .iter()
                        .flat_map(|h| &h.rows)
                        .filter(|r| r.kind != RowKind::Del)
                        .map(|r| r.text.clone())
                        .collect();
                    return Ok((loaded, file, Some(Arc::new(lines)), ""));
                }
                _ => {}
            }
            // Reveals need the file's text at the head; until the first one, the patch is all there is.
            if !wants_text || file.patch.is_none() {
                return Ok((loaded, file, None, ""));
            }
            let f = client(&pool).await?;
            let mut lines = match after {
                Some(l) => l,
                None => read_after(&f, &repo, &path, &loaded.member.head_sha).await?,
            };
            let agrees = |file: &ChangedFile, lines: &[String]| {
                matches_after(
                    &parse_patch(file.patch.as_deref().unwrap_or_default()),
                    lines,
                )
            };
            if !agrees(&file, &lines) {
                // The PR moved since its diff was read: read both again, once.
                loaded = load(&f, &repo, number, None).await?;
                file = find(&loaded)?;
                lines = read_after(&f, &repo, &path, &loaded.member.head_sha).await?;
                if !agrees(&file, &lines) {
                    return Ok((loaded, file, None, "mismatch"));
                }
            }
            Ok::<_, AppError>((loaded, file, Some(lines), ""))
        };
        Box::pin(job.into_actor(self).map(move |result, act, _| {
            let (loaded, file, lines, status) = result?;
            if let Some(lines) = &lines {
                let at = (
                    key.split('#').next().unwrap_or_default().to_owned(),
                    loaded.member.head_sha.clone(),
                    file.filename.clone(),
                );
                act.afters.insert(at, lines.clone());
            }
            act.diffs.insert(key, loaded);
            Ok(pb::GetFilePartsResponse {
                parts: file_parts(&file, lines.as_deref().map(Vec::as_slice), &reveals),
                gap_status: status.into(),
                ..Default::default()
            })
        }))
    }
}
