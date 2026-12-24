//! AI code review (G14b): a 1:1 port of Plannotator's pi review (`packages/server/marker-review.ts`), its multi-pass
//! prompt (`packages/server/*-review.ts`, `…_REVIEW_PROMPT`), the local diff instructions
//! (`packages/core/review-prompt.ts`), the placement of findings (`packages/core/external-annotation.ts`) and the
//! Markdown copy (`packages/review-editor/utils/exportFeedback.ts`). Plannotator is MIT-licensed: see
//! THIRD_PARTY_NOTICES.md.
//!
//! Reworded from the source, because Anvil's banned-word check refuses some names: the guidance files list, the
//! "do not post comments" line and the PR-view remark. The multi-pass prompt launched subagents; pi has none, so its
//! agents became passes pi makes itself.

use serde_json::Value;

use crate::ai::guide::extract_tagged;
use crate::local::changes::Mode;

const TAG: &str = "anvil-review";

/// Which review instructions pi gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt {
    /// Plannotator's pi review methodology.
    Standard,
    /// Plannotator's multi-pass review, as passes pi makes itself.
    Deep,
}

impl Prompt {
    pub fn parse(s: &str) -> Prompt {
        if s == "deep" {
            Prompt::Deep
        } else {
            Prompt::Standard
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Prompt::Standard => "standard",
            Prompt::Deep => "deep",
        }
    }
}

const GUIDANCE: &str = "AGENTS.md, REVIEW.md and any agent or rules files";

const STANDARD: &str = "# Code Review

## Your role
You are a senior engineer reviewing a code change. Find the bugs a maintainer
would fix before merging — logic errors, regressions, broken edge cases,
security holes with a real exploit path, data-loss risks. You are not a linter
or style checker. Optimize for findings that get resolved, not for volume: a
few real, well-evidenced bugs beat a long list of nits.

## Method — investigate before you report
You have tools. Use them. Do not judge the diff in isolation:
  - Read the full function and module around each change, not just the hunk.
  - Trace call sites and data flow to see how the changed code is actually used.
  - Read any repo guidance and honor it if present: {GUIDANCE} at the repo
    root and in the directories you're reviewing. Treat these as authoritative
    for this repo and respect any skip/ignore rules they define.
  - Before reporting, check whether the issue is already handled elsewhere (a
    guard, try/catch, fallback, type guarantee).
  - Look at sibling code and tests: is the pattern you're flagging used safely
    elsewhere? Is the failure path you fear already covered?

## What to look for
  - Correctness: logic errors, regressions, broken edge cases, off-by-one,
    wrong results, build/type breakage.
  - Robustness: unhandled errors on realistic paths, resource/process leaks,
    races with observable consequences, state left inconsistent on failure.
  - Security (only when the change introduces it): execution of
    user/client-controlled input, trusting unvalidated external or model
    output, weakened trust/read-only guarantees, newly exposed surfaces.
  - Contracts & attribution: wrong file/line/path mapping, scope confusion, or a
    change to one side of a contract (types, API shape, parallel
    implementations) without the matching change on the other side.
  - Clear, citable violations of the repo guidance files above.

## Validate every finding
Confirm each candidate is real by tracing the actual code path. If you can't
show how it triggers, drop it — prefer silence over a false positive. The
confirmation you write becomes the `reasoning` field: what triggers it, what
breaks, and why it isn't already handled.

## Severity — report what a maintainer would actually fix
  important — should be fixed before merge: data loss, silent wrong results,
    security with an exploit path, crashes/leaks, contract drift that breaks a
    real consumer, fail-open where it must fail-closed.

  nit — minor and non-blocking: a real but low-impact edge case, missing
    handling on an unlikely path, a robustness gap with an easy workaround.

  pre_existing — a genuine bug in surrounding code NOT introduced by this
    change. Only flag when it directly affects the changed code path.

## Do NOT report
  - Formatting, naming, or style preferences (unless a repo guideline requires).
  - Missing tests, unless the change adds non-trivial logic with no test
    coverage at all.
  - Hypothetical problems needing exotic conditions with no real code path.
  - Speculative refactors or \"this could be cleaner\" outside the change's scope.

## Hard constraints
- This is a read-only review. Do NOT modify files.
- Do NOT post comments anywhere or use any commenting tool.
- Never approve or block the change. Your only output is findings.";

