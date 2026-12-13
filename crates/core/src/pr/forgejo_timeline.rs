//! Maps Forgejo's issue timeline (`GET /repos/{o}/{r}/issues/{n}/timeline`), the PR's reviews and its commits to the
//! Summary timeline's events and feedback items. No donor counterpart: the donor read the dropped host's GraphQL timeline.

use crate::pr::feedback::{FeedbackItem, feedback_items};
use crate::pr::feedback_timeline::FeedbackEvent;
use serde_json::Value;

fn text(value: &Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// The events (pushes, force-pushes, review requests, merge, close, reopen) and conversation items of one PR.
/// Code comments, branch deletions, cross-references and every other timeline type are dropped.
pub fn feedback(
    timeline: &[Value],
    reviews: &[Value],
    commits: &[Value],
) -> (Vec<FeedbackEvent>, Vec<FeedbackItem>) {
    let mut events = Vec::new();
    let mut comments = Vec::new();
    let mut review_items = Vec::new();
    for entry in timeline {
        let id = entry.get("id").map(Value::to_string).unwrap_or_default();
        let at = text(entry, "/created_at");
        let actor = non_empty(text(entry, "/user/login"));
        let event = |kind: &str| FeedbackEvent {
            kind: kind.into(),
            id: id.clone(),
            at: at.clone(),
            actor: actor.clone(),
            ..Default::default()
        };
        match entry
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "comment" => comments.push(FeedbackItem {
                id: id.clone(),
                kind: "comment".into(),
                author: actor.clone().unwrap_or_default(),
                at: at.clone(),
                body: text(entry, "/body"),
                url: text(entry, "/html_url"),
                ..Default::default()
            }),
            "review" => {
                let review_id = entry.get("review_id").and_then(Value::as_i64);
                let Some(review) = reviews
                    .iter()
                    .find(|r| r.get("id").and_then(Value::as_i64) == review_id)
                else {
                    continue;
                };
                let verdict = if review.get("dismissed").and_then(Value::as_bool) == Some(true) {
                    "DISMISSED"
                } else {
                    match review
                        .get("state")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                    {
                        "APPROVED" => "APPROVED",
                        "REQUEST_CHANGES" => "CHANGES_REQUESTED",
                        "PENDING" => "PENDING",
                        _ => "COMMENTED",
                    }
                };
                let inline = review
                    .get("comments_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    > 0;
                review_items.push((
                    FeedbackItem {
                        id: id.clone(),
                        kind: "review".into(),
                        verdict: verdict.into(),
                        author: non_empty(text(review, "/user/login"))
                            .or(actor.clone())
                            .unwrap_or_default(),
                        at: non_empty(text(review, "/submitted_at")).unwrap_or(at.clone()),
                        body: text(review, "/body"),
                        url: non_empty(text(review, "/html_url"))
                            .unwrap_or_else(|| text(entry, "/html_url")),
                    },
                    inline,
                ));
            }
            "pull_push" => {
                let body: Value = serde_json::from_str(&text(entry, "/body")).unwrap_or_default();
                let ids: Vec<String> = body["commit_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                if body["is_force_push"].as_bool() == Some(true) {
                    events.push(FeedbackEvent {
                        before: ids.first().cloned().unwrap_or_default(),
                        after: ids.get(1).cloned().unwrap_or_default(),
                        ..event("force-push")
                    });
                    continue;
                }
                for sha in ids {
                    let commit = commits
                        .iter()
                        .find(|c| c.get("sha").and_then(Value::as_str) == Some(sha.as_str()));
                    // The row says who pushed: Forgejo names the pusher, while a commit's author may be a git name
                    // not linked to any account, which would split one push into rows by spelling.
                    let message = match commit {
                        Some(c) => text(c, "/commit/message")
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_string(),
                        // A commit no longer on the branch (force-pushed away): Forgejo no longer lists its message.
                        None => "(no longer on the branch)".into(),
                    };
                    let author = actor.clone();
                    events.push(FeedbackEvent {
                        id: format!("{id}:{sha}"),
                        sha,
                        message,
                        actor: author,
                        ..event("commit")
                    });
                }
            }
            "review_request" => {
                // A withdrawn request is not a request.
                if entry.get("removed_assignee").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let reviewer = non_empty(text(entry, "/assignee/login"))
                    .or_else(|| non_empty(text(entry, "/assignee_team/name")));
                if let Some(reviewer) = reviewer {
                    events.push(FeedbackEvent {
                        reviewer,
                        ..event("review-requested")
                    });
                }
            }
            "merge_pull" => events.push(event("merged")),
            "close" => events.push(event("closed")),
            "reopen" => events.push(event("reopened")),
            _ => {}
        }
    }
    (events, feedback_items(comments, review_items))
}

/// A PR's states, for its stats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrPhase {
    Open,
    InReview,
    ChangesRequested,
    Approved,
    Merged,
    Closed,
}

