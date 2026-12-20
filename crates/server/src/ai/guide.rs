//! Guides: one pi call per PR writes its sections (prompt, contract and validation in `anvil_core::ai::guide`). A guide
//! is written in a task per PR; its state (writing, failed, too large, and the last guide) is a watch channel the
//! page listens to. The last guide per PR is kept in SQLite with the sections marked reviewed.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::otp::{
    CallError, ChildSpec, Ctx, Flow, GenServer, Handle, HandleCall, INFINITY, Reason, Reply, Root,
};
use crate::{casts, requests};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use anvil_core::ai::guide::{
    self, extract_marked, prompt_limit, prompt_tokens, user_message, validate,
};
use anvil_core::ai::guide_noise::{NoiseFile, cut_noise};
use anvil_core::ai::guide_options::{GuideOptions, exclusion, instructions};
use anvil_core::ai::json_repair::{json_error_excerpt, parse_model_json};
use anvil_core::markdown::render;

use crate::actors::{self, AppError};
use crate::ai::agent::{Agent, Model, Out, Place, QueueCall};
use crate::proto::anvil::v1 as pb;
use crate::review::pr::{GetGuideSource, GuideSource, PrActor};
use anvil_core::ai::pi_events::ChatEvent;
use tokio::sync::broadcast;

/// The settings key for the options last used: the next guide starts from them.
const OPTIONS: &str = "guide";
/// How long one guide may take; Cancel ends it sooner.
pub const GUIDE_LIMIT: Duration = Duration::from_secs(60 * 60);
const NOT_PLACED: &str = "Not placed in a section";

/// A guide as stored: the model's sections, validated, and what the prompt left out.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Stored {
    guide: guide::Guide,
    /// Files the filters kept out of the prompt, with why.
    excluded: Vec<(String, String)>,
    /// Hunks cut as noise: path, label, reason.
    left_out: Vec<(String, String, String)>,
    options: GuideOptions,
    /// The pi session that wrote it.
    #[serde(default)]
    chat_id: String,
}

/// A guide's prompt, built from the PR and the options.
struct Built {
    prompt: String,
    changed: Vec<String>,
    excluded: Vec<(String, String)>,
    left_out: Vec<(String, String, String)>,
}

fn build(source: &GuideSource, options: &GuideOptions, nonce: &str) -> Built {
    let mut excluded = vec![];
    let mut included = vec![];
    for file in &source.files {
        // A local review's files that look like secrets never reach pi.
        let secret = || match source.url.starts_with("local:") {
            true => crate::local::secret_reason(file),
            false => None,
        };
        match exclusion(&file.filename, options).or_else(secret) {
            Some(reason) => excluded.push((file.filename.clone(), reason)),
            None => included.push(file),
        }
    }
    let empty = vec![];
    let noise_files: Vec<NoiseFile> = included
        .iter()
        .map(|f| NoiseFile {
            path: &f.filename,
            patch: f.patch.as_deref().unwrap_or_default(),
            blocks: if options.reduce_noise {
                source
                    .noise
                    .get(&f.filename)
                    .map_or(&empty, |b| b.as_slice())
            } else {
                &empty
            },
        })
        .collect();
    let (patches, left_out) = cut_noise(&noise_files);
    let mut diff = String::new();
    for (file, patch) in included.iter().zip(&patches) {
        diff.push_str(&format!("diff --git a/{0} b/{0}\n", file.filename));
        if file.patch.is_none() {
            diff.push_str("(no text diff: binary, or too large)\n");
        }
        diff.push_str(patch);
        if !patch.ends_with('\n') {
            diff.push('\n');
        }
    }
    let files: Vec<(String, u32, u32)> = included
        .iter()
        .map(|f| (f.filename.clone(), f.additions, f.deletions))
        .collect();
    let request = user_message(&source.title, &source.description, &files, &diff, &left_out);
    Built {
        prompt: guide::prompt(
            &instructions(options),
            nonce,
            &request,
            options.draw_pictures,
        ),
        changed: files.into_iter().map(|(p, _, _)| p).collect(),
        excluded,
        left_out: left_out
            .into_iter()
            .map(|l| (l.path.clone(), l.label(), l.reason))
            .collect(),
    }
}

/// Why a prompt does not fit a model, if it does not.
fn too_large(prompt: &str, model: &Model) -> Option<pb::watch_guide_response::TooLarge> {
    let limit = prompt_limit(model.context_window, model.max_tokens)?;
    let tokens = prompt_tokens(prompt);
    (tokens > limit).then(|| pb::watch_guide_response::TooLarge {
        prompt_tokens: tokens,
        limit,
        model: model.id.clone(),
        ..Default::default()
    })
}

/// The id of the pi session writing a PR's guide: letters, digits and dashes, as chat ids are.
fn chat_id(repo: &str, number: u64) -> String {
    let name: String = repo
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    format!("guide-{name}-{number}-{:x}", now_ms())
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub(crate) fn nonce() -> String {
    format!("{:012x}", rand_u64() & 0xffff_ffff_ffff)
}

/// A random number from the standard library's per-process random hasher keys.
fn rand_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(now_ms() as u128);
    h.finish()
}

fn options_proto(o: &GuideOptions) -> pb::GuideOptions {
    pb::GuideOptions {
        style: o.style.clone(),
        custom_instructions: o.custom_instructions.clone(),
        reduce_noise: o.reduce_noise,
        exclude_generated: o.exclude_generated,
        exclude_tests: o.exclude_tests,
        hidden_extensions: o.hidden_extensions.clone(),
        model: o.model.clone(),
        thinking: o.thinking.clone(),
        draw_pictures: o.draw_pictures,
        ..Default::default()
    }
}

