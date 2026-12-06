//! Ported from the donor's `lib/feedback-timeline.ts`, for one PR: its description, comments, reviews, commits and
//! events, oldest first. Consecutive commits read as one push, and consecutive comments from one bot collapse into one
//! row, so automation does not bury what people said. Not ported: `earlier` entries, `threadIndex`,
//! `conversationOnly` and stacks.

use crate::host_actors::is_automation;
use crate::pr::feedback::FeedbackItem;
use chrono::{DateTime, FixedOffset};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// A push, force-push or PR event. One flat shape: fields a kind does not use stay empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackEvent {
    /// commit | force-push | review-requested | merged | closed | reopened
    pub kind: String,
    pub id: String,
    pub at: String,
    /// Who acted; for a commit, its author.
    pub actor: Option<String>,
    pub sha: String,
    /// A commit's subject.
    pub message: String,
    pub before: String,
    pub after: String,
    pub reviewer: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TimelineEntry {
    Description {
        key: String,
        at: String,
    },
    Item {
        key: String,
        at: String,
        item: FeedbackItem,
        bot: bool,
    },
    Bots {
        key: String,
        at: String,
        login: String,
        items: Vec<FeedbackItem>,
    },
    Commits {
        key: String,
        at: String,
        author: Option<String>,
        commits: Vec<FeedbackEvent>,
    },
    Event {
        key: String,
        at: String,
        event: FeedbackEvent,
    },
    /// Several force-pushes or review requests in a row, by one person.
    Events {
        key: String,
        at: String,
        kind: String,
        actor: Option<String>,
        events: Vec<FeedbackEvent>,
    },
}

impl TimelineEntry {
    pub fn key(&self) -> &str {
        match self {
            Self::Description { key, .. }
            | Self::Item { key, .. }
            | Self::Bots { key, .. }
            | Self::Commits { key, .. }
            | Self::Event { key, .. }
            | Self::Events { key, .. } => key,
        }
    }
    pub fn at(&self) -> &str {
        match self {
            Self::Description { at, .. }
            | Self::Item { at, .. }
            | Self::Bots { at, .. }
            | Self::Commits { at, .. }
            | Self::Event { at, .. }
            | Self::Events { at, .. } => at,
        }
    }
}

/// Times compare as instants, since Forgejo's offsets may differ; an unreadable time sorts first.
pub(crate) fn time(at: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(at).ok()
}

/// A bot: a `[bot]` login, or Forgejo Actions.
pub fn is_bot(item: &FeedbackItem) -> bool {
    is_automation(Some(&item.author))
}

pub fn build_timeline(
    pr_url: &str,
    opened_at: &str,
    events: &[FeedbackEvent],
    items: &[FeedbackItem],
) -> Vec<TimelineEntry> {
    // Every PR opens with its description, even an empty one, so the page always starts where the PR did.
    let mut raw = vec![TimelineEntry::Description {
        key: format!("{pr_url}#description"),
        at: opened_at.into(),
    }];
    for event in events {
        let (key, at) = (format!("{pr_url}#{}", event.id), event.at.clone());
        raw.push(if event.kind == "commit" {
            TimelineEntry::Commits {
                key,
                at,
                author: event.actor.clone(),
                commits: vec![event.clone()],
            }
        } else {
            TimelineEntry::Event {
                key,
                at,
                event: event.clone(),
            }
        });
    }
    for item in items {
        raw.push(TimelineEntry::Item {
            key: format!("{pr_url}#{}", item.id),
            at: item.at.clone(),
            item: item.clone(),
            bot: is_bot(item),
        });
    }
    // Stable: equal times keep the order above, so a description leads its PR's first push.
    let order =
        |entry: &TimelineEntry| u8::from(!matches!(entry, TimelineEntry::Description { .. }));
    raw.sort_by(|a, b| {
        time(a.at())
            .cmp(&time(b.at()))
            .then(order(a).cmp(&order(b)))
    });

    let mut result: Vec<TimelineEntry> = Vec::new();
    for entry in raw {
        let rest = match result.last_mut() {
            Some(last) => join(last, entry),
            None => Some(entry),
        };
        result.extend(rest);
    }
    result
}

