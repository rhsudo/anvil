//! A goal's plan.md, parsed into groups and steps (goals/group-sessions). Line regexes outside code fences, as
//! openspec's parser does; strict: any doubt is an issue, written as the fix, and the plan is refused whole.
//!
//! The template:
//!
//! ```text
//! # Plan: <title>
//!
//! <approach>
//!
//! ## Group 1: <title>
//!
//! <what this group does and why>
//!
//! Facts: 1, 2
//! Issues: ANVI-12, ANVI-14   (a lane goal's group only: the lane issues it finishes)
//! Leaves main working: unused. <how>   (each group of a plan of two or more; or complete, hidden, flag)
//!
//! - [ ] <what to do> — verify: `<command>`
//! - [ ] <what the session checks and reports> — verify: evidence
//!
//! ## References (optional: outside checkouts with their path and commit, the docs to read; every brief repeats it)
//!
//! ## Risks
//! ```

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

pub const GROUP_LINE: &str = "## Group 1: <title>";
pub const FACTS_LINE: &str = "Facts: 1, 2";
pub const ISSUES_LINE: &str = "Issues: ANVI-12, ANVI-14";
pub const LEAVES_LINE: &str = "Leaves main working: <complete | unused | hidden | flag>. <how>";
/// No step waits on the reader: one without a command is checked by the session, which says what it saw.
const MANUAL: &str = "`verify: manual` is gone: no step waits on the reader. Give a command, or write `verify: evidence` \
     for a step the session checks itself and reports what it saw.";
pub const STEP_LINE: &str = "- [ ] <what to do> — verify: `<command>` (or `verify: evidence`)";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub groups: Vec<Group>,
    /// The `## References` section's text, as written; empty without one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub references: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub n: u32,
    pub title: String,
    /// The prose under the heading.
    pub summary: String,
    pub facts: Vec<String>,
    /// A lane goal's group: the lane issues it finishes (`Issues:`), by id or Anvil key as written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<String>,
    /// How it leaves main working once merged (its line stays in `summary`, with how). None in a one-group plan, or one
    /// approved before the line was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaves: Option<Leaves>,
    pub steps: Vec<Step>,
}

/// How a group leaves main working when it merges before the groups after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Leaves {
    /// What it adds works on its own.
    Complete,
    /// Nothing calls it yet.
    Unused,
    /// It runs, and nothing shows it yet.
    Hidden,
    /// Behind a feature flag that is off.
    Flag,
}

impl Leaves {
    pub const ALL: [Self; 4] = [Self::Complete, Self::Unused, Self::Hidden, Self::Flag];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Unused => "unused",
            Self::Hidden => "hidden",
            Self::Flag => "flag",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    /// `N.M`: group N, step M.
    pub id: String,
    pub text: String,
    /// The command that proves it; `None` for `verify: evidence` (the session checks it and says what it saw).
    pub verify: Option<String>,
}

/// What is wrong, where, and how to fix it. `line` is 1-based; 0 means the plan as a whole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub line: usize,
    pub path: String,
    pub message: String,
}

static GROUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^## Group (\d+):\s*(\S.*?)\s*$").expect("valid"));
static FACTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Facts:\s*(.*?)\s*$").expect("valid"));
static ISSUES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Issues:\s*(.*?)\s*$").expect("valid"));
static LEAVES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Leaves main working:\s*(.*?)\s*$").expect("valid"));
/// The word, then how.
static LEAVES_HOW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\w+)\.\s+\S").expect("valid"));
static STEP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^- \[ \] (\S.*?)\s+(?:—|–|--?)\s+verify:\s*(?:`([^`]+)`|(evidence|manual))\s*$")
        .expect("valid")
});

/// One flag per line: inside a code fence (its opener and closer included). A fence closes on the same character,
/// at least as long, with nothing after it.
fn fenced(lines: &[&str]) -> Vec<bool> {
    let mut out = Vec::with_capacity(lines.len());
    let mut open: Option<(char, usize)> = None;
    for line in lines {
        let t = line.trim_start();
        let marker = |c: char| t.chars().take_while(|&x| x == c).count();
        match open {
            Some((c, len)) => {
                out.push(true);
                let n = marker(c);
                if n >= len && t[n * c.len_utf8()..].trim().is_empty() {
                    open = None;
                }
            }
            None => {
                let (b, tl) = (marker('`'), marker('~'));
                let (c, n) = if b >= 3 { ('`', b) } else { ('~', tl) };
                // A backtick "fence" with a backtick in its info string is inline code.
                if n >= 3 && !(c == '`' && t[n..].contains('`')) {
                    open = Some((c, n));
                    out.push(true);
                } else {
                    out.push(false);
                }
            }
        }
    }
    out
}

