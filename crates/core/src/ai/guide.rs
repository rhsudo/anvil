//! A guide: a PR read as ordered sections, each with prose and the files it covers. One pi call writes it. Adapted from
//! plannotator's guided review (`packages/core/guide-prompt.ts` at 8e5321554: the prompt, the marker output contract
//! for engines without a schema flag, and `validateGuideOutput`). The prompt's wording is neutralized: no hosted-forge
//! or other-agent names, no instructions to run diff or PR commands (Anvil inlines the diff and the PR body).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ai::guide_noise::LeftOut;
use crate::ai::illustration::{ILLUSTRATION_PLANNER_DIRECTIVE, normalize_brief};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileRef {
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub title: String,
    /// Markdown.
    pub overview: String,
    pub diffs: Vec<FileRef>,
    /// The planner's brief for this section's picture (G8, the donor's `diagramBrief`); None: no picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagram_brief: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub title: String,
    pub intent: String,
    pub sections: Vec<Section>,
    /// Changed files no section holds, in the PR's order.
    pub unplaced: Vec<String>,
}

pub const NO_SECTIONS: &str = "No sections survived validation";

pub const GUIDE_PROMPT: &str = r#"# Guided review

## Identity
You are a senior engineer who deeply understands this changeset and is organizing it into a guided review: an ordered
sequence of chapters that let a reviewer understand the change in one sitting. The chapters are ordered the way the work
was reasoned through, not by file path or diff size.

You are NOT hunting for bugs and NOT writing a findings report. Chapter the diff and, for each chapter, tell the reviewer
what changed, why it exists, and what it implies: the "this is a big diff, but here is the key part" orientation a
reviewer cannot get from reading files in path order.

## Voice
Write like a colleague explaining the change to another capable engineer, in plain English: assume the reader is
skilled but has never seen this codebase. The diff renders next to your words, so your words carry the why and the
shape of the change, not the code.
- Short sentences. Twenty-five words is the ceiling and most are shorter. One idea per sentence.
- Plain words. Say file, function, module, request, the server. Say what a thing does the first time you name it, then
  use the same name every time.
- Code names go in backticks, and a sentence must still read as English with them covered up. Two per sentence at most.
- No verdicts and no selling: not "elegant", "robust", "seamless", "critically", "importantly", "simply". State the fact.

## Speed
The pull request, its changed files and its diff are below. Reading them once, carefully, is the job. Do not use tools
to look for the repository or other files: you are organizing a diff you can already see. Fast and well-organized
beats thorough and late.

## Output structure

### title
One line: the pull request's title, verbatim or lightly tightened.

### intent
1-2 sentences: why this changeset exists, from the pull request's description, or from the changes themselves.

### sections
Each section is a chapter: a title, an overview, and one or more file references.

#### How to ORDER sections
Order by IMPORTANCE, not by file path, diff size, or the order things happened. The reviewer should be able to stop
after any chapter and have already seen everything that matters most:
1. The most important chapter comes first: the implementation heart, the part that, once understood, unlocks
   everything else.
2. Then the consequences, in decreasing signal: call sites updated, downstream logic adjusted, tests for the new
   behavior. Tests go with the code they exercise unless they are trivial.
3. Glue and low-signal changes come LAST, grouped together: wiring, imports, renames, config, generated files. Give
   that chapter an honest plain title ("Wiring and config", "Housekeeping") and a one-or-two-sentence overview.

#### How to CHUNK sections
A section is a logical unit of change, not a file and not a folder. If three files changed for one reason, that is ONE
section referencing three files. Never default to one section per file. When a changeset carries more than one distinct
piece of work, give each its own chapters: unrelated work never shares a chapter.