pub fn options_of(o: &pb::GuideOptions) -> GuideOptions {
    GuideOptions::normalize(&serde_json::json!({
        "style": o.style, "customInstructions": o.custom_instructions, "reduceNoise": o.reduce_noise,
        "excludeGenerated": o.exclude_generated, "excludeTests": o.exclude_tests,
        "hiddenExtensions": o.hidden_extensions, "model": o.model, "thinking": o.thinking,
        "drawPictures": o.draw_pictures,
    }))
}

/// The stored guide as the page shows it.
fn guide_proto(
    stored: &Stored,
    reviewed: &[bool],
    head_sha: &str,
    written_ms: i64,
    current_head: Option<&str>,
    links: &anvil_core::markdown::Links,
    pictures: &HashMap<usize, pb::Picture>,
) -> pb::Guide {
    let g = &stored.guide;
    let mut unplaced: Vec<pb::GuideUnplaced> = g
        .unplaced
        .iter()
        .map(|p| pb::GuideUnplaced {
            path: p.clone(),
            reason: NOT_PLACED.into(),
            ..Default::default()
        })
        .collect();
    unplaced.extend(stored.excluded.iter().map(|(p, r)| pb::GuideUnplaced {
        path: p.clone(),
        reason: r.clone(),
        ..Default::default()
    }));
    pb::Guide {
        title: g.title.clone(),
        intent: g.intent.clone(),
        sections: g
            .sections
            .iter()
            .enumerate()
            .map(|(i, s)| pb::GuideSection {
                title: s.title.clone(),
                overview_html: render(&s.overview, links, 3),
                files: s
                    .diffs
                    .iter()
                    .map(|d| pb::GuideFile {
                        path: d.file.clone(),
                        summary: d.summary.clone().unwrap_or_default(),
                        ..Default::default()
                    })
                    .collect(),
                reviewed: reviewed.get(i).copied().unwrap_or(false),
                picture: match pictures.get(&i) {
                    Some(p) => Some(p.clone()).into(),
                    // Planned, but no drawing finished or runs (Anvil stopped while it drew).
                    None if s.diagram_brief.is_some() && stored.options.draw_pictures => {
                        Some(stopped()).into()
                    }
                    None => None.into(),
                },
                ..Default::default()
            })
            .collect(),
        unplaced,
        left_out: stored
            .left_out
            .iter()
            .map(|(path, label, reason)| pb::GuideLeftOut {
                path: path.clone(),
                label: label.clone(),
                reason: reason.clone(),
                ..Default::default()
            })
            .collect(),
        head_sha: head_sha.into(),
        options: Some(options_proto(&stored.options)).into(),
        written_ms,
        stale: current_head.is_some_and(|h| h != head_sha),
        chat_id: stored.chat_id.clone(),
        model: stored.options.model.clone(),
        ..Default::default()
    }
}

/// A section's picture to draw: the section, what the writer and critic read, and the planner's brief.
pub struct PictureJob {
    section: usize,
    source: String,
    brief: serde_json::Value,
}

/// The pictures a guide plans (sections with a brief, when it draws pictures) that `pick` keeps, with what the writer
/// and critic read: the section and its files' patches.
fn picture_jobs(
    stored: &Stored,
    source: &GuideSource,
    pick: impl Fn(usize) -> bool,
) -> Vec<PictureJob> {
    if !stored.options.draw_pictures {
        return vec![];
    }
    stored
        .guide
        .sections
        .iter()
        .enumerate()
        .filter(|(i, _)| pick(*i))
        .filter_map(|(i, s)| {
            let mut text = format!("# {}\n\n{}\n", s.title, s.overview);
            for d in &s.diffs {
                let patch = source
                    .files
                    .iter()
                    .find(|f| f.filename == d.file)
                    .and_then(|f| f.patch.as_deref());
                text.push_str(&format!(
                    "\ndiff --git a/{0} b/{0}\n{1}\n",
                    d.file,
                    patch.unwrap_or("(no text diff)")
                ));
            }
            Some(PictureJob {
                section: i,
                source: text,
                brief: s.diagram_brief.clone()?,
            })
        })
        .collect()
}

/// A picture whose drawing ended before it finished (Anvil stopped, Cancel, Regenerate): Draw again draws it.
fn stopped() -> pb::Picture {
    pb::Picture {
        stopped: true,
        ..omitted("Drawing stopped before it finished.")
    }
}

fn omitted(why: &str) -> pb::Picture {
    pb::Picture {
        state: Some(pb::picture::State::Omitted(why.into())),
        ..Default::default()
    }
}

/// Owned by a guide's drawing task: when the task ends, whether finished, aborted (Cancel, Regenerate) or by a panic,
/// the sections it had not drawn stop showing as drawing. Only that guide's (its `written_ms`): a new one may be showing.
struct Leftovers {
    state: watch::Sender<pb::WatchGuideResponse>,
    written_ms: i64,
}

impl Drop for Leftovers {
    fn drop(&mut self) {
        self.state.send_if_modified(|s| {
            let Some(g) = s
                .guide
                .as_option_mut()
                .filter(|g| g.written_ms == self.written_ms)
            else {
                return false;
            };
            let mut changed = false;
            for section in &mut g.sections {
                if matches!(
                    section.picture.as_option().and_then(|p| p.state.as_ref()),
                    Some(pb::picture::State::Drawing(_))
                ) {
                    section.picture = Some(stopped()).into();
                    changed = true;
                }
            }
            changed
        });
    }
}

