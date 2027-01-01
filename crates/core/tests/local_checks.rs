use anvil_core::local::checks::*;
use anvil_core::local::pr::{GateInput, GateKind, LocalPrState, gates};
use anvil_core::pr::review_write::ReviewEvent;

#[test]
fn act_lines() {
    let out = parse_act_line(
        r#"{"job":"CI/test   ","jobID":"test","level":"info","msg":"hello\n","raw_output":true,"stage":"Main","step":"Run tests","stepID":["1"],"time":"t"}"#,
    )
    .unwrap();
    assert_eq!(out.job, "CI/test");
    assert_eq!(out.step.as_deref(), Some("Run tests"));
    assert_eq!(out.output.as_deref(), Some("hello\n"));
    assert_eq!(out.step_result, None);

    let ok = parse_act_line(
        r#"{"job":"CI/test","msg":"  ✅  Success - Main Run tests","step":"Run tests","stepResult":"success"}"#,
    )
    .unwrap();
    assert_eq!(ok.step_result, Some(CheckState::Success));
    assert_eq!(ok.output, None);
    let bad = parse_act_line(
        r#"{"job":"CI/test","msg":"  ❌  Failure - Main Run tests","step":"Run tests","stepResult":"failure"}"#,
    )
    .unwrap();
    assert_eq!(bad.step_result, Some(CheckState::Failure));

    let job =
        parse_act_line(r#"{"job":"CI/lint    ","jobResult":"failure","msg":"🏁  Job failed"}"#)
            .unwrap();
    assert_eq!(job.job, "CI/lint");
    assert_eq!(job.job_result, Some(CheckState::Failure));
    assert_eq!(job.step, None);

    let skip = parse_act_line(
        r#"{"job":"CI/mac","level":"info","msg":"🚧  Skipping unsupported platform -- Try running with `-P macos-14=...`"}"#,
    )
    .unwrap();
    assert_eq!(skip.unsupported.as_deref(), Some("macos-14"));
    assert_eq!(ok.unsupported, None);

    assert_eq!(parse_act_line("not json"), None);
    assert_eq!(
        parse_act_line("Error: Could not find any stages to run"),
        None
    );
}

fn job(state: CheckState) -> JobSummary {
    JobSummary {
        state,
        unsupported: None,
    }
}

#[test]
fn every_head_checks_case() {
    use CheckState::*;
    let passed = [job(Success), job(Skipped)];
    let f = |jobs: &[JobSummary]| head_checks(true, Some((RunState::Finished, jobs)));
    assert_eq!(head_checks(false, None), HeadChecks::NoWorkflows);
    assert_eq!(
        head_checks(false, Some((RunState::Finished, &passed))),
        HeadChecks::NoWorkflows
    );
    assert_eq!(
        head_checks(true, Some((RunState::NoJobs, &[]))),
        HeadChecks::NoWorkflows
    );
    assert_eq!(head_checks(true, None), HeadChecks::NotRun);
    assert_eq!(
        head_checks(true, Some((RunState::Interrupted, &passed))),
        HeadChecks::NotRun
    );
    for s in [RunState::Queued, RunState::Running] {
        assert_eq!(head_checks(true, Some((s, &passed))), HeadChecks::Running);
    }
    assert_eq!(
        head_checks(true, Some((RunState::Stopped, &passed))),
        HeadChecks::Stopped
    );
    assert_eq!(f(&[]), HeadChecks::Empty);
    assert_eq!(f(&[job(Skipped), job(Skipped)]), HeadChecks::Empty);
    let unsupported = JobSummary {
        state: Skipped,
        unsupported: Some("macos-14".into()),
    };
    assert_eq!(
        f(&[job(Success), unsupported]),
        HeadChecks::Unsupported("macos-14".into())
    );
    assert_eq!(f(&[job(Success), job(Failure)]), HeadChecks::Failed);
    assert_eq!(f(&[job(Success), job(Cancelled)]), HeadChecks::Failed);
    assert_eq!(f(&passed), HeadChecks::Passed);
}

#[test]
fn states_round_trip() {
    for s in CheckState::ALL {
        assert_eq!(CheckState::parse(s.as_str()), Some(s));
    }
    for s in RunState::ALL {
        assert_eq!(RunState::parse(s.as_str()), Some(s));
    }
    assert_eq!(CheckState::parse("Success"), None);
}

#[test]
fn container_name_matches_acts() {
    // Worked by hand from act's createContainerName: non-alphanumerics to '-', one pass of "--" to "-", the sha256 of
    // that, the name cut to 63 and trimmed of '-'.
    assert_eq!(
        act_container(
            "Pull request/Rust tests -- and clippy on the whole workspace, with a long name"
        ),
        "act-Pull-request-Rust-tests--and-clippy-on-the-whole-workspace-68776ae1e645fc0d36c238e04b972821031de241e63040787c57211f081928a2"
    );
}

#[test]
fn act_args_stay_in_containers_without_secrets() {
    let a = act_args("/c/.forgejo/workflows", "/c/event.json", "anvil");
    let has = |x: &str| a.iter().any(|v| v == x);
    let pair = |k: &str, v: &str| a.windows(2).any(|w| w[0] == k && w[1] == v);
    assert_eq!(a[0], "pull_request");
    assert!(pair("-W", "/c/.forgejo/workflows"));
    assert!(pair("-e", "/c/event.json"));
    assert!(pair("-s", "GITHUB_TOKEN=unused"));
    assert!(pair("--container-options-policy", "restrict"));
    assert!(pair("--container-daemon-socket", "-"));
    assert!(pair("--env", "GITHUB_REPOSITORY=local/anvil"));
    for f in ["--env-file", "--secret-file", "--var-file", "--input-file"] {
        assert!(pair(f, "/dev/null"), "{f}");
    }
    assert!(has("--json") && has("--rm") && has("--no-cache-server"));
    for bad in ["-b", "--bind", "--privileged"] {
        assert!(!has(bad), "{bad}");
    }
    let platforms: Vec<&String> = a
        .windows(2)
        .filter(|w| w[0] == "-P")
        .map(|w| &w[1])
        .collect();
    assert_eq!(platforms.len(), PLATFORMS.len());
    for p in platforms {
        let (_, image) = p.split_once('=').unwrap();
        assert!(!image.starts_with('-'), "{p} runs on the host");
    }
}

#[test]
fn each_gate_says_its_words() {
    let reviews = vec![(ReviewEvent::Approve, "h".to_owned())];
    let says = |checks: HeadChecks| {
        let g = gates(&GateInput {
            state: LocalPrState::Open,
            title: "T",
            reviews: &reviews,
            head_sha: "h",
            unanswered: false,
            checks,
            contact_merges: false,
        });
        let c = g.into_iter().find(|g| g.kind == GateKind::Checks).unwrap();
        (c.passed, c.says)
    };
    let cases = [
        (HeadChecks::NoWorkflows, true, "No checks ran"),
        (HeadChecks::Passed, true, "Checks passed at the head"),
        (HeadChecks::NotRun, false, "checks have not run at the head"),
        (
            HeadChecks::Running,
            false,
            "checks are still running at the head",
        ),
        (HeadChecks::Failed, false, "checks failed at the head"),
        (
            HeadChecks::Stopped,
            false,
            "checks were stopped at the head",
        ),
        (
            HeadChecks::Empty,
            false,
            "the checks at the head ran no job",
        ),
        (
            HeadChecks::Unsupported("macos-14".into()),
            false,
            "a job needs runs-on macos-14, which has no image here",
        ),
    ];
    for (c, pass, words) in cases {
        assert_eq!(says(c), (pass, words.to_owned()));
    }
}

fn command(name: &str, command: &str) -> CheckCommand {
    CheckCommand {
        name: name.into(),
        command: command.into(),
    }
}

#[test]
fn workflow_files_then_commands_then_nothing() {
    let saved = [command("Tests", "make test")];
    let dir = ".github/workflows";
    assert_eq!(
        ChecksSource::of(Some(dir), &saved),
        ChecksSource::Workflows(dir)
    );
    assert_eq!(ChecksSource::of(None, &saved), ChecksSource::Commands);
    assert_eq!(ChecksSource::of(None, &[]), ChecksSource::Nothing);
}

#[test]
fn a_commands_workflow_has_one_job_with_a_step_each() {
    let typed = "echo '${{ github.token }}'\necho \"two\" \u{2028}\u{85}";
    let text = commands_workflow(
        None,
        &[command("Tests", "make test"), command("${{", typed)],
    );
    assert!(!text.contains(['\u{2028}', '\u{85}']), "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["on"], "pull_request");
    let job = &v["jobs"]["run"];
    assert_eq!(v["jobs"].as_object().unwrap().len(), 1);
    assert_eq!(COMMANDS_JOB, format!("{}/run", v["name"].as_str().unwrap()));
    assert_eq!(job["container"], STANDARD_IMAGE);
    let steps = job["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3, "{steps:?}");
    assert_eq!(steps[0]["uses"], "actions/checkout@v4");
    assert_eq!(steps[1]["name"], "Tests");
    assert_eq!(steps[1]["run"], "make test");
    // Each `${{` is act's expression for the text itself, so the shell gets what was typed.
    let run = steps[2]["run"].as_str().unwrap();
    assert!(run.contains("${{ '${{' }} github.token }}"), "{run}");
    assert_eq!(run.replace("${{ '${{' }}", "${{"), typed);
    assert_eq!(steps[2]["name"], "${{ '${{' }}");
}

#[test]
fn just_is_installed_only_in_the_standard_container_and_only_when_used() {
    let installs = |image, line: &str| {
        commands_workflow(image, &[command("T", line)]).contains("Install just")
    };
    for line in ["just test", "cd web && just", "(just a; b)"] {
        assert!(installs(None, line), "{line}");
        assert!(!installs(Some("anvil-checks-x"), line), "{line}");
    }
    for line in ["make test", "npm run adjust", "./just x", "just-lint"] {
        assert!(!installs(None, line), "{line}");
    }
}

#[test]
fn commands_that_cannot_be_saved_say_why() {
    let why = |c: &[CheckCommand]| commands_refusal(c).unwrap_or_default();
    assert_eq!(why(&[command("a", "x"), command("b", "x\ny")]), "");
    assert!(why(&[command(" ", "x")]).contains("needs a name"));
    assert!(why(&[command("a\nb", "x")]).contains("one line"));
    assert!(why(&[command("a", " ")]).contains("needs a command line"));
    assert!(why(&[command("a", "x"), command("a ", "y")]).contains("Two commands"));
}
