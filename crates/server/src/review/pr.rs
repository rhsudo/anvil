//! One pull request: its metadata, its diff split into files, and each file's hunks and context gaps.
//!
//! The diff is read whole from Forgejo (`.diff`) and kept per PR until its head moves. A file's text at the head is
//! read when the user first reveals a gap in it, or when the view asks for the file's code structure, and kept per
//! commit. Structure (breadcrumbs, Show whole function, show scope) parses the head text, and the old side at the
//! merge base when a hunk only deletes, with tree-sitter off the actor's thread.

use anvil_core::pr::forgejo_timeline::PrPhase;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use sqlx::SqlitePool;

use anvil_core::ai::overview::updated_label;
use anvil_core::ai::summary::{SummaryInput, summarize};
use anvil_core::code::import_noise::{FileComparison, ImportsRequest, file_noise_blocks};
use anvil_core::code::intelligence::{CodeIntelligenceSettings, path_enabled};
use anvil_core::code::semantic_noise::NO_NOISE_FILTER;
use anvil_core::code::semantic_noise::{
    NoiseBlock, NoiseFilter, block_key, file_noise, hidden, hunk_noise, noise_label,
};
use anvil_core::code::syntax_contents::{
    SYNTAX_CONTENTS_MAX_CHARACTERS, patch_whole_side, syntax_contents_plan, whole_file_text,
};
use anvil_core::code::syntax_scope::{
    DefinitionReveal, RevealKind, SyntaxDefinition, definitions, syntax_language,
};
use anvil_core::diff::file_kinds::path_file_kinds;
use anvil_core::diff::files::{ChangedFile, FileStatus, files_of_unified_diff};
use anvil_core::diff::gaps::{
    DiffGap, GAP_STEP, GapDirection, GapHunk, GapPart, GapReveals, HUNK_SLICE_LIMIT,
    HUNK_SLICE_SIZE, RowKind, SMALL_GAP, Side, after_lines, diff_gaps, hunk_counts, hunk_range,
    hunk_slices, matches_after, parse_patch, pin_lines, reveal_gap, reveal_span, revealed_parts,
    shown_lines, with_pins,
};
use anvil_core::diff::hunk_scopes::{
    HunkScope, ScopeCrumb, SideDefinitions, definition_noun, hunk_scopes, jump_label,
    provisional_scopes, reveal_label, spoken_chain,
};
use anvil_core::diff::lock_summary::lock_summary;
use anvil_core::diff::quiet_changes::quiet_header;
use anvil_core::diff::safety::always_shown;
use anvil_core::diff::show_scope::{
    SCOPE_CONTEXT_BUDGET, SCOPE_JOIN_LINES, ShownScope, show_scope_plan,
};
use anvil_core::diff::since_read::CantTell;
use anvil_core::host_access::{HostFailure, access_message};
use anvil_core::local::checks::RunState;
use anvil_core::markdown::Links;
use anvil_core::pr::commits::{
    PrCommit, commit_mark, commit_viewed_mark, commits_from_forgejo, selected_commit,
};
use anvil_core::workbench::iso_ms;
use anvil_core::workbench::{ReviewMember, Role};

use crate::actors::{self, AppError};
use crate::forge::job_logs;
use crate::forge::{
    Attempt, Forge, ForgeError, Forges, NoReruns, RepoForge, RerunRefused, forge_for,
};
use crate::local::goals::Goals;
use crate::local::{self, LocalRef};
use crate::otp::{Ctx, GenServer, Handle, HandleCall, INFINITY, Reply};
use crate::proto::anvil::v1 as pb;
use crate::review::fix_check::Fixer;
use crate::review::hidden::is_lock_change;
use crate::review::moves::{self, PrMoves};
use crate::review::queue::{Account, MarkRead, QueueActor, convert};
use crate::review::since::{self, Compared, ComparedFiles, GetSinceRead, Reading, ReviewAt, Since};
use crate::review::viewed::{self, FileOutline, file_outline, symbol_rows, viewed_state};
use crate::{casts, requests};
use anvil_core::code::moved_marks::{MoveMark, move_marks};
use anvil_core::code::moved_symbols_view::moved_line_keys;
use anvil_core::code::symbol_outline::line_key;
use anvil_core::code::tree_symbol_review::{FileMark, file_after_tick, review_stops};
use anvil_core::diff::files::is_unchanged_move;
use anvil_core::diff::token_marks::LineMarks;
use anvil_core::diff::viewed::{content_key, file_mark, symbol_mark};
use anvil_core::pr::checks::{NoRerun, PrCheck, can_rerun, failed, strip_ansi};

/// A PR with its diff, at one head commit.
pub struct Loaded {
    pub(crate) member: ReviewMember,
    /// The commit the diff is taken from: the old side of a file is read here.
    pub(crate) merge_base: String,
    pub(crate) files: Vec<ChangedFile>,
}
impl Loaded {
    /// The two commits the diff is between: a commit's diff and its PR's can end at the same one.
    fn range(&self) -> String {
        format!("{}..{}", self.merge_base, self.member.head_sha)
    }
}

/// (repo, commit sha, path)
type AtCommit = (String, String, String);
type Definitions = Arc<Vec<SyntaxDefinition>>;

pub struct PrActor {
    pub(crate) pool: SqlitePool,
    pub(crate) queue: Handle<QueueActor>,
    pub(crate) forges: Handle<Forges>,
    /// Says when a goal's PR waits for the one it is stacked on.
    pub(crate) goals: Goals,
    /// Has an agent fix a failed check.
    pub(crate) fixer: Fixer,
    /// One local draft is posted to the inbox at a time: a second request for it finds it gone.
    pub(crate) posting: Arc<tokio::sync::Mutex<()>>,
    /// By `owner/name#index`.
    pub(crate) diffs: HashMap<String, Arc<Loaded>>,
    /// After-side lines by (repo, head sha, path).
    afters: HashMap<AtCommit, Arc<Vec<String>>>,
    /// Parsed definitions of a file's text at a commit; none when it would not parse.
    structures: HashMap<AtCommit, Option<Definitions>>,
    /// A file's quiet-change blocks and the marks inside them, by (repo, `Loaded::range`, path); none when it was not
    /// compared (too large).
    noise: HashMap<AtCommit, Option<Arc<FileComparison>>>,
    /// The PR's moves by (repo, head sha, merge base).
    moves: HashMap<AtCommit, Arc<PrMoves>>,
    /// The Summary tab by (PR url, updated at, head sha): a comment moves `updated_at`, a push the head.
    /// Each PR's summary at its head, with its states for the stats recounted on each read.
    summaries: HashMap<AtCommit, Summarized>,
    /// Commits by (repo, PR number, sha), each diffed against its first parent; apart from `diffs`, which holds PRs.
    /// Keyed by PR: an entry was checked against that PR's commits and carries its url (its Viewed marks).
    commits: HashMap<(String, u64, String), Arc<Loaded>>,
    /// The PR's commit list by PR url, with the head it was read at.
    commit_lists: HashMap<String, (String, Arc<Vec<PrCommit>>)>,
    /// By `owner/name#index`: each file against what was read of it, and the reader's last submitted review.
    pub(super) since: HashMap<String, ComparedFiles>,
    pub(super) reviewed: HashMap<String, ReviewAt>,
}

impl PrActor {
    pub fn new(
        pool: SqlitePool,
        queue: Handle<QueueActor>,
        forges: Handle<Forges>,
        goals: Goals,
        fixer: Fixer,
    ) -> Self {
        Self {
            pool,
            queue,
            forges,
            goals,
            fixer,
            posting: Arc::default(),
            diffs: HashMap::new(),
            afters: HashMap::new(),
            structures: HashMap::new(),
            moves: HashMap::new(),
            noise: HashMap::new(),
            summaries: HashMap::new(),
            commits: HashMap::new(),
            commit_lists: HashMap::new(),
            since: HashMap::new(),
            reviewed: HashMap::new(),
        }
    }
}

// The PR server's messages. Every call reads Forgejo or Git, so none has a timeout of its own (`INFINITY`): the
// clients bound the wait. A handler returns `Reply::then`: the read runs off the loop and ends in a step that caches
// the result and makes the reply, run in the server's loop.
pub use crate::review::comments::{Comments, Written};
pub use crate::review::fix_check::AskFix;
pub use crate::review::pr_actions::{PrActions, PrCandidates};

casts!(PrActor, Cast {});

requests!(PrActor, Call {
    GetPr => Result<pb::GetPrResponse, AppError>, timeout = INFINITY;
    GetLoaded => Result<Arc<Loaded>, AppError>, timeout = INFINITY;
    GetFileParts => Result<pb::GetFilePartsResponse, AppError>, timeout = INFINITY;
    SetViewed => Result<pb::SetViewedResponse, AppError>, timeout = INFINITY;
    GetMoves => Result<pb::GetMovesResponse, AppError>, timeout = INFINITY;
    GetSinceRead => Result<pb::GetSinceReadResponse, AppError>, timeout = INFINITY;
    GetSummary => Result<pb::GetSummaryResponse, AppError>, timeout = INFINITY;
    GetCommits => Result<pb::GetCommitsResponse, AppError>, timeout = INFINITY;
    GetCommit => Result<pb::GetCommitResponse, AppError>, timeout = INFINITY;
    GetChecks => Result<pb::GetChecksResponse, AppError>, timeout = INFINITY;
    GetJobLog => Result<pb::GetJobLogResponse, AppError>, timeout = INFINITY;
    RerunCheck => Result<(), AppError>, timeout = INFINITY;
    AskFix => Result<String, AppError>, timeout = INFINITY;
    GetGuideSource => Result<GuideSource, AppError>, timeout = INFINITY;
    Comments => Result<Written, AppError>, timeout = INFINITY;
    PrActions => Result<pb::PrActions, AppError>, timeout = INFINITY;
    PrCandidates => Result<pb::GetPrCandidatesResponse, AppError>, timeout = INFINITY;
});

impl GenServer for PrActor {
    type Args = (SqlitePool, Handle<QueueActor>, Handle<Forges>, Goals, Fixer);
    type Call = Call;
    type Cast = Cast;
    type Info = ();

    /// Starts with nothing cached: a restart reads again what it needs.
    async fn init(
        (pool, queue, forges, goals, fixer): Self::Args,
        _: &Ctx<Self>,
    ) -> Result<Self, String> {
        Ok(Self::new(pool, queue, forges, goals, fixer))
    }
}

/// A forge's failure for the user: the access message for a host failure, the forge's own words for a refusal.
pub(crate) fn host_error(repo: &str) -> impl Fn(ForgeError) -> AppError + '_ {
    move |e| match e {
        ForgeError::Host(f) => {
            AppError::Host(access_message(&f, Some(repo).filter(|r| !r.is_empty())), f)
        }
        ForgeError::Refused(s) => AppError::Precondition(s),
    }
}

/// Where a review's reads come from: a forge's PR, or a local checkout (G14), whose key stands in for `owner/name`.
pub(crate) enum Src {
    Forge(RepoForge),
    Local(LocalRef),
}

/// The source for `repo`: a local review's key reads from Git and needs no sign-in; a Local PR's is the Local forge.
pub(crate) async fn source(forges: &Handle<Forges>, repo: &str) -> Result<Src, AppError> {
    match local::review_key(repo) {
        Some(r) => Ok(Src::Local(r)),
        None => Ok(Src::Forge(forge_for(forges, repo).await?)),
    }
}

/// A file's text at `sha` (for a local review, a commit or a working-tree or index token).
pub(super) async fn read_text(
    f: &Src,
    repo: &str,
    path: &str,
    sha: &str,
) -> Result<String, AppError> {
    match f {
        Src::Forge(f) => f.raw_file(repo, path, sha).await.map_err(host_error(repo)),
        Src::Local(r) => local::read_text(r, path, sha).await,
    }
}