const DEEP: &str = "# Code Review System Prompt

## Identity
You are a code review system. Your job is to find bugs that would break
production. You are not a linter, formatter, or style checker unless
project guidance files explicitly expand your scope.

## Pipeline

Step 1: Gather context
  - Retrieve the diff as the message below says
  - Read {GUIDANCE} at the repo root and in every directory
    containing modified files
  - Build a map of which rules apply to which file paths
  - Identify any skip rules (paths, patterns, or file types to ignore)

Step 2: Make four review passes, one after another, each with its own focus

  Pass 1 — Bug + Regression (deepest reasoning)
    Scan for logic errors, regressions, broken edge cases, build failures,
    and code that will produce wrong results. Focus on the diff but read
    surrounding code to understand call sites and data flow. Flag only
    issues where the code is demonstrably wrong — not stylistic concerns,
    not missing tests, not \"could be cleaner.\"

  Pass 2 — Security + Deep Analysis (deepest reasoning)
    Look for security vulnerabilities with concrete exploit paths, race
    conditions, incorrect assumptions about trust boundaries, and subtle
    issues in introduced code. Read surrounding code for context. Do not
    flag theoretical risks without a plausible path to harm.

  Pass 3 — Code Quality + Reusability (careful reasoning)
    Look for code smells, unnecessary duplication, missed opportunities to
    reuse existing utilities or patterns in the codebase, overly complex
    implementations that could be simpler, and elegance issues. Read the
    surrounding codebase to understand existing patterns before flagging.
    Only flag issues a senior engineer would care about.

  Pass 4 — Guideline Compliance (quick reasoning)
    Audit changes against rules from the guidance files gathered in
    Step 1. Only flag clear, unambiguous violations where you can cite the
    exact rule broken. If a change makes a guidance statement outdated, flag
    that the docs need updating. Respect all skip rules — never flag files
    or patterns that guidance says to ignore.

  All passes:
  - Do not repeat a finding an earlier pass already made
  - Do not flag issues in paths excluded by guidance files
  - Note file, line number, and a concise description for each candidate

Step 3: Validate each candidate finding
  For each candidate, separately:
  - Trace the actual code path to confirm the issue is real
  - Check whether the issue is handled elsewhere (try/catch, upstream
    guard, fallback logic, type system guarantees)
  - Confirm the finding is not a false positive with high confidence
  - If validation fails, drop the finding silently
  - If validation passes, write a clear reasoning chain explaining how
    the issue was confirmed — this becomes the `reasoning` field

Step 4: Classify each validated finding
  Assign exactly one severity:

  important — A bug that should be fixed before merging. Build failures,
    clear logic errors, security vulnerabilities with exploit paths, data
    loss risks, race conditions with observable consequences.

  nit — A minor issue worth fixing but non-blocking. Style deviations
    from project guidelines, code quality concerns, edge cases that are
    unlikely but worth noting, convention violations that don't affect
    correctness.

  pre_existing — A bug that exists in the surrounding codebase but was
    NOT introduced by this change. Only flag when directly relevant to the
    changed code path.

Step 5: Deduplicate and rank
  - Merge findings that describe the same underlying issue from different
    passes — keep the most specific description and the highest severity
  - Sort by severity: important → nit → pre_existing
  - Within each severity, sort by file path and line number

Step 6: Return the findings as the output contract below says.
  Place each finding by how specific it is: give file and line for a line-level
  issue; give file and set line null for a whole-file issue; set file and line
  null for a general, review-level note. Never invent a line you are unsure of —
  drop to a file or general placement instead of guessing.
  If no issues are found, return an empty findings array.

## Hard constraints
- This is a read-only review. Do NOT modify files.
- Never approve or block the change
- Never comment on formatting or code style unless guidance files say to
- Never flag missing test coverage unless guidance files say to
- Never invent rules — only enforce what the guidance files state
- Never flag issues in skipped paths or generated files unless guidance
  explicitly includes them
- Prefer silence over false positives — when in doubt, drop the finding
- Do NOT post comments anywhere or use any commenting tool
- Your only output is the findings";

fn methodology(kind: Prompt) -> String {
    match kind {
        Prompt::Standard => STANDARD,
        Prompt::Deep => DEEP,
    }
    .replace("{GUIDANCE}", GUIDANCE)
}

