//! Local checks (issue d91b8a40): a repository's own workflow files run through act in containers, recorded per
//! commit and job. The states, what act's `--json` lines say, act's arguments, and what a head's checks mean for a
//! Local PR's merge.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// A job's or a step's state, in Forgejo's status words so the Checks tab reads it as it reads Forgejo's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Waiting,
    Running,
    Success,
    Failure,
    Cancelled,
    Skipped,
}

impl CheckState {
    pub const ALL: [Self; 6] = [
        Self::Waiting,
        Self::Running,
        Self::Success,
        Self::Failure,
        Self::Cancelled,
        Self::Skipped,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Running => "running",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    pub fn finished(self) -> bool {
        !matches!(self, Self::Waiting | Self::Running)
    }
}

/// Where one run of a head's workflows stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Queued,
    Running,
    /// act exited; its jobs say how.
    Finished,
    /// The reader stopped it.
    Stopped,
    /// Anvil stopped while it was queued or running.
    Interrupted,
    /// act found no job for the event.
    NoJobs,
}

impl RunState {
    pub const ALL: [Self; 6] = [
        Self::Queued,
        Self::Running,
        Self::Finished,
        Self::Stopped,
        Self::Interrupted,
        Self::NoJobs,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Stopped => "stopped",
            Self::Interrupted => "interrupted",
            Self::NoJobs => "no_jobs",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    /// The run is no longer going.
    pub fn ended(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

/// What `head_checks` reads of a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobSummary {
    pub state: CheckState,
    /// The `runs-on` label act skipped the job for: it has no image here.
    pub unsupported: Option<String>,
}

/// What the checks at a head mean for its merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeadChecks {
    /// No workflow files at the head, or none of their jobs runs for a pull request.
    NoWorkflows,
    NotRun,
    Running,
    Passed,
    Failed,
    Stopped,
    /// A job needs this `runs-on` label, which has no image here.
    Unsupported(String),
    /// The run finished with no job that passed.
    Empty,
}

/// What a group's finish does with the checks at its Local PR's head.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FinishCi {
    /// Not picked up yet, or still running: wait.
    Wait,
    /// No workflow runs for the PR: nothing to wait for.
    NoChecks,
    Green,
    Red,
    /// The checks can't pass here; the words say why and who decides.
    Held(String),
}

/// What finish does at a head's checks.
pub fn finish_ci(checks: &HeadChecks) -> FinishCi {
    match checks {
        HeadChecks::NotRun | HeadChecks::Running => FinishCi::Wait,
        HeadChecks::NoWorkflows => FinishCi::NoChecks,
        HeadChecks::Passed => FinishCi::Green,
        HeadChecks::Failed | HeadChecks::Stopped => FinishCi::Red,
        HeadChecks::Unsupported(label) => FinishCi::Held(format!(
            "a job needs runs-on {label}, which has no image here: the point of contact decides; don't edit workflows for it"
        )),
        HeadChecks::Empty => FinishCi::Held(
            "the checks ran no job: the point of contact decides; don't edit workflows for it"
                .into(),
        ),
    }
}

/// The head's checks from whether it has workflow files and its newest run (its state and jobs).
pub fn head_checks(has_workflows: bool, run: Option<(RunState, &[JobSummary])>) -> HeadChecks {
    let Some((state, jobs)) = run.filter(|_| has_workflows) else {
        return if has_workflows {
            HeadChecks::NotRun
        } else {
            HeadChecks::NoWorkflows
        };
    };
    match state {
        RunState::NoJobs => HeadChecks::NoWorkflows,
        RunState::Interrupted => HeadChecks::NotRun,
        RunState::Queued | RunState::Running => HeadChecks::Running,
        RunState::Stopped => HeadChecks::Stopped,
        RunState::Finished => {
            if let Some(label) = jobs.iter().find_map(|j| j.unsupported.clone()) {
                HeadChecks::Unsupported(label)
            } else if jobs
                .iter()
                .any(|j| !matches!(j.state, CheckState::Success | CheckState::Skipped))
            {
                HeadChecks::Failed
            } else if jobs.iter().any(|j| j.state == CheckState::Success) {
                HeadChecks::Passed
            } else {
                HeadChecks::Empty
            }
        }
    }
}

