//! The Summary tab's response, built from the captured Forgejo timeline and commits of PR #9 of this repo. No donor
//! counterpart: it glues the ported timeline and Markdown to the proto `GetSummaryResponse` JSON shape.

use anvil_core::ai::summary::{EntryKind, SummaryInput, summarize};
use anvil_core::markdown::Links;
use serde_json::{Value, json};

const URL: &str = "https://git.example/rh/anvil/pulls/9";

fn input(extra_timeline: Vec<Value>, reviews: Vec<Value>) -> SummaryInput {
    let mut timeline: Vec<Value> = serde_json::from_str(include_str!(
        "../../server/tests/data/forgejo-timeline.json"
    ))
    .unwrap();
    timeline.extend(extra_timeline);
    SummaryInput {
        description: "# Changes\n\nSee [the plan](docs/plan.md).".into(),
        author: "rh".into(),
        opened_at: "2026-12-01T21:42:47-05:00".into(),
        url: URL.into(),
        files: 12,
        additions: 340,
        deletions: 25,
        links: Links {
            base: "https://git.example".into(),
            repo: "rh/anvil".into(),
            head: "9892236".into(),
        },
        timeline,
        reviews,
        commits: serde_json::from_str(include_str!(
            "../../server/tests/data/forgejo-pr-commits.json"
        ))
        .unwrap(),
    }
}

fn kind(entry: &EntryKind) -> &'static str {
    match entry {
        EntryKind::Description { .. } => "description",
        EntryKind::Item(_) => "item",
        EntryKind::Bots { .. } => "bots",
        EntryKind::Commits { .. } => "commits",
        EntryKind::Event(_) => "event",
        EntryKind::Events { .. } => "events",
    }
}

#[test]
fn the_capture_reads_description_push_force_push_push_merge() {
    let summary = summarize(input(vec![], vec![]));
    assert_eq!(summary.commits, 11);
    assert_eq!(
        summary.description_html,
        "<h3 data-reading-level=\"1\">Changes</h3>\n<p>See <a href=\"https://git.example/rh/anvil/src/commit/9892236/docs/plan.md\" target=\"_blank\" rel=\"noopener noreferrer\">the plan</a>.</p>\n"
    );
    // The description opens the page even when the first push shares its time.
    assert_eq!(
        summary
            .entries
            .iter()
            .map(|e| kind(&e.entry))
            .collect::<Vec<_>>(),
        ["description", "commits", "event", "commits", "event"]
    );
    let EntryKind::Event(force) = &summary.entries[2].entry else {
        panic!()
    };
    assert_eq!(
        (force.kind.as_str(), force.actor.as_str()),
        ("force-push", "rh")
    );
    let EntryKind::Commits {
        author,
        commits,
        summary: line,
        lines,
        ..
    } = &summary.entries[3].entry
    else {
        panic!()
    };
    assert_eq!(author, "rh", "the pusher, not the commits' git name");
    assert_eq!(
        commits
            .iter()
            .map(|c| c.subject.as_str())
            .collect::<Vec<_>>(),
        [
            "G4b: tree and outline without checkboxes; outline is sticky",
            "G4b: tree icons and collapsible files; a viewed file folds to its header",
            "G4b: tree file rows drop the x/y viewed count",
            "Diff: no band where two slices of a long hunk meet",
            "Diff header: style the Viewed checkbox for the dark header, as the donor's",
            "Outline: chips wrap (up to five rows, then scroll inside) instead of scrolling sideways",
            "G4b review: v marks files, not symbols; review fixes",
            "Diff: a long hunk's slices scroll sideways together",
            "Diff: only a hunk's last slice shows a scrollbar",
            "e2e: click the Viewed box in the failed-tick case; check() raced the undo on CI",
        ],
        "Ten consecutive pushes by one author are one row"
    );
    assert_eq!(line, "10 other");
    assert_eq!(lines.len(), 10);
    let EntryKind::Event(merged) = &summary.entries[4].entry else {
        panic!()
    };
    assert_eq!(merged.kind, "merged");
    assert_eq!(summary.entries[4].key, format!("{URL}#1123"));
}