/// The stored pictures of a guide, by section.
async fn pictures(pool: &SqlitePool, key: &str) -> HashMap<usize, pb::Picture> {
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT section, picture FROM guide_pictures WHERE pr = ?")
            .bind(key)
            .fetch_all(pool)
            .await
            .unwrap_or_default();
    rows.into_iter()
        .filter_map(|(i, p)| Some((i as usize, serde_json::from_str(&p).ok()?)))
        .collect()
}

/// What the guides' work reads and calls: no state of its own, so a handle and a running task each hold a copy.
#[derive(Clone)]
struct Work {
    pool: SqlitePool,
    agent: Agent,
    pr: Handle<PrActor>,
}

/// The guides: a cheap handle to the `guides` server, which owns each PR's run (its state channel, the task writing
/// it and the pictures being drawn). Reads that change no run (the PR, the stored guide, the setup) run in the caller.
#[derive(Clone)]
pub struct Guides {
    work: Work,
    server: Handle<GuidesServer>,
}

fn failed(message: impl Into<String>, answer: &str) -> pb::watch_guide_response::State {
    pb::watch_guide_response::State::Failed(Box::new(pb::watch_guide_response::Failed {
        message: message.into(),
        answer: answer.into(),
        ..Default::default()
    }))
}

/// The server is restarting (or gone): the call is refused, not lost.
fn down(e: CallError) -> AppError {
    AppError::Precondition(format!("The guides are unavailable: {e}"))
}

/// Ends a chat whose run is over or cancelled; its saved session stays on disk. Off the caller's way, and reported.
pub(crate) fn close_chat(agent: &Agent, chat: String) {
    let agent = agent.clone();
    tokio::spawn(async move {
        if let Err(e) = agent.close(&chat).await {
            eprintln!("anvil: closing chat {chat} failed: {e}");
        }
    });
}

impl Guides {
    /// The handle; nothing runs until `child_spec` is started (under `runs_sup`, or by `start`).
    pub fn new(pool: SqlitePool, agent: Agent, pr: Handle<PrActor>) -> Self {
        Self {
            work: Work { pool, agent, pr },
            server: Handle::new(),
        }
    }

    pub fn child_spec(&self) -> ChildSpec {
        ChildSpec::worker("guides", &self.server, ())
    }

    /// Guides on their own tree, outside Anvil's root (tests: another Anvil reading what this one stored).
    pub async fn start(
        pool: SqlitePool,
        agent: Agent,
        pr: Handle<PrActor>,
    ) -> Result<(Self, Root), String> {
        let guides = Self::new(pool, agent, pr);
        let root = Root::start(crate::ROOT_FLAGS, vec![guides.child_spec()]).await?;
        Ok((guides, root))
    }

    /// The same guides, written through another agent.
    pub fn with_agent(&self, agent: Agent) -> Self {
        let mut me = self.clone();
        me.work.agent = agent;
        me
    }

