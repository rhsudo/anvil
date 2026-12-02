//! One pull request: its metadata, its diff split into files, and each file's hunks and context gaps.
//!
//! The diff is read whole from Forgejo (`.diff`) and kept per PR until its head moves. A file's text at the head is
//! read when the user first reveals a gap in it, or when the view asks for the file's code structure, and kept per
//! commit. Structure (breadcrumbs, Show whole function, show scope) parses the head text, and the old side at the
//! merge base when a hunk only deletes, with tree-sitter off the actor's thread.

use std::collections::HashMap;
use std::sync::Arc;

use actix::prelude::*;
use forgejo_api::Forgejo;
use sqlx::SqlitePool;

use anvil_core::code_intelligence::{CodeIntelligenceSettings, path_enabled};
use anvil_core::diff_files::{ChangedFile, FileStatus, files_of_unified_diff};
use anvil_core::diff_gaps::{
    DiffGap, GAP_STEP, GapDirection, GapHunk, GapPart, GapReveals, HUNK_SLICE_LIMIT,
    HUNK_SLICE_SIZE, RowKind, SMALL_GAP, Side, after_lines, diff_gaps, hunk_counts, hunk_range,
    hunk_slices, matches_after, parse_patch, pin_lines, reveal_gap, reveal_span, revealed_parts,
    shown_lines, with_pins,
};
use anvil_core::file_kinds::path_file_kinds;
use anvil_core::host_access::access_message;
use anvil_core::hunk_scopes::{
    HunkScope, ScopeCrumb, SideDefinitions, definition_noun, hunk_scopes, jump_label,
    provisional_scopes, reveal_label, spoken_chain,
};
use anvil_core::show_scope::{SCOPE_CONTEXT_BUDGET, SCOPE_JOIN_LINES, ShownScope, show_scope_plan};
use anvil_core::syntax_contents::{
    SYNTAX_CONTENTS_MAX_CHARACTERS, patch_whole_side, syntax_contents_plan, whole_file_text,
};
use anvil_core::syntax_scope::{
    DefinitionReveal, RevealKind, SyntaxDefinition, definitions, syntax_language,
};
use anvil_core::workbench::{ReviewMember, Role};

use crate::actors::{self, AppError};
use crate::host::{self, Secret};
use crate::proto::anvil::v1 as pb;
use crate::queue::{Account, MarkRead, QueueActor, convert};
use crate::viewed::{self, FileOutline, file_outline, symbol_rows, viewed_state};
use anvil_core::tree_symbol_review::{FileMark, file_after_tick, review_stops};
use anvil_core::viewed::{content_key, file_mark, symbol_mark};

/// A PR with its diff, at one head commit.
struct Loaded {
    member: ReviewMember,
    /// The commit the diff is taken from: the old side of a file is read here.
    merge_base: String,
    files: Vec<ChangedFile>,
}

/// (repo, commit sha, path)
type AtCommit = (String, String, String);
type Definitions = Arc<Vec<SyntaxDefinition>>;

pub struct PrActor {
    pool: SqlitePool,
    queue: Addr<QueueActor>,
    /// By `owner/name#index`.
    diffs: HashMap<String, Arc<Loaded>>,
    /// After-side lines by (repo, head sha, path).
    afters: HashMap<AtCommit, Arc<Vec<String>>>,
    /// Parsed definitions of a file's text at a commit; none when it would not parse.
    structures: HashMap<AtCommit, Option<Definitions>>,
}