/// One line of act's `--json` output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActLine {
    /// `<workflow name>/<job name>`, without act's padding.
    pub job: String,
    pub step: Option<String>,
    pub step_result: Option<CheckState>,
    pub job_result: Option<CheckState>,
    /// A step's own output (`raw_output`).
    pub output: Option<String>,
    pub msg: String,
    /// The label of a "Skipping unsupported platform" line.
    pub unsupported: Option<String>,
}

/// One `--json` line of act, or none when it is not one of act's JSON objects.
pub fn parse_act_line(line: &str) -> Option<ActLine> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let text = |k: &str| v.get(k).and_then(Value::as_str);
    let msg = text("msg").unwrap_or_default().to_owned();
    let unsupported = msg
        .contains("Skipping unsupported platform")
        .then(|| msg.split("-P ").nth(1)?.split('=').next())
        .flatten()
        .map(str::to_owned);
    Some(ActLine {
        job: text("job").unwrap_or_default().trim().to_owned(),
        step: text("step").map(str::to_owned).filter(|s| !s.is_empty()),
        step_result: text("stepResult").and_then(CheckState::parse),
        job_result: text("jobResult").and_then(CheckState::parse),
        output: (v.get("raw_output").and_then(Value::as_bool) == Some(true)).then(|| msg.clone()),
        msg,
        unsupported,
    })
}

/// The name act gives a job's container (and its volume; the other is `<name>-env`): act's
/// `createContainerName("act", job)`.
pub fn act_container(job: &str) -> String {
    let name: String = format!("act-{job}")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .replace("--", "-");
    let hash = Sha256::digest(name.as_bytes());
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    let trimmed = name[..name.len().min(63)].trim_matches('-');
    format!("{trimmed}-{hex}")
}

/// Every `runs-on` label with an image; any other is skipped by act, and holds the merge. None maps to the host.
pub const PLATFORMS: [(&str, &str); 4] = [
    ("ubuntu-latest", "catthehacker/ubuntu:act-latest"),
    ("ubuntu-24.04", "catthehacker/ubuntu:act-24.04"),
    ("ubuntu-22.04", "catthehacker/ubuntu:act-22.04"),
    ("self-hosted", "node:24-bookworm"),
];

/// act's arguments for a pull request's run: in containers only, without the reader's token, secrets or files, and
/// with the workflow's container options restricted.
pub fn act_args(workflows_dir: &str, event_path: &str, repo_name: &str) -> Vec<String> {
    let mut a: Vec<String> = [
        "pull_request",
        "-W",
        workflows_dir,
        "-e",
        event_path,
        "--json",
        "--rm",
        "--pull=false",
        "--container-daemon-socket",
        "-",
        "--container-options-policy",
        "restrict",
        "--no-cache-server",
        "-s",
        "GITHUB_TOKEN=unused",
        "--env-file",
        "/dev/null",
        "--secret-file",
        "/dev/null",
        "--var-file",
        "/dev/null",
        "--input-file",
        "/dev/null",
    ]
    .map(str::to_owned)
    .into();
    a.extend([
        "--env".into(),
        format!("GITHUB_REPOSITORY=local/{repo_name}"),
    ]);
    for (label, image) in PLATFORMS {
        a.extend(["-P".into(), format!("{label}={image}")]);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_ci_maps_each_head_state() {
        assert_eq!(finish_ci(&HeadChecks::NotRun), FinishCi::Wait);
        assert_eq!(finish_ci(&HeadChecks::Running), FinishCi::Wait);
        assert_eq!(finish_ci(&HeadChecks::NoWorkflows), FinishCi::NoChecks);
        assert_eq!(finish_ci(&HeadChecks::Passed), FinishCi::Green);
        assert_eq!(finish_ci(&HeadChecks::Failed), FinishCi::Red);
        assert_eq!(finish_ci(&HeadChecks::Stopped), FinishCi::Red);
        let FinishCi::Held(w) = finish_ci(&HeadChecks::Unsupported("gpu".into())) else {
            panic!()
        };
        assert!(
            w.contains("runs-on gpu") && w.contains("point of contact decides"),
            "{w}"
        );
        let FinishCi::Held(w) = finish_ci(&HeadChecks::Empty) else {
            panic!()
        };
        assert!(w.contains("don't edit workflows"), "{w}");
    }
}
