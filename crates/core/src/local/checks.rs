//! Local checks (issue d91b8a40): a repository's own workflow files, else its saved commands, run through act in
//! containers, recorded per commit and job. The states, what act's `--json` lines say, act's arguments, and what a head's
//! checks mean for a Local PR's merge.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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

/// What a head's checks are: its workflow files, else the repository's saved commands, else nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChecksSource {
    /// The workflow files in this folder.
    Workflows(&'static str),
    Commands,
    Nothing,
}

impl ChecksSource {
    /// The one order, from the head's folder of workflow files and the repository's saved commands.
    pub fn of(workflows: Option<&'static str>, commands: &[CheckCommand]) -> Self {
        match workflows {
            Some(dir) => Self::Workflows(dir),
            None if commands.is_empty() => Self::Nothing,
            None => Self::Commands,
        }
    }
}

/// One of a repository's saved check commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckCommand {
    pub name: String,
    pub command: String,
}

/// Why these commands can't be saved, if they can't.
pub fn commands_refusal(commands: &[CheckCommand]) -> Option<String> {
    let mut names = std::collections::HashSet::new();
    commands.iter().find_map(|c| {
        if c.name.trim().is_empty() {
            Some("A command needs a name.".into())
        } else if c.name.chars().any(char::is_control) {
            Some("A command's name is one line.".into())
        } else if c.command.trim().is_empty() {
            Some(format!("\"{}\" needs a command line.", c.name))
        } else if !names.insert(c.name.trim()) {
            Some(format!("Two commands are named \"{}\".", c.name))
        } else {
            None
        }
    })
}

/// What the checks at a head mean for its merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeadChecks {
    /// Nothing to run at the head (no workflow files, no saved commands), or no job for a pull request.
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

/// The head's checks from whether it has anything to run and its newest run (its state and jobs).
pub fn head_checks(has_checks: bool, run: Option<(RunState, &[JobSummary])>) -> HeadChecks {
    let Some((state, jobs)) = run.filter(|_| has_checks) else {
        return if has_checks {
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

/// The container a repository's commands run in when it has no Dockerfile.
pub const STANDARD_IMAGE: &str = "node:24-bookworm";

/// The job a run of saved commands records, as act names it: `<workflow name>/<job id>`.
pub const COMMANDS_JOB: &str = "Commands/run";

/// The tag of the image built from a repository's Dockerfile: one per repository.
pub fn checks_image(repo: &str) -> String {
    let hash = Sha256::digest(repo.as_bytes());
    let hex: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("anvil-checks-{hex}:latest")
}

/// Installs `just` in the standard container. The archives' SHA-256 are from the release's SHA256SUMS.
const INSTALL_JUST: &str = r#"case "$(uname -m)" in
  aarch64 | arm64) arch=aarch64 sum=0f87f3faa0b6de4316e75e599543d9011476299702015191ad085870466125ca ;;
  x86_64) arch=x86_64 sum=c8f0c3c43a4ad4061857a491dce23427f2828f24cff2ebb6dd8d8024ba79a131 ;;
  *) echo "Anvil has no just for $(uname -m): add a .forgejo/Dockerfile that installs it." >&2; exit 1 ;;
esac
curl -fsSL --retry 3 -o /tmp/just.tar.gz "https://github.com/casey/just/releases/download/1.60.0/just-1.60.0-$arch-unknown-linux-musl.tar.gz"
echo "$sum  /tmp/just.tar.gz" | sha256sum -c -
tar -xzf /tmp/just.tar.gz -C /usr/local/bin just
"#;

/// The workflow that runs a repository's saved commands: one job, a step each, in `image` (built from its Dockerfile)
/// or the standard container. Written as JSON, which is YAML. act reads no job's `timeout-minutes`: the run's hour is
/// held by the actor's wait on act.
pub fn commands_workflow(image: Option<&str>, commands: &[CheckCommand]) -> String {
    // act reads `${{` in names and commands as an expression; this one's value is `${{` itself.
    let typed = |s: &str| s.replace("${{", "${{ '${{' }}");
    // act answers the checkout itself by copying the clone into the container: nothing is downloaded.
    let mut steps = vec![json!({ "name": "Check out", "uses": "actions/checkout@v4" })];
    let uses_just = commands.iter().any(|c| {
        c.command
            .split(|ch: char| !(ch.is_alphanumeric() || "-_./".contains(ch)))
            .any(|word| word == "just")
    });
    if image.is_none() && uses_just {
        steps.push(json!({ "name": "Install just", "run": INSTALL_JUST }));
    }
    steps.extend(
        commands
            .iter()
            .map(|c| json!({ "name": typed(&c.name), "run": typed(&c.command) })),
    );
    let workflow = json!({
        "name": "Commands",
        "on": "pull_request",
        "jobs": { "run": {
            "runs-on": "self-hosted",
            // Also what makes act run the steps with `sh`: with no `container`, its default is bash.
            "container": image.unwrap_or(STANDARD_IMAGE),
            "steps": steps,
        } },
    });
    // JSON leaves these as they are; YAML refuses them, or reads a line break.
    workflow
        .to_string()
        .chars()
        .map(|c| match c {
            '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}' | '\u{feff}' => {
                format!("\\u{:04x}", u32::from(c))
            }
            c => c.to_string(),
        })
        .collect()
}

/// Every `runs-on` label with an image; any other is skipped by act, and holds the merge. None maps to the host.
pub const PLATFORMS: [(&str, &str); 4] = [
    ("ubuntu-latest", "catthehacker/ubuntu:act-latest"),
    ("ubuntu-24.04", "catthehacker/ubuntu:act-24.04"),
    ("ubuntu-22.04", "catthehacker/ubuntu:act-22.04"),
    ("self-hosted", STANDARD_IMAGE),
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