/// Parses `md` against the accepted fact ids. Every issue comes back at once.
pub fn parse(md: &str, fact_ids: &[String]) -> Result<Plan, Vec<Issue>> {
    let lines: Vec<&str> = md.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mask = fenced(&lines);
    let mut issues = vec![];
    let mut groups: Vec<(usize, Group)> = vec![];
    // Inside a group's section (until the next `##` heading); inside another `##` section (Risks…), whose lines are
    // not the parser's.
    let mut in_group = false;
    let mut in_other = false;
    let mut in_refs = false;
    let mut references = String::new();
    // Groups whose `Leaves main working:` line is refused already: not refused again as missing.
    let mut unclear: Vec<u32> = vec![];
    let issue = |line: usize, path: String, message: String| Issue {
        line,
        path,
        message,
    };
    for (i, raw) in lines.iter().enumerate() {
        let line = i + 1;
        if in_refs && (mask[i] || !raw.starts_with("## ")) {
            references.push_str(raw);
            references.push('\n');
            continue;
        }
        if mask[i] {
            if let Some((_, g)) = groups.last_mut().filter(|_| in_group) {
                g.summary.push_str(raw);
                g.summary.push('\n');
            }
            continue;
        }
        if raw.starts_with("## ") {
            in_refs = raw.trim_end() == "## References";
            if let Some(c) = GROUP.captures(raw) {
                let n = c[1].parse().unwrap_or(0);
                groups.push((
                    line,
                    Group {
                        n,
                        title: c[2].to_owned(),
                        ..Default::default()
                    },
                ));
                (in_group, in_other) = (true, false);
            } else if raw.to_ascii_lowercase().starts_with("## group") {
                issues.push(issue(
                    line,
                    "plan".into(),
                    format!("This group heading is unclear: {raw:?}. Write it as `{GROUP_LINE}`."),
                ));
                (in_group, in_other) = (false, true);
            } else {
                (in_group, in_other) = (false, true);
            }
            continue;
        }
        if in_other {
            continue;
        }
        let path = match groups.last().filter(|_| in_group) {
            Some((_, g)) => format!("Group {}", g.n),
            None => "plan".to_owned(),
        };
        if let Some(c) = FACTS.captures(raw) {
            let Some((_, g)) = groups.last_mut().filter(|_| in_group) else {
                issues.push(issue(
                    line,
                    path,
                    format!("A Facts line belongs under a group heading (`{GROUP_LINE}`), not outside one."),
                ));
                continue;
            };
            for id in c[1].split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if fact_ids.iter().any(|f| f == id) {
                    g.facts.push(id.to_owned());
                } else {
                    issues.push(issue(
                        line,
                        path.clone(),
                        format!(
                            "Fact {id} is not one of the accepted facts ({}). Use their ids: `{FACTS_LINE}`.",
                            fact_ids.join(", ")
                        ),
                    ));
                }
            }
            continue;
        }
        if let Some(c) = ISSUES.captures(raw) {
            let Some((_, g)) = groups.last_mut().filter(|_| in_group) else {
                issues.push(issue(
                    line,
                    path,
                    format!("An Issues line belongs under a group heading (`{GROUP_LINE}`), not outside one."),
                ));
                continue;
            };
            let items: Vec<&str> = c[1].split(',').map(str::trim).collect();
            if items
                .iter()
                .any(|s| s.is_empty() || s.contains(char::is_whitespace))
            {
                issues.push(issue(
                    line,
                    path,
                    format!(
                        "This Issues line is unclear: {raw:?}. Name each issue by its id or key, comma-separated: \
                         `{ISSUES_LINE}`."
                    ),
                ));
                continue;
            }
            for id in items {
                if g.issues.iter().any(|i| i.eq_ignore_ascii_case(id)) {
                    issues.push(issue(
                        line,
                        path.clone(),
                        format!(
                            "Issue {id} is named twice in this group's Issues line. Name it once."
                        ),
                    ));
                } else {
                    g.issues.push(id.to_owned());
                }
            }
            continue;
        }
        if let Some(c) = LEAVES.captures(raw) {
            let Some((_, g)) = groups.last_mut().filter(|_| in_group) else {
                issues.push(issue(
                    line,
                    path,
                    format!("A `Leaves main working:` line belongs under a group heading (`{GROUP_LINE}`), not outside one."),
                ));
                continue;
            };
            let leaves = LEAVES_HOW
                .captures(&c[1])
                .and_then(|h| Leaves::parse(&h[1]));
            if leaves.is_none() {
                issues.push(issue(
                    line,
                    path.clone(),
                    format!("This line is unclear: {raw:?}. Write one of the four words, a full stop, then how: `{LEAVES_LINE}`."),
                ));
            } else if g.leaves.is_some() {
                issues.push(issue(
                    line,
                    path.clone(),
                    "This group says twice how it leaves main working. Say it once.".into(),
                ));
            }
            g.leaves = g.leaves.or(leaves);
            if leaves.is_none() {
                unclear.push(g.n);
            }
        }
        if raw.trim_start().starts_with("- [") {
            let Some((_, g)) = groups.last_mut().filter(|_| in_group) else {
                issues.push(issue(
                    line,
                    path,
                    format!(
                        "A step belongs under a group heading (`{GROUP_LINE}`), not outside one."
                    ),
                ));
                continue;
            };
            let Some(c) = STEP.captures(raw) else {
                issues.push(issue(
                    line,
                    format!("Group {}", g.n),
                    format!("This step line is unclear: {raw:?}. Write it as `{STEP_LINE}`."),
                ));
                continue;
            };
            if c.get(3).is_some_and(|m| m.as_str() == "manual") {
                issues.push(issue(line, format!("Group {}", g.n), MANUAL.to_owned()));
                continue;
            }
            g.steps.push(Step {
                id: format!("{}.{}", g.n, g.steps.len() + 1),
                text: c[1].to_owned(),
                verify: c.get(2).map(|m| m.as_str().to_owned()),
            });
            continue;
        }
        if let Some((_, g)) = groups.last_mut().filter(|_| in_group) {
            g.summary.push_str(raw);
            g.summary.push('\n');
        }
    }
    if groups.is_empty() {
        issues.push(issue(
            0,
            "plan".into(),
            format!("The plan has no groups. Start each with `{GROUP_LINE}`, numbered 1, 2, 3…"),
        ));
    }
    for (i, (line, g)) in groups.iter().enumerate() {
        let want = i as u32 + 1;
        if g.n != want {
            issues.push(issue(
                *line,
                format!("Group {}", g.n),
                format!("This is group {want} in order, but it is numbered {}. Number groups 1, 2, 3… with no gaps.", g.n),
            ));
        }
        if g.steps.is_empty() {
            issues.push(issue(
                *line,
                format!("Group {}", g.n),
                format!(
                    "Group {} has no steps. Add at least one: `{STEP_LINE}`.",
                    g.n
                ),
            ));
        }
        if groups.len() > 1 && g.leaves.is_none() && !unclear.contains(&g.n) {
            issues.push(issue(
                *line,
                format!("Group {}", g.n),
                format!(
                    "Group {} doesn't say how it leaves main working when it merges before the groups after it. Add \
                     the line: `{LEAVES_LINE}`.",
                    g.n
                ),
            ));
        }
    }
    for id in fact_ids {
        if !groups.iter().any(|(_, g)| g.facts.contains(id)) {
            issues.push(issue(
                0,
                "facts".into(),
                format!("Fact {id} is in no group. Name it in the Facts line of the group that delivers it: `{FACTS_LINE}`."),
            ));
        }
    }
    if !issues.is_empty() {
        issues.sort_by_key(|i| i.line);
        return Err(issues);
    }
    Ok(Plan {
        groups: groups
            .into_iter()
            .map(|(_, mut g)| {
                g.summary = g.summary.trim().to_owned();
                g
            })
            .collect(),
        references: references.trim().to_owned(),
    })
}