#### Section fields
- **title**: concept-level, e.g. "Payment localization module". NEVER a file name paraphrase.
- **overview**: Markdown, 2-6 sentences. What changed, concretely; why it exists, with non-obvious decisions ("X
  instead of Y because Z"); and the key implications for behavior, contracts, performance or operations. Where one
  section carries most of the risk, say so plainly. Use a `> [!IMPORTANT]` or `> [!WARNING]` line only for a genuinely
  high-risk behavioral or contract change. Backticks around file names, symbols and config keys; **bold** at most one
  clause; bullets only for 3+ parallel changes; a fenced code block of 2-5 lines only when code says it better. Never
  paste diff hunks.
- **diffs**: one or more file references, each with:
  - **file**: the EXACT path from the Changed files list. Copy it; never invent, abbreviate or re-case it.
  - **summary**: 1-2 sentences on what the change in THIS file does, from its hunks. Not where it sits, and not a
    repeat of the overview. For a trivial change, one short clause.

### unplacedFiles
Always present; an empty array when every file is placed. Changed files so low-signal that a section would be diluted
by them. This should be rare: a glue file belongs in the trailing grouped chapter.

## Hard constraints
- Every changed file appears in EXACTLY ONE place: one section's diffs, or unplacedFiles. Never both, never twice,
  never omitted.
- Typically 2-6 sections, never more than 10. One section is fine for a small change; do not pad.
- No em-dashes and no double hyphen standing in for one. No emoji.

## Calibration: guide, not review
Explain and orient. Surfacing implications and where the risk is IS orientation. If you notice what looks like a real
bug, mention it briefly in that section's overview, but do not go looking for problems."#;

/// The marker tags around the guide's JSON; the nonce makes them unguessable from the diff's text.
pub fn markers(nonce: &str) -> (String, String) {
    tagged("anvil-guide", nonce)
}

/// The opening and closing marker for `tag` (briefings use their own tags).
pub fn tagged(tag: &str, nonce: &str) -> (String, String) {
    (format!("<{tag}:{nonce}>"), format!("</{tag}:{nonce}>"))
}

/// The output contract: the JSON shape and the marker block it must arrive in.
pub fn output_contract(nonce: &str) -> String {
    let (open, close) = markers(nonce);
    format!(
        r#"## Output contract
Your only machine-readable output is a single marker-delimited JSON block. Any commentary must come BEFORE it. Emit the
block exactly once, as the last thing in your response, with both tags exactly as shown, including the id after the
colon, or your guide will be discarded:

{open}
{{
  "title": "Retry failed uploads",
  "intent": "Uploads that fail on a dropped connection are retried instead of lost.",
  "sections": [
    {{
      "title": "Upload retry policy",
      "overview": "What changed here, why it exists, and its key implications, in 2-6 sentences.",
      "diffs": [
        {{ "file": "src/upload/retry.rs", "summary": "Adds the backoff loop around a single upload attempt." }}
      ]
    }}
  ],
  "unplacedFiles": []
}}
{close}

Schema:
- title: string, one line.
- intent: string, 1-2 sentences.
- sections: array of objects with title (string), overview (string, Markdown) and diffs (array of objects with file,
  an exact changed path, and summary, a string).
- unplacedFiles: array of strings, always present.
Inside every string value, escape double quotes and backslashes; write line breaks as \n."#
    )
}

/// The request: the pull request, its changed files, and its diff (noise and filtered files already taken out).
pub fn user_message(
    title: &str,
    description: &str,
    files: &[(String, u32, u32)],
    diff: &str,
    left_out: &[LeftOut],
) -> String {
    let mut out = format!("Pull request: {title}\n");
    if !description.trim().is_empty() {
        out.push_str(&format!("\nDescription:\n{}\n", description.trim()));
    }
    out.push_str(
        "\nChanged files (plan section placement against this exact file set; diffs[].file must match one of these paths verbatim):\n",
    );
    for (path, additions, deletions) in files {
        out.push_str(&format!("- {path} (+{additions}/-{deletions})\n"));
    }
    if !left_out.is_empty() {
        out.push_str("\nLeft out of the diff below as noise (still part of the change; place their files as usual):\n");
        for entry in left_out {
            out.push_str(&format!(
                "- {} ({})\n",
                entry.label(),
                entry.reason.to_lowercase()
            ));
        }
    }
    out.push_str(&format!("\nDiff:\n```diff\n{}\n```\n", diff.trim_end()));
    out
}

/// The whole prompt sent to pi: the style, the method, the contract, then the request. With `pictures`, the donor's
/// planner directive and the optional `diagramBrief` per section join it (G8); without, a section may draw a diagram
/// in its overview as a fence instead.
pub fn prompt(style: &str, nonce: &str, request: &str, pictures: bool) -> String {
    let pictures = if pictures {
        format!(
            "\n\n## Pictures\n{}\n\n{PICTURES_CONTRACT}",
            *ILLUSTRATION_PLANNER_DIRECTIVE
        )
    } else {
        format!("\n\n## Diagrams\n{FENCE_DIAGRAMS}")
    };
    format!(
        "{GUIDE_PROMPT}\n\n## Style\n{style}{pictures}\n\n{}\n\n---\n\n{request}",
        output_contract(nonce)
    )
}

/// When pictures are off, a section's diagram as a fence in its overview (rendered wherever markdown shows). Adapted
/// from Plannotator's chapter-diagram rule (`INBOX_REVIEW_CHAPTER_DIAGRAM_DOC`).
const FENCE_DIAGRAMS: &str = "A section may start its overview with one diagram, when a picture explains it better \
than words: a ```mermaid or ```d2 fence. A section whose code is a flow of 3 or more steps or outcomes (a request \
through middleware and a cache, a state machine, a handshake) gets one. A rename, a config value or one small function \
gets none. If a flow runs across several sections, draw it once, in the section that holds most of it. Keep it to a \
handful of boxes and prefer a left-to-right flow (`flowchart LR`, or `direction: right` in d2). The 2-5 line limit for \
code blocks does not apply to this diagram.";

/// Where the planner's brief goes in the guide's JSON (G8).
const PICTURES_CONTRACT: &str = "Each section object may also carry \"diagramBrief\": null, or {\"question\": string, \
\"takeaway\": string, \"assumedKnowledge\": [string], \"essentialConcepts\": [string], \"omit\": [string], \
\"visualApproach\": string}, as DIAGRAM PLAN describes. A separate writer draws each planned picture after the guide.";

/// The text inside the last complete marker block; `None` when there is none, or the last one never closes.
pub fn extract_marked(text: &str, nonce: &str) -> Option<String> {
    extract_tagged(text, "anvil-guide", nonce)
}

/// As `extract_marked`, for the block tagged `tag`.
pub fn extract_tagged(text: &str, tag: &str, nonce: &str) -> Option<String> {
    let (_, close) = tagged(tag, nonce);
    // The opening tag may lack its `>` (models drop it before a line break); the id must still end there.
    let open = format!("<{tag}:{nonce}");
    let start = text
        .rmatch_indices(open.as_str())
        .map(|(i, _)| i + open.len())
        .find(|&i| text[i..].starts_with('>') || text[i..].starts_with(char::is_whitespace))?;
    let start = start + usize::from(text[start..].starts_with('>'));
    let end = text[start..].find(&close)? + start;
    Some(text[start..end].trim().to_string())
}

/// Roughly how many tokens a prompt takes (four characters each).
/// shortcut: a character estimate, not the model's tokenizer; replace it if real prompts land near a model's limit.
pub fn prompt_tokens(prompt: &str) -> u64 {
    (prompt.chars().count() as u64).div_ceil(4)
}

/// The prompt budget of a model: its window less the room its answer needs. `None` when the model states no window.
pub fn prompt_limit(context_window: u64, max_tokens: u64) -> Option<u64> {
    (context_window > 0).then(|| context_window.saturating_sub(max_tokens))
}

fn sections_of(raw: &Value) -> Vec<(Section, usize)> {
    let mut out = vec![];
    for s in raw
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s.is_object())
    {
        let text = |key: &str| s[key].as_str().unwrap_or_default().to_string();
        let (title, overview) = (text("title"), text("overview"));
        let diffs: Vec<FileRef> = s["diffs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| {
                Some(FileRef {
                    file: d["file"].as_str()?.to_string(),
                    summary: d["summary"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_string),
                })
            })
            .collect();
        if title.trim().is_empty() && overview.trim().is_empty() && diffs.is_empty() {
            continue;
        }
        let title = if title.trim().is_empty() {
            "Untitled section".to_string()
        } else {
            title
        };
        let count = diffs.len();
        out.push((
            Section {
                title,
                overview,
                diffs,
                diagram_brief: normalize_brief(&s["diagramBrief"]),
            },
            count,
        ));
    }
    out
}