#[test]
fn the_json_has_the_proto_shape() {
    let value = serde_json::to_value(summarize(input(vec![], vec![]))).unwrap();
    assert_eq!(value["openedAt"], "2026-12-01T21:42:47-05:00");
    assert_eq!(value["files"], 12);
    assert_eq!(value["url"], URL);
    assert_eq!(
        value["entries"][0],
        json!({"key": format!("{URL}#description"), "at": "2026-12-01T21:42:47-05:00", "description": {"author": "rh"}})
    );
    assert_eq!(
        value["entries"][2]["event"],
        json!({"kind": "force-push", "actor": "rh", "before": "ab7e91a70a3a232cab2cf318789f63e61865d44f", "after": "f418bec3af442aaa89adaec79b8e4ab87f866ce6", "reviewer": ""})
    );
    let commits = &value["entries"][1]["commits"];
    assert_eq!(
        commits["commits"],
        json!([{"sha": "ab7e91a70a3a232cab2cf318789f63e61865d44f", "subject": "(no longer on the branch)", "author": "rh"}])
    );
    assert_eq!(
        commits["lines"][0],
        json!({"commit": {"sha": "ab7e91a70a3a232cab2cf318789f63e61865d44f", "subject": "(no longer on the branch)", "author": "rh"}, "mergesFrom": "", "merges": []})
    );
    assert!(value["descriptionHtml"].is_string());
}

#[test]
fn comments_and_reviews_interleave_by_instant_and_bots_group() {
    let item = |id: i64, kind: &str, login: &str, at: &str, extra: Value| {
        let mut v = json!({"id": id, "type": kind, "user": {"login": login}, "body": "", "created_at": at, "review_id": 0, "html_url": format!("{URL}#issuecomment-{id}")});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    let extra = vec![
        // 03:20Z on Dec 2 is 22:20 on Dec 1 in the capture's offset: between the pushes at 22:10 and 22:38.
        item(
            2001,
            "comment",
            "maya",
            "2026-12-02T03:20:00Z",
            json!({"body": "## Looks **good**\n\n<script>x</script>"}),
        ),
        item(
            2002,
            "review",
            "maya",
            "2026-12-02T03:50:00Z",
            json!({"review_id": 7}),
        ),
        item(
            2003,
            "comment",
            "renovate[bot]",
            "2026-12-02T03:55:00Z",
            json!({"body": "Check passed"}),
        ),
        item(
            2004,
            "comment",
            "renovate[bot]",
            "2026-12-02T03:56:00Z",
            json!({"body": "<!-- x -->Lint passed"}),
        ),
    ];
    let reviews = vec![
        json!({"id": 7, "state": "APPROVED", "body": "", "user": {"login": "maya"}, "submitted_at": "2026-12-01T22:50:00-05:00", "dismissed": false, "comments_count": 0}),
    ];
    let summary = summarize(input(extra, reviews));
    assert_eq!(
        summary
            .entries
            .iter()
            .map(|e| kind(&e.entry))
            .collect::<Vec<_>>(),
        [
            "description",
            "commits",
            "event",
            "commits",
            "item",
            "commits",
            "item",
            "event",
            "bots"
        ],
        "The comment splits the push; the merge (22:51) follows the approval (22:50); the bots follow"
    );
    let EntryKind::Item(comment) = &summary.entries[4].entry else {
        panic!()
    };
    assert_eq!(
        comment.body_html,
        "<h4 data-reading-level=\"2\">Looks <strong>good</strong></h4>\n"
    );
    assert_eq!(comment.body_text, "Looks good x");
    assert!(!comment.bot);
    let EntryKind::Item(review) = &summary.entries[6].entry else {
        panic!()
    };
    assert_eq!(
        (
            review.kind.as_str(),
            review.verdict.as_str(),
            review.body_html.as_str()
        ),
        ("review", "APPROVED", "")
    );
    let EntryKind::Bots {
        login,
        summary: line,
        items,
    } = &summary.entries[8].entry
    else {
        panic!()
    };
    assert_eq!(
        (login.as_str(), line.as_str(), items.len()),
        ("renovate[bot]", "Check passed, Lint passed", 2)
    );
    assert!(items.iter().all(|i| i.bot));
}