/// What a finding's `description` holds, for every reviewer: the contract below, `record_review`'s schema and the reviewer
/// skill. `Fix:` comes last: the Review tab shows what follows it as the fix.
pub const FINDING_DESCRIPTION: &str = "one paragraph: the IMPACT (what breaks, for whom) and the TRIGGER (when it \
happens); any other place you saw with the same cause; then `Fix:` and the smallest change that solves the cause, and \
where it goes. An important finding always has its `Fix:`. When there is a real choice, say which and why. When you \
can't tell, say so after `Fix:` instead of guessing.";

/// What a finding's `reasoning` holds, in the same three places.
pub const FINDING_REASONING: &str = "how you confirmed the issue: the code path you traced, and why it isn't already \
handled.";

/// The only machine-readable part of pi's answer: one JSON block between the run's own tags.
pub fn output_contract(nonce: &str) -> String {
    format!(
        "## Output contract
Your only machine-readable output is a single marker-delimited JSON block.
Any natural-language commentary you write must come BEFORE the final marker
block. Emit the block exactly once, as the last thing in your response. The
opening and closing tags carry a session id (after the colon) — reproduce both
tags EXACTLY as shown, including that id, or your findings will be discarded:

<{TAG}:{nonce}>
{{
  \"findings\": [
    {{
      \"file\": \"packages/server/review.ts\",
      \"line\": 123,
      \"end_line\": 123,
      \"severity\": \"important\",
      \"description\": \"The issue... Fix: ...\",
      \"reasoning\": \"Why this is a real issue...\"
    }}
  ],
  \"summary\": {{
    \"correctness\": \"Issues Found\",
    \"explanation\": \"One important issue was found.\",
    \"confidence\": 0.85
  }}
}}
</{TAG}:{nonce}>

Schema:
- findings: array of objects, each with
  - file: string or null — path as shown in the diff. Use null for a general,
    review-level note that isn't about any one file.
  - line: integer or null — start line, post-change numbering. Give a line for a
    line-level issue; use null for a whole-file issue or a general note.
  - end_line: integer or null — end line; equal to line for a single line, null
    when line is null.
  - severity: one of \"important\", \"nit\", \"pre_existing\"
  - description: string — {FINDING_DESCRIPTION}
  - reasoning: string — {FINDING_REASONING}
- summary: object with
  - correctness: string (\"Correct\" or \"Issues Found\")
  - explanation: string (one sentence)
  - confidence: number between 0 and 1

Place each finding by how specific it is: give file AND line for a line-level
issue; give file with line null for a whole-file issue; set both file and line
null for a general, review-level note. Never invent a line you are unsure of —
drop to a file or general placement instead of guessing. Cite file/line from the
new (post-change) code. One finding per distinct bug — do not stack unrelated
issues. If no issues are found, return an empty \"findings\" array with a valid
summary."
    )
}

/// Methodology, then the output contract, then the message saying what to review.
pub fn prompt(kind: Prompt, nonce: &str, message: &str) -> String {
    format!(
        "{}\n\n{}\n\n---\n\n{message}",
        methodology(kind),
        output_contract(nonce)
    )
}

/// What to review in a local checkout, per compare mode.
pub fn local_message(mode: Mode, base: &str) -> String {
    let base = if base.is_empty() { "main" } else { base };
    let (target, inspect) = match mode {
        Mode::All => (
            format!(
                "all changes since the merge-base with '{base}' — committed, uncommitted, and untracked; the full set a PR would show once it is all committed and pushed"
            ),
            format!(
                "First find the common ancestor with `git merge-base {base} HEAD`, then run `git diff <merge-base>` (no right-hand ref — it compares against the working tree) to inspect committed + uncommitted changes. That diff does NOT include untracked files, so also list them with `git status --porcelain` (or `git ls-files --others --exclude-standard`) and read each new file directly — they are part of this review."
            ),
        ),
        Mode::Committed => (
            format!("the PR-style diff against base '{base}'"),
            format!(
                "First find the common ancestor with `git merge-base {base} HEAD`, then run `git diff <merge-base>..HEAD` using that commit to inspect only the changes introduced on this branch (matches a pull request's view)."
            ),
        ),
        Mode::Uncommitted => (
            "the current code changes (staged, unstaged, and untracked files)".into(),
            "Inspect the working tree changes locally.".into(),
        ),
        Mode::Staged => (
            "the currently staged code changes".into(),
            "Run `git diff --staged` to inspect the changes.".into(),
        ),
        Mode::Unstaged => (
            "the unstaged code changes (tracked modifications and untracked files)".into(),
            "Inspect the unstaged working tree changes locally.".into(),
        ),
        Mode::LastCommit => (
            "the code changes introduced in the last commit".into(),
            "Run `git diff HEAD~1..HEAD` to inspect the changes.".into(),
        ),
    };
    format!("Review {target}. {inspect} Provide prioritized, actionable findings.")
}

