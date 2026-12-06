//! Ported from the donor's `tests/feedback.test.ts` cases for `lib/feedback-timeline.ts`.
//!
//! Dropped from "the Feedback timeline reads oldest first…" (469): its `feedbackEvents` half maps the dropped host's GraphQL
//! events (replaced by `forgejo_timeline.rs`, which keeps the "requests with no reviewer are skipped" assertion), and
//! its `conversationOnly` assertion (filtered views are not ported). Every other case in that file is listed as dropped
//! in `feedback.rs`.

use anvil_core::pr::feedback::FeedbackItem;
use anvil_core::pr::feedback_timeline::{
    BIG_GROUP, CommitLine, FeedbackEvent, TimelineEntry, bot_summary, build_timeline, commit_kind,
    commit_lines, entry_items, merge_source, summarize_commits,
};

const URL: &str = "https://forgejo.example/o/r/pulls/1";

fn say(id: &str, login: &str, at: &str) -> FeedbackItem {
    FeedbackItem {
        id: id.into(),
        kind: "comment".into(),
        author: login.into(),
        at: at.into(),
        body: "Keep the cancellation guard.".into(),
        ..Default::default()
    }
}

fn event(kind: &str, id: &str, at: &str, actor: Option<&str>) -> FeedbackEvent {
    FeedbackEvent {
        kind: kind.into(),
        id: id.into(),
        at: at.into(),
        actor: actor.map(Into::into),
        ..Default::default()
    }
}

fn kind(entry: &TimelineEntry) -> &'static str {
    match entry {
        TimelineEntry::Description { .. } => "description",
        TimelineEntry::Item { .. } => "item",
        TimelineEntry::Bots { .. } => "bots",
        TimelineEntry::Commits { .. } => "commits",
        TimelineEntry::Event { .. } => "event",
        TimelineEntry::Events { .. } => "events",
    }
}

#[test]
fn the_timeline_reads_oldest_first_groups_pushes_and_repeated_bots() {
    let events = vec![
        FeedbackEvent {
            sha: "a".repeat(40),
            message: "One".into(),
            ..event("commit", "k1", "2026-11-01T09:00:00Z", Some("oddur"))
        },
        FeedbackEvent {
            sha: "b".repeat(40),
            message: "Two".into(),
            ..event("commit", "k2", "2026-11-01T09:01:00Z", Some("oddur"))
        },
        FeedbackEvent {
            before: "b".repeat(40),
            after: "c".repeat(40),
            ..event("force-push", "f1", "2026-11-01T11:00:00Z", Some("oddur"))
        },
        FeedbackEvent {
            reviewer: "core-team".into(),
            ..event(
                "review-requested",
                "q1",
                "2026-11-01T12:00:00Z",
                Some("oddur"),
            )
        },
        event("merged", "m1", "2026-11-02T08:00:00Z", Some("maya")),
    ];
    let timeline = build_timeline(
        URL,
        "2026-11-01T08:00:00Z",
        &events,
        &[
            say("ci-1", "ci-runner[bot]", "2026-11-01T10:00:00Z"),
            say("ci-2", "ci-runner[bot]", "2026-11-01T10:01:00Z"),
            say("ci-3", "ci-runner[bot]", "2026-11-01T10:02:00Z"),
            say("human", "maya", "2026-11-01T10:30:00Z"),
            say("lone", "linear[bot]", "2026-11-01T13:00:00Z"),
        ],
    );
    assert_eq!(
        timeline.iter().map(kind).collect::<Vec<_>>(),
        [
            "description",
            "commits",
            "bots",
            "item",
            "event",
            "event",
            "item",
            "event"
        ],
        "Description, one push, one bot row, a person, a force-push, a request, a lone bot, the merge"
    );
    assert!(matches!(&timeline[1], TimelineEntry::Commits { commits, .. } if commits.len() == 2));
    assert!(matches!(&timeline[2], TimelineEntry::Bots { items, .. } if items.len() == 3));
    assert!(
        matches!(&timeline[6], TimelineEntry::Item { bot: true, .. }),
        "A [bot] login is quiet even without its type"
    );
    assert_eq!(bot_summary(&["A", "B", "C", "D"], 3), "A, B, C, …");
    // Rust-side additions: keys, and what an entry carries.
    assert_eq!(timeline[0].key(), format!("{URL}#description"));
    assert_eq!(timeline[2].key(), format!("{URL}#ci-1+bots"));
    assert_eq!(entry_items(&timeline[2]).len(), 3);
    assert_eq!(entry_items(&timeline[1]).len(), 0);
}