/// Folds `entry` into the row before it when they read as one; otherwise hands it back.
fn join(last: &mut TimelineEntry, entry: TimelineEntry) -> Option<TimelineEntry> {
    use TimelineEntry as E;
    match (last, entry) {
        (
            E::Commits {
                author, commits, ..
            },
            E::Commits {
                author: next,
                commits: more,
                ..
            },
        ) if *author == next => commits.extend(more),
        (
            E::Bots { login, items, .. },
            E::Item {
                item, bot: true, ..
            },
        ) if *login == item.author => items.push(item),
        (
            last @ E::Item { bot: true, .. },
            E::Item {
                item, bot: true, ..
            },
        ) if matches!(&*last, E::Item { item: previous, .. } if previous.author == item.author) => {
            let E::Item {
                key,
                at,
                item: previous,
                ..
            } = last.clone()
            else {
                unreachable!()
            };
            *last = E::Bots {
                key: format!("{key}+bots"),
                at,
                login: item.author.clone(),
                items: vec![previous, item],
            };
        }
        // Force-pushes and review requests by one person in a row read as one row.
        (
            E::Events {
                kind,
                actor,
                events,
                ..
            },
            E::Event { event, .. },
        ) if *kind == event.kind && *actor == event.actor => events.push(event),
        (last @ E::Event { .. }, E::Event { event, .. })
            if matches!(event.kind.as_str(), "force-push" | "review-requested")
                && matches!(&*last, E::Event { event: previous, .. } if previous.kind == event.kind && previous.actor == event.actor) =>
        {
            let E::Event {
                key,
                at,
                event: previous,
            } = last.clone()
            else {
                unreachable!()
            };
            *last = E::Events {
                key: format!("{key}+events"),
                at,
                kind: event.kind.clone(),
                actor: event.actor.clone(),
                events: vec![previous, event],
            };
        }
        (_, entry) => return Some(entry),
    }
    None
}

/// A timeline group this large shows a summary, a short preview and Show all instead of every line. One threshold
/// for pushes, bot runs and runs of events.
pub const BIG_GROUP: usize = 8;
/// How many lines a collapsed group previews.
pub const GROUP_PREVIEW: usize = 4;

const PREFIXES: [&str; 11] = [
    "feat", "fix", "refactor", "docs", "test", "chore", "content", "perf", "style", "ci", "build",
];

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}
static MERGE_QUOTED: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^Merge (?:remote-tracking )?branch '([^']+)'"));
static MERGE_PR: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^Merge pull request #\d+ from (\S+)"));
static MERGE_BARE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^Merge (?:remote-tracking )?branch (\S+)"));
static MERGE_ANY: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^Merge\b"));
static KIND: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^([a-z]+)(?:\([^)]*\))?!?:"));
static NOISE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(fixup!|squash!|amend!|wip\b)"));

/// The branch a merge commit brought in, from Git's and Forgejo's merge messages; None when it is not a merge.
pub fn merge_source(message: &str) -> Option<String> {
    [&*MERGE_QUOTED, &*MERGE_PR, &*MERGE_BARE]
        .iter()
        .find_map(|pattern| pattern.captures(message).map(|c| c[1].to_string()))
        .or_else(|| {
            MERGE_ANY
                .is_match(message)
                .then(|| "other branches".to_string())
        })
}

/// A commit's conventional prefix (`feat`, `fix(scope)!:` …), or `other`.
pub fn commit_kind(message: &str) -> String {
    KIND.captures(message.trim())
        .map(|c| c[1].to_lowercase())
        .filter(|prefix| PREFIXES.contains(&prefix.as_str()))
        .unwrap_or_else(|| "other".into())
}