async fn read_after(
    f: &Src,
    repo: &str,
    path: &str,
    sha: &str,
) -> Result<Arc<Vec<String>>, AppError> {
    Ok(Arc::new(after_lines(&read_text(f, repo, path, sha).await?)))
}

/// The review now: a PR as Forgejo has it, or a local checkout as Git has it.
pub(crate) async fn load(
    f: &Src,
    repo: &str,
    number: u64,
    cached: Option<Arc<Loaded>>,
) -> Result<Arc<Loaded>, AppError> {
    match f {
        Src::Forge(f) => load_forge(f, repo, number, cached).await,
        Src::Local(r) => Ok(Arc::new(local::load(r).await?)),
    }
}

/// The PR as its forge has it now. Its diff is read again only when the head moved since `cached`.
pub(crate) async fn load_forge(
    f: &RepoForge,
    repo: &str,
    number: u64,
    cached: Option<Arc<Loaded>>,
) -> Result<Arc<Loaded>, AppError> {
    let (member, merge_base) = f
        .pull_with_base(repo, number, Role::Watched)
        .await
        .map_err(host_error(repo))?;
    if let Some(c) = cached.filter(|c| c.member.head_sha == member.head_sha) {
        return Ok(Arc::new(Loaded {
            member,
            merge_base,
            files: c.files.clone(),
        }));
    }
    let diff = f.pull_diff(repo, number).await.map_err(host_error(repo))?;
    Ok(Arc::new(Loaded {
        member,
        merge_base,
        files: files_of_unified_diff(&diff),
    }))
}

/// The PR's commits at its head, newest first.
async fn commit_list(f: &Src, repo: &str, number: u64) -> Result<Arc<Vec<PrCommit>>, AppError> {
    let f = match f {
        Src::Forge(f) => f,
        Src::Local(r) => return Ok(Arc::new(local::commit_list(r).await?)),
    };
    let raw = f
        .pull_commits(repo, number)
        .await
        .map_err(host_error(repo))?;
    Ok(Arc::new(commits_from_forgejo(&raw)))
}

/// One of the PR's commits as a `Loaded`: its diff against its first parent, read at the commit (`head_sha`) and
/// the parent (`merge_base`; empty for an initial commit). A sha that is not one of the PR's commits is refused.
async fn load_commit(
    f: &Src,
    repo: &str,
    sha: &str,
    member: &ReviewMember,
    list: &[PrCommit],
) -> Result<Arc<Loaded>, AppError> {
    let commit = selected_commit(list, sha).map_err(AppError::Invalid)?;
    let diff = match f {
        Src::Forge(f) => f.commit_diff(repo, sha).await.map_err(host_error(repo))?,
        Src::Local(r) => {
            local::commit_diff(r, sha, commit.parents.first().map(String::as_str)).await?
        }
    };
    Ok(Arc::new(Loaded {
        member: ReviewMember {
            head_sha: sha.to_string(),
            ..member.clone()
        },
        merge_base: commit.parents.first().cloned().unwrap_or_default(),
        files: files_of_unified_diff(&diff),
    }))
}

/// A commit's marks as file marks (`file:<key>`), so `viewed_state` reads them as it reads the PR's.
fn commit_file_marks(
    marks: &std::collections::HashSet<String>,
    sha: &str,
) -> std::collections::HashSet<String> {
    marks
        .iter()
        .filter_map(|m| {
            let [at, key]: [String; 2] = serde_json::from_str(m.strip_prefix("commit:")?).ok()?;
            (at == sha).then(|| file_mark(&key))
        })
        .collect()
}

/// The PR's Viewed marks for the signed-in account; none before sign-in.
pub(super) async fn marks_of(
    queue: &Handle<QueueActor>,
    pool: &SqlitePool,
    pr_url: &str,
) -> Result<(String, std::collections::HashSet<String>), AppError> {
    let account = match pr_url.starts_with("local:") {
        true => local::LOCAL_ACCOUNT.to_string(),
        false => match queue.send(Account).await {
            Ok(Ok(a)) => a,
            _ => return Ok((String::new(), Default::default())),
        },
    };
    let marks = viewed::marks(pool, &account, pr_url).await?;
    Ok((account, marks))
}

/// A file's outline from its parsed sides, if its new side parsed.
fn outline_of(
    file: &ChangedFile,
    structure: &Structure,
    marks: &[MoveMark],
    hidden: &[NoiseBlock],
) -> Option<FileOutline> {
    let after = structure.after.as_deref()?;
    let hunks = parse_patch(file.patch.as_deref().unwrap_or_default());
    file_outline(
        &hunks,
        SideDefinitions {
            after: Some(after.as_slice()),
            before: structure.before.as_deref().map(Vec::as_slice),
        },
        marks,
        hidden,
    )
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
        unchanged_move: is_unchanged_move(f),
        lock_file: is_lock_change(f),
        lock: lock_summary(&f.filename, f.patch.as_deref().unwrap_or_default())
            .map(|s| pb::LockSummary {
                line: s.line,
                risks: s.risks,
                ..Default::default()
            })
            .into(),
        ..Default::default()
    }
}

/// The files as the page lists them, each with its mark. Off the runtime: a lock file's diff can be long.
async fn files_proto(
    loaded: &Arc<Loaded>,
    viewed: impl Fn(&ChangedFile) -> bool + Send + 'static,
) -> Result<Vec<pb::PrFile>, AppError> {
    let loaded = loaded.clone();
    tokio::task::spawn_blocking(move || {
        let file = |f| pb::PrFile {
            viewed: viewed(f),
            ..file_proto(f)
        };
        loaded.files.iter().map(file).collect()
    })
    .await
    .map_err(|e| AppError::Precondition(format!("Listing the files failed: {e}")))
}

