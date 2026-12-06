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
