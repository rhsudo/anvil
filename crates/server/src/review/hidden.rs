//! Everything a PR's diff hides and why, for the list beside "You read X of Y changed lines". Each file that can hide
//! something is asked for as the diff asks for it (`GetFileParts`), so the list names the bars the reader sees.

use futures::StreamExt;

use anvil_core::code::semantic_noise::{NoiseFilter, noise_filter_on};
use anvil_core::code::syntax_scope::syntax_language;
use anvil_core::diff::files::{ChangedFile, FileStatus, is_unchanged_move};
use anvil_core::diff::gaps::{GapHunk, RowKind, parse_patch};
use anvil_core::diff::lock_summary::is_lock_file;

use crate::actors::AppError;
use crate::otp::{CallError, Handle};
use crate::proto::anvil::v1 as pb;
use crate::review::moves::READS_AT_ONCE;
use crate::review::pr::{GetFileParts, GetLoaded, PrActor};

#[derive(Clone, Copy, Debug)]
enum Reason {
    Quiet,
    LockFile,
    ReadBefore,
    Renamed,
}

impl Reason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Quiet => "quiet",
            Self::LockFile => "lock-file",
            Self::ReadBefore => "read-before",
            Self::Renamed => "renamed",
        }
    }
}

/// A lock file with changed lines: one bar until opened. One renamed as it was, or binary, has none to hide.
pub(crate) fn is_lock_change(file: &ChangedFile) -> bool {
    file.patch.is_some() && is_lock_file(&file.filename)
}

/// The lines these hunks cover on each side, from the first to the last.
fn place(hunks: &[GapHunk]) -> pb::HiddenChange {
    let start = hunks.first().map_or((0, 0), |h| (h.old_start, h.new_start));
    let count = |not: RowKind| {
        hunks
            .iter()
            .flat_map(|h| &h.rows)
            .filter(|r| r.kind != not)
            .count() as i64
    };
    let line = |n: i64| u32::try_from(n).unwrap_or(0);
    pb::HiddenChange {
        old_start: line(start.0),
        old_end: line(start.0 + count(RowKind::Add) - 1),
        new_start: line(start.1),
        new_end: line(start.1 + count(RowKind::Del) - 1),
        ..Default::default()
    }
}

fn whole_file(file: &ChangedFile, reason: Reason, label: &str) -> pb::HiddenChange {
    let hunks = parse_patch(file.patch.as_deref().unwrap_or_default());
    pb::HiddenChange {
        path: file.filename.clone(),
        reason: reason.as_str().into(),
        label: label.into(),
        lines: file.additions + file.deletions,
        ..place(hunks.get(..1).unwrap_or_default())
    }
}

/// A hunk that shows as a bar; none for one that shows its lines.
fn hidden_hunk(path: &str, hunk: &pb::DiffHunk) -> Option<pb::HiddenChange> {
    let (reason, label) = match (hunk.noise_label.as_str(), hunk.read_before) {
        ("", false) => return None,
        ("", true) => (Reason::ReadBefore, "Read before"),
        (label, _) => (Reason::Quiet, label),
    };
    // A long hunk comes in slices, one after the other.
    let slices: Vec<_> = hunk
        .slices
        .iter()
        .flat_map(|s| parse_patch(&s.patch))
        .collect();
    Some(pb::HiddenChange {
        path: path.into(),
        reason: reason.as_str().into(),
        label: label.into(),
        key: hunk.key.clone(),
        read_before: hunk.read_before,
        lines: hunk.added + hunk.deleted,
        range_label: hunk.range_label.clone(),
        ..place(&slices)
    })
}

pub(crate) async fn hidden(
    pr: &Handle<PrActor>,
    repo: String,
    number: u64,
    quiet: NoiseFilter,
    came_back: &[String],
) -> Result<Result<pb::GetHiddenResponse, AppError>, CallError> {
    let loaded = pr.send(GetLoaded {
        repo: repo.clone(),
        number,
    });
    let loaded = match loaded.await? {
        Ok(loaded) => loaded,
        Err(e) => return Ok(Err(e)),
    };
    let of_file = async |file: &ChangedFile| -> Vec<pb::HiddenChange> {
        if is_unchanged_move(file) {
            return vec![whole_file(file, Reason::Renamed, "Renamed, unchanged")];
        }
        if file.patch.is_none() {
            return Vec::new();
        }
        if is_lock_change(file) {
            return vec![whole_file(file, Reason::LockFile, "Lock file")];
        }
        let since_read = came_back.contains(&file.filename);
        let can_be_quiet = noise_filter_on(&quiet)
            && matches!(file.status, FileStatus::Modified | FileStatus::Renamed)
            && syntax_language(&file.filename).is_some();
        if !since_read && !can_be_quiet {
            return Vec::new();
        }
        let parts = pr.send(GetFileParts {
            repo: repo.clone(),
            number,
            path: file.filename.clone(),
            reveals: Vec::new(),
            shows: Vec::new(),
            collapsed: Vec::new(),
            structure: true,
            moves: false,
            quiet,
            shown_noise: Vec::new(),
            whole: false,
            commit: None,
            since_read,
        });
        // A file that can't be read hides nothing here: its own diff says what went wrong.
        let Ok(Ok(parts)) = parts.await else {
            return Vec::new();
        };
        if let Some(noise) = parts.noise.as_option().filter(|n| n.all_hidden) {
            return vec![whole_file(file, Reason::Quiet, &noise.label)];
        }
        parts
            .parts
            .iter()
            .filter_map(|p| match &p.part {
                Some(pb::diff_part::Part::Hunk(h)) => hidden_hunk(&file.filename, h),
                _ => None,
            })
            .collect()
    };
    let hidden: Vec<Vec<_>> = futures::stream::iter(loaded.files.iter().map(of_file))
        .buffered(READS_AT_ONCE)
        .collect()
        .await;
    Ok(Ok(pb::GetHiddenResponse {
        changed: loaded.files.iter().map(|f| f.additions + f.deletions).sum(),
        hidden: hidden.into_iter().flatten().collect(),
        ..Default::default()
    }))
}