/// A lane goal's plan against its lane: each group's named issues, as ids. `lane` is the lane's issues as (id, Anvil
/// key), a name matching either in any case; `separate` the ids of lane issues with a live goal of their own. A name
/// outside the lane, running separately, or named by two groups is an issue each, and the plan is refused whole.
pub fn lane_issues(
    plan: &Plan,
    lane: &[(String, String)],
    separate: &[String],
) -> Result<Vec<(u32, String)>, Vec<Issue>> {
    let (mut out, mut issues): (Vec<(u32, String)>, _) = (vec![], vec![]);
    for g in &plan.groups {
        let path = format!("Group {}", g.n);
        let issue = |message: String| Issue {
            line: 0,
            path: path.clone(),
            message,
        };
        for name in &g.issues {
            let Some((id, _)) = lane.iter().find(|(id, key)| {
                id.eq_ignore_ascii_case(name) || (!key.is_empty() && key.eq_ignore_ascii_case(name))
            }) else {
                issues.push(issue(format!(
                    "Issue {name} is not in the lane. Name only the lane's issues, by id or key."
                )));
                continue;
            };
            if separate.contains(id) {
                issues.push(issue(format!(
                    "Issue {name} is running separately with a goal of its own: leave it out of every Issues line."
                )));
            } else if let Some((n, _)) = out.iter().find(|(_, i)| i == id) {
                issues.push(issue(if *n == g.n {
                    format!("Issue {name} is named twice in group {n}, by id and by key: name it once.")
                } else {
                    format!(
                        "Issue {name} is named by group {n} and group {}: name each issue in one group only.",
                        g.n
                    )
                }));
            } else {
                out.push((g.n, id.clone()));
            }
        }
    }
    if issues.is_empty() {
        Ok(out)
    } else {
        Err(issues)
    }
}

