//! The Summary tab: a PR's rendered description and its one read-only timeline, in the JSON shape of the proto
//! message `GetSummaryResponse` (proto3 JSON: lowerCamelCase names, a `oneof` member as its own key).

use crate::markdown::{Links, render};
use crate::pr::feedback::{FeedbackItem, plain_comment_text};
use crate::pr::feedback_timeline::{
    CommitLine, FeedbackEvent, TimelineEntry, bot_summary, build_timeline, commit_lines, is_bot,
    summarize_commits,
};
use crate::pr::forgejo_timeline::feedback;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub struct SummaryInput {
    pub description: String,
    pub author: String,
    /// RFC 3339, as Forgejo sends it.
    pub opened_at: String,
    /// The PR on Forgejo.
    pub url: String,
    pub files: u32,
    pub additions: u32,
    pub deletions: u32,
    pub links: Links,
    /// Forgejo's issue timeline, the PR's reviews and its commits, as Forgejo sends them.
    pub timeline: Vec<Value>,
    pub reviews: Vec<Value>,
    pub commits: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub description_html: String,
    pub author: String,
    pub opened_at: String,
    pub files: u32,
    pub additions: u32,
    pub deletions: u32,
    pub commits: u32,
    pub entries: Vec<Entry>,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    pub at: String,
    #[serde(flatten)]
    pub entry: EntryKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum EntryKind {
    Description {
        author: String,
    },
    Item(Item),
    Bots {
        login: String,
        summary: String,
        items: Vec<Item>,
    },
    Commits {
        author: String,
        commits: Vec<Commit>,
        summary: String,
        preview: Vec<Commit>,
        lines: Vec<Line>,
    },
    Event(Event),
    Events {
        kind: String,
        actor: String,
        events: Vec<Event>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub kind: String,
    pub verdict: String,
    pub author: String,
    pub body_html: String,
    pub body_text: String,
    pub bot: bool,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub author: String,
}

/// A commit, or one branch's merges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub commit: Option<Commit>,
    pub merges_from: String,
    pub merges: Vec<Commit>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub kind: String,
    pub actor: String,
    pub before: String,
    pub after: String,
    pub reviewer: String,
}

pub fn summarize(input: SummaryInput) -> Summary {
    let (events, items) = feedback(&input.timeline, &input.reviews, &input.commits);
    let links = &input.links;
    let item = |item: &FeedbackItem| Item {
        kind: item.kind.clone(),
        verdict: item.verdict.clone(),
        author: item.author.clone(),
        body_html: render(&item.body, links, 4),
        body_text: plain_comment_text(&item.body),
        bot: is_bot(item),
        url: item.url.clone(),
    };
    let commit = |c: &FeedbackEvent| Commit {
        sha: c.sha.clone(),
        subject: c.message.clone(),
        author: c.actor.clone().unwrap_or_default(),
    };
    let event = |e: &FeedbackEvent| Event {
        kind: e.kind.clone(),
        actor: e.actor.clone().unwrap_or_default(),
        before: e.before.clone(),
        after: e.after.clone(),
        reviewer: e.reviewer.clone(),
    };
    let entries = build_timeline(&input.url, &input.opened_at, &events, &items)
        .into_iter()
        .map(|entry| {
            let (key, at) = (entry.key().to_string(), entry.at().to_string());
            let entry = match entry {
                TimelineEntry::Description { .. } => EntryKind::Description {
                    author: input.author.clone(),
                },
                TimelineEntry::Item { item: i, .. } => EntryKind::Item(item(&i)),
                TimelineEntry::Bots { login, items, .. } => {
                    let texts: Vec<String> =
                        items.iter().map(|i| plain_comment_text(&i.body)).collect();
                    EntryKind::Bots {
                        login,
                        summary: bot_summary(&texts, 3),
                        items: items.iter().map(item).collect(),
                    }
                }
                TimelineEntry::Commits {
                    author, commits, ..
                } => {
                    let summary = summarize_commits(&commits);
                    let lines = commit_lines(&commits)
                        .iter()
                        .map(|line| match line {
                            CommitLine::Commit(c) => Line {
                                commit: Some(commit(c)),
                                merges_from: String::new(),
                                merges: vec![],
                            },
                            CommitLine::Merges { source, commits } => Line {
                                commit: None,
                                merges_from: source.clone(),
                                merges: commits.iter().map(commit).collect(),
                            },
                        })
                        .collect();
                    EntryKind::Commits {
                        author: author.unwrap_or_default(),
                        commits: commits.iter().map(commit).collect(),
                        summary: summary.line,
                        preview: summary.preview.iter().map(commit).collect(),
                        lines,
                    }
                }
                TimelineEntry::Event { event: e, .. } => EntryKind::Event(event(&e)),
                TimelineEntry::Events {
                    kind,
                    actor,
                    events,
                    ..
                } => EntryKind::Events {
                    kind,
                    actor: actor.unwrap_or_default(),
                    events: events.iter().map(event).collect(),
                },
            };
            Entry { key, at, entry }
        })
        .collect();
    Summary {
        description_html: render(&input.description, links, 3),
        author: input.author,
        opened_at: input.opened_at,
        files: input.files,
        additions: input.additions,
        deletions: input.deletions,
        commits: input.commits.len() as u32,
        entries,
        url: input.url,
    }
}
