//! Ported from the donor's `lib/pr-checks.ts` (the generic half), on Forgejo's data: Actions jobs of a commit's
//! runs, with their steps, and the commit's other statuses. `current_checks` keeps the newest run of each workflow
//! and event, and the newest attempt of each job.
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckStep {
    pub name: String,
    pub number: u32,
    /// queued | in_progress | completed
    pub status: String,
    pub conclusion: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckRun {
    pub id: i64,
    pub number: i64,
    pub workflow_id: String,
    pub event: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrCheck {
    /// `job:<id>` | `status:<id>`
    pub id: String,
    /// actions | status
    pub kind: String,
    pub name: String,
    /// The workflow file, or the status's context.
    pub workflow: String,
    /// queued | in_progress | completed
    pub status: String,
    pub conclusion: Option<String>,
    pub url: String,
    pub description: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub run: Option<CheckRun>,
    pub job_id: i64,
    pub attempt: u32,
    pub steps: Vec<CheckStep>,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn time(at: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// "2m 47s" from a start and, once completed, an end; empty before it starts or when the times disagree.
pub fn check_duration(
    status: &str,
    started_at: Option<&str>,
    completed_at: Option<&str>,
    now: i64,
) -> String {
    if !matches!(status, "in_progress" | "completed") {
        return String::new();
    }
    let Some(start) = started_at.and_then(time) else {
        return String::new();
    };
    let end = if status == "completed" {
        completed_at.and_then(time)
    } else {
        Some(now)
    };
    let Some(end) = end.filter(|e| *e >= start) else {
        return String::new();
    };
    let s = (end - start) / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m {}s", s / 3600, (s % 3600) / 60, s % 60),
    }
}

/// Forgejo's job or step state as the donor's status and conclusion: waiting and blocked are queued.
fn job_state(state: &str) -> (&'static str, Option<String>) {
    match state {
        "running" => ("in_progress", None),
        "success" | "failure" | "cancelled" | "skipped" => ("completed", Some(state.to_string())),
        _ => ("queued", None),
    }
}

/// A commit status as a check, counted as the queue counts it (`host::checks`): warning passes.
fn status_state(state: &str) -> (&'static str, Option<String>) {
    match state {
        "success" | "warning" => ("completed", Some("success".into())),
        "failure" => ("completed", Some("failure".into())),
        "error" => ("completed", Some("error".into())),
        "skipped" => ("completed", Some("skipped".into())),
        _ => ("in_progress", None),
    }
}

fn optional(v: &Value, key: &str) -> Option<String> {
    Some(text(v, key).to_string()).filter(|s| !s.is_empty())
}

/// The event of a run a schedule started, as Forgejo's `trigger_event` names it.
pub const SCHEDULE: &str = "schedule";

/// What started a run: the workflow's trigger. Forgejo's `event` is `push` on a scheduled run too (the push that
/// registered the schedule); local runs have only `event`.
fn run_event(run: &Value) -> &str {
    match text(run, "trigger_event") {
        "" => text(run, "event"),
        trigger => trigger,
    }
}

/// The newest run a schedule started of each workflow among `runs`: (workflow, the commit it ran at), by workflow.
pub fn latest_scheduled(runs: &[Value]) -> Vec<(String, String)> {
    let mut newest: BTreeMap<&str, &Value> = BTreeMap::new();
    let id = |r: &Value| r.get("id").and_then(Value::as_i64);
    for run in runs.iter().filter(|r| run_event(r) == SCHEDULE) {
        let last = newest.entry(text(run, "workflow_id")).or_insert(run);
        if id(run) > id(last) {
            *last = run;
        }
    }
    newest
        .into_iter()
        .map(|(workflow, run)| (workflow.to_string(), text(run, "commit_sha").to_string()))
        .collect()
}

/// One job of a run (`GET /actions/jobs/{id}`, with its steps). It runs from its first step's start to its last's end.
pub fn from_forgejo_job(job: &Value, run: &Value) -> PrCheck {
    let (status, conclusion) = job_state(text(job, "status"));
    let steps: Vec<CheckStep> = job
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|s| {
            let (status, conclusion) = job_state(text(s, "status"));
            CheckStep {
                name: text(s, "name").to_string(),
                number: s.get("number").and_then(Value::as_u64).unwrap_or(0) as u32,
                status: status.into(),
                conclusion,
                started_at: optional(s, "started"),
                completed_at: optional(s, "stopped"),
            }
        })
        .collect();
    let id = job.get("id").and_then(Value::as_i64).unwrap_or_default();
    PrCheck {
        id: format!("job:{id}"),
        kind: "actions".into(),
        name: text(job, "name").to_string(),
        workflow: text(run, "workflow_id").to_string(),
        status: status.into(),
        conclusion,
        url: optional(job, "html_url").unwrap_or_else(|| text(run, "html_url").to_string()),
        description: String::new(),
        started_at: steps.iter().find_map(|s| s.started_at.clone()),
        completed_at: steps.iter().rev().find_map(|s| s.completed_at.clone()),
        run: Some(CheckRun {
            id: run.get("id").and_then(Value::as_i64).unwrap_or_default(),
            number: run
                .get("index_in_repo")
                .and_then(Value::as_i64)
                .unwrap_or_default(),
            workflow_id: text(run, "workflow_id").to_string(),
            event: run_event(run).to_string(),
            title: text(run, "title").to_string(),
        }),
        job_id: id,
        attempt: job.get("attempt").and_then(Value::as_u64).unwrap_or(1) as u32,
        steps,
    }
}

/// A commit status that is not a Forgejo Actions job (those come from the jobs list). Relative targets are made
/// absolute on `base`.
pub fn from_forgejo_status(status: &Value, base: &str, repo: &str) -> Option<PrCheck> {
    let target = text(status, "target_url");
    if target.contains(&format!("{repo}/actions/runs/")) {
        return None;
    }
    let url = if target.starts_with('/') {
        format!("{}{target}", base.trim_end_matches('/'))
    } else {
        target.to_string()
    };
    let (state, conclusion) = status_state(text(status, "status"));
    let id = status.get("id").and_then(Value::as_i64).unwrap_or_default();
    Some(PrCheck {
        id: format!("status:{id}"),
        kind: "status".into(),
        name: text(status, "context").to_string(),
        workflow: text(status, "context").to_string(),
        status: state.into(),
        conclusion,
        url,
        description: text(status, "description").to_string(),
        started_at: optional(status, "created_at"),
        completed_at: optional(status, "updated_at"),
        ..Default::default()
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckGroup {
    Attention,
    Running,
    Passed,
    Skipped,
}

impl CheckGroup {
    pub fn as_str(self) -> &'static str {
        match self {
            CheckGroup::Attention => "attention",
            CheckGroup::Running => "running",
            CheckGroup::Passed => "passed",
            CheckGroup::Skipped => "skipped",
        }
    }
}

pub fn check_group(status: &str, conclusion: Option<&str>) -> CheckGroup {
    match (status, conclusion) {
        (s, _) if s != "completed" => CheckGroup::Running,
        (_, Some("success")) => CheckGroup::Passed,
        (_, Some("skipped" | "neutral")) => CheckGroup::Skipped,
        _ => CheckGroup::Attention,
    }
}

pub fn check_label(status: &str, conclusion: Option<&str>) -> &'static str {
    if status != "completed" {
        return if status == "in_progress" {
            "Running"
        } else {
            "Queued"
        };
    }
    match conclusion.unwrap_or_default() {
        "success" => "Passed",
        "failure" => "Failed",
        "cancelled" => "Cancelled",
        "skipped" => "Skipped",
        "neutral" => "Neutral",
        "error" => "Error",
        _ => "Needs attention",
    }
}

fn group_of(c: &PrCheck) -> CheckGroup {
    check_group(&c.status, c.conclusion.as_deref())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CheckCounts {
    pub attention: usize,
    /// Of `attention`: cancelled, not failed (a newer run replaced it, or someone stopped it).
    pub cancelled: usize,
    pub running: usize,
    pub passed: usize,
    pub skipped: usize,
}

pub fn check_counts(checks: &[PrCheck]) -> CheckCounts {
    let mut n = CheckCounts::default();
    for c in checks {
        match group_of(c) {
            CheckGroup::Attention => {
                n.attention += 1;
                n.cancelled += usize::from(c.conclusion.as_deref() == Some("cancelled"));
            }
            CheckGroup::Running => n.running += 1,
            CheckGroup::Passed => n.passed += 1,
            CheckGroup::Skipped => n.skipped += 1,
        }
    }
    n
}

/// The Checks tab's count, "5/6": passed of the checks that decide, skipped and neutral ones left out; empty when
/// none decide.
pub fn check_tally(checks: &[PrCheck]) -> String {
    let n = check_counts(checks);
    let deciding = n.attention + n.running + n.passed;
    if deciding == 0 {
        return String::new();
    }
    format!("{}/{deciding}", n.passed)
}

/// Compact outcomes, without making skipped or neutral checks look like failures.
pub fn check_summary(checks: &[PrCheck]) -> String {
    if checks.is_empty() {
        return "No checks reported".into();
    }
    let n = check_counts(checks);
    if n.attention > 0 {
        let verb = if n.attention == 1 {
            "check needs"
        } else {
            "checks need"
        };
        return format!("{} {verb} attention", n.attention);
    }
    let skipped = checks
        .iter()
        .filter(|c| c.status == "completed" && c.conclusion.as_deref() == Some("skipped"))
        .count();
    let neutral = n.skipped - skipped;
    [
        (n.running, "running"),
        (n.passed, "passed"),
        (skipped, "skipped"),
        (neutral, "neutral"),
    ]
    .iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, word)| format!("{count} {word}"))
    .collect::<Vec<_>>()
    .join(" · ")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckFilter {
    All,
    Attention,
    Running,
}

/// Attention first, then running, passed, skipped; by name within each.
pub fn ordered_checks(checks: &[PrCheck], filter: CheckFilter) -> Vec<PrCheck> {
    let rank = |c: &PrCheck| group_of(c) as u8;
    let mut shown: Vec<PrCheck> = checks
        .iter()
        .filter(|c| match filter {
            CheckFilter::All => true,
            CheckFilter::Attention => group_of(c) == CheckGroup::Attention,
            CheckFilter::Running => group_of(c) == CheckGroup::Running,
        })
        .cloned()
        .collect();
    shown.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    shown
}

/// Why a check can't run again on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoRerun {
    /// A commit status: another service ran it.
    Status,
    /// A local run runs whole.
    Local,
    Superseded,
    NotFailed,
    /// The forge has no call for it.
    Unserved,
    /// The forge was asked and refused, for this reason.
    Refused(String),
}

impl NoRerun {
    pub fn why(&self) -> &str {
        match self {
            Self::Status => "Another service reported this check: run it again there.",
            Self::Local => "These checks run again together, not one by one.",
            Self::Superseded => "A newer run replaced this one.",
            Self::NotFailed => "Only a failed check can run again.",
            Self::Unserved => "This Forgejo's API can't run a job again.",
            Self::Refused(why) => why,
        }
    }
}

/// What the check itself says about running again; whether its forge can is the forge's to say.
pub fn can_rerun(c: &PrCheck, superseded: bool) -> Result<(), NoRerun> {
    if c.run.is_none() {
        Err(NoRerun::Status)
    } else if superseded {
        Err(NoRerun::Superseded)
    } else if group_of(c) != CheckGroup::Attention {
        Err(NoRerun::NotFailed)
    } else {
        Ok(())
    }
}

/// Whether the check failed: cancelled is not a failure to fix.
pub fn failed(c: &PrCheck) -> bool {
    group_of(c) == CheckGroup::Attention && c.conclusion.as_deref() != Some("cancelled")
}

fn workflow_key(run: &CheckRun) -> (String, String) {
    (run.workflow_id.clone(), run.event.clone())
}

/// The checks that count for a commit, and the superseded ones: only the newest run of each workflow and event, and
/// the newest attempt of each job in it. A run skipped whole (a label that isn't Anvil's) replaces none that ran.
/// Statuses stay as reported. A clean list comes back unchanged.
pub fn current_checks(checks: Vec<PrCheck>) -> (Vec<PrCheck>, Vec<PrCheck>) {
    // Whether any of the run's jobs ran, then its id: a run that ran beats a newer one that didn't.
    let mut latest: HashMap<(String, String), (bool, i64)> = HashMap::new();
    for c in &checks {
        if let Some(run) = &c.run {
            let this = (group_of(c) != CheckGroup::Skipped, run.id);
            let best = latest.entry(workflow_key(run)).or_insert(this);
            *best = (*best).max(this);
        }
    }
    // The newest attempt of each job name in each run.
    let mut newest: HashMap<(i64, String), (u32, i64)> = HashMap::new();
    for c in &checks {
        if let Some(run) = &c.run {
            let best = newest
                .entry((run.id, c.name.clone()))
                .or_insert((c.attempt, c.job_id));
            *best = (*best).max((c.attempt, c.job_id));
        }
    }
    let (mut current, mut superseded) = (Vec::new(), Vec::new());
    for c in checks {
        let keep = match &c.run {
            None => true,
            Some(run) => {
                latest.get(&workflow_key(run)).map(|l| l.1) == Some(run.id)
                    && newest.get(&(run.id, c.name.clone())) == Some(&(c.attempt, c.job_id))
            }
        };
        if keep {
            current.push(c)
        } else {
            superseded.push(c)
        }
    }
    (current, superseded)
}

/// Two distinct runs of one workflow and event among a commit's runs (Forgejo's `ActionRun` JSON).
pub fn has_superseded_runs(runs: &[Value]) -> bool {
    let mut seen: HashMap<(String, String), i64> = HashMap::new();
    for run in runs {
        let id = run.get("id").and_then(Value::as_i64).unwrap_or_default();
        let key = (
            text(run, "workflow_id").to_string(),
            run_event(run).to_string(),
        );
        match seen.insert(key, id) {
            Some(other) if other != id => return true,
            _ => {}
        }
    }
    false
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07]*(\x07|\x1b\\)|\r").unwrap()
});

/// A log without terminal escapes (colours, cursor moves) or carriage returns, for display.
pub fn strip_ansi(text: &str) -> String {
    ANSI.replace_all(text, "").into_owned()
}