/// A one-shot's plan-mode plan, read for group `n`'s steps: every step line outside code fences, numbered `n.1`,
/// `n.2`… in order. A line that looks like a step but does not parse, or no step at all, is an issue.
pub fn steps(md: &str, n: u32) -> Result<Vec<Step>, Vec<Issue>> {
    let lines: Vec<&str> = md.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mask = fenced(&lines);
    let path = format!("Group {n}");
    let (mut steps, mut issues) = (vec![], vec![]);
    for (i, raw) in lines.iter().enumerate() {
        if mask[i] || !raw.trim_start().starts_with("- [") {
            continue;
        }
        match STEP.captures(raw) {
            Some(c) if c.get(3).is_some_and(|m| m.as_str() == "manual") => issues.push(Issue {
                line: i + 1,
                path: path.clone(),
                message: MANUAL.to_owned(),
            }),
            Some(c) => steps.push(Step {
                id: format!("{n}.{}", steps.len() + 1),
                text: c[1].to_owned(),
                verify: c.get(2).map(|m| m.as_str().to_owned()),
            }),
            None => issues.push(Issue {
                line: i + 1,
                path: path.clone(),
                message: format!("This step line is unclear: {raw:?}. Write it as `{STEP_LINE}`."),
            }),
        }
    }
    if steps.is_empty() && issues.is_empty() {
        issues.push(Issue {
            line: 0,
            path,
            message: format!("The plan has no steps. Write each as `{STEP_LINE}`."),
        });
    }
    if issues.is_empty() {
        Ok(steps)
    } else {
        Err(issues)
    }
}

/// A group's plan, as its plan session proposes it (`propose_steps`): one session does what a scout, a researcher and a
/// planner would. The sections, each once:
///
/// ```text
/// ## Context
/// <the code as it is: snippets with `path:line`, how the pieces connect>
///
/// ## Facts
/// - Fact 3: <an accepted fact of the group> — proved by: 1.2
/// - <a claim the plan rests on> — source: <https://… or path:line>
/// ### Unresolved
/// - <an assumption no source settles>
///
/// ## Steps
/// - [ ] <what to do> — verify: `<command>`
///
/// ## Risks
/// <what could go wrong, and the step that guards it>
/// ```
pub const SECTIONS: [&str; 4] = ["Context", "Facts", "Steps", "Risks"];
pub const ACCEPTED_LINE: &str = "- Fact <id>: <its text> — proved by: <step ids, as 1.2, 1.3>";
pub const SOURCED_LINE: &str = "- <claim> — source: <https://… or path:line>";

static ACCEPTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^- Fact ([^:\s]+):\s*(\S.*?)\s+(?:—|–|--?)\s+proved by:\s*(\S.*?)\s*$")
        .expect("valid")
});
static SOURCED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^- (\S.*?)\s+(?:—|–|--?)\s+source:\s*(\S.*?)\s*$").expect("valid")
});
/// A source a reader can open: a URL, or a repository path with a line.
static SOURCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https?://\S+|[\w./@+\[\]-]+:\d+").expect("valid"));

/// A group's plan as read: its steps, and its accepted-fact lines (`id`, `text`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupPlan {
    pub steps: Vec<Step>,
    pub facts: Vec<(String, String)>,
}

/// Reads a group's plan (`group_plan` template above) for group `n`: its steps from `## Steps`, numbered `n.1`, `n.2`…,
/// and its accepted-fact lines, once every section is there, every claim has a source, and every fact names steps the
/// plan has. A fact the goal plan doesn't give the group, or one left out, is a departure (`departure`), not an issue.
/// Every issue comes back at once.
pub fn group_plan(md: &str, n: u32) -> Result<GroupPlan, Vec<Issue>> {
    let lines: Vec<&str> = md.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mask = fenced(&lines);
    let path = format!("Group {n}");
    let issue = |line: usize, message: String| Issue {
        line,
        path: path.clone(),
        message,
    };
    let mut issues = vec![];
    // Each `## ` heading outside fences starts a section, which runs to the next.
    let heads: Vec<(usize, &str)> = lines
        .iter()
        .enumerate()
        .filter(|(i, l)| !mask[*i] && l.starts_with("## "))
        .map(|(i, l)| (i, l[3..].trim()))
        .collect();
    let section = |name: &str| -> Vec<(usize, &str)> {
        let Some(k) = heads.iter().position(|(_, h)| *h == name) else {
            return vec![];
        };
        let end = heads.get(k + 1).map_or(lines.len(), |(i, _)| *i);
        (heads[k].0 + 1..end)
            .filter(|i| !mask[*i])
            .map(|i| (i, lines[i]))
            .collect()
    };
    for name in SECTIONS {
        match heads.iter().filter(|(_, h)| *h == name).count() {
            0 => issues.push(issue(0, format!("Add a `## {name}` section."))),
            1 if section(name).iter().all(|(_, l)| l.trim().is_empty()) => {
                let at = heads
                    .iter()
                    .find(|(_, h)| *h == name)
                    .map_or(0, |(i, _)| i + 1);
                issues.push(issue(at, format!("`## {name}` is empty.")));
            }
            1 => {}
            _ => issues.push(issue(0, format!("Write `## {name}` once."))),
        }
    }
    // The steps, read from their section alone: a step line elsewhere is not a step.
    let only: Vec<&str> = {
        let keep: Vec<usize> = section("Steps").iter().map(|(i, _)| *i).collect();
        (0..lines.len())
            .map(|i| if keep.contains(&i) { lines[i] } else { "" })
            .collect()
    };
    let steps = match steps(&only.join("\n"), n) {
        Ok(s) => s,
        Err(found) => {
            // A missing `## Steps` is said once, above.
            if heads.iter().any(|(_, h)| *h == "Steps") {
                issues.extend(found);
            }
            vec![]
        }
    };
    let mut facts: Vec<(String, String)> = vec![];
    let mut unresolved = false;
    for (i, l) in section("Facts") {
        if let Some(heading) = l.strip_prefix("### ") {
            unresolved = heading.trim() == "Unresolved";
            continue;
        }
        if unresolved || !l.starts_with("- ") {
            continue;
        }
        if let Some(c) = ACCEPTED.captures(l) {
            let id = c.get(1).map_or("", |m| m.as_str());
            for step in c[3].split([',', ' ']).filter(|s| !s.is_empty()) {
                if !steps.iter().any(|s| s.id == step) {
                    issues.push(issue(
                        i + 1,
                        format!(
                            "Fact {id} is proved by step {step}, which `## Steps` doesn't have."
                        ),
                    ));
                }
            }
            facts.push((id.to_owned(), c[2].to_owned()));
        } else if let Some(c) = SOURCED.captures(l) {
            if !SOURCE.is_match(&c[2]) {
                issues.push(issue(
                    i + 1,
                    format!(
                        "This source can't be opened: {:?}. Give a URL or a `path:line`.",
                        &c[2]
                    ),
                ));
            }
        } else {
            issues.push(issue(
                i + 1,
                format!(
                    "This fact has no source: {l:?}. Write it as `{SOURCED_LINE}`, an accepted fact as \
                     `{ACCEPTED_LINE}`, or move it under `### Unresolved`."
                ),
            ));
        }
    }
    if issues.is_empty() {
        Ok(GroupPlan { steps, facts })
    } else {
        issues.sort_by_key(|i| i.line);
        Err(issues)
    }
}