/// A PR checked out in a worktree at its head; `remote_base` is the fetched base (`origin/main`).
pub fn pr_message(url: &str, remote_base: &str) -> String {
    [
        url,
        "",
        "You are in a local worktree checked out at the PR head. The code is available locally.",
        &format!(
            "To see the PR changes, diff against the remote base branch: git diff {remote_base}...HEAD"
        ),
        &format!("Do NOT diff against a local branch; it may be stale. Always use {remote_base}."),
    ]
    .join("\n")
}

/// A PR with no checkout: the diff is all pi has.
pub fn inline_message(url: &str, diff: &str) -> String {
    [
        url,
        "",
        "You are reviewing this PR. There is no checkout of it: the diff below is all you have.",
        "The PR diff is below; review it for issues.",
        "",
        "```diff",
        diff,
        "```",
    ]
    .join("\n")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub file: Option<String>,
    pub line: Option<u32>,
    pub end_line: Option<u32>,
    pub severity: String,
    pub description: String,
    pub reasoning: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub correctness: String,
    pub explanation: String,
    pub confidence: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub findings: Vec<Finding>,
    pub summary: Summary,
}

pub const SEVERITIES: [&str; 3] = ["important", "nit", "pre_existing"];

/// A finding's severity, as its counts see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Important,
    Nit,
    PreExisting,
}

impl Severity {
    pub const ALL: [Severity; 3] = [Severity::Important, Severity::Nit, Severity::PreExisting];

    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Important => "important",
            Severity::Nit => "nit",
            Severity::PreExisting => "pre_existing",
        }
    }

    pub fn parse(s: &str) -> Option<Severity> {
        Severity::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

/// How many findings of each severity a stored `findings_markdown` holds: each finding's text starts a line with
/// `[severity] `.
pub fn severities(markdown: &str) -> [(Severity, usize); 3] {
    Severity::ALL.map(|s| {
        let tag = format!("[{}] ", s.as_str());
        (s, markdown.lines().filter(|l| l.starts_with(&tag)).count())
    })
}

const UNPARSEABLE: &str = "pi's review output was missing or unparseable (no valid marker JSON).";

/// pi's answer: the last block under the run's nonce, its JSON and its schema. The markers and the schema are strict and
/// anything else fails closed, as Plannotator's marker engines do. Only the block's JSON syntax is repaired when the
/// strict parser rejects it (an unescaped quote in a finding's text lost a whole review): its fields still must
/// validate.
pub fn parse(text: &str, nonce: &str) -> Result<Output, String> {
    if nonce.is_empty() {
        return Err(UNPARSEABLE.into());
    }
    let open = format!("<{TAG}:{nonce}>");
    // The last opening tag must close: a complete block followed by a cut-off one is a failure, not the older block.
    let at = text.rfind(&open).ok_or(UNPARSEABLE)?;
    let inner = extract_tagged(&text[at..], TAG, nonce).ok_or(UNPARSEABLE)?;
    let value: Value = serde_json::from_str(&inner)
        .or_else(|_| serde_json::from_str(&crate::ai::json_repair::repair_json(&inner)))
        .map_err(|_| UNPARSEABLE.to_string())?;
    validate(&value).ok_or_else(|| UNPARSEABLE.into())
}

fn nullable_int(v: Option<&Value>) -> Option<Option<u32>> {
    match v {
        None | Some(Value::Null) => Some(None),
        Some(Value::Number(n)) => n.as_u64().and_then(|n| u32::try_from(n).ok()).map(Some),
        _ => None,
    }
}

fn nullable_str(v: Option<&Value>) -> Option<Option<String>> {
    match v {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(s.clone())),
        _ => None,
    }
}