    /// The PR's guide state now, then each change.
    pub async fn watch(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<watch::Receiver<pb::WatchGuideResponse>, AppError> {
        let key = format!("{repo}#{number}");
        let source = self.work.source(repo, number, false).await?;
        let guide = self.work.stored(&key, &source).await?;
        let msg = guides::Attach {
            key,
            head_sha: source.head_sha,
            guide,
        };
        self.server.send(msg).await.map_err(down)
    }

    /// The options to start from, and each model with whether this PR fits it.
    pub async fn setup(&self, repo: &str, number: u64) -> Result<pb::GetSetupResponse, AppError> {
        self.work.setup(repo, number).await
    }

    /// Starts writing a guide; refused while one is being written.
    pub async fn generate(
        &self,
        repo: &str,
        number: u64,
        options: GuideOptions,
    ) -> Result<(), AppError> {
        self.work
            .agent
            .refuse_ai_start()
            .map_err(AppError::Precondition)?;
        let models = self
            .work
            .agent
            .models()
            .await
            .map_err(AppError::Precondition)?;
        let Some(model) = models.into_iter().find(|m| m.id == options.model) else {
            return Err(AppError::Invalid(format!(
                "pi has no model {:?}",
                options.model
            )));
        };
        let key = format!("{repo}#{number}");
        let source = self.work.source(repo, number, false).await?;
        let guide = self.work.stored(&key, &source).await?;
        let msg = guides::Begin {
            attach: guides::Attach {
                key,
                head_sha: source.head_sha,
                guide,
            },
            repo: repo.to_owned(),
            number,
            model,
            options,
            work: self.work.clone(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Draws the guide's pictures that stopped before they finished (no stored picture, though planned), as after a
    /// guide is written: in order, in the background, cancellable. Only for the guide of the PR's current head.
    pub async fn draw_again(&self, repo: &str, number: u64) -> Result<(), AppError> {
        self.work
            .agent
            .refuse_ai_start()
            .map_err(AppError::Precondition)?;
        self.watch(repo, number).await?;
        let key = format!("{repo}#{number}");
        // Claimed before the slow reads, so a second click is refused instead of starting a second drawing.
        self.server
            .send(guides::Claim(key.clone()))
            .await
            .map_err(down)??;
        let prepared = self.work.stopped_pictures(&key, repo, number).await;
        let msg = guides::Draw {
            key,
            label: crate::local::label(repo, number),
            place: Place::Guide {
                repo: repo.to_string(),
                number,
            },
            prepared,
            work: self.work.clone(),
        };
        self.server.send(msg).await.map_err(down)?
    }

    /// Ends the guide being written and its pi (the session stays on disk); the last guide stays.
    pub async fn cancel(&self, repo: &str, number: u64) -> Result<(), AppError> {
        let msg = guides::Cancel(format!("{repo}#{number}"), self.work.agent.clone());
        self.server.send(msg).await.map_err(down)
    }

    /// Cancels every guide being written (Quiet mode), as `cancel` does one.
    pub async fn cancel_all(&self) -> Result<(), AppError> {
        let msg = guides::CancelAll(self.work.agent.clone());
        self.server.send(msg).await.map_err(down)
    }

    pub async fn set_reviewed(
        &self,
        repo: &str,
        number: u64,
        section: usize,
        reviewed: bool,
    ) -> Result<(), AppError> {
        let key = self
            .work
            .set_reviewed(repo, number, section, reviewed)
            .await?;
        let msg = guides::Reviewed {
            key,
            section,
            reviewed,
        };
        self.server.send(msg).await.map_err(down)
    }
}

impl Work {
    async fn source(&self, repo: &str, number: u64, noise: bool) -> Result<GuideSource, AppError> {
        self.pr
            .send(GetGuideSource {
                repo: repo.into(),
                number,
                noise,
            })
            .await
            .map_err(|e| AppError::Precondition(e.to_string()))?
    }

    /// The PR's stored guide, as shown against the PR's current head.
    async fn stored(&self, key: &str, source: &GuideSource) -> Result<Option<pb::Guide>, AppError> {
        let row: Option<(String, i64, String, String)> =
            sqlx::query_as("SELECT head_sha, written_ms, guide, reviewed FROM guides WHERE pr = ?")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        let pictures = pictures(&self.pool, key).await;
        Ok(row.and_then(|(head, written, guide, reviewed)| {
            let stored: Stored = serde_json::from_str(&guide).ok()?;
            let reviewed: Vec<bool> = serde_json::from_str(&reviewed).unwrap_or_default();
            Some(guide_proto(
                &stored,
                &reviewed,
                &head,
                written,
                Some(&source.head_sha),
                &source.links,
                &pictures,
            ))
        }))
    }

    /// The options to start from, and each model with whether this PR fits it.
    pub async fn setup(&self, repo: &str, number: u64) -> Result<pb::GetSetupResponse, AppError> {
        let saved: serde_json::Value = actors::get(&self.pool, OPTIONS)
            .await?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut options = GuideOptions::normalize(&saved);
        if options.model.is_empty() {
            let ai = actors::ai(&self.pool).await?;
            (options.model, options.thinking) = (ai.model, ai.thinking);
        }
        let models = match self.agent.models().await {
            Ok(models) => models,
            Err(unavailable) => {
                return Ok(pb::GetSetupResponse {
                    options: Some(options_proto(&options)).into(),
                    unavailable,
                    ..Default::default()
                });
            }
        };
        let source = self.source(repo, number, options.reduce_noise).await?;
        let built = build(&source, &options, &nonce());
        Ok(pb::GetSetupResponse {
            options: Some(options_proto(&options)).into(),
            models: models
                .iter()
                .map(|m| pb::SetupModel {
                    too_large: too_large(&built.prompt, m)
                        .map(|t| {
                            format!(
                                "This PR is about {} tokens; this model takes {}.",
                                t.prompt_tokens, t.limit
                            )
                        })
                        .unwrap_or_default(),
                    model: Some(crate::rpc::model_proto(m)).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
    }

    async fn ask(
        &self,
        state: &watch::Sender<pb::WatchGuideResponse>,
        chat: &str,
        text: &str,
    ) -> Result<String, String> {
        ask(&self.agent, chat, text, GUIDE_LIMIT, || {
            // The clock starts when the model is free, not while the guide waits its turn.
            state.send_if_modified(|s| match &mut s.state {
                Some(pb::watch_guide_response::State::Writing(w)) if w.waiting => {
                    w.waiting = false;
                    w.started_ms = now_ms();
                    true
                }
                _ => false,
            });
        })
        .await
    }

    async fn write(
        &self,
        repo: &str,
        number: u64,
        options: &GuideOptions,
        model: &Model,
        chat: &str,
        state: &watch::Sender<pb::WatchGuideResponse>,
    ) -> Result<(pb::Guide, Vec<PictureJob>), pb::watch_guide_response::State> {
        let key = format!("{repo}#{number}");
        let source = self
            .source(repo, number, options.reduce_noise)
            .await
            .map_err(|e| failed(message(e), ""))?;
        let nonce = nonce();
        let built = build(&source, options, &nonce);
        if let Some(t) = too_large(&built.prompt, model) {
            return Err(pb::watch_guide_response::State::TooLarge(Box::new(t)));
        }
        let answer = self
            .ask(state, chat, &built.prompt)
            .await
            .map_err(|e| failed(e, ""))?;
        // The donor's retry, as a reply in the same session: pi still has the diff, so only the fix is asked for.
        let raw = match read(&answer, &nonce) {
            Ok(raw) => raw,
            Err(problem) => {
                let (open, close) = guide::markers(&nonce);
                let again = format!(
                    "Your previous response was not valid JSON ({problem}). Inside every string value, escape double \
                     quotes and backslashes, and write line breaks as \\n. Return only the guide JSON between {open} \
                     and {close}."
                );
                let answer = self
                    .ask(state, chat, &again)
                    .await
                    .map_err(|e| failed(e, ""))?;
                read(&answer, &nonce).map_err(|problem| {
                    failed(
                        format!("pi's answer was not a readable guide ({problem})."),
                        &answer,
                    )
                })?
            }
        };
        let guide = validate(&raw, &built.changed).map_err(|e| failed(e, &answer))?;
        let stored = Stored {
            guide,
            excluded: built.excluded,
            left_out: built.left_out,
            options: options.clone(),
            chat_id: chat.to_string(),
        };
        let written = now_ms();
        sqlx::query(
            "INSERT INTO guides (pr, head_sha, written_ms, guide, reviewed) VALUES (?, ?, ?, ?, '[]') \
             ON CONFLICT(pr) DO UPDATE SET head_sha = excluded.head_sha, written_ms = excluded.written_ms, \
             guide = excluded.guide, reviewed = '[]'",
        )
        .bind(&key)
        .bind(&source.head_sha)
        .bind(written)
        .bind(serde_json::to_string(&stored).unwrap_or_default())
        .execute(&self.pool)
        .await
        .map_err(|e| failed(e.to_string(), ""))?;
        // A new guide replaces the last one's pictures; its own are drawn next.
        sqlx::query("DELETE FROM guide_pictures WHERE pr = ?")
            .bind(&key)
            .execute(&self.pool)
            .await
            .map_err(|e| failed(e.to_string(), ""))?;
        let jobs = picture_jobs(&stored, &source, |_| true);
        let drawing = pb::Picture {
            state: Some(pb::picture::State::Drawing(Default::default())),
            ..Default::default()
        };
        let pictures = jobs.iter().map(|j| (j.section, drawing.clone())).collect();
        let guide = guide_proto(
            &stored,
            &[],
            &source.head_sha,
            written,
            None,
            &source.links,
            &pictures,
        );
        Ok((guide, jobs))
    }

    /// The stored guide's pictures with nothing stored, to draw again: its `written_ms`, options and jobs.
    async fn stopped_pictures(
        &self,
        key: &str,
        repo: &str,
        number: u64,
    ) -> Result<(i64, GuideOptions, Vec<PictureJob>), AppError> {
        let row: Option<(String, i64, String)> =
            sqlx::query_as("SELECT head_sha, written_ms, guide FROM guides WHERE pr = ?")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        let Some((head, written_ms, stored)) =
            row.and_then(|(h, w, g)| Some((h, w, serde_json::from_str::<Stored>(&g).ok()?)))
        else {
            return Err(AppError::Precondition("This PR has no guide.".into()));
        };
        let source = self
            .source(repo, number, stored.options.reduce_noise)
            .await?;
        if source.head_sha != head {
            return Err(AppError::Precondition(
                "The PR has new commits since this guide: generate a new one.".into(),
            ));
        }
        let drawn = pictures(&self.pool, key).await;
        let jobs = picture_jobs(&stored, &source, |i| !drawn.contains_key(&i));
        if jobs.is_empty() {
            return Err(AppError::Precondition("No picture is left to draw.".into()));
        }
        Ok((written_ms, stored.options, jobs))
    }

    /// Stores the mark; the PR's key, for the run to show it.
    async fn set_reviewed(
        &self,
        repo: &str,
        number: u64,
        section: usize,
        reviewed: bool,
    ) -> Result<String, AppError> {
        let key = format!("{repo}#{number}");
        let saved: Option<(String, String)> =
            sqlx::query_as("SELECT reviewed, guide FROM guides WHERE pr = ?")
                .bind(&key)
                .fetch_optional(&self.pool)
                .await?;
        let Some((saved, guide)) = saved else {
            return Err(AppError::Precondition("This PR has no guide.".into()));
        };
        let sections = serde_json::from_str::<Stored>(&guide).map_or(0, |s| s.guide.sections.len());
        if section >= sections {
            return Err(AppError::Precondition(format!(
                "The guide has no section {section}."
            )));
        }
        let mut marks: Vec<bool> = serde_json::from_str(&saved).unwrap_or_default();
        if marks.len() <= section {
            marks.resize(section + 1, false);
        }
        marks[section] = reviewed;
        sqlx::query("UPDATE guides SET reviewed = ? WHERE pr = ?")
            .bind(serde_json::to_string(&marks).unwrap_or_default())
            .bind(&key)
            .execute(&self.pool)
            .await?;
        Ok(key)
    }
}

/// One PR's guide: its state channel and the work changing it.
struct Run {
    state: watch::Sender<pb::WatchGuideResponse>,
    /// The guide being written, a monitored task; numbered so a cancelled one's end changes nothing.
    task: Option<(u64, AbortHandle)>,
    /// The sections' pictures being drawn (G8), one after another.
    pictures: Option<AbortHandle>,
    /// A Draw again is preparing its pictures (reading the guide and the PR): a second one is refused.
    claimed: bool,
}

impl Run {
    /// A guide being written or pictures being drawn (or about to be).
    fn busy(&self) -> bool {
        self.claimed
            || self.pictures.as_ref().is_some_and(|p| !p.is_finished())
            || matches!(
                self.state.borrow().state,
                Some(pb::watch_guide_response::State::Writing(_))
            )
    }

    fn stop_pictures(&mut self) {
        if let Some(task) = self.pictures.take() {
            task.abort();
        }
    }

    /// Starts drawing `jobs`, ending any drawing it still had, so no drawing task is ever out of reach of Stop.
    fn start_pictures(
        &mut self,
        work: &Work,
        key: &str,
        label: &str,
        place: Place,
        options: &GuideOptions,
        jobs: Vec<PictureJob>,
    ) {
        self.stop_pictures();
        let (agent, pool, state, key) = (
            work.agent.clone(),
            work.pool.clone(),
            self.state.clone(),
            key.to_string(),
        );
        let (options, label, count) = (options.clone(), label.to_string(), jobs.len());
        let written_ms = state.borrow().guide.as_option().map_or(0, |g| g.written_ms);
        let task = tokio::spawn(async move {
            let _leftovers = Leftovers {
                state: state.clone(),
                written_ms,
            };
            for (i, job) in jobs.into_iter().enumerate() {
                let model = crate::ai::illustrations::PiAsk {
                    agent: agent.clone(),
                    model: options.model.clone(),
                    thinking: options.thinking.clone(),
                    call: QueueCall {
                        label: format!("Picture {} of {count} · {label}", i + 1),
                        place: place.clone(),
                    },
                };
                let picture =
                    match crate::ai::illustrations::draw(&model, &job.source, &job.brief).await {
                        Ok(drawn) => match serde_json::from_value::<pb::Illustration>(drawn) {
                            Ok(ready) => pb::Picture {
                                state: Some(pb::picture::State::Ready(Box::new(ready))),
                                ..Default::default()
                            },
                            Err(e) => omitted(&format!("The picture could not be read back: {e}")),
                        },
                        Err(why) => omitted(&why),
                    };
                let saved = sqlx::query(
                    "INSERT INTO guide_pictures (pr, section, picture) VALUES (?, ?, ?) \
                     ON CONFLICT(pr, section) DO UPDATE SET picture = excluded.picture",
                )
                .bind(&key)
                .bind(job.section as i64)
                .bind(serde_json::to_string(&picture).unwrap_or_default())
                .execute(&pool)
                .await;
                // Shown anyway; only a later Anvil misses it.
                if let Err(e) = saved {
                    eprintln!("anvil: saving a guide picture failed: {e}");
                }
                state.send_modify(|s| {
                    if let Some(section) = s
                        .guide
                        .as_option_mut()
                        .and_then(|g| g.sections.get_mut(job.section))
                    {
                        section.picture = Some(picture).into();
                    }
                });
            }
        });
        self.pictures = Some(task.abort_handle());
    }
}

/// The `guides` server: each PR's run, by `owner/name#n`.
pub struct GuidesServer {
    runs: HashMap<String, Run>,
    started: u64,
}

/// What a finished (or crashed) guide task brings back to the server.
pub struct Written {
    key: String,
    n: u64,
    outcome: Result<Result<(pb::Guide, Vec<PictureJob>), pb::watch_guide_response::State>, Reason>,
    chat: String,
    label: String,
    /// Where the guide shows: the queue links its pictures there.
    place: Place,
    options: GuideOptions,
    work: Work,
}

pub mod guides {
    use super::*;

    /// The PR's run, made from its stored guide when it has none yet.
    pub struct Attach {
        pub key: String,
        pub head_sha: String,
        pub guide: Option<pb::Guide>,
    }
    pub struct Begin {
        pub attach: Attach,
        pub repo: String,
        pub number: u64,
        pub model: Model,
        pub options: GuideOptions,
        pub(super) work: Work,
    }
    pub struct Claim(pub String);
    pub struct Draw {
        pub key: String,
        pub label: String,
        pub place: Place,
        pub prepared: Result<(i64, GuideOptions, Vec<PictureJob>), AppError>,
        pub(super) work: Work,
    }
    pub struct Cancel(pub String, pub Agent);
    pub struct CancelAll(pub Agent);
    pub struct Reviewed {
        pub key: String,
        pub section: usize,
        pub reviewed: bool,
    }

    requests!(GuidesServer, Call {
        Attach => watch::Receiver<pb::WatchGuideResponse>;
        // Opens the guide's chat through the agent.
        Begin => Result<(), AppError>, timeout = INFINITY;
        Claim => Result<(), AppError>;
        Draw => Result<(), AppError>;
        Cancel => ();
        CancelAll => ();
        Reviewed => ();
    });
    casts!(GuidesServer, Cast {});
}

impl GenServer for GuidesServer {
    type Args = ();
    type Call = guides::Call;
    type Cast = guides::Cast;
    type Info = Box<Written>;

    async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self {
            runs: HashMap::new(),
            started: 0,
        })
    }

    async fn handle_info(&mut self, w: Box<Written>, _: &Ctx<Self>) -> Flow {
        let Written {
            key,
            n,
            outcome,
            chat,
            label,
            place,
            options,
            work,
        } = *w;
        let Some(run) = self.runs.get_mut(&key) else {
            return Flow::Continue;
        };
        // Cancelled, or replaced by a newer guide: that one owns the run now.
        if run.task.as_ref().is_none_or(|(m, _)| *m != n) {
            return Flow::Continue;
        }
        run.task = None;
        // pi ends with the guide; its session stays on disk.
        close_chat(&work.agent, chat.clone());
        let mut jobs = vec![];
        run.state.send_modify(|s| match outcome {
            Ok(Ok((guide, drawn))) => {
                s.guide = Some(guide).into();
                s.state = None;
                jobs = drawn;
            }
            Ok(Err(mut e)) => {
                if let pb::watch_guide_response::State::Failed(f) = &mut e {
                    f.chat_id = chat.clone();
                    f.model = options.model.clone();
                }
                s.state = Some(e);
            }
            Err(reason) => {
                s.state = Some(failed(format!("The guide stopped: {reason}"), ""));
            }
        });
        run.start_pictures(&work, &key, &label, place, &options, jobs);
        Flow::Continue
    }
}

impl GuidesServer {
    /// The PR's run, made from its stored guide when it has none; its stale mark follows the PR's head.
    fn attach(&mut self, a: &guides::Attach) -> &mut Run {
        let run = self.runs.entry(a.key.clone()).or_insert_with(|| Run {
            state: watch::Sender::new(pb::WatchGuideResponse {
                guide: a.guide.clone().into(),
                ..Default::default()
            }),
            task: None,
            pictures: None,
            claimed: false,
        });
        // The head may have moved since the guide was written or last watched.
        run.state
            .send_if_modified(|s| match s.guide.as_option_mut() {
                Some(g) if g.stale != (g.head_sha != a.head_sha) => {
                    g.stale = !g.stale;
                    true
                }
                _ => false,
            });
        run
    }
}

impl HandleCall<guides::Attach> for GuidesServer {
    async fn handle_call(
        &mut self,
        a: guides::Attach,
        _: &Ctx<Self>,
    ) -> Reply<Self, guides::Attach> {
        Reply::now(self.attach(&a).state.subscribe())
    }
}

impl HandleCall<guides::Begin> for GuidesServer {
    async fn handle_call(
        &mut self,
        b: guides::Begin,
        me: &Ctx<Self>,
    ) -> Reply<Self, guides::Begin> {
        let guides::Begin {
            attach,
            repo,
            number,
            model,
            options,
            work,
        } = b;
        let key = attach.key.clone();
        self.started += 1;
        let n = self.started;
        let run = self.attach(&attach);
        if matches!(
            run.state.borrow().state,
            Some(pb::watch_guide_response::State::Writing(_))
        ) {
            return Reply::now(Err(AppError::Precondition(
                "A guide is already being written for this PR.".into(),
            )));
        }
        let saved = actors::put(
            &work.pool,
            OPTIONS,
            &serde_json::to_string(&options).unwrap_or_default(),
        )
        .await;
        if let Err(e) = saved {
            return Reply::now(Err(e.into()));
        }
        let chat = chat_id(&repo, number);
        if let Err(e) = work
            .agent
            .open_chat(&chat, &model.id, &options.thinking)
            .await
        {
            return Reply::now(Err(AppError::Precondition(e)));
        }
        let label = crate::local::label(&repo, number);
        let place = Place::Guide {
            repo: repo.clone(),
            number,
        };
        work.agent
            .set_call(
                &chat,
                QueueCall {
                    label: format!("Guide · {label}"),
                    place: place.clone(),
                },
            )
            .await;
        // Borrowed again after the awaits; nothing else ran meanwhile (one message at a time).
        let run = self.attach(&attach);
        run.state.send_modify(|s| {
            s.state = Some(pb::watch_guide_response::State::Writing(Box::new(
                pb::watch_guide_response::Writing {
                    model: model.id.clone(),
                    started_ms: now_ms(),
                    chat_id: chat.clone(),
                    waiting: true,
                    ..Default::default()
                },
            )));
        });
        // A new guide replaces the last one's pictures, drawn or not, and any claim a Draw again left.
        run.claimed = false;
        run.stop_pictures();
        let state = run.state.clone();
        let task = {
            let (work, chat, options) = (work.clone(), chat.clone(), options.clone());
            tokio::spawn(async move {
                work.write(&repo, number, &options, &model, &chat, &state)
                    .await
            })
        };
        run.task = Some((n, task.abort_handle()));
        me.monitor(task, move |outcome| {
            Box::new(Written {
                key,
                n,
                outcome,
                chat,
                label,
                place,
                options,
                work,
            })
        });
        Reply::now(Ok(()))
    }
}

fn busy() -> AppError {
    AppError::Precondition("This guide is being written or its pictures drawn already.".into())
}

impl HandleCall<guides::Claim> for GuidesServer {
    async fn handle_call(
        &mut self,
        guides::Claim(key): guides::Claim,
        _: &Ctx<Self>,
    ) -> Reply<Self, guides::Claim> {
        let Some(run) = self.runs.get_mut(&key) else {
            return Reply::now(Err(AppError::Precondition("This PR has no guide.".into())));
        };
        if run.busy() {
            return Reply::now(Err(busy()));
        }
        run.claimed = true;
        Reply::now(Ok(()))
    }
}

impl HandleCall<guides::Draw> for GuidesServer {
    async fn handle_call(&mut self, d: guides::Draw, _: &Ctx<Self>) -> Reply<Self, guides::Draw> {
        let Some(run) = self.runs.get_mut(&d.key) else {
            return Reply::now(Err(AppError::Precondition("This PR has no guide.".into())));
        };
        run.claimed = false;
        let (written_ms, options, jobs) = match d.prepared {
            Ok(p) => p,
            Err(e) => return Reply::now(Err(e)),
        };
        // A Generate may have started, or finished with a new guide, while the PR was read.
        let showing = run.state.borrow().guide.as_option().map(|g| g.written_ms);
        if run.busy() || showing != Some(written_ms) {
            return Reply::now(Err(busy()));
        }
        let drawing = pb::Picture {
            state: Some(pb::picture::State::Drawing(Default::default())),
            ..Default::default()
        };
        run.state.send_modify(|s| {
            if let Some(g) = s.guide.as_option_mut() {
                for j in &jobs {
                    if let Some(section) = g.sections.get_mut(j.section) {
                        section.picture = Some(drawing.clone()).into();
                    }
                }
            }
        });
        run.start_pictures(&d.work, &d.key, &d.label, d.place, &options, jobs);
        Reply::now(Ok(()))
    }
}

impl HandleCall<guides::Cancel> for GuidesServer {
    async fn handle_call(
        &mut self,
        guides::Cancel(key, agent): guides::Cancel,
        _: &Ctx<Self>,
    ) -> Reply<Self, guides::Cancel> {
        if let Some(run) = self.runs.get_mut(&key) {
            cancel_run(run, &agent);
        }
        Reply::now(())
    }
}

impl HandleCall<guides::CancelAll> for GuidesServer {
    async fn handle_call(
        &mut self,
        guides::CancelAll(agent): guides::CancelAll,
        _: &Ctx<Self>,
    ) -> Reply<Self, guides::CancelAll> {
        // A drawing alone ends by itself: its quick run stops on Quiet mode.
        for run in self.runs.values_mut().filter(|r| r.task.is_some()) {
            cancel_run(run, &agent);
        }
        Reply::now(())
    }
}

/// Ends a guide's run: its task aborted, its pictures stopped and its chat closed.
fn cancel_run(run: &mut Run, agent: &Agent) {
    if let Some((_, task)) = run.task.take() {
        task.abort();
    }
    // A Draw again whose caller went away mid-read never sends its Draw: its claim ends here.
    run.claimed = false;
    run.stop_pictures();
    // Pictures still being drawn stop with the guide (`Leftovers`); the drawn ones stay.
    run.state.send_modify(|s| {
        if let Some(pb::watch_guide_response::State::Writing(w)) = &s.state {
            close_chat(agent, w.chat_id.clone());
        }
        s.state = None;
    });
}

impl HandleCall<guides::Reviewed> for GuidesServer {
    async fn handle_call(
        &mut self,
        r: guides::Reviewed,
        _: &Ctx<Self>,
    ) -> Reply<Self, guides::Reviewed> {
        if let Some(run) = self.runs.get(&r.key) {
            run.state.send_modify(|s| {
                if let Some(g) = s.guide.as_option_mut()
                    && let Some(sec) = g.sections.get_mut(r.section)
                {
                    sec.reviewed = r.reviewed;
                }
            });
        }
        Reply::now(())
    }
}

/// Sends `text` in a chat and returns pi's answer to it, once pi settles, within `limit` (the guide's and the AI
/// review's runs). The wait for a model-queue slot comes first and does not count against `limit`; `on_start` runs
/// once the slot is taken.
pub(crate) async fn ask(
    agent: &Agent,
    chat: &str,
    text: &str,
    limit: Duration,
    on_start: impl FnOnce(),
) -> Result<String, String> {
    let (_, _, _, mut out) = agent.watch(chat).await?;
    agent.send(chat, text, false).await?;
    on_start();
    let collect = async {
        let mut answer = String::new();
        loop {
            match out.recv().await {
                Ok(Out::TextHtml { text, .. }) => answer.push_str(&text),
                Ok(Out::Event(ChatEvent::Finished { .. })) => {
                    return Ok(answer.trim().to_string());
                }
                Ok(Out::Event(ChatEvent::Error { message })) => return Err(message),
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return Err("pi exited".into()),
            }
        }
    };
    tokio::time::timeout(limit, collect)
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "pi did not finish within {} min",
                limit.as_secs() / 60
            ))
        })
}

/// The guide JSON in pi's answer: the marker block, parsed with repair.
fn read(answer: &str, nonce: &str) -> Result<serde_json::Value, String> {
    let block = extract_marked(answer, nonce).ok_or("no complete guide block")?;
    parse_model_json(&block).map_err(|e| {
        let excerpt = json_error_excerpt(&block, &e, 60).unwrap_or_default();
        format!("{e} near {excerpt}")
    })
}

pub(crate) fn message(e: AppError) -> String {
    match e {
        AppError::Invalid(m) | AppError::Precondition(m) | AppError::Host(m, _) => m,
        AppError::Db(e) => e.to_string(),
    }
}

#[cfg(test)]
mod claim_tests {
    use super::*;

    #[tokio::test]
    async fn cancel_ends_a_draw_again_claim_whose_caller_went_away() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        let agent = Agent::new(crate::ai::agent::PiConfig::new(dir.path()));
        let (guides, mut root) = Guides::start(pool, agent.clone(), Handle::new())
            .await
            .unwrap();
        let key = "o/r#1".to_string();
        let attach = guides::Attach {
            key: key.clone(),
            head_sha: "h".into(),
            guide: None,
        };
        guides.server.send(attach).await.unwrap();
        // A Draw again claimed, then its caller dropped before sending Draw.
        guides
            .server
            .send(guides::Claim(key.clone()))
            .await
            .unwrap()
            .unwrap();
        guides
            .server
            .send(guides::Cancel(key.clone(), agent))
            .await
            .unwrap();
        assert!(
            guides
                .server
                .send(guides::Claim(key))
                .await
                .unwrap()
                .is_ok(),
            "the claim ended with Cancel"
        );
        root.shutdown().await;
    }
}