/// A diff that lost changes (cut off by the host) has fewer files, or a different net change, than the PR's counts.
/// The line counts themselves may differ with nothing missing: Forgejo counts with `git diff --numstat`, and its
/// `.diff` can line up a moved line differently, which adds one line and deletes one more. Not caught: a cut inside a
/// file that drops as many added lines as deleted ones.
fn diff_warning(l: &Loaded) -> String {
    let (adds, dels) = l.files.iter().fold((0u64, 0u64), |(a, d), f| {
        (a + f.additions as u64, d + f.deletions as u64)
    });
    let files = l.files.len() as u64;
    let who = match l.member.is_local() {
        true => "Git",
        false => "Forgejo",
    };
    if let Some(n) = l.member.changed_file_count
        && n != files
    {
        return format!(
            "{who} reports {n} changed files for this PR, but its diff shows {files}. Some changes may be missing."
        );
    }
    match (l.member.additions, l.member.deletions) {
        (Some(a), Some(d)) if a as i64 - d as i64 != adds as i64 - dels as i64 => format!(
            "{who} reports +{a} −{d} for this PR, but its diff shows +{adds} −{dels}. Some changes may be missing."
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

/// Both sides' definitions of one file, as far as they parsed.
#[derive(Clone, Default)]
pub struct Structure {
    pub after: Option<Definitions>,
    pub before: Option<Definitions>,
}

/// What the reader did to one file's diff, replayed on every request: gap clicks, definitions shown (in order among
/// the clicks), and show-scope definitions collapsed back.
#[derive(Clone, Copy, Default)]
pub struct View<'a> {
    pub clicks: &'a [pb::GapReveal],
    pub shows: &'a [pb::ShowDefinition],
    pub collapsed: &'a [String],
    /// Settings: a short definition around a change shows whole.
    pub show_scope: bool,
    /// The file can show structure: until it is parsed, hunks name their patch header's text.
    pub provisional: bool,
    /// The file's quiet blocks, the reader's filter, and the hunks (keys, or "file") the reader opened anyway.
    pub noise: &'a [NoiseBlock],
    pub filter: NoiseFilter,
    /// What changed inside the file's changed lines.
    pub marks: Option<&'a LineMarks>,
    pub shown_noise: &'a [String],
    /// The file against what the reader read of it, when asked for.
    pub(crate) since: Option<&'a Since>,
}

fn reveal_of(r: &pb::DefinitionReveal) -> DefinitionReveal {
    DefinitionReveal {
        kind: if r.kind == "signature" {
            RevealKind::Signature
        } else {
            RevealKind::Whole
        },
        start: i64::from(r.start),
        end: i64::from(r.end),
    }
}

fn reveal_proto(r: DefinitionReveal) -> pb::DefinitionReveal {
    pb::DefinitionReveal {
        kind: match r.kind {
            RevealKind::Whole => "whole",
            RevealKind::Signature => "signature",
        }
        .into(),
        start: u32::try_from(r.start).unwrap_or(0),
        end: u32::try_from(r.end).unwrap_or(0),
        ..Default::default()
    }
}

fn crumb_proto(c: &ScopeCrumb) -> pb::Crumb {
    pb::Crumb {
        crumb: c.definition.crumb.clone(),
        keyword: c.definition.crumb_keyword.clone().unwrap_or_default(),
        jump_label: if c.provisional {
            c.definition.crumb.clone()
        } else {
            jump_label(&c.definition)
        },
        reveal: c.reveal.map(reveal_proto).into(),
        start: u32::try_from(c.definition.start).unwrap_or(0),
        end: u32::try_from(c.definition.end).unwrap_or(0),
        provisional: c.provisional,
        ..Default::default()
    }
}

/// The hunks with the reader's pins, the gaps between them, and the reveals of the clicks and shows, replayed in
/// order. A signature past the cap pins its lines, which splits a gap: later clicks name gaps after that split.
fn replay(
    base: &[GapHunk],
    lines: Option<&[String]>,
    view: View,
) -> (Vec<GapHunk>, Option<Vec<DiffGap>>, GapReveals) {
    let count = lines.map(|l| l.len() as i64);
    let mut hunks = base.to_vec();
    let mut gaps = diff_gaps(&hunks, count);
    let mut reveals = GapReveals::new();
    let mut pins: Vec<(i64, i64)> = Vec::new();
    for i in 0..=view.clicks.len() {
        for show in view
            .shows
            .iter()
            .filter(|s| (s.after_reveals as usize).min(view.clicks.len()) == i)
        {
            let (Some(g), Some(lines), Some(r)) = (&gaps, lines, show.reveal.as_option()) else {
                continue;
            };
            let r = reveal_of(r);
            if r.kind == RevealKind::Whole {
                reveals = reveal_span(&reveals, g, r.start, r.end);
                continue;
            }
            let (pin, next) = pin_lines(&hunks, g, &reveals, r.start, r.end);
            if let Some(pin) = pin {
                pins.push(pin);
                hunks = with_pins(base, &pins, lines);
                gaps = diff_gaps(&hunks, count);
            }
            reveals = next;
        }
        if let (Some(click), Some(g)) = (view.clicks.get(i), &gaps)
            && let Some(gap) = g.get(click.gap as usize)
        {
            reveals = reveal_gap(
                &reveals,
                gap,
                hunks.len(),
                direction(&click.direction),
                GAP_STEP,
            );
        }
    }
    (hunks, gaps, reveals)
}

/// A whole file as one hunk of context: an unchanged rename the reader asked to see.
fn context_patch(lines: &[String]) -> String {
    let n = lines.len();
    let mut patch = format!("@@ -1,{n} +1,{n} @@\n");
    for line in lines {
        patch.push(' ');
        patch.push_str(line);
        patch.push('\n');
    }
    patch
}

/// A file's quiet changes under the reader's filter, for its header, bar, tree row and the Quiet chip; none when
/// nothing is hidden.
fn noise_proto(
    file: &ChangedFile,
    blocks: &[NoiseBlock],
    filter: &NoiseFilter,
) -> Option<pb::FileNoise> {
    let noise = file_noise(blocks, filter);
    if noise.kinds.is_empty() {
        return None;
    }
    let header = quiet_header(&noise, i64::from(file.additions), i64::from(file.deletions));
    let n = |v: i64| u32::try_from(v).unwrap_or(0);
    let (code_added, code_deleted) = header.code.unwrap_or((0, 0));
    // The donor's TREE_WORDS.
    let word = match header.text.as_str() {
        "Whitespace only" => "Spaces",
        "Formatting only" | "Reformatted" => "Format",
        "Comments only" => "Comments",
        "Imports only" | "Sorted imports only" => "Imports",
        _ => "Quiet",
    };
    Some(pb::FileNoise {
        all_hidden: noise.all,
        label: if noise.all {
            header.text.clone()
        } else {
            noise_label(noise.kinds.iter().copied())
        },
        stat: if noise.all {
            String::new()
        } else {
            header.text
        },
        code_added: n(code_added),
        code_deleted: n(code_deleted),
        changes: u32::try_from(noise.kinds.len()).unwrap_or(0),
        lines: n(noise.added + noise.deleted),
        word: word.into(),
        hidden_lines: n(noise.added + noise.deleted),
        ..Default::default()
    })
}

/// The marks of a hunk's changed lines, as `DiffHunk.token_marks` writes them.
fn token_marks(hunk: &GapHunk, marks: &LineMarks) -> Vec<String> {
    let (mut old, mut new) = (hunk.old_start, hunk.new_start);
    let mut out = Vec::new();
    for row in &hunk.rows {
        let at = match row.kind {
            RowKind::Context => None,
            RowKind::Del => Some((Side::Before, old)),
            RowKind::Add => Some((Side::After, new)),
        };
        old += i64::from(row.kind != RowKind::Add);
        new += i64::from(row.kind != RowKind::Del);
        let Some((side, line)) = at else { continue };
        if let Some(mark) = marks.get(&(side, line)) {
            let spans: Vec<_> = mark.spans.iter().map(|(a, b)| format!("{a}-{b}")).collect();
            let key = line_key(side, line);
            out.push(format!("{key}:{}:{}", mark.length, spans.join(",")));
        }
    }
    out
}

/// One file's hunks and gaps, after the reader's clicks and shows, with each hunk's breadcrumb when `structure` has
/// the file's definitions. Without `lines`, reveals wait and the patch shows as it is.
pub fn file_parts(
    file: &ChangedFile,
    lines: Option<&[String]>,
    structure: Option<&Structure>,
    view: View,
    marks: &[MoveMark],
) -> Vec<pb::DiffPart> {
    let patch = file.patch.as_deref().unwrap_or_default();
    let base = parse_patch(patch);
    let defs = structure.and_then(|s| {
        s.after.as_deref().map(|after| SideDefinitions {
            after: Some(after.as_slice()),
            before: s.before.as_deref().map(Vec::as_slice),
        })
    });
    // Show scope: planned once per revision from the diff before any reveal, so revealing never changes it.
    let plan: Vec<ShownScope> = match (defs, lines, diff_gaps(&base, lines.map(|l| l.len() as i64)))
    {
        (Some(defs), Some(lines), Some(gaps)) if view.show_scope => {
            let parts = revealed_parts(&base, &gaps, &GapReveals::new(), Some(lines), SMALL_GAP);
            show_scope_plan(
                &parts,
                Some(&gaps),
                defs,
                SCOPE_CONTEXT_BUDGET,
                SCOPE_JOIN_LINES,
            )
            .into_iter()
            .filter(|s| !view.collapsed.contains(&s.key))
            .collect()
        }
        _ => Vec::new(),
    };
    let (hunks, gaps, mut reveals) = replay(&base, lines, view);
    let parts = match &gaps {
        Some(gaps) => {
            for scope in &plan {
                for &(start, end) in &scope.spans {
                    reveals = reveal_span(&reveals, gaps, start, end);
                }
            }
            revealed_parts(&hunks, gaps, &reveals, lines, SMALL_GAP)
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
    let scopes: Vec<(String, HunkScope)> = match defs {
        Some(defs) => hunk_scopes(
            &parts,
            Some(gaps.as_deref().unwrap_or_default()),
            defs,
            &shown_lines(&parts).after,
        ),
        None if view.provisional => provisional_scopes(&parts, Some(patch)),
        None => Vec::new(),
    };
    let mut notes = moves::hunk_notes(&parts, marks);
    let kinds: HashMap<String, _> = view
        .noise
        .iter()
        .map(|b| (block_key(b.old_start, b.new_start), b.kind))
        .collect();
    let shown: HashSet<String> = always_shown(&file.filename, &base)
        .into_iter()
        .map(|(side, n)| line_key(side, n))
        .collect();
    let mut moved = moved_line_keys(marks);
    moved.retain(|key| !shown.contains(key));
    let (since_here, _) = view
        .since
        .map(|s| since::split(file, s))
        .unwrap_or_default();
    let name = file.filename.rsplit('/').next().unwrap_or(&file.filename);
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
                    let scope = scopes.iter().find(|(k, _)| *k == key).map(|(_, s)| s);
                    let move_notes = notes.remove(&key).unwrap_or_default();
                    // Quiet: a hunk of only hidden changes is a bar until opened; else its hidden lines dim.
                    let quiet = hunk_noise(&hunk, &kinds, &view.filter);
                    let opened = |k: &str| view.shown_noise.iter().any(|s| s == k);
                    let bar = quiet.hidden && !opened(&key) && !opened("file");
                    let quiet_lines = quiet
                        .lines
                        .iter()
                        .map(|&(side, n)| {
                            format!("{}{n}", if side == Side::After { 'a' } else { 'b' })
                        })
                        .collect();
                    // The innermost definition of the chain that show scope shows whole, so the hunk can collapse it.
                    let shown = scope.and_then(|s| {
                        s.chain.iter().rev().find_map(|c| {
                            plan.iter().find(|p| {
                                p.definition.start == c.definition.start
                                    && p.definition.end == c.definition.end
                            })
                        })
                    });
                    let (read_before, taken_back) =
                        since::hunk_since(view.since, &since_here, &hunk);
                    pb::diff_part::Part::Hunk(Box::new(pb::DiffHunk {
                        read_before,
                        taken_back,
                        key,
                        range_label: range.label,
                        range_spoken: range.spoken,
                        added: counts.added,
                        deleted: counts.deleted,
                        slices,
                        crumbs: scope
                            .map_or(Vec::new(), |s| s.chain.iter().map(crumb_proto).collect()),
                        crumbs_spoken: scope
                            .filter(|s| !s.chain.is_empty())
                            .map(|s| spoken_chain(name, &s.chain))
                            .unwrap_or_default(),
                        reveal: scope.and_then(|s| s.reveal).map(reveal_proto).into(),
                        reveal_label: scope
                            .filter(|s| s.reveal.is_some())
                            .map(|s| reveal_label(&s.definition, s.reveal))
                            .unwrap_or_default(),
                        scope_key: shown.map(|p| p.key.clone()).unwrap_or_default(),
                        collapse_label: shown
                            .map(|p| format!("Collapse {}", definition_noun(p.definition.kind)))
                            .unwrap_or_default(),
                        moved_lines: moved.clone(),
                        move_notes,
                        noise_label: if bar {
                            noise_label(quiet.kinds)
                        } else {
                            String::new()
                        },
                        noise_lines: if bar {
                            // Opening the bar shows the whole hunk, context too (the donor's `rows`).
                            line(hunk.rows.len() as i64)
                        } else {
                            0
                        },
                        quiet_lines,
                        token_marks: view
                            .marks
                            .map(|marks| token_marks(&hunk, marks))
                            .unwrap_or_default(),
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

/// Whether a file can show structure, and which sides need reading: the after side, plus the old side when `both`.
/// None for a file without a grammar, with its language off, an image, a generated file, or one too large. A side
/// the patch holds whole needs no read.
fn structure_wanted(file: &ChangedFile, settings: &CodeIntelligenceSettings) -> Option<bool> {
    let allowed = |p: &str| path_enabled(settings, p);
    if let Some(plan) = syntax_contents_plan(file, allowed) {
        return Some(plan.both);
    }
    let side = patch_whole_side(file)?;
    let path = match side {
        Side::Before => file.previous_filename.as_deref().unwrap_or(&file.filename),
        Side::After => file.filename.as_str(),
    };
    (allowed(path) && !path_file_kinds(&file.filename).generated.value).then_some(false)
}

fn text_of(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

/// A file's definitions, parsed on a blocking thread. None when it has no grammar or is too large.
async fn parse(path: &str, text: String) -> Option<Definitions> {
    let language = syntax_language(path)?;
    if text.len() > SYNTAX_CONTENTS_MAX_CHARACTERS {
        return None;
    }
    tokio::task::spawn_blocking(move || {
        definitions(language, &text).map(|r| Arc::new(r.definitions))
    })
    .await
    .ok()
    .flatten()
}

pub struct GetPr {
    /// `owner/name`
    pub repo: String,
    pub number: u64,
}

/// A PR merged in the last 7 days: CI on the branch it merged into, when that is failing or still running.
// shortcut: a failed read shows no line rather than an error; the Overview's sync reads the same branch.
async fn merged_base_ci(
    f: &RepoForge,
    pool: &SqlitePool,
    repo: &str,
    number: u64,
) -> Option<pb::BaseCi> {
    use anvil_core::pr::base_ci::{BASE_CI_WINDOW_MS, base_ci_of};
    repo.split_once('/')?;
    let merge = f.merged(repo, number).await.ok()??;
    if now_ms() - merge.merged_at > BASE_CI_WINDOW_MS {
        return None;
    }
    let head = f.branch_head(repo, &merge.member.base_branch).await.ok()?;
    let combined = f.combined_status_json(repo, &head).await.ok()?;
    let base = actors::base(pool).await.ok().flatten().unwrap_or_default();
    let ci = base_ci_of(&merge, &head, &combined, &base);
    (ci.state != "success").then(|| pb::BaseCi {
        branch: ci.branch,
        head_sha: ci.head_sha,
        state: ci.state,
        failing_url: ci.failing_url,
        head_is_merge: ci.head_is_merge,
        ..Default::default()
    })
}

/// The PR as its diffs show it: read once, for `hidden`.
pub struct GetLoaded {
    pub repo: String,
    pub number: u64,
}

pub struct GetFileParts {
    pub repo: String,
    pub number: u64,
    pub path: String,
    pub reveals: Vec<pb::GapReveal>,
    pub shows: Vec<pb::ShowDefinition>,
    pub collapsed: Vec<String>,
    pub structure: bool,
    /// Include the file's moves (the PR's are matched by `GetMoves`).
    pub moves: bool,
    /// The quiet changes the reader hides, and the hunks (or "file") opened anyway.
    pub quiet: NoiseFilter,
    pub shown_noise: Vec<String>,
    /// A renamed file with its contents unchanged: show it whole.
    pub whole: bool,
    /// One of the PR's commits (full sha): the file in that commit's diff. Quiet and moves are off.
    pub commit: Option<String>,
    /// Compare it with what the reader last read of it. Not with `commit`.
    pub since_read: bool,
}

/// What a request worked out off the actor: the PR, the file, its after lines, its structure, and what to cache.
struct Read {
    loaded: Arc<Loaded>,
    file: ChangedFile,
    lines: Option<Arc<Vec<String>>>,
    status: &'static str,
    settings: CodeIntelligenceSettings,
    wanted: bool,
    structure: Option<Structure>,
    parsed: Vec<(AtCommit, Option<Definitions>)>,
    outline: Option<FileOutline>,
    viewed: Option<pb::ViewedState>,
    marks: Vec<MoveMark>,
    noise: Option<Arc<FileComparison>>,
    /// The comparison made by this request, to cache.
    classified: Option<Option<Arc<FileComparison>>>,
    since: Option<Since>,
    /// The comparison and the review read by this request, to cache.
    compared: Option<Compared>,
    reviewed: Option<ReviewAt>,
}

pub struct SetViewed {
    pub repo: String,
    pub number: u64,
    pub paths: Vec<String>,
    /// Symbols of the one file in `paths`; empty: the files themselves.
    pub ids: Vec<String>,
    pub viewed: bool,
    /// Files of this commit (full sha): commit marks, apart from the PR's.
    pub commit: Option<String>,
}

pub struct GetMoves {
    pub repo: String,
    pub number: u64,
}

pub struct GetSummary {
    pub repo: String,
    pub number: u64,
}

impl PrActor {
    /// The commit's `Loaded` (cached, or read and validated against the PR's commits) and the PR's current list.
    fn commit_job(
        &self,
        repo: &str,
        number: u64,
        sha: &str,
    ) -> impl std::future::Future<Output = Result<Arc<Loaded>, AppError>> + 'static {
        let cached = self
            .commits
            .get(&(repo.to_string(), number, sha.to_string()))
            .cloned();
        let pr = self.diffs.get(&format!("{repo}#{number}")).cloned();
        let (forges, repo, sha) = (self.forges.clone(), repo.to_string(), sha.to_string());
        async move {
            if let Some(c) = cached {
                return Ok(c);
            }
            let f = source(&forges, &repo).await?;
            let pr = match pr {
                Some(p) => p,
                None => load(&f, &repo, number, None).await?,
            };
            let list = commit_list(&f, &repo, number).await?;
            load_commit(&f, &repo, &sha, &pr.member, &list).await
        }
    }
}

pub struct GetCommits {
    pub repo: String,
    pub number: u64,
}

pub struct GetCommit {
    pub repo: String,
    pub number: u64,
    pub sha: String,
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn check_proto(c: &PrCheck, rerun: Result<(), NoRerun>, now: i64) -> pb::PrCheck {
    use anvil_core::pr::checks::{check_duration, check_group, check_label};
    let run = c.run.clone().unwrap_or_default();
    pb::PrCheck {
        id: c.id.clone(),
        kind: c.kind.clone(),
        name: c.name.clone(),
        workflow: c.workflow.clone(),
        group: check_group(&c.status, c.conclusion.as_deref())
            .as_str()
            .into(),
        label: check_label(&c.status, c.conclusion.as_deref()).into(),
        description: c.description.clone(),
        url: c.url.clone(),
        job_id: c.job_id,
        attempt: c.attempt,
        run_title: run.title,
        run_number: run.number,
        event: run.event,
        duration: check_duration(
            &c.status,
            c.started_at.as_deref(),
            c.completed_at.as_deref(),
            now,
        ),
        started_at: c.started_at.clone().unwrap_or_default(),
        can_rerun: rerun.is_ok(),
        no_rerun: rerun.err().map_or_else(String::new, |no| no.why().into()),
        steps: c
            .steps
            .iter()
            .map(|s| pb::CheckStep {
                name: s.name.clone(),
                number: s.number,
                group: check_group(&s.status, s.conclusion.as_deref())
                    .as_str()
                    .into(),
                label: check_label(&s.status, s.conclusion.as_deref()).into(),
                duration: check_duration(
                    &s.status,
                    s.started_at.as_deref(),
                    s.completed_at.as_deref(),
                    now,
                ),
                started_at: s.started_at.clone().unwrap_or_default(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

pub struct GetChecks {
    pub repo: String,
    pub number: u64,
    /// A commit to read instead of the PR's head (an agent's branch with no PR yet); empty: the PR's head.
    pub sha: String,
}

/// Runs a failed job of the PR's head (or of `sha`) again.
pub struct RerunCheck {
    pub repo: String,
    pub number: u64,
    pub sha: String,
    pub job_id: i64,
}

/// Why the forge refused to run a job again, when it would refuse the next time too. A lost connection, a token to
/// enter again or a server's error says nothing about the job.
fn refused_for_good(e: &ForgeError, repo: &str) -> Option<String> {
    match e {
        ForgeError::Host(HostFailure::NotFound) => Some(
            "This Forgejo can't run this job again: it has no such call, or no longer has the job."
                .into(),
        ),
        ForgeError::Host(HostFailure::Forbidden { .. }) => Some(format!(
            "Forgejo didn't let your account run this job again: that takes write access to {repo}, and a token that has it."
        )),
        ForgeError::Host(HostFailure::Other(s @ (400 | 405 | 409 | 422))) => {
            Some(format!("Forgejo refused to run this job again ({s})."))
        }
        ForgeError::Host(_) => None,
        ForgeError::Refused(why) => Some(why.clone()),
    }
}

/// How often `wait_checks` reads the checks again.
const CI_POLL: Duration = Duration::from_secs(5);
/// How long `wait_checks` waits for a run to be listed before saying there is none.
const NO_RUN_GRACE: Duration = Duration::from_secs(20);
/// How long `wait_checks` waits for a run to end before answering with it still running.
const WAIT_AT_MOST: Duration = Duration::from_secs(60 * 60);

/// The checks at `sha` (or the PR's head) once none runs: with `wait`, read again until every check ended and no
/// local run is live, no run came within the grace (`gave_up` says so), or an hour passed. Without `wait`, read once.
pub async fn wait_checks(
    pr: &Handle<PrActor>,
    msg: GetChecks,
    wait: bool,
) -> Result<(pb::GetChecksResponse, &'static str), AppError> {
    let began = std::time::Instant::now();
    loop {
        let got = pr
            .send(GetChecks {
                repo: msg.repo.clone(),
                number: msg.number,
                sha: msg.sha.clone(),
            })
            .await
            .map_err(|e| AppError::Precondition(format!("Anvil's PR server: {e:?}")))??;
        let live = run_live(&got);
        if !wait || (!got.checks.is_empty() && got.running == 0 && !live) {
            return Ok((got, ""));
        }
        // A run is listed as soon as Forgejo takes the push; none by then means none is coming (a branch with no PR,
        // a commit never pushed).
        if got.checks.is_empty() && !live && began.elapsed() >= NO_RUN_GRACE {
            return Ok((got, "No CI run for this commit: nothing to wait for.\n"));
        }
        if began.elapsed() >= WAIT_AT_MOST {
            return Ok((
                got,
                "Still running after 60 min: call again to keep waiting.\n",
            ));
        }
        tokio::time::sleep(CI_POLL).await;
    }
}

pub struct GetJobLog {
    pub repo: String,
    pub number: u64,
    pub job_id: i64,
    /// 0: the job's latest attempt.
    pub attempt: u32,
    /// The job is known to be one of the PR's (a stream checked it on its first read).
    pub checked: bool,
    /// Steps not to read again while the job runs: the stream has their whole log.
    pub skip: Vec<u32>,
    /// The job must be a run of this commit instead of the PR's head; empty: the PR's head.
    pub sha: String,
}

/// A log as the page shows it: by step when it is split, else whole; ANSI codes stripped.
fn log_response(log: &job_logs::Log, stored: bool, attempt: u32) -> pb::GetJobLogResponse {
    let steps: Vec<pb::StepLog> = log
        .parts()
        .iter()
        .enumerate()
        .map(|(i, part)| pb::StepLog {
            number: i as u32,
            text: strip_ansi(part),
            done: true,
            ..Default::default()
        })
        .collect();
    pb::GetJobLogResponse {
        attempt,
        bytes: log.text.len() as u64,
        text: if steps.is_empty() {
            strip_ansi(&String::from_utf8_lossy(&log.text))
        } else {
            String::new()
        },
        steps,
        stored,
        ..Default::default()
    }
}

fn finished(status: &str) -> bool {
    matches!(status, "success" | "failure" | "cancelled" | "skipped")
}

/// What a guide is written from: the PR at its head, its files, and each file's noise blocks (classified as Changes
/// classifies them; none for a file that cannot be).
pub struct GuideSource {
    pub url: String,
    pub title: String,
    pub description: String,
    pub head_branch: String,
    /// The branch the PR merges into; for a local review, the base in words ("origin/main").
    pub base_branch: String,
    pub head_sha: String,
    pub links: Links,
    /// The files that may be sent to pi (`local::sendable`), whatever the source.
    pub files: Vec<ChangedFile>,
    /// The files that may not (they look like secrets, or could not be checked), with why.
    pub withheld: Vec<(String, String)>,
    pub noise: HashMap<String, Arc<FileComparison>>,
}

pub struct GetGuideSource {
    pub repo: String,
    pub number: u64,
    /// Classify noise (a guide with noise reduction off skips reading the files).
    pub noise: bool,
}

/// Files read at once while classifying a PR's noise.
const GUIDE_READS: usize = 8;

impl PrActor {
    /// Ticks files of one commit. Its last file marked marks the commit; any untick unmarks it. The PR's own marks
    /// are never touched (the donor's "Viewed progress is for this comparison").
    fn set_commit_viewed(&mut self, msg: SetViewed, sha: String) -> Reply<Self, SetViewed> {
        let load = self.commit_job(&msg.repo, msg.number, &sha);
        let (pool, queue) = (self.pool.clone(), self.queue.clone());
        let (repo, number, cache_sha) = (msg.repo.clone(), msg.number, sha.clone());
        let job = async move {
            if !msg.ids.is_empty() {
                return Err(AppError::Invalid(
                    "A commit's files are ticked whole, not by symbol.".into(),
                ));
            }
            let loaded = load.await?;
            let (account, mut marks) = marks_of(&queue, &pool, &loaded.member.url).await?;
            if account.is_empty() {
                return Err(AppError::Precondition(
                    "Sign in to mark files viewed.".into(),
                ));
            }
            let (mut add, mut remove) = (Vec::new(), Vec::new());
            for path in &msg.paths {
                let file = loaded
                    .files
                    .iter()
                    .find(|f| &f.filename == path)
                    .ok_or_else(|| {
                        AppError::Invalid(format!("This commit does not change {path}."))
                    })?;
                let mark = commit_mark(&sha, &content_key(file));
                if msg.viewed {
                    add.push(mark)
                } else {
                    remove.push(mark)
                }
            }
            for m in &remove {
                marks.remove(m);
            }
            marks.extend(add.iter().cloned());
            let all = !loaded.files.is_empty()
                && loaded
                    .files
                    .iter()
                    .all(|f| marks.contains(&commit_mark(&sha, &content_key(f))));
            if all {
                add.push(commit_viewed_mark(&sha))
            } else {
                remove.push(commit_viewed_mark(&sha))
            }
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64);
            // The reader saw that commit's change only: the file as the PR has it isn't read.
            let none = Reading::default();
            viewed::write(
                &pool,
                &account,
                &loaded.member.url,
                &add,
                &remove,
                &none,
                at,
            )
            .await?;
            let marks = commit_file_marks(&marks, &sha);
            let files = msg
                .paths
                .iter()
                .filter_map(|p| loaded.files.iter().find(|f| &f.filename == p))
                .map(|f| viewed_state(&f.filename, &content_key(f), None, &marks))
                .collect();
            Ok((
                loaded,
                pb::SetViewedResponse {
                    files,
                    ..Default::default()
                },
            ))
        };

        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let (loaded, response) = result?;
                act.commits.insert((repo, number, cache_sha), loaded);
                Ok(response)
            }
        })
    }
}

impl HandleCall<GetPr> for PrActor {
    async fn handle_call(&mut self, msg: GetPr, _: &Ctx<Self>) -> Reply<Self, GetPr> {
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
        let pool = self.pool.clone();
        let forges = self.forges.clone();
        let queue = self.queue.clone();
        let job = async move {
            let f = source(&forges, &msg.repo).await?;
            let loaded = load(&f, &msg.repo, msg.number, cached).await?;
            let (_, marks) = marks_of(&queue, &pool, &loaded.member.url).await?;
            let base_ci = match (&f, loaded.member.merged) {
                (Src::Forge(f), true) => merged_base_ci(f, &pool, &msg.repo, msg.number).await,
                _ => None,
            };
            let files = files_proto(&loaded, move |f| {
                marks.contains(&file_mark(&content_key(f)))
            })
            .await?;
            Ok::<_, AppError>((loaded, files, base_ci))
        };

        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let (loaded, files, base_ci) = result?;
                act.diffs.insert(key, loaded.clone());
                // The queue is restarting: the PR stays unread until the next open.
                if let Err(e) = act.queue.cast(MarkRead {
                    url: loaded.member.url.clone(),
                }) {
                    eprintln!("anvil: marking {} read failed: {e}", loaded.member.url);
                }
                Ok(pb::GetPrResponse {
                    pr: convert::<pb::PullRequest>(&loaded.member).into(),
                    description: loaded.member.description.clone(),
                    files,
                    diff_warning: diff_warning(&loaded),
                    base_ci: base_ci.into(),
                    updated: iso_ms(&loaded.member.updated_at)
                        .map(|u| updated_label(u, now_ms()))
                        .unwrap_or_default(),
                    ..Default::default()
                })
            }
        })
    }
}

impl HandleCall<GetLoaded> for PrActor {
    async fn handle_call(&mut self, msg: GetLoaded, _: &Ctx<Self>) -> Reply<Self, GetLoaded> {
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
        let forges = self.forges.clone();
        Reply::then(async move {
            let result = match cached {
                Some(c) => Ok(c),
                None => match source(&forges, &msg.repo).await {
                    Ok(f) => load(&f, &msg.repo, msg.number, None).await,
                    Err(e) => Err(e),
                },
            };
            move |act: &mut PrActor| {
                if let Ok(loaded) = &result {
                    act.diffs.insert(key, loaded.clone());
                }
                result
            }
        })
    }
}

impl HandleCall<GetFileParts> for PrActor {
    async fn handle_call(&mut self, msg: GetFileParts, _: &Ctx<Self>) -> Reply<Self, GetFileParts> {
        let key = format!("{}#{}", msg.repo, msg.number);
        let pr_cached = self.diffs.get(&key).cloned();
        let cached = match &msg.commit {
            Some(sha) => self
                .commits
                .get(&(msg.repo.clone(), msg.number, sha.clone()))
                .cloned(),
            None => pr_cached.clone(),
        };
        let at = |sha: &str, path: &str| (msg.repo.clone(), sha.to_owned(), path.to_owned());
        let after = cached
            .as_ref()
            .and_then(|c| self.afters.get(&at(&c.member.head_sha, &msg.path)).cloned());
        // Parsed sides at the PR's current commits, if any; a moved head misses and parses again.
        let known: HashMap<AtCommit, Option<Definitions>> = cached
            .as_ref()
            .map(|c| {
                self.structures
                    .iter()
                    .filter(|((r, sha, _), _)| {
                        *r == msg.repo && (*sha == c.member.head_sha || *sha == c.merge_base)
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        // The file's comparison and the PR's moves at every commit known, picked in the job by the commit it reads: a
        // reload there (the PR moved) must not use the old head's.
        let noise_at: HashMap<String, Option<Arc<FileComparison>>> = self
            .noise
            .iter()
            .filter(|((r, _, p), _)| *r == msg.repo && *p == msg.path)
            .map(|((_, range, _), v)| (range.clone(), v.clone()))
            .collect();
        let moves_at: HashMap<(String, String), Arc<PrMoves>> = self
            .moves
            .iter()
            .filter(|((r, _, _), _)| *r == msg.repo)
            .map(|((_, head, base), v)| ((head.clone(), base.clone()), v.clone()))
            .collect();
        let pool = self.pool.clone();
        let forges = self.forges.clone();
        let queue = self.queue.clone();
        let GetFileParts {
            repo,
            number,
            path,
            reveals,
            shows,
            collapsed,
            structure,
            moves: with_moves,
            quiet,
            shown_noise,
            whole,
            commit,
            since_read,
        } = msg;
        // A commit is read as the donor's commit mode: no Quiet, no moves (they are matched across the whole PR).
        let (with_moves, quiet) = match commit {
            Some(_) => (false, NO_NOISE_FILTER),
            None => (with_moves, quiet),
        };
        let wants_reveal = !reveals.is_empty() || !shows.is_empty();
        let caching = commit.clone();
        let since_read = since_read && commit.is_none();
        let compared = self.since.get(&key).and_then(|s| s.get(&path)).cloned();
        let since_sources = self.since_sources(&key);
        let job = async move {
            let find = |l: &Loaded| {
                l.files
                    .iter()
                    .find(|f| f.filename == path)
                    .cloned()
                    .ok_or_else(|| {
                        AppError::Invalid(match &commit {
                            Some(_) => format!("This commit does not change {path}."),
                            None => format!("This pull request does not change {path}."),
                        })
                    })
            };
            let mut loaded = match (cached, &commit) {
                (Some(c), _) => c,
                (None, None) => load(&source(&forges, &repo).await?, &repo, number, None).await?,
                (None, Some(sha)) => {
                    let f = source(&forges, &repo).await?;
                    let pr = match pr_cached {
                        Some(c) => c,
                        None => load(&f, &repo, number, None).await?,
                    };
                    let list = commit_list(&f, &repo, number).await?;
                    load_commit(&f, &repo, sha, &pr.member, &list).await?
                }
            };
            let mut file = find(&loaded)?;
            if whole && is_unchanged_move(&file) {
                let f = source(&forges, &repo).await?;
                let lines = read_after(&f, &repo, &path, &loaded.member.head_sha).await?;
                file.patch = Some(context_patch(&lines));
            }
            let settings = actors::code_intelligence(&pool).await?;
            let both = structure_wanted(&file, &settings);
            let wanted = both.is_some();
            let parse_now = structure && wanted;
            // A deleted file has no text at the head (the donor reads none), and an added file's patch is its whole
            // text: both are known without a read, and neither has unchanged lines to reveal.
            let (lines, status): (Option<Arc<Vec<String>>>, &'static str) = match file.status {
                FileStatus::Deleted => (Some(Arc::new(Vec::new())), ""),
                FileStatus::Added => {
                    let rows = parse_patch(file.patch.as_deref().unwrap_or_default());
                    let lines = rows
                        .iter()
                        .flat_map(|h| &h.rows)
                        .filter(|r| r.kind != RowKind::Del)
                        .map(|r| r.text.clone())
                        .collect();
                    (Some(Arc::new(lines)), "")
                }
                // Until the first reveal or structure request, the patch is all there is.
                _ if !(wants_reveal || parse_now) || file.patch.is_none() => (None, ""),
                _ => {
                    let f = source(&forges, &repo).await?;
                    let read =
                        async |loaded: &Loaded,
                               file: &ChangedFile,
                               cached: Option<Arc<Vec<String>>>| {
                            let lines = match cached {
                                Some(l) => l,
                                None => {
                                    read_after(&f, &repo, &path, &loaded.member.head_sha).await?
                                }
                            };
                            let agrees = matches_after(
                                &parse_patch(file.patch.as_deref().unwrap_or_default()),
                                &lines,
                            );
                            Ok::<_, AppError>((lines, agrees))
                        };
                    match read(&loaded, &file, after).await {
                        Ok((lines, true)) => (Some(lines), ""),
                        // A commit never moves: its diff and its text disagree for good.
                        Ok((_, false)) if commit.is_some() => (None, "mismatch"),
                        Ok((_, false)) => {
                            // The PR moved since its diff was read: read both again, once.
                            loaded = load(&f, &repo, number, None).await?;
                            file = find(&loaded)?;
                            match read(&loaded, &file, None).await? {
                                (lines, true) => (Some(lines), ""),
                                (_, false) => (None, "mismatch"),
                            }
                        }
                        // Structure alone is not worth an error: the hunks keep their provisional crumbs.
                        Err(_) if !wants_reveal => (None, ""),
                        Err(e) => return Err(e),
                    }
                }
            };
            let mut parsed = Vec::new();
            let structure = match (parse_now, &lines) {
                (true, Some(after)) => {
                    let mut side = async |sha: &str,
                                          path: &str,
                                          text: Option<String>|
                           -> Option<Definitions> {
                        let k: AtCommit = (repo.clone(), sha.to_owned(), path.to_owned());
                        if let Some(d) = known.get(&k) {
                            return d.clone();
                        }
                        let text = match text {
                            Some(t) => t,
                            None => {
                                let f = source(&forges, &repo).await.ok()?;
                                read_text(&f, &repo, path, sha).await.ok()?
                            }
                        };
                        let d = parse(path, text).await;
                        parsed.push((k, d.clone()));
                        d
                    };
                    let old_path = file
                        .previous_filename
                        .clone()
                        .unwrap_or_else(|| file.filename.clone());
                    let patch = file.patch.clone().unwrap_or_default();
                    let head = loaded.member.head_sha.clone();
                    let merge_base = loaded.merge_base.clone();
                    let after_defs = if file.status == FileStatus::Deleted {
                        Some(Arc::new(Vec::new()))
                    } else {
                        side(&head, &file.filename, Some(text_of(after))).await
                    };
                    let before_defs = if file.status == FileStatus::Deleted {
                        side(
                            &merge_base,
                            &old_path,
                            whole_file_text(&patch, Side::Before),
                        )
                        .await
                    } else if both == Some(true) {
                        side(&merge_base, &old_path, None).await
                    } else {
                        None
                    };
                    Some(Structure {
                        after: after_defs,
                        before: before_defs,
                    })
                }
                _ => None,
            };
            // With structure: the file's changed symbols and what the reader has marked in it.
            let pr_moves =
                moves_at.get(&(loaded.member.head_sha.clone(), loaded.merge_base.clone()));
            let known_noise = noise_at.get(&loaded.range()).cloned();
            let marks = match (with_moves, pr_moves) {
                (true, Some(m)) => move_marks(&m.moves, &file.filename),
                _ => Vec::new(),
            };
            // Quiet changes and the marks inside lines: the file compared once per head, from its new side.
            let mut classified = None;
            let noise = match (known_noise, &lines, syntax_language(&file.filename)) {
                (Some(known), _, _) => known,
                (None, Some(after), Some(language))
                    if matches!(file.status, FileStatus::Modified | FileStatus::Renamed)
                        && file.patch.is_some() =>
                {
                    let (text, hunks) = (
                        text_of(after),
                        parse_patch(file.patch.as_deref().unwrap_or_default()),
                    );
                    let name = file.filename.clone();
                    let blocks = tokio::task::spawn_blocking(move || {
                        let imports = ImportsRequest {
                            path: &name,
                            patch: &hunks,
                            before: None,
                        };
                        file_noise_blocks(language, &text, &hunks, Some(imports)).map(Arc::new)
                    })
                    .await
                    .ok()
                    .flatten();
                    classified = Some(blocks.clone());
                    blocks
                }
                _ => None,
            };
            let hidden_blocks: Vec<NoiseBlock> = noise
                .iter()
                .flat_map(|c| &c.blocks)
                .filter(|b| hidden(Some(b.kind), &quiet))
                .cloned()
                .collect();
            let outline = structure
                .as_ref()
                .and_then(|s| outline_of(&file, s, &marks, &hidden_blocks));
            let viewed = match &structure {
                Some(_) => {
                    let (_, marks) = marks_of(&queue, &pool, &loaded.member.url).await?;
                    let marks = match &commit {
                        Some(sha) => commit_file_marks(&marks, sha),
                        None => marks,
                    };
                    Some(viewed_state(
                        &file.filename,
                        &content_key(&file),
                        outline.as_ref(),
                        &marks,
                    ))
                }
                None => None,
            };
            // The diff shows whatever becomes of the comparison: a read that failed is a reason.
            let (mut since, mut newly, mut reviewed) = (None, None, None);
            if since_read {
                let f = source(&forges, &repo).await?;
                match since::read_state(&since_sources, &f, &repo, number, &loaded).await {
                    Ok((state, review)) => {
                        let (s, keep) =
                            since::since_of(&f, &repo, &loaded, &file, &state, compared.as_ref())
                                .await;
                        (since, newly, reviewed) = (Some(s), keep, review);
                    }
                    Err(_) => since = Some(Since::NotKnown(CantTell::Unreadable)),
                }
            }
            Ok::<_, AppError>(Read {
                since,
                compared: newly,
                reviewed,
                loaded,
                file,
                lines,
                status,
                settings,
                wanted,
                structure,
                parsed,
                outline,
                viewed,
                marks,
                noise,
                classified,
            })
        };

        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let r = result?;
                let repo = key.split('#').next().unwrap_or_default().to_owned();
                if let Some(lines) = &r.lines
                    && matches!(r.file.status, FileStatus::Modified | FileStatus::Renamed)
                {
                    act.afters.insert(
                        (
                            repo,
                            r.loaded.member.head_sha.clone(),
                            r.file.filename.clone(),
                        ),
                        lines.clone(),
                    );
                }
                act.structures.extend(r.parsed);
                act.keep_since(
                    &key,
                    r.reviewed,
                    r.compared.map(|c| (r.file.filename.clone(), c)),
                );
                if let Some(blocks) = r.classified {
                    act.noise.insert(
                        (
                            key.split('#').next().unwrap_or_default().to_owned(),
                            r.loaded.range(),
                            r.file.filename.clone(),
                        ),
                        blocks,
                    );
                }
                match &caching {
                    Some(sha) => {
                        let repo = key.split('#').next().unwrap_or_default().to_owned();
                        act.commits.insert((repo, number, sha.clone()), r.loaded);
                    }
                    None => {
                        act.diffs.insert(key, r.loaded);
                    }
                }
                let view = View {
                    clicks: &reveals,
                    shows: &shows,
                    collapsed: &collapsed,
                    show_scope: r.settings.show_scope,
                    provisional: r.wanted,
                    noise: r.noise.as_deref().map_or(&[], |c| &c.blocks),
                    marks: r.noise.as_deref().map(|c| &c.marks),
                    filter: quiet,
                    shown_noise: &shown_noise,
                    since: r.since.as_ref(),
                };
                let parts = file_parts(
                    &r.file,
                    r.lines.as_deref().map(Vec::as_slice),
                    r.structure.as_ref(),
                    view,
                    &r.marks,
                );
                Ok(pb::GetFilePartsResponse {
                    parts,
                    gap_status: r.status.into(),
                    symbols: r.outline.as_ref().map(symbol_rows).unwrap_or_default(),
                    outline_summary: r.outline.map(|o| o.summary).unwrap_or_default(),
                    viewed: r.viewed.into(),
                    since: r
                        .since
                        .as_ref()
                        .map(|s| pb::SinceRead {
                            taken_back: since::split(&r.file, s)
                                .1
                                .iter()
                                .map(since::taken_back_proto)
                                .collect(),
                            ..since::since_proto(&r.file.filename, s)
                        })
                        .into(),
                    noise: r
                        .noise
                        .as_deref()
                        .and_then(|c| noise_proto(&r.file, &c.blocks, &quiet))
                        .into(),
                    ..Default::default()
                })
            }
        })
    }
}

impl HandleCall<SetViewed> for PrActor {
    async fn handle_call(&mut self, msg: SetViewed, _: &Ctx<Self>) -> Reply<Self, SetViewed> {
        if let Some(sha) = msg.commit.clone() {
            return self.set_commit_viewed(msg, sha);
        }
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
        // The files' parsed sides, as `GetFileParts` left them: a symbol tick needs the file's review items.
        let structures: HashMap<String, Structure> = cached
            .as_ref()
            .map(|c| {
                c.files
                    .iter()
                    .filter(|f| msg.paths.contains(&f.filename))
                    .filter_map(|f| {
                        let at = |sha: &str, path: &str| {
                            self.structures
                                .get(&(msg.repo.clone(), sha.to_owned(), path.to_owned()))
                                .cloned()
                                .flatten()
                        };
                        let old = f.previous_filename.as_deref().unwrap_or(&f.filename);
                        let after = match f.status {
                            FileStatus::Deleted => Some(Arc::new(Vec::new())),
                            _ => at(&c.member.head_sha, &f.filename),
                        }?;
                        Some((
                            f.filename.clone(),
                            Structure {
                                after: Some(after),
                                before: at(&c.merge_base, old),
                            },
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let pool = self.pool.clone();
        let forges = self.forges.clone();
        let queue = self.queue.clone();
        let SetViewed {
            repo,
            number,
            paths,
            ids,
            viewed,
            ..
        } = msg;
        let job = async move {
            if !ids.is_empty() && paths.len() != 1 {
                return Err(AppError::Invalid(
                    "Symbols are ticked one file at a time.".into(),
                ));
            }
            let loaded = match cached {
                Some(c) => c,
                None => load(&source(&forges, &repo).await?, &repo, number, None).await?,
            };
            let (account, mut marks) = marks_of(&queue, &pool, &loaded.member.url).await?;
            if account.is_empty() {
                return Err(AppError::Precondition(
                    "Sign in to mark files viewed.".into(),
                ));
            }
            let (mut add, mut remove) = (Vec::new(), Vec::new());
            let mut files = Vec::new();
            for path in &paths {
                let file = loaded
                    .files
                    .iter()
                    .find(|f| &f.filename == path)
                    .ok_or_else(|| {
                        AppError::Invalid(format!("This pull request does not change {path}."))
                    })?;
                let key = content_key(file);
                // Ticks are per file (G4b); a symbol tick's items are counted without moves.
                let outline = structures
                    .get(path)
                    .and_then(|s| outline_of(file, s, &[], &[]));
                let set =
                    |on: bool, mark: String, add: &mut Vec<String>, remove: &mut Vec<String>| {
                        if on {
                            add.push(mark)
                        } else {
                            remove.push(mark)
                        }
                    };
                if ids.is_empty() {
                    set(viewed, file_mark(&key), &mut add, &mut remove);
                } else {
                    // The last item ticked marks the file; any untick of a Viewed file unmarks it, keeping the rest
                    // ticked as the file showed them (the donor's `fileAfterTick`).
                    let counted: Option<Vec<String>> = outline.as_ref().map(|o| {
                        review_stops(&o.nodes, o.top.as_ref())
                            .into_iter()
                            .filter(|s| s.counted)
                            .map(|s| s.id)
                            .collect()
                    });
                    let after = file_after_tick(
                        counted.as_deref(),
                        &ids,
                        viewed,
                        marks.contains(&file_mark(&key)),
                        &|id| marks.contains(&symbol_mark(&key, id)),
                    );
                    for id in &ids {
                        set(viewed, symbol_mark(&key, id), &mut add, &mut remove);
                    }
                    for id in &after.others {
                        add.push(symbol_mark(&key, id));
                    }
                    match after.file {
                        Some(FileMark::Mark) => add.push(file_mark(&key)),
                        Some(FileMark::Unmark) => remove.push(file_mark(&key)),
                        None => {}
                    }
                }
                files.push((path.clone(), key, outline));
            }
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64);
            let marked: Vec<&ChangedFile> = loaded
                .files
                .iter()
                .filter(|f| add.contains(&file_mark(&content_key(f))))
                .collect();
            let f = source(&forges, &repo).await?;
            let reading = since::reading(&f, &repo, &loaded, &marked, at).await;
            viewed::write(
                &pool,
                &account,
                &loaded.member.url,
                &add,
                &remove,
                &reading,
                at,
            )
            .await?;
            for m in remove {
                marks.remove(&m);
            }
            marks.extend(add);
            Ok(pb::SetViewedResponse {
                files: files
                    .iter()
                    .map(|(path, key, outline)| viewed_state(path, key, outline.as_ref(), &marks))
                    .collect(),
                ..Default::default()
            })
        };
        Reply::off(job)
    }
}

/// Matches the PR's moves once per revision: reads the new sides it needs, `READS_AT_ONCE` at a time, and
/// fingerprints and matches them on a blocking thread.
impl HandleCall<GetMoves> for PrActor {
    async fn handle_call(&mut self, msg: GetMoves, _: &Ctx<Self>) -> Reply<Self, GetMoves> {
        use futures::StreamExt;
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
        let known = cached.as_ref().and_then(|c| {
            self.moves
                .get(&(
                    msg.repo.clone(),
                    c.member.head_sha.clone(),
                    c.merge_base.clone(),
                ))
                .cloned()
        });
        let afters: HashMap<String, Arc<Vec<String>>> = cached
            .as_ref()
            .map(|c| {
                self.afters
                    .iter()
                    .filter(|((r, sha, _), _)| *r == msg.repo && *sha == c.member.head_sha)
                    .map(|((_, _, path), lines)| (path.clone(), lines.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let pool = self.pool.clone();
        let forges = self.forges.clone();
        let GetMoves { repo, number } = msg;
        let job = async move {
            let loaded = match cached {
                Some(c) => c,
                None => load(&source(&forges, &repo).await?, &repo, number, None).await?,
            };
            if let Some(m) = known {
                return Ok((loaded, m, false));
            }
            let settings = actors::code_intelligence(&pool).await?;
            let allowed = |p: &str| path_enabled(&settings, p);
            let planned = moves::planned(&loaded.files, &allowed);
            let mut texts: HashMap<String, String> = HashMap::new();
            if planned.len() <= moves::MOVES_MAX_FILES {
                let f = source(&forges, &repo).await?;
                let head = loaded.member.head_sha.clone();
                let reads = planned
                    .iter()
                    .filter(|(file, plan)| moves::needs_read(file, plan))
                    .map(|(file, _)| {
                        let (f, repo, head, path) = (&f, &repo, &head, file.filename.clone());
                        let cached = afters.get(&path).cloned();
                        async move {
                            let lines = match cached {
                                Some(l) => Some(l),
                                None => read_after(f, repo, &path, head).await.ok(),
                            };
                            (path, lines)
                        }
                    })
                    .collect::<Vec<_>>();
                let read: Vec<_> = futures::stream::iter(reads)
                    .buffer_unordered(moves::READS_AT_ONCE)
                    .collect()
                    .await;
                // An unread side leaves its file out: `match_pr` then leaves its family out.
                texts.extend(
                    read.into_iter()
                        .filter_map(|(p, l)| Some((p, text_of(&l?)))),
                );
            }
            let files = loaded.clone();
            let result = tokio::task::spawn_blocking(move || {
                let allowed = |p: &str| path_enabled(&settings, p);
                moves::match_pr(&moves::planned(&files.files, &allowed), &texts)
            })
            .await
            // A matcher that panicked finds no moves.
            .unwrap_or(PrMoves {
                moves: Vec::new(),
                status: "incomplete",
            });
            Ok::<_, AppError>((loaded, Arc::new(result), true))
        };

        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let (loaded, found, fresh) = result?;
                let repo = key.split('#').next().unwrap_or_default().to_owned();
                if fresh {
                    act.moves.insert(
                        (
                            repo,
                            loaded.member.head_sha.clone(),
                            loaded.merge_base.clone(),
                        ),
                        found.clone(),
                    );
                }
                act.diffs.insert(key, loaded);
                let mut paths: Vec<String> = found
                    .moves
                    .iter()
                    .flat_map(|m| [m.from.diff_path.clone(), m.to.diff_path.clone()])
                    .collect();
                paths.sort();
                paths.dedup();
                Ok(pb::GetMovesResponse {
                    paths,
                    status: found.status.into(),
                    ..Default::default()
                })
            }
        })
    }
}

/// A PR's summary at one head, and its states (oldest first) for its stats.
type Summarized = (Arc<pb::GetSummaryResponse>, Arc<Vec<(i64, PrPhase)>>);
/// Reads the PR (cheap) to learn whether the cached summary is current; reads the timeline, reviews and commits
/// only when it is not.
impl HandleCall<GetSummary> for PrActor {
    async fn handle_call(&mut self, msg: GetSummary, _: &Ctx<Self>) -> Reply<Self, GetSummary> {
        let pool = self.pool.clone();
        let forges = self.forges.clone();
        let known = self.summaries.clone();
        let GetSummary { repo, number } = msg;
        let job = async move {
            let f = forge_for(&forges, &repo).await?;
            let (member, _) = f
                .pull_with_base(&repo, number, Role::Watched)
                .await
                .map_err(host_error(&repo))?;
            let key = (
                member.url.clone(),
                member.updated_at.clone(),
                member.head_sha.clone(),
            );
            if let Some(s) = known.get(&key) {
                return Ok::<_, AppError>((key, s.clone(), false));
            }
            let sources = f
                .summary_sources(&repo, number)
                .await
                .map_err(host_error(&repo))?;
            let base = actors::base(&pool).await?.unwrap_or_default();
            let (events, items) = anvil_core::pr::forgejo_timeline::feedback(
                &sources.timeline,
                &sources.reviews,
                &sources.commits,
            );
            let opened = anvil_core::workbench::iso_ms(&member.created_at).unwrap_or_default();
            let states = Arc::new(anvil_core::pr::forgejo_timeline::states(
                opened, &events, &items,
            ));
            let summary = summarize(SummaryInput {
                description: member.description.clone(),
                author: member.author.clone(),
                opened_at: member.created_at.clone(),
                url: member.url.clone(),
                files: member.changed_file_count.unwrap_or(0) as u32,
                additions: member.additions.unwrap_or(0) as u32,
                deletions: member.deletions.unwrap_or(0) as u32,
                links: Links {
                    base,
                    repo: repo.clone(),
                    head: member.head_sha.clone(),
                },
                timeline: sources.timeline,
                reviews: sources.reviews,
                commits: sources.commits,
            });
            let summary = Arc::new(convert::<pb::GetSummaryResponse>(&summary));
            Ok::<_, AppError>((key, (summary, states), true))
        };

        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let (key, summary, fresh) = result?;
                if fresh {
                    // One summary per PR: an older revision's is dropped.
                    act.summaries.retain(|(url, _, _), _| *url != key.0);
                    act.summaries.insert(key, summary.clone());
                }
                // The stats count the current state to now: on each read, the cached one's too.
                let (summary, states) = summary;
                let mut summary = (*summary).clone();
                summary.stats = Some(pr_stats(&states)).into();
                Ok(summary)
            }
        })
    }
}

/// A PR's stats from its states (oldest first).
fn pr_stats(states: &[(i64, PrPhase)]) -> crate::proto::anvil::v1::Stats {
    crate::local::issues::stats_proto(anvil_core::stats::stats(
        states,
        crate::local::spans::now_ms(),
    ))
}

/// A local branch's states: working from its first commit to its last, idle since. A branch doesn't end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BranchPhase {
    Working,
    Idle,
}

impl anvil_core::stats::Phase for BranchPhase {
    fn name(self) -> String {
        match self {
            BranchPhase::Working => "working",
            BranchPhase::Idle => "idle",
        }
        .into()
    }
    fn working(self) -> bool {
        self == BranchPhase::Working
    }
    fn done(self) -> bool {
        false
    }
}

/// A local branch's stats from its commit times; one commit time is no stretch of work, only the time since.
fn branch_stats(commits: &[PrCommit]) -> crate::proto::anvil::v1::Stats {
    let mut times: Vec<i64> = commits
        .iter()
        .filter_map(|c| anvil_core::workbench::iso_ms(&c.committed_at))
        .collect();
    times.sort_unstable();
    let changes = match (times.first(), times.last()) {
        (Some(&first), Some(&last)) if first == last => vec![(last, BranchPhase::Idle)],
        (Some(&first), Some(&last)) => {
            vec![(first, BranchPhase::Working), (last, BranchPhase::Idle)]
        }
        _ => vec![],
    };
    crate::local::issues::stats_proto(anvil_core::stats::stats(
        &changes,
        crate::local::spans::now_ms(),
    ))
}

/// Reads the PR (cheap) for its head; the list is read again only when the head moved.
impl HandleCall<GetCommits> for PrActor {
    async fn handle_call(&mut self, msg: GetCommits, _: &Ctx<Self>) -> Reply<Self, GetCommits> {
        let lists = self.commit_lists.clone();
        let (pool, queue) = (self.pool.clone(), self.queue.clone());
        let forges = self.forges.clone();
        let GetCommits { repo, number } = msg;
        let job = async move {
            let f = source(&forges, &repo).await?;
            let member = match &f {
                Src::Forge(f) => {
                    f.pull_with_base(&repo, number, Role::Watched)
                        .await
                        .map_err(host_error(&repo))?
                        .0
                }
                Src::Local(r) => local::load(r).await?.member,
            };
            let list = match lists.get(&member.url) {
                Some((head, list)) if *head == member.head_sha => list.clone(),
                _ => commit_list(&f, &repo, number).await?,
            };
            let (_, marks) = marks_of(&queue, &pool, &member.url).await?;
            let local = matches!(f, Src::Local(_));
            Ok::<_, AppError>((member, list, marks, local))
        };

        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let (member, list, marks, local) = result?;
                let stats = local.then(|| branch_stats(&list));
                act.commit_lists
                    .insert(member.url.clone(), (member.head_sha.clone(), list.clone()));
                Ok(pb::GetCommitsResponse {
                    commits: list
                        .iter()
                        .map(|c| {
                            convert::<pb::PrCommit>(&PrCommit {
                                viewed: marks.contains(&commit_viewed_mark(&c.sha)),
                                ..c.clone()
                            })
                        })
                        .collect(),
                    stats: stats.into(),
                    ..Default::default()
                })
            }
        })
    }
}

impl HandleCall<GetCommit> for PrActor {
    async fn handle_call(&mut self, msg: GetCommit, _: &Ctx<Self>) -> Reply<Self, GetCommit> {
        let load = self.commit_job(&msg.repo, msg.number, &msg.sha);
        let lists = self.commit_lists.clone();
        let (pool, queue) = (self.pool.clone(), self.queue.clone());
        let forges = self.forges.clone();
        let GetCommit { repo, number, sha } = msg;
        let job = async move {
            let loaded = load.await?;
            let commit = match lists.get(&loaded.member.url) {
                Some((_, list)) if list.iter().any(|c| c.sha == sha) => list.clone(),
                _ => commit_list(&source(&forges, &repo).await?, &repo, number).await?,
            };
            let commit = selected_commit(&commit, &sha)
                .map_err(AppError::Invalid)?
                .clone();
            let (_, marks) = marks_of(&queue, &pool, &loaded.member.url).await?;
            let commit = PrCommit {
                viewed: marks.contains(&commit_viewed_mark(&sha)),
                ..commit
            };
            let at = sha.clone();
            let files = files_proto(&loaded, move |f| {
                marks.contains(&commit_mark(&at, &content_key(f)))
            })
            .await?;
            Ok::<_, AppError>((repo, sha, loaded, commit, files))
        };

        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let (repo, sha, loaded, commit, files) = result?;
                act.commits
                    .insert((repo, number, sha.clone()), loaded.clone());
                Ok(pb::GetCommitResponse {
                    commit: convert::<pb::PrCommit>(&commit).into(),
                    files,
                    parent: loaded.merge_base.clone(),
                    ..Default::default()
                })
            }
        })
    }
}

/// The wire's state for a local run's.
fn run_state_wire(s: Option<RunState>) -> pb::LocalRunState {
    match s {
        None => pb::LocalRunState::LOCAL_RUN_STATE_UNSPECIFIED,
        Some(RunState::Queued) => pb::LocalRunState::LOCAL_RUN_STATE_QUEUED,
        Some(RunState::Running) => pb::LocalRunState::LOCAL_RUN_STATE_RUNNING,
        Some(RunState::Finished) => pb::LocalRunState::LOCAL_RUN_STATE_FINISHED,
        Some(RunState::Stopped) => pb::LocalRunState::LOCAL_RUN_STATE_STOPPED,
        Some(RunState::Interrupted) => pb::LocalRunState::LOCAL_RUN_STATE_INTERRUPTED,
        Some(RunState::NoJobs) => pb::LocalRunState::LOCAL_RUN_STATE_NO_JOBS,
    }
}

/// Whether the newest local run is still to end: queued behind another it has no job yet, so `running` alone misses it.
pub(crate) fn run_live(got: &pb::GetChecksResponse) -> bool {
    matches!(
        got.run_state.as_known(),
        Some(
            pb::LocalRunState::LOCAL_RUN_STATE_QUEUED | pb::LocalRunState::LOCAL_RUN_STATE_RUNNING
        )
    )
}

/// The PR's head checks, read fresh each time: the tab re-reads while jobs run, as the donor's list does.
pub(super) async fn read_checks(
    pool: &SqlitePool,
    forges: &Handle<Forges>,
    GetChecks { repo, number, sha }: GetChecks,
) -> Result<pb::GetChecksResponse, AppError> {
    use anvil_core::pr::checks::{
        CheckFilter, check_counts, check_summary, check_tally, current_checks, from_forgejo_job,
        from_forgejo_status, ordered_checks,
    };
    let f = forge_for(forges, &repo).await?;
    let base = actors::base(pool).await?.unwrap_or_default();
    let sha = if sha.is_empty() {
        let (member, _) = f
            .pull_with_base(&repo, number, Role::Watched)
            .await
            .map_err(host_error(&repo))?;
        member.head_sha
    } else {
        sha
    };
    let (runs, statuses) =
        futures::try_join!(f.action_runs(&repo, &sha), f.commit_statuses(&repo, &sha),)
            .map_err(host_error(&repo))?;
    // The newest run's state, for a local repository only: a Forgejo run's `status` means something else. A run
    // queued behind another has no job yet, so the jobs alone would hide it.
    let run_state = local::parse_key(&repo)
        .and_then(|_| RunState::parse(runs.first()?.get("status")?.as_str()?));
    let id = |v: &serde_json::Value, k: &str| v.get(k).and_then(serde_json::Value::as_i64);
    let run_ids: Vec<i64> = runs.iter().filter_map(|r| id(r, "id")).collect();
    let jobs = f
        .run_jobs(&repo, &run_ids)
        .await
        .map_err(host_error(&repo))?;
    let mut all: Vec<_> = jobs
        .iter()
        .filter_map(|j| {
            let run = runs.iter().find(|r| id(r, "id") == id(j, "run_id"))?;
            Some(from_forgejo_job(j, run))
        })
        .collect();
    // Statuses come newest first: the first of each context is its state now.
    let mut seen = std::collections::HashSet::new();
    all.extend(
        statuses
            .iter()
            .filter(|s| {
                let key = s
                    .get("context")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                seen.insert(key.to_string())
            })
            .filter_map(|s| from_forgejo_status(s, &base, &repo)),
    );
    let (current, superseded) = current_checks(all);
    let local = local::parse_key(&repo).is_some();
    let attempt = |c: &PrCheck| Attempt {
        repo: repo.clone(),
        job_id: c.job_id,
        attempt: c.attempt,
    };
    let itself = |c: &PrCheck, old: bool| match local {
        true => Err(NoRerun::Local),
        false => can_rerun(c, old),
    };
    // The forge is asked only for the checks that could: most lists have none.
    let asked: Vec<Attempt> = current
        .iter()
        .filter(|c| itself(c, false).is_ok())
        .map(attempt)
        .collect();
    let no = match asked.is_empty() {
        true => HashMap::new(),
        false => forges
            .send(NoReruns(asked))
            .await
            .map_err(|_| AppError::Precondition("Anvil's forges are not running.".into()))?,
    };
    let rerun = |c: &PrCheck, old: bool| {
        itself(c, old)?;
        no.get(&attempt(c)).cloned().map_or(Ok(()), Err)
    };
    let now = now_ms();
    let counts = check_counts(&current);
    Ok(pb::GetChecksResponse {
        head_sha: sha,
        summary: check_summary(&current),
        tally: check_tally(&current),
        attention: counts.attention as u32,
        cancelled: counts.cancelled as u32,
        running: counts.running as u32,
        run_state: run_state_wire(run_state).into(),
        checks: ordered_checks(&current, CheckFilter::All)
            .iter()
            .map(|c| pb::PrCheck {
                // A local review has no pull request to fix.
                can_ask_fix: number > 0 && failed(c),
                ..check_proto(c, rerun(c, false), now)
            })
            .collect(),
        superseded: ordered_checks(&superseded, CheckFilter::All)
            .iter()
            .map(|c| check_proto(c, rerun(c, true), now))
            .collect(),
        ..Default::default()
    })
}

impl HandleCall<GetChecks> for PrActor {
    async fn handle_call(&mut self, msg: GetChecks, _: &Ctx<Self>) -> Reply<Self, GetChecks> {
        let fixer = self.fixer.clone();
        Reply::off(async move { fixer.checks(msg).await })
    }
}

/// The checks are read again first: the job must be one of them, and able to run again now.
impl HandleCall<RerunCheck> for PrActor {
    async fn handle_call(&mut self, msg: RerunCheck, _: &Ctx<Self>) -> Reply<Self, RerunCheck> {
        let (pool, forges) = (self.pool.clone(), self.forges.clone());
        let RerunCheck {
            repo,
            number,
            sha,
            job_id,
        } = msg;
        Reply::off(async move {
            let at = GetChecks {
                repo: repo.clone(),
                number,
                sha,
            };
            let now = read_checks(&pool, &forges, at).await?;
            let mut all = now.checks.iter().chain(&now.superseded);
            let Some(check) = all.find(|c| job_id > 0 && c.job_id == job_id) else {
                return Err(AppError::Invalid(
                    "This job is not one of this pull request's checks.".into(),
                ));
            };
            if !check.can_rerun {
                return Err(AppError::Precondition(check.no_rerun.clone()));
            }
            let forge = forge_for(&forges, &repo).await?;
            let Err(e) = forge.rerun_job(&repo, job_id).await else {
                return Ok(());
            };
            let Some(why) = refused_for_good(&e, &repo) else {
                return Err(host_error(&repo)(e));
            };
            let at = Attempt {
                repo,
                job_id,
                attempt: check.attempt,
            };
            // Not kept, the button stays and says so again.
            let _ = forges.send(RerunRefused(at, why.clone())).await;
            Err(AppError::Precondition(why))
        })
    }
}

/// The job must be one of a run of the PR's head. A stored log is then read from SQLite. While it runs, each
/// started step's log is read from Forgejo (never stored); once it has completed, every step's log is read and
/// stored as one log with the steps' lengths.
impl HandleCall<GetJobLog> for PrActor {
    async fn handle_call(&mut self, msg: GetJobLog, _: &Ctx<Self>) -> Reply<Self, GetJobLog> {
        let pool = self.pool.clone();
        let forges = self.forges.clone();
        let GetJobLog {
            repo,
            number,
            job_id,
            attempt,
            checked,
            skip,
            sha,
        } = msg;
        let job = async move {
            // Ownership first, even for a stored log: the store is shared by every account signed in here.
            let f = forge_for(&forges, &repo).await?;
            let job = f
                .action_job(&repo, job_id)
                .await
                .map_err(host_error(&repo))?;
            if !checked {
                let head = if sha.is_empty() {
                    let (member, _) = f
                        .pull_with_base(&repo, number, Role::Watched)
                        .await
                        .map_err(host_error(&repo))?;
                    member.head_sha
                } else {
                    sha
                };
                let runs = f
                    .action_runs(&repo, &head)
                    .await
                    .map_err(host_error(&repo))?;
                let run_id = job.get("run_id").and_then(serde_json::Value::as_i64);
                if !runs
                    .iter()
                    .any(|r| r.get("id").and_then(serde_json::Value::as_i64) == run_id)
                {
                    return Err(AppError::Invalid(
                        "This job is not one of this pull request's checks.".into(),
                    ));
                }
            }
            let latest = job
                .get("attempt")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(1) as u32;
            let attempt = if attempt == 0 { latest } else { attempt };
            if let Some(log) = job_logs::read(&pool, &repo, job_id, attempt).await? {
                return Ok(log_response(&log, true, attempt));
            }
            let text = |v: &serde_json::Value, k: &str| {
                v.get(k)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            // The job's steps describe its latest attempt only.
            let steps: Vec<(u32, String)> = match attempt == latest {
                true => job
                    .get("steps")
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|s| {
                        let n = s.get("number").and_then(serde_json::Value::as_u64);
                        (n.unwrap_or_default() as u32, text(s, "status"))
                    })
                    .collect(),
                false => vec![],
            };
            let read = |step: Option<u32>| {
                let (f, repo) = (&f, &repo);
                async move {
                    f.job_log(repo, job_id, attempt, step)
                        .await
                        .map_err(host_error(repo))
                }
            };
            let status = text(&job, "status");
            if attempt == latest && !finished(&status) {
                // No runner has picked it up: Forgejo has no log yet (404), so there is nothing to read.
                if matches!(status.as_str(), "waiting" | "blocked") && steps.is_empty() {
                    return Ok(pb::GetJobLogResponse {
                        live: true,
                        attempt,
                        ..Default::default()
                    });
                }
                if steps.is_empty() {
                    let bytes = read(None).await?;
                    return Ok(pb::GetJobLogResponse {
                        text: strip_ansi(&String::from_utf8_lossy(&bytes)),
                        live: true,
                        attempt,
                        bytes: bytes.len() as u64,
                        ..Default::default()
                    });
                }
                let started: Vec<&(u32, String)> = steps
                    .iter()
                    .filter(|(n, status)| {
                        !skip.contains(n) && !matches!(status.as_str(), "" | "waiting" | "blocked")
                    })
                    .collect();
                let logs =
                    futures::future::try_join_all(started.iter().map(|(n, _)| read(Some(*n))))
                        .await?;
                return Ok(pb::GetJobLogResponse {
                    live: true,
                    attempt,
                    steps: started
                        .iter()
                        .zip(logs)
                        .map(|((n, status), bytes)| pb::StepLog {
                            number: *n,
                            text: strip_ansi(&String::from_utf8_lossy(&bytes)),
                            done: finished(status),
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                });
            }
            let log = if steps.is_empty() {
                job_logs::Log {
                    text: read(None).await?,
                    steps: vec![],
                }
            } else {
                let parts =
                    futures::future::try_join_all(steps.iter().map(|(n, _)| read(Some(*n))))
                        .await?;
                job_logs::Log {
                    steps: parts.iter().map(Vec::len).collect(),
                    text: parts.concat(),
                }
            };
            let settings = actors::job_logs(&pool).await?;
            let limits = job_logs::Limits {
                max_age_days: settings.max_age_days,
                max_total_mb: settings.max_total_mb,
            };
            match job_logs::store(&pool, &repo, job_id, attempt, &log, limits, now_ms()).await? {
                job_logs::Stored::Refused(why) => Ok(pb::GetJobLogResponse {
                    refused: why,
                    attempt,
                    bytes: log.text.len() as u64,
                    ..Default::default()
                }),
                job_logs::Stored::Kept => Ok(log_response(&log, false, attempt)),
            }
        };
        Reply::off(job)
    }
}

impl HandleCall<GetGuideSource> for PrActor {
    async fn handle_call(
        &mut self,
        msg: GetGuideSource,
        _: &Ctx<Self>,
    ) -> Reply<Self, GetGuideSource> {
        use futures::StreamExt;
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
        let known = self.noise.clone();
        let pool = self.pool.clone();
        let forges = self.forges.clone();
        let repo = msg.repo.clone();
        let msg_repo = msg.repo.clone();
        let job = async move {
            let f = source(&forges, &repo).await?;
            let loaded = load(&f, &repo, msg.number, cached).await?;
            let head = loaded.member.head_sha.clone();
            let classifiable: Vec<&ChangedFile> = loaded
                .files
                .iter()
                .filter(|file| {
                    msg.noise
                        && matches!(file.status, FileStatus::Modified | FileStatus::Renamed)
                        && file.patch.is_some()
                        && syntax_language(&file.filename).is_some()
                })
                .collect();
            let classified: Vec<(String, Option<Arc<FileComparison>>)> = futures::stream::iter(
                (classifiable)
                    .into_iter()
                    .map(|file| {
                        let (f, repo, head) = (&f, &repo, &head);
                        let at = (repo.clone(), loaded.range(), file.filename.clone());
                        let known = known.get(&at).cloned();
                        async move {
                            if let Some(blocks) = known {
                                return (file.filename.clone(), blocks);
                            }
                            let Ok(after) = read_after(f, repo, &file.filename, head).await else {
                                return (file.filename.clone(), None);
                            };
                            let language = syntax_language(&file.filename).expect("filtered");
                            let (text, hunks, name) = (
                                text_of(&after),
                                parse_patch(file.patch.as_deref().unwrap_or_default()),
                                file.filename.clone(),
                            );
                            let blocks = tokio::task::spawn_blocking(move || {
                                let imports = ImportsRequest {
                                    path: &name,
                                    patch: &hunks,
                                    before: None,
                                };
                                file_noise_blocks(language, &text, &hunks, Some(imports))
                                    .map(Arc::new)
                            })
                            .await
                            .ok()
                            .flatten();
                            (file.filename.clone(), blocks)
                        }
                    })
                    .collect::<Vec<_>>(),
            )
            .buffer_unordered(GUIDE_READS)
            .collect()
            .await;
            let base = actors::base(&pool).await?.unwrap_or_default();
            Ok::<_, AppError>((loaded, classified, base))
        };

        Reply::then(async move {
            let result = job.await;
            move |act: &mut PrActor| -> Result<_, AppError> {
                let (loaded, classified, base) = result?;
                act.diffs.insert(key, loaded.clone());
                let head = loaded.member.head_sha.clone();
                let mut noise = HashMap::new();
                for (path, blocks) in classified {
                    act.noise.insert(
                        (msg_repo.clone(), loaded.range(), path.clone()),
                        blocks.clone(),
                    );
                    if let Some(blocks) = blocks {
                        noise.insert(path, blocks);
                    }
                }
                let (files, withheld) = local::sendable(&loaded.files);
                Ok(GuideSource {
                    url: loaded.member.url.clone(),
                    title: loaded.member.title.clone(),
                    description: loaded.member.description.clone(),
                    head_branch: loaded.member.head_branch.clone(),
                    base_branch: loaded.member.base_branch.clone(),
                    head_sha: head.clone(),
                    links: Links {
                        base,
                        repo: msg_repo.clone(),
                        head,
                    },
                    files: files.into_iter().cloned().collect(),
                    withheld,
                    noise,
                })
            }
        })
    }
}

#[cfg(test)]
mod branch_stats_tests {
    use super::*;

    fn at(committed_at: &str) -> PrCommit {
        PrCommit {
            committed_at: committed_at.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_branch_works_from_its_first_commit_to_its_last_then_idles() {
        let s = branch_stats(&[
            at("2026-12-01T05:00:00Z"),
            at("2026-12-01T01:00:00Z"),
            at("2026-12-01T03:00:00Z"),
        ]);
        let states: Vec<&str> = s.timeline.iter().map(|t| t.state.as_str()).collect();
        assert_eq!(states, ["working", "idle"]);
        assert_eq!(s.totals[0].ms, 4 * 3_600_000, "first to last commit");
        assert_eq!(s.lead_ms, 0, "a branch doesn't end");
        assert!(branch_stats(&[]).timeline.is_empty());
    }
}