#[test]
fn force_pushes_and_requests_by_one_person_in_a_row_read_as_one_row() {
    let timeline = build_timeline(
        URL,
        "2026-11-01T08:00:00Z",
        &[
            event("force-push", "f1", "2026-11-01T09:00:00Z", Some("oddur")),
            event("force-push", "f2", "2026-11-01T09:01:00Z", Some("oddur")),
            event("force-push", "f3", "2026-11-01T09:02:00Z", Some("oddur")),
            event("force-push", "f4", "2026-11-01T09:03:00Z", Some("maya")),
            event("merged", "m1", "2026-11-01T10:00:00Z", Some("maya")),
            event("merged", "m2", "2026-11-01T10:01:00Z", Some("maya")),
        ],
        &[],
    );
    assert_eq!(
        timeline.iter().map(kind).collect::<Vec<_>>(),
        ["description", "events", "event", "event", "event"]
    );
    assert!(
        matches!(&timeline[1], TimelineEntry::Events { events, kind, .. } if events.len() == 3 && kind == "force-push")
    );
}

#[test]
fn times_sort_as_instants_across_offsets() {
    let timeline = build_timeline(
        URL,
        "2026-11-01T08:00:00Z",
        &[event("merged", "m1", "2026-11-01T10:00:00Z", None)],
        // 09:00Z, before the merge, though its text sorts after.
        &[say("c", "maya", "2026-11-01T04:00:00-05:00")],
    );
    assert_eq!(
        timeline.iter().map(kind).collect::<Vec<_>>(),
        ["description", "item", "event"]
    );
}

#[test]
fn a_big_push_is_summarized_by_prefix_its_merges_grouped_by_branch() {
    assert_eq!(
        merge_source("Merge branch 'local/cv2-scope' into local/cv3-filters").as_deref(),
        Some("local/cv2-scope")
    );
    assert_eq!(
        merge_source("Merge pull request #12 from klang/retry").as_deref(),
        Some("klang/retry")
    );
    assert_eq!(
        merge_source("Merge remote-tracking branch 'origin/main'").as_deref(),
        Some("origin/main")
    );
    assert_eq!(merge_source("Merged the docs"), None);
    assert_eq!(commit_kind("feat(queue)!: bound the queue"), "feat");
    assert_eq!(commit_kind("Refactor: move filters"), "refactor");
    assert_eq!(commit_kind("Update README"), "other");
    assert_eq!(
        commit_kind("wip: try"),
        "other",
        "Unknown prefixes count as other"
    );
    let mut n = 0;
    let mut commit = |message: String| {
        n += 1;
        FeedbackEvent {
            kind: "commit".into(),
            id: format!("k{n}"),
            at: format!("2026-11-01T10:{n:02}:00Z"),
            sha: format!("{n:0>40}"),
            message,
            actor: Some("marijnz".into()),
            ..Default::default()
        }
    };
    let mut push = vec![commit("fixup! refactor: x".into())];
    push.extend((0..31).map(|i| commit(format!("refactor: move filter {i}"))));
    push.extend((0..6).map(|i| commit(format!("fix: guard {i}"))));
    push.extend(
        (0..11).map(|_| commit("Merge branch 'local/cv2-scope' into local/cv3-filters".into())),
    );
    push.extend((0..8).map(|i| commit(format!("content: copy {i}"))));
    push.extend((0..3).map(|i| commit(format!("docs: note {i}"))));
    push.push(commit("test: cover filters".into()));
    assert!(push.len() > BIG_GROUP);
    let summary = summarize_commits(&push);
    assert_eq!(
        summary.line,
        "31 refactor · 8 content · 6 fix · 3 docs · 1 test · 1 other · 11 merges from local/cv2-scope"
    );
    assert_eq!(
        summary
            .preview
            .iter()
            .map(|c| c.message.as_str())
            .collect::<Vec<_>>(),
        [
            "refactor: move filter 0",
            "refactor: move filter 1",
            "refactor: move filter 2",
            "refactor: move filter 3"
        ],
        "Fixups and merges are not previewed"
    );
    let lines = commit_lines(&push);
    assert_eq!(
        lines
            .iter()
            .filter(|l| matches!(l, CommitLine::Merges { .. }))
            .count(),
        1,
        "One line per merged branch"
    );
    let merges = lines.iter().find_map(|l| match l {
        CommitLine::Merges { commits, .. } => Some(commits.len()),
        _ => None,
    });
    assert_eq!(merges, Some(11));
    assert_eq!(
        lines
            .iter()
            .position(|l| matches!(l, CommitLine::Merges { .. })),
        Some(38),
        "The merge line sits where the first merge was"
    );
    assert_eq!(lines.len(), push.len() - 10);
}
