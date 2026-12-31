//! What a review or a single comment sends to Forgejo, or why it cannot be sent: the rules of the donor's
//! `src/review-write-service.ts` (`submitPrReview`, `createReviewComment`) without its transport. Forgejo has no
//! line ranges, so every comment is on one line; suggestions come with G12.

use serde::{Deserialize, Serialize};

use crate::diff::gaps::Side;
use crate::pr::review_threads::{DiffLines, ReviewComment};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

impl ReviewEvent {
    /// Forgejo's name for it.
    pub fn forgejo(self) -> &'static str {
        match self {
            Self::Approve => "APPROVED",
            Self::RequestChanges => "REQUEST_CHANGES",
            Self::Comment => "COMMENT",
        }
    }

    /// The event Forgejo's name stands for.
    pub fn from_forgejo(s: &str) -> Option<Self> {
        [Self::Approve, Self::RequestChanges, Self::Comment]
            .into_iter()
            .find(|e| e.forgejo() == s)
    }
}

/// A comment waiting to be posted, with the head it was written on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftComment {
    pub path: String,
    pub side: Side,
    pub line: u32,
    pub body: String,
    pub head_sha: String,
}

/// The PR as Forgejo has it now.
pub struct PrNow<'a> {
    pub open: bool,
    /// A Local PR: what it refuses never names Forgejo.
    pub local: bool,
    /// The reader wrote it: Forgejo takes only comments from them.
    pub is_author: bool,
    pub head_sha: &'a str,
}

/// One line comment as Forgejo's `CreatePullReviewComment` takes it: the line on its side, 0 on the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedComment {
    pub path: String,
    pub body: String,
    pub new_position: u32,
    pub old_position: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewPlan {
    pub event: &'static str,
    pub body: String,
    pub comments: Vec<PlannedComment>,
    /// Drafts written into the body because their line is not in the current diff.
    pub folded: usize,
}

pub const KEPT: &str = "Your drafts are kept.";

fn check_body(body: &str) -> Result<(), String> {
    if body.trim().is_empty() || body.chars().count() > 65_536 {
        return Err("Enter a comment of at most 65,536 characters.".into());
    }
    Ok(())
}

/// The page's head must be the PR's: comments written on older code would land on the wrong lines.
fn check_pr(pr: &PrNow, seen_head: &str) -> Result<(), String> {
    if !pr.open {
        return Err("This PR is no longer open for review.".into());
    }
    if seen_head.is_empty() || seen_head != pr.head_sha {
        return Err(format!(
            "This PR changed since it was loaded. Reload before posting. {KEPT}"
        ));
    }
    Ok(())
}

fn on_diff(lines: &DiffLines, path: &str, side: Side, line: u32) -> bool {
    lines
        .get(path)
        .is_some_and(|l| l.contains_key(&(side, line)))
}

fn planned(path: &str, side: Side, line: u32, body: &str) -> PlannedComment {
    let (new_position, old_position) = match side {
        Side::After => (line, 0),
        Side::Before => (0, line),
    };
    PlannedComment {
        path: path.into(),
        body: body.into(),
        new_position,
        old_position,
    }
}

/// One comment posted now: its line must be in the current diff. A reply goes on its thread's line even when that
/// line left the diff: Forgejo takes any line, and groups the reply with its thread there.
#[allow(clippy::too_many_arguments)]
pub fn plan_comment(
    path: &str,
    side: Side,
    line: u32,
    body: &str,
    reply: bool,
    seen_head: &str,
    pr: &PrNow,
    lines: &DiffLines,
) -> Result<PlannedComment, String> {
    check_body(body)?;
    check_pr(pr, seen_head)?;
    if !reply && !on_diff(lines, path, side, line) {
        return Err(if pr.local {
            "This line is outside the current diff. Comment on a line in a changed section."
        } else {
            "This line is outside Forgejo's current diff. Comment on a line in a changed section."
        }
        .into());
    }
    Ok(planned(path, side, line, body))
}