impl PrActor {
    pub fn new(pool: SqlitePool, queue: Addr<QueueActor>) -> Self {
        Self {
            pool,
            queue,
            diffs: HashMap::new(),
            afters: HashMap::new(),
            structures: HashMap::new(),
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
    let (member, merge_base) = host::pull_with_base(f, repo, number, Role::Watched)
        .await
        .map_err(host_error(repo))?;
    if let Some(c) = cached.filter(|c| c.member.head_sha == member.head_sha) {
        return Ok(Arc::new(Loaded {
            member,
            merge_base,
            files: c.files.clone(),
        }));
    }
    let diff = host::pull_diff(f, repo, number)
        .await
        .map_err(host_error(repo))?;
    Ok(Arc::new(Loaded {
        member,
        merge_base,
        files: files_of_unified_diff(&diff),
    }))
}

/// The PR's Viewed marks for the signed-in account; none before sign-in.
async fn marks_of(
    queue: &Addr<QueueActor>,
    pool: &SqlitePool,
    pr_url: &str,
) -> Result<(String, std::collections::HashSet<String>), AppError> {
    let Ok(Ok(account)) = queue.send(Account).await else {
        return Ok((String::new(), Default::default()));
    };
    let marks = viewed::marks(pool, &account, pr_url).await?;
    Ok((account, marks))
}

/// A file's outline from its parsed sides, if its new side parsed.
fn outline_of(file: &ChangedFile, structure: &Structure) -> Option<FileOutline> {
    let after = structure.after.as_deref()?;
    let hunks = parse_patch(file.patch.as_deref().unwrap_or_default());
    file_outline(
        &hunks,
        SideDefinitions {
            after: Some(after.as_slice()),
            before: structure.before.as_deref().map(Vec::as_slice),
        },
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
        ..Default::default()
    }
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
    if let Some(n) = l.member.changed_file_count
        && n != files
    {
        return format!(
            "Forgejo reports {n} changed files for this PR, but its diff shows {files}. Some changes may be missing."
        );
    }
    match (l.member.additions, l.member.deletions) {
        (Some(a), Some(d)) if a as i64 - d as i64 != adds as i64 - dels as i64 => format!(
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

/// One file's hunks and gaps, after the reader's clicks and shows, with each hunk's breadcrumb when `structure` has
/// the file's definitions. Without `lines`, reveals wait and the patch shows as it is.
pub fn file_parts(
    file: &ChangedFile,
    lines: Option<&[String]>,
    structure: Option<&Structure>,
    view: View,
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
                    // The innermost definition of the chain that show scope shows whole, so the hunk can collapse it.
                    let shown = scope.and_then(|s| {
                        s.chain.iter().rev().find_map(|c| {
                            plan.iter().find(|p| {
                                p.definition.start == c.definition.start
                                    && p.definition.end == c.definition.end
                            })
                        })
                    });
                    pb::diff_part::Part::Hunk(Box::new(pb::DiffHunk {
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
        let queue = self.queue.clone();
        let job = async move {
            let f = client(&pool).await?;
            let loaded = load(&f, &msg.repo, msg.number, cached).await?;
            let (_, marks) = marks_of(&queue, &pool, &loaded.member.url).await?;
            Ok::<_, AppError>((loaded, marks))
        };
        Box::pin(job.into_actor(self).map(move |result, act, _| {
            let (loaded, marks) = result?;
            act.diffs.insert(key, loaded.clone());
            act.queue.do_send(MarkRead {
                url: loaded.member.url.clone(),
            });
            Ok(pb::GetPrResponse {
                pr: convert::<pb::PullRequest>(&loaded.member).into(),
                description: loaded.member.description.clone(),
                files: loaded
                    .files
                    .iter()
                    .map(|f| pb::PrFile {
                        viewed: marks.contains(&file_mark(&content_key(f))),
                        ..file_proto(f)
                    })
                    .collect(),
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
    pub shows: Vec<pb::ShowDefinition>,
    pub collapsed: Vec<String>,
    pub structure: bool,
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
}

impl Handler<GetFileParts> for PrActor {
    type Result = ResponseActFuture<Self, Result<pb::GetFilePartsResponse, AppError>>;

    fn handle(&mut self, msg: GetFileParts, _: &mut Context<Self>) -> Self::Result {
        let key = format!("{}#{}", msg.repo, msg.number);
        let cached = self.diffs.get(&key).cloned();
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
        let pool = self.pool.clone();
        let queue = self.queue.clone();
        let GetFileParts {
            repo,
            number,
            path,
            reveals,
            shows,
            collapsed,
            structure,
        } = msg;
        let wants_reveal = !reveals.is_empty() || !shows.is_empty();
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
                    let f = client(&pool).await?;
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
                                let f = client(&pool).await.ok()?;
                                host::raw_file(&f, &repo, path, sha).await.ok()?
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
            let outline = structure.as_ref().and_then(|s| outline_of(&file, s));
            let viewed = match &structure {
                Some(_) => {
                    let (_, marks) = marks_of(&queue, &pool, &loaded.member.url).await?;
                    Some(viewed_state(
                        &file.filename,
                        &content_key(&file),
                        outline.as_ref(),
                        &marks,
                    ))
                }
                None => None,
            };
            Ok::<_, AppError>(Read {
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
            })
        };
        Box::pin(job.into_actor(self).map(move |result, act, _| {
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
            act.diffs.insert(key, r.loaded);
            let view = View {
                clicks: &reveals,
                shows: &shows,
                collapsed: &collapsed,
                show_scope: r.settings.show_scope,
                provisional: r.wanted,
            };
            let parts = file_parts(
                &r.file,
                r.lines.as_deref().map(Vec::as_slice),
                r.structure.as_ref(),
                view,
            );
            Ok(pb::GetFilePartsResponse {
                parts,
                gap_status: r.status.into(),
                symbols: r.outline.as_ref().map(symbol_rows).unwrap_or_default(),
                outline_summary: r.outline.map(|o| o.summary).unwrap_or_default(),
                viewed: r.viewed.into(),
                ..Default::default()
            })
        }))
    }
}

#[derive(Message)]
#[rtype(result = "Result<pb::SetViewedResponse, AppError>")]
pub struct SetViewed {
    pub repo: String,
    pub number: u64,
    pub paths: Vec<String>,
    /// Symbols of the one file in `paths`; empty: the files themselves.
    pub ids: Vec<String>,
    pub viewed: bool,
}

impl Handler<SetViewed> for PrActor {
    type Result = ResponseActFuture<Self, Result<pb::SetViewedResponse, AppError>>;

    fn handle(&mut self, msg: SetViewed, _: &mut Context<Self>) -> Self::Result {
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
        let queue = self.queue.clone();
        let SetViewed {
            repo,
            number,
            paths,
            ids,
            viewed,
        } = msg;
        let job = async move {
            if !ids.is_empty() && paths.len() != 1 {
                return Err(AppError::Invalid(
                    "Symbols are ticked one file at a time.".into(),
                ));
            }
            let loaded = match cached {
                Some(c) => c,
                None => load(&client(&pool).await?, &repo, number, None).await?,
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
                let outline = structures.get(path).and_then(|s| outline_of(file, s));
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
            viewed::write(&pool, &account, &loaded.member.url, &add, &remove, at).await?;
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
        Box::pin(job.into_actor(self))
    }
}