/// Fixups and near-empty subjects say nothing about the change; they are not previewed.
fn meaningful(message: &str) -> bool {
    !NOISE.is_match(message.trim()) && message.trim().chars().count() > 3
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommitSummary {
    pub line: String,
    /// Merges by the branch they brought in, in first-seen order.
    pub merges: Vec<(String, Vec<FeedbackEvent>)>,
    pub preview: Vec<FeedbackEvent>,
}

/// A deterministic summary of a push: counts by conventional prefix, merges grouped by the branch they brought in, and
/// the first few meaningful subjects as a preview. "31 refactor · 8 content · 6 fix · 11 merges from local/cv2-scope".
pub fn summarize_commits(commits: &[FeedbackEvent]) -> CommitSummary {
    let mut kinds: Vec<(String, usize)> = Vec::new();
    let mut merges: Vec<(String, Vec<FeedbackEvent>)> = Vec::new();
    for commit in commits {
        if let Some(source) = merge_source(&commit.message) {
            match merges.iter_mut().find(|(s, _)| *s == source) {
                Some((_, list)) => list.push(commit.clone()),
                None => merges.push((source, vec![commit.clone()])),
            }
        } else {
            let kind = commit_kind(&commit.message);
            match kinds.iter_mut().find(|(k, _)| *k == kind) {
                Some((_, n)) => *n += 1,
                None => kinds.push((kind, 1)),
            }
        }
    }
    let other = kinds.iter().find(|(k, _)| k == "other").map(|(_, n)| *n);
    kinds.retain(|(k, _)| k != "other");
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut counted: Vec<String> = kinds
        .iter()
        .map(|(kind, n)| format!("{n} {kind}"))
        .collect();
    counted.extend(other.map(|n| format!("{n} other")));
    for (source, list) in &merges {
        counted.push(format!(
            "{} {} from {source}",
            list.len(),
            if list.len() == 1 { "merge" } else { "merges" }
        ));
    }
    let preview = commits
        .iter()
        .filter(|c| merge_source(&c.message).is_none() && meaningful(&c.message))
        .take(GROUP_PREVIEW)
        .cloned()
        .collect();
    CommitSummary {
        line: counted.join(" · "),
        merges,
        preview,
    }
}

/// A push's lines when shown whole: commits in order, with each branch's merges as one line where its first one was.
#[derive(Clone, Debug, PartialEq)]
pub enum CommitLine {
    Commit(FeedbackEvent),
    Merges {
        source: String,
        commits: Vec<FeedbackEvent>,
    },
}

pub fn commit_lines(commits: &[FeedbackEvent]) -> Vec<CommitLine> {
    let mut merges = summarize_commits(commits).merges;
    commits
        .iter()
        .filter_map(|commit| match merge_source(&commit.message) {
            None => Some(CommitLine::Commit(commit.clone())),
            // Taking a branch's merges out of the map leaves later merges from it with nothing to add.
            Some(source) => {
                let at = merges.iter().position(|(s, _)| *s == source)?;
                let (source, commits) = merges.remove(at);
                Some(CommitLine::Merges { source, commits })
            }
        })
        .collect()
}

/// The items an entry carries.
pub fn entry_items(entry: &TimelineEntry) -> &[FeedbackItem] {
    match entry {
        TimelineEntry::Item { item, .. } => std::slice::from_ref(item),
        TimelineEntry::Bots { items, .. } => items,
        _ => &[],
    }
}

/// A one-line summary of a bot's comments: "Static Data Validation Passed, Update Migration Test Passed, …".
pub fn bot_summary(texts: &[impl AsRef<str>], limit: usize) -> String {
    let shown: Vec<&str> = texts
        .iter()
        .map(AsRef::as_ref)
        .filter(|t| !t.is_empty())
        .take(limit)
        .collect();
    shown.join(", ") + if texts.len() > limit { ", …" } else { "" }
}