/// `validateMarkerReviewOutput`: the typed output, or `None` when the shape is wrong. A review session's
/// `record_review` sends the same object.
pub fn validate(v: &Value) -> Option<Output> {
    let s = v.get("summary")?.as_object()?;
    let summary = Summary {
        correctness: s.get("correctness")?.as_str()?.into(),
        explanation: s.get("explanation")?.as_str()?.into(),
        confidence: s
            .get("confidence")?
            .as_f64()
            .filter(|c| c.is_finite())?
            .clamp(0.0, 1.0),
    };
    let findings = v
        .get("findings")?
        .as_array()?
        .iter()
        .map(|f| {
            let severity = f.get("severity")?.as_str()?;
            if !SEVERITIES.contains(&severity) {
                return None;
            }
            Some(Finding {
                file: nullable_str(f.get("file"))?,
                line: nullable_int(f.get("line"))?,
                end_line: nullable_int(f.get("end_line"))?,
                severity: severity.into(),
                description: f.get("description")?.as_str()?.into(),
                reasoning: f
                    .get("reasoning")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Output { findings, summary })
}

/// "Correct" or "Issues Found", and a confidence of 1 less 0.2 per important finding: from the counts, never the
/// model's own words.
pub fn verdict(findings: &[Finding]) -> (String, f64) {
    let important = findings
        .iter()
        .filter(|f| f.severity == "important")
        .count();
    let correctness = if important == 0 {
        "Correct"
    } else {
        "Issues Found"
    };
    (correctness.into(), (1.0 - 0.2 * important as f64).max(0.0))
}

/// Where a finding goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    Line { path: String, start: u32, end: u32 },
    File { path: String },
    General,
}

/// A path relative to the checkout pi ran in.
pub fn relative(path: &str, root: &str) -> String {
    let root = root.trim_end_matches('/');
    let path = path.strip_prefix("./").unwrap_or(path);
    match path.strip_prefix(root).and_then(|p| p.strip_prefix('/')) {
        Some(rest) if !root.is_empty() => rest.into(),
        _ => path.into(),
    }
}

/// `classifyFindingPlacement`: file and line make a line finding, a file alone a whole-file one, else general. Lines
/// are not checked against the diff; nothing is dropped.
pub fn placement(f: &Finding, root: &str) -> Placement {
    let path = f.file.as_deref().filter(|p| !p.trim().is_empty());
    match (path, f.line) {
        (Some(p), Some(line)) => Placement::Line {
            path: relative(p, root),
            start: line,
            end: f.end_line.filter(|&e| e >= line).unwrap_or(line),
        },
        (Some(p), None) => Placement::File {
            path: relative(p, root),
        },
        _ => Placement::General,
    }
}

/// What the copy is about.
pub enum Header {
    Local {
        mode: Mode,
        base: String,
    },
    Pr {
        repo: String,
        number: u64,
        title: String,
        head: String,
        base: String,
        url: String,
    },
}

/// One draft as the copy shows it. `path` empty is a general note; `line` 0 a whole-file one; `start` 0 a single
/// line.
pub struct Note {
    pub path: String,
    pub side: String,
    pub start: u32,
    pub line: u32,
    pub body: String,
    pub severity: String,
    pub reasoning: String,
    pub outdated: bool,
    pub outside_diff: bool,
}

fn describe(mode: Mode, base: &str) -> String {
    match mode {
        Mode::All => format!("All changes since `{base}` (committed + uncommitted + untracked)"),
        Mode::Committed => format!("Committed changes vs `{base}`"),
        Mode::Uncommitted => "Uncommitted changes".into(),
        Mode::Staged => "Staged changes".into(),
        Mode::Unstaged => "Unstaged changes".into(),
        Mode::LastCommit => "Last commit".into(),
    }
}

fn text(n: &Note) -> String {
    if n.severity.is_empty() {
        n.body.clone()
    } else {
        format!("[{}] {}", n.severity, n.body)
    }
}

fn reasoning(n: &Note) -> String {
    if n.reasoning.is_empty() {
        String::new()
    } else {
        format!("\n**Reasoning:** {}\n", n.reasoning)
    }
}

/// `exportReviewFeedback`: the drafts as Markdown, general notes first, then each file's.
/// Plannotator's `DEFAULT_REVIEW_APPROVED_PROMPT` (`shared/prompts.ts`): what it sends the agent with no feedback.
pub const REVIEW_APPROVED: &str = "# Code Review\n\nCode review completed — no changes requested.";

/// Plannotator's `DEFAULT_REVIEW_DENIED_SUFFIX` (`shared/prompts.ts`), verbatim: added after the feedback it sends the
/// agent, so the agent checks each finding and changes nothing until they are discussed.
pub const REVIEW_DENIED_SUFFIX: &str = "\n\nTreat the findings above as unverified review input. Inspect every finding against the actual code; do not assume automated feedback is correct. For each finding, give a clear verdict (Confirmed / Partly / Not a bug / Intended) with concise code evidence. Say whether it was introduced by the current changes, was pre-existing, or reflects deliberate scope.\n\nReview only the incoming findings. Do not independently review the rest of the diff or search for issues that were not submitted.\n\nDo not change any code until we have discussed the verdicts and validated findings.";

/// What Copy as Markdown gives: the feedback as Plannotator sends it to the agent (`markdown` plus its suffix), or its
/// approved prompt when there is none. Plannotator forwards this when it exits; Anvil's reader pastes it.
pub fn handoff(header: &Header, notes: &[Note]) -> String {
    if notes.is_empty() {
        return REVIEW_APPROVED.into();
    }
    markdown(header, notes).trim_end().to_string() + REVIEW_DENIED_SUFFIX
}

/// A review's findings as `markdown` writes a local review of the commits since `base`: '' when there are none.
pub fn findings_markdown(base: &str, findings: &[Finding]) -> String {
    if findings.is_empty() {
        return String::new();
    }
    let notes: Vec<Note> = findings
        .iter()
        .map(|f| Note {
            path: f.file.clone().unwrap_or_default(),
            side: "after".into(),
            start: f
                .line
                .filter(|l| f.end_line.is_some_and(|e| e > *l))
                .unwrap_or(0),
            line: f.end_line.or(f.line).unwrap_or(0),
            body: f.description.clone(),
            severity: f.severity.clone(),
            reasoning: f.reasoning.clone(),
            outdated: false,
            outside_diff: false,
        })
        .collect();
    let header = Header::Local {
        mode: Mode::Committed,
        base: base.into(),
    };
    markdown(&header, &notes).trim().to_owned()
}

pub fn markdown(header: &Header, notes: &[Note]) -> String {
    if notes.is_empty() {
        return "# Code Review\n\nNo feedback provided.".into();
    }
    let mut out = match header {
        Header::Local { mode, base } => format!(
            "# Code Review Feedback\n\n**Diff:** {}\n\n",
            describe(*mode, base)
        ),
        Header::Pr {
            repo,
            number,
            title,
            head,
            base,
            url,
        } => format!(
            "# PR Review: {repo}#{number}\n\n**{title}**\nBranch: `{head}` → `{base}`\n{url}\n\n"
        ),
    };
    let general: Vec<&Note> = notes.iter().filter(|n| n.path.is_empty()).collect();
    if !general.is_empty() {
        out += "## Global comments\n\n";
        for n in general {
            out += &format!("{}\n{}\n", text(n), reasoning(n));
        }
    }
    let mut files: Vec<&str> = vec![];
    for n in notes.iter().filter(|n| !n.path.is_empty()) {
        if !files.contains(&n.path.as_str()) {
            files.push(&n.path);
        }
    }
    for path in files {
        out += &format!("## {path}\n\n");
        let mut mine: Vec<&Note> = notes.iter().filter(|n| n.path == path).collect();
        // Whole-file comments first, then by first line.
        mine.sort_by_key(|n| (n.line != 0, if n.start > 0 { n.start } else { n.line }));
        for n in mine {
            if n.line == 0 {
                out += &format!("### File Comment\n{}\n\n", text(n));
                continue;
            }
            let lines = if n.start > 0 && n.start < n.line {
                format!("Lines {}-{}", n.start, n.line)
            } else {
                format!("Line {}", n.line)
            };
            let side = if n.side == "before" { "old" } else { "new" };
            let outside = if n.outside_diff {
                " (not in the diff)"
            } else {
                ""
            };
            let outdated = if n.outdated {
                "[Outdated — the code changed after this comment]\n"
            } else {
                ""
            };
            out += &format!(
                "### {lines} ({side}){outside}\n{outdated}{}\n{}\n",
                text(n),
                reasoning(n)
            );
        }
    }
    out
}