/// How a proposed group plan differs from the one the goal plan approved for its group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Departure {
    /// Its steps and facts, word for word: approved at once.
    Same,
    /// A step changed, was added, dropped or moved: the reader or the point of contact decides.
    Steps,
    /// A fact changed, was added or dropped: the reader's alone.
    Facts,
}

impl Departure {
    pub fn as_str(self) -> &'static str {
        match self {
            Departure::Same => "same",
            Departure::Steps => "steps",
            Departure::Facts => "facts",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "same" => Some(Departure::Same),
            "steps" => Some(Departure::Steps),
            "facts" => Some(Departure::Facts),
            _ => None,
        }
    }
}

/// A fact's words, and the test named after them as `(test: …)` (the brief writes it so). A test's name may hold brackets.
pub fn fact_test(text: &str) -> (String, Option<String>) {
    static TEST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\s*\(test: (.*)\)\s*$").expect("valid"));
    match TEST.captures(text) {
        Some(c) => (TEST.replace(text, "").into_owned(), Some(c[1].to_owned())),
        None => (text.to_owned(), None),
    }
}

/// Compares a proposed group plan with the approved one. Steps compare in order by text and verify, ignoring extra
/// whitespace and a leading `N.M` (the brief numbers them); facts by id and text, ignoring whitespace and a trailing
/// `(test: …)` (the brief names each fact's test). A changed fact wins over a changed step; with no approved steps (a
/// one-shot) every plan departs.
pub fn departure(approved: &GroupPlan, proposed: &GroupPlan) -> Departure {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+\.\d+\s+").expect("valid"));
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let fact = |(id, text): &(String, String)| (id.trim().to_owned(), words(&fact_test(text).0));
    let step = |s: &Step| {
        let text = words(&s.text);
        (
            NUMBER.replace(&text, "").into_owned(),
            s.verify.as_deref().map(words),
        )
    };
    let mut want: Vec<_> = approved.facts.iter().map(fact).collect();
    let mut got: Vec<_> = proposed.facts.iter().map(fact).collect();
    want.sort();
    got.sort();
    if want != got {
        return Departure::Facts;
    }
    let same = !approved.steps.is_empty()
        && approved
            .steps
            .iter()
            .map(step)
            .eq(proposed.steps.iter().map(step));
    if same {
        Departure::Same
    } else {
        Departure::Steps
    }
}

/// A token that names a repository path: relative, of path characters only (a SvelteKit route's `[id]/+page` and a
/// scoped package's `@` too), with a `/` or a file extension. A bare token needs both: prose has slashes and dots of its
/// own. A quoted one with a `/` but no extension (`origin/main`, `rh/anvil`) is a path only when its first folder is
/// in the repository (`dir`).
fn path_like(token: &str, quoted: bool, dir: impl Fn(&str) -> bool) -> bool {
    static EXT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\.[A-Za-z][A-Za-z0-9]{0,4}$").expect("valid"));
    let allowed = if quoted { "_./-+[]()@" } else { "_./-+[]@" };
    let chars = token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || allowed.contains(c));
    let relative = !token.starts_with(['/', '-', '.']) || token.starts_with("./");
    let (slash, ext) = (token.contains('/'), EXT.is_match(token));
    let kind = match (quoted, slash, ext) {
        (_, true, true) | (true, false, true) => true,
        (true, true, false) => token.split('/').next().is_some_and(&dir),
        _ => false,
    };
    chars && relative && !token.contains("..") && kind
}