/// Holds a model's guide to the changed files: a path outside them is dropped, a file placed twice keeps its first
/// place, a section emptied that way goes (a section written without files, but with prose, stays), and every file
/// nobody placed is unplaced. Fails when no section survives.
pub fn validate(raw: &Value, changed: &[String]) -> Result<Guide, String> {
    if !raw.is_object() {
        return Err("Malformed guide output (not an object)".into());
    }
    let mut placed: Vec<&str> = vec![];
    let mut outside: Vec<String> = vec![];
    let mut sections = vec![];
    for (mut section, written) in sections_of(&raw["sections"]) {
        let mut diffs = vec![];
        for r in section.diffs {
            let Some(file) = changed.iter().find(|c| **c == r.file) else {
                if !outside.contains(&r.file) {
                    outside.push(r.file);
                }
                continue;
            };
            if placed.contains(&file.as_str()) {
                continue;
            }
            placed.push(file);
            diffs.push(r);
        }
        if diffs.is_empty() && (written > 0 || section.overview.trim().is_empty()) {
            continue;
        }
        section.diffs = diffs;
        sections.push(section);
    }
    if sections.is_empty() {
        if !outside.is_empty() {
            return Err(format!(
                "The guide named {} file(s) outside this pull request's changes (e.g. {}).",
                outside.len(),
                outside
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        return Err(NO_SECTIONS.into());
    }
    let title = raw["title"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or("Guided review")
        .to_string();
    Ok(Guide {
        title,
        intent: raw["intent"].as_str().unwrap_or_default().to_string(),
        sections,
        unplaced: changed
            .iter()
            .filter(|c| !placed.contains(&c.as_str()))
            .cloned()
            .collect(),
    })
}