impl crate::stats::Phase for PrPhase {
    fn name(self) -> String {
        match self {
            PrPhase::Open => "open",
            PrPhase::InReview => "in review",
            PrPhase::ChangesRequested => "changes requested",
            PrPhase::Approved => "approved",
            PrPhase::Merged => "merged",
            PrPhase::Closed => "closed",
        }
        .into()
    }
    fn working(self) -> bool {
        matches!(
            self,
            PrPhase::InReview | PrPhase::ChangesRequested | PrPhase::Approved
        )
    }
    fn done(self) -> bool {
        matches!(self, PrPhase::Merged | PrPhase::Closed)
    }
}

/// What moves a PR between states, read from its timeline and reviews.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    ReviewRequested,
    Approved,
    ChangesRequested,
    Pushed,
    Merged,
    Closed,
    Reopened,
}

impl Mark {
    /// A timeline event's mark; `None` for events that move nothing.
    fn of_event(e: &FeedbackEvent) -> Option<Mark> {
        Some(match e.kind.as_str() {
            "review-requested" => Mark::ReviewRequested,
            "commit" | "force-push" => Mark::Pushed,
            "merged" => Mark::Merged,
            "closed" => Mark::Closed,
            "reopened" => Mark::Reopened,
            _ => return None,
        })
    }

    /// A review's mark: approved or changes requested; a comment moves nothing.
    fn of_review(i: &FeedbackItem) -> Option<Mark> {
        match (i.kind.as_str(), i.verdict.as_str()) {
            ("review", "APPROVED") => Some(Mark::Approved),
            ("review", "CHANGES_REQUESTED") => Some(Mark::ChangesRequested),
            _ => None,
        }
    }
}

/// The PR's states in order, for its stats: open from `opened_ms`; in review at a review request; approved or changes
/// requested at a review's verdict; back in review at a push after changes were requested; merged, closed, or open
/// again at a reopen. Times are ms; an entry whose time doesn't parse is left out.
pub fn states(
    opened_ms: i64,
    events: &[FeedbackEvent],
    items: &[FeedbackItem],
) -> Vec<(i64, PrPhase)> {
    let at = |s: &str| crate::workbench::iso_ms(s);
    let mut marks: Vec<(i64, Mark)> = events
        .iter()
        .filter_map(|e| Some((at(&e.at)?, Mark::of_event(e)?)))
        .chain(
            items
                .iter()
                .filter_map(|i| Some((at(&i.at)?, Mark::of_review(i)?))),
        )
        .collect();
    marks.sort_by_key(|(t, _)| *t);
    let mut state = PrPhase::Open;
    let mut out = vec![(opened_ms, state)];
    for (t, mark) in marks {
        let ended = matches!(state, PrPhase::Merged | PrPhase::Closed);
        let next = match mark {
            Mark::Merged => PrPhase::Merged,
            Mark::Closed if !ended => PrPhase::Closed,
            Mark::Reopened => PrPhase::Open,
            _ if ended => continue,
            Mark::ReviewRequested if state == PrPhase::Open => PrPhase::InReview,
            Mark::Approved => PrPhase::Approved,
            Mark::ChangesRequested => PrPhase::ChangesRequested,
            Mark::Pushed if state == PrPhase::ChangesRequested => PrPhase::InReview,
            _ => continue,
        };
        if next != state {
            state = next;
            out.push((t, state));
        }
    }
    out
}

#[cfg(test)]
mod states_tests {
    use super::*;

    fn event(kind: &str, at: &str) -> FeedbackEvent {
        FeedbackEvent {
            kind: kind.into(),
            at: at.into(),
            ..Default::default()
        }
    }

    fn review(verdict: &str, at: &str) -> FeedbackItem {
        FeedbackItem {
            kind: "review".into(),
            verdict: verdict.into(),
            at: at.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_pr_goes_open_in_review_changes_back_in_review_approved_merged() {
        let t = |h: u32| format!("2026-12-01T{h:02}:00:00Z");
        let ms = |h: u32| crate::workbench::iso_ms(&t(h)).unwrap();
        let events = [
            event("review-requested", &t(1)),
            event("commit", &t(3)),
            event("merged", &t(5)),
        ];
        let items = [
            review("CHANGES_REQUESTED", &t(2)),
            review("COMMENTED", &t(3)),
            review("APPROVED", &t(4)),
        ];
        let got = states(ms(0), &events, &items);
        use PrPhase::*;
        let want: Vec<(i64, PrPhase)> = [
            (0, Open),
            (1, InReview),
            (2, ChangesRequested),
            (3, InReview),
            (4, Approved),
            (5, Merged),
        ]
        .into_iter()
        .map(|(h, s)| (ms(h), s))
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn a_closed_pr_stays_closed_until_reopened() {
        let t = |h: u32| format!("2026-12-01T{h:02}:00:00Z");
        let ms = |h: u32| crate::workbench::iso_ms(&t(h)).unwrap();
        let events = [
            event("closed", &t(1)),
            event("review-requested", &t(2)),
            event("reopened", &t(3)),
        ];
        let got: Vec<PrPhase> = states(ms(0), &events, &[])
            .into_iter()
            .map(|(_, s)| s)
            .collect();
        assert_eq!(got, [PrPhase::Open, PrPhase::Closed, PrPhase::Open]);
    }
}