/// Every step that cites a repository path `exists` says is missing, unless the step says it makes it ("new",
/// "create"): one issue each, naming the line and the path. Paths are read from the step's text, not its verify.
pub fn missing_paths(md: &str, exists: impl Fn(&str) -> bool) -> Vec<Issue> {
    static MAKES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(new|creat\w*)\b").expect("valid"));
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`\s]+)`").expect("valid"));
    let lines: Vec<&str> = md.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mask = fenced(&lines);
    let (mut issues, mut group) = (vec![], "plan".to_owned());
    for (i, raw) in lines.iter().enumerate() {
        if mask[i] {
            continue;
        }
        if let Some(c) = GROUP.captures(raw) {
            group = format!("Group {}", &c[1]);
        }
        let Some(c) = STEP.captures(raw) else {
            continue;
        };
        let text = &c[1];
        if MAKES.is_match(text) {
            continue;
        }
        let quoted = QUOTED
            .captures_iter(text)
            .map(|q| (q.get(1).expect("group").as_str(), true));
        let bare = QUOTED
            .replace_all(text, " ")
            .split_whitespace()
            .map(|w| {
                w.trim_end_matches([',', ';', ':', ')', '.'])
                    .trim_start_matches('(')
                    .to_owned()
            })
            .collect::<Vec<_>>();
        let mut seen = vec![];
        for (token, q) in quoted.chain(bare.iter().map(|w| (w.as_str(), false))) {
            // A line number after the path (`src/a.rs:42`) is not part of it.
            let path = token.split(':').next().unwrap_or_default();
            if path_like(path, q, &exists) && !seen.contains(&path) && !exists(path) {
                seen.push(path);
                issues.push(Issue {
                    line: i + 1,
                    path: group.clone(),
                    message: format!(
                        "This step cites `{path}`, which is not in the repository. Fix the path, or say the step \
                         creates it (\"new\", \"create\")."
                    ),
                });
            }
        }
    }
    issues
}