/// A review with every draft. Drafts on lines outside the current diff, or written on an older head, are folded into
/// the body with their place, so no feedback is lost.
pub fn plan_review(
    event: ReviewEvent,
    body: &str,
    drafts: &[DraftComment],
    seen_head: &str,
    pr: &PrNow,
    lines: &DiffLines,
) -> Result<ReviewPlan, String> {
    for d in drafts {
        check_body(&d.body)?;
    }
    check_pr(pr, seen_head)?;
    if pr.is_author && event != ReviewEvent::Comment {
        return Err(if pr.local {
            "You can only comment on your own PR."
        } else {
            "Forgejo takes only comments on your own PR."
        }
        .into());
    }
    if body.trim().is_empty() && drafts.is_empty() && event != ReviewEvent::Approve {
        return Err("Write what the review says, or add comments to it.".into());
    }
    let (inline, folded): (Vec<&DraftComment>, Vec<&DraftComment>) = drafts
        .iter()
        .partition(|d| d.head_sha == pr.head_sha && on_diff(lines, &d.path, d.side, d.line));
    let mut text = body.to_string();
    if !folded.is_empty() {
        text += &format!(
            "\n\n---\n_{} comment(s) could not be posted inline (lines outside the diff, or written on an earlier \
             commit):_\n\n",
            folded.len()
        );
        let notes: Vec<String> = folded
            .iter()
            .map(|d| {
                let side = if d.side == Side::Before { " (old)" } else { "" };
                match (d.path.as_str(), d.line) {
                    ("", _) => d.body.clone(),
                    (path, 0) => format!("**{path}** — {}", d.body),
                    (path, line) => format!("**{path}:{line}{side}** — {}", d.body),
                }
            })
            .collect();
        text += &notes.join("\n\n");
    }
    Ok(ReviewPlan {
        event: event.forgejo(),
        body: text.trim_start().to_string(),
        comments: inline
            .iter()
            .map(|d| planned(&d.path, d.side, d.line, &d.body))
            .collect(),
        folded: folded.len(),
    })
}

/// Whether a comment may cover lines `start`–`line`: all of them in the diff, on its side. A gap between two hunks is
/// not in it. `start` 0, or the same line, is a one-line comment, which any line may have.
pub fn check_range(
    lines: &DiffLines,
    path: &str,
    side: Side,
    start: u32,
    line: u32,
) -> Result<(), String> {
    if start == 0 || start == line {
        return Ok(());
    }
    let whole = start < line
        && lines.get(path).is_some_and(|l| {
            l.range((side, start)..=(side, line)).count() == (line - start) as usize + 1
        });
    if whole {
        Ok(())
    } else {
        Err("A comment's lines must follow each other in the diff, on one side of it.".into())
    }
}

/// A comment on lines `start`–`line` as Forgejo takes it: on the last line, naming its range.
/// `start` 0, or the same line, is a one-line comment.
pub fn ranged(start: u32, line: u32, body: &str) -> String {
    if start > 0 && start < line {
        format!("Lines {start}–{line}: {body}")
    } else {
        body.into()
    }
}

/// A reply as Forgejo will show it. Its API cannot add a comment to a conversation (the web page's Reply can), so
/// the reply opens a conversation of its own on the same line and quotes the comment it answers, with a link to it.
pub fn quoted_reply(to: &ReviewComment, link: &str, body: &str) -> String {
    let text: String = to.body.trim().chars().take(300).collect();
    let more = if to.body.trim().chars().count() > 300 {
        "…"
    } else {
        ""
    };
    let quote: Vec<String> = format!("{text}{more}")
        .lines()
        .map(|l| format!("> {l}"))
        .collect();
    format!(
        "> **@{}** [wrote]({link}):\n{}\n\n{body}",
        to.author,
        quote.join("\n")
    )
}