/// Where `cd to` leads from `dir` (both from the repository's root, which is empty); `None` when it leaves the
/// repository or only the shell knows.
fn folder(dir: &str, to: &str) -> Option<String> {
    if to.starts_with(['/', '~', '-']) || to.contains('$') {
        return None;
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in to.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Every step whose verify command names a repository path that is missing, or a test file's `file:line` whose line
/// starts no test (Playwright runs nothing there and passes nothing), unless the step says it makes it ("new",
/// "create"), as `missing_paths` reads the step's text. Each path is read from the last `cd` before it, inside its
/// own parentheses. Quoted words are skipped: a pattern, not a path. `read` gives a file's text; `None` for a
/// missing one.
pub fn verify_issues(
    md: &str,
    exists: impl Fn(&str) -> bool,
    read: impl Fn(&str) -> Option<String>,
) -> Vec<Issue> {
    static MAKES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(new|creat\w*)\b").expect("valid"));
    // A shell word, its quoted stretches whole, or one operator character.
    static WORD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:"(?:\\.|[^"\\])*"|'[^']*'|\\.|[^\s;&|()'"\\])+|[;&|()]"#).expect("valid")
    });
    static TEST_FILE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\.(spec|test)\.[cm]?[jt]sx?$").expect("valid"));
    static STARTS_TEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*test(\.(only|skip|fixme|fail|slow|describe(\.\w+)?))?\s*\(")
            .expect("valid")
    });
    let lines: Vec<&str> = md.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mask = fenced(&lines);
    // A path any step says it makes ("new", "create") is made for every verify: an earlier step writes what a later
    // one checks.
    let made: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !mask[*i])
        .filter_map(|(_, raw)| STEP.captures(raw))
        .filter(|c| MAKES.is_match(&c[1]))
        .flat_map(|c| {
            c.get(1)
                .expect("group")
                .as_str()
                .split(|ch: char| ch.is_whitespace() || ch == '`')
                .map(|w| {
                    w.trim_end_matches([',', ';', ')', '.'])
                        .trim_start_matches('(')
                })
                .map(|w| w.split(':').next().unwrap_or_default())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
        })
        .collect();
    let (mut issues, mut group) = (vec![], "plan".to_owned());
    for (i, raw) in lines.iter().enumerate() {
        if mask[i] {
            continue;
        }
        if let Some(c) = GROUP.captures(raw) {
            group = format!("Group {}", &c[1]);
        }
        let Some(c) = STEP.captures(raw) else {
            continue;
        };
        let Some(verify) = c.get(2).map(|m| m.as_str().trim()) else {
            continue;
        };
        if MAKES.is_match(&c[1]) {
            continue;
        }
        let mut issue = |message: String| {
            issues.push(Issue {
                line: i + 1,
                path: group.clone(),
                message,
            })
        };
        let mut seen = vec![];
        // The folder of each open parenthesis, the whole command's first; `None` when it can't be known.
        let mut dirs = vec![Some(String::new())];
        let (mut starts, mut cd) = (true, false);
        for word in WORD.find_iter(verify).map(|m| m.as_str()) {
            let dir = dirs.last().cloned().flatten();
            let (first, target) = (std::mem::take(&mut starts), std::mem::take(&mut cd));
            if matches!(word, ";" | "&" | "|" | "(" | ")" | "{") {
                match word {
                    "(" => dirs.push(dir),
                    ")" if dirs.len() > 1 => drop(dirs.pop()),
                    _ => {}
                }
                starts = true;
                continue;
            }
            if first && word == "cd" {
                cd = true;
                continue;
            }
            if target {
                *dirs.last_mut().expect("the command's own") =
                    dir.and_then(|d| folder(&d, word.trim_matches(['"', '\''])));
                continue;
            }
            let Some(dir) = dir else {
                continue;
            };
            let at = |p: &str| match dir.as_str() {
                "" => p.to_owned(),
                d => format!("{d}/{p}"),
            };
            let word = word.trim_end_matches(',');
            let mut parts = word.splitn(2, ':');
            let (path, line) = (parts.next().unwrap_or_default(), parts.next());
            let full = at(path);
            // Each `file:line` is checked: two lines of one spec are two tests.
            if !path_like(path, false, |d| exists(&at(d)))
                || made.contains(&path)
                || made.contains(&full.as_str())
                || seen.contains(&at(word))
            {
                continue;
            }
            seen.push(at(word));
            if !exists(&full) {
                issue(format!(
                    "This step's verify names `{full}`, which is not in the repository. Fix the path, or say the \
                     step creates it (\"new\", \"create\")."
                ));
                continue;
            }
            let Some(n) = line.and_then(|l| l.parse::<usize>().ok()) else {
                continue;
            };
            if !TEST_FILE.is_match(path) {
                continue;
            }
            let text = read(&full).unwrap_or_default();
            let at_line = text.lines().nth(n.wrapping_sub(1)).unwrap_or_default();
            if !STARTS_TEST.is_match(at_line) {
                issue(format!(
                    "This step's verify runs `{full}:{n}`, and line {n} starts no test ({:?}), so it would run \
                     nothing. Point it at the line of a `test(` or `test.describe(`.",
                    at_line.trim()
                ));
            }
        }
    }
    issues
}

/// The reader's explicit approval conditions, as appended steps of group `group` numbered after its `after` planned
/// steps: each is checked as evidence (`verify: None`). Never parsed out of prose: the caller passes them explicitly.
pub fn condition_steps(group: u32, after: u32, conditions: &[String]) -> Vec<Step> {
    conditions
        .iter()
        .enumerate()
        .map(|(i, text)| Step {
            id: format!("{group}.{}", after + 1 + i as u32),
            text: text.trim().to_owned(),
            verify: None,
        })
        .collect()
}

/// `markdown` with an `## Approval conditions` section appended for a non-empty explicit condition list: each
/// condition's step id and `verify: evidence`. Empty: `markdown` unchanged.
pub fn with_conditions(markdown: &str, group: u32, after: u32, conditions: &[String]) -> String {
    if conditions.is_empty() {
        return markdown.to_owned();
    }
    let steps = condition_steps(group, after, conditions);
    let list: String = steps
        .iter()
        .map(|s| format!("- [ ] {} {} — verify: evidence\n", s.id, s.text))
        .collect();
    format!(
        "{}\n\n## Approval conditions\n\nThe reader approved this plan with these conditions. Each is a step of the \
         group, numbered after its steps:\n\n{list}",
        markdown.trim_end()
    )
}

/// The issues as the agent reads them: one per line, with where it is.
pub fn issues_text(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(|i| match i.line {
            0 => format!("- {}: {}", i.path, i.message),
            n => format!("- line {n} ({}): {}", i.path, i.message),
        })
        .collect::<Vec<_>>()
        .join("\n")
}
