//! The report the Overview's briefing is written from: the dashboard's numbers and lists (`Stats`), the ledger's
//! events in the window (issues and goals, each from its owner), the queue items that ran and the sessions' decisions,
//! and what waits on the reader. Every part comes from its owning actor; with no forge it is complete, and a forge
//! only adds its open PRs. Each issue, goal and PR it names is listed as a `Ref`, so the answer's references to them
//! become links to their pages in Anvil.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use anvil_core::ai::briefing::{Ref, Window};
use anvil_core::local::pr::LocalPrState;
use anvil_core::workbench::ms_iso;

use crate::actors::AppError;
use crate::local::goals::Goals;
use crate::local::inbox::Inbox;
use crate::local::issues::Issues;
use crate::local::issues::dashboard::Planned;
use crate::local::stats::{self, Stats};
use crate::local::terminals::Terminals;
use crate::proto::anvil::v1 as pb;

/// Events listed per subject (issues, goals); the rest are counted.
const EVENTS: usize = 20;
/// The report's length, in characters; the rest is cut, and the cut is stated.
const LIMIT: usize = 40_000;

/// The owners the report asks.
#[derive(Clone)]
pub struct Local {
    pub stats: Stats,
    pub issues: Issues,
    pub goals: Goals,
    pub inbox: Inbox,
    pub terminals: Terminals,
}

/// The report's text and the references it named.
#[derive(Debug, Default)]
pub struct Report {
    pub text: String,
    pub refs: Vec<Ref>,
    /// The window's start, and its end: now, as `Stats` counts it.
    pub from_ms: i64,
    pub now: i64,
}

/// What the report names, each once.
#[derive(Default)]
struct Names {
    refs: Vec<Ref>,
    /// An issue's key, by its id.
    keys: HashMap<String, String>,
    /// A goal's slug, by its id.
    slugs: HashMap<String, String>,
}

impl Names {
    fn add(&mut self, text: String, href: String) -> String {
        if !self.refs.iter().any(|r| r.text == text) {
            self.refs.push(Ref {
                text: text.clone(),
                href,
            });
        }
        text
    }

    /// An issue as the report writes it: its key (a ref) and title.
    fn issue(&mut self, id: &str, title: &str) -> String {
        match self.keys.get(id).cloned().filter(|k| !k.is_empty()) {
            Some(key) => {
                let key = self.add(key, format!("/local/issue?id={}", enc(id)));
                format!("{key} \"{title}\"")
            }
            None => format!("issue \"{title}\""),
        }
    }

    /// A goal as the report writes it: `goal <slug>` (a ref) and title.
    fn goal(&mut self, id: &str, title: &str) -> String {
        match self.slugs.get(id).cloned().filter(|s| !s.is_empty()) {
            Some(slug) => {
                let slug = self.add(slug, format!("/local/goal?id={}", enc(id)));
                format!("goal {slug} \"{title}\"")
            }
            None => format!("goal \"{title}\""),
        }
    }

    /// A PR by its url: a Local PR's `local:<folder>#n`, a forge PR's `owner/name#n`; a ref either way.
    fn pr(&mut self, url: &str) -> String {
        if let Some((path, n)) = crate::forge::local::parse_pr_url(url) {
            let text = format!("local:{}#{n}", stats::name_of(&path));
            return self.add(text, format!("/local/pr?path={}&n={n}", enc(&path)));
        }
        match url.rsplit_once("/pulls/").and_then(|(repo, n)| {
            let n: u64 = n.trim_matches('/').parse().ok()?;
            let mut parts = repo.rsplit('/');
            let (name, owner) = (parts.next()?, parts.next()?);
            Some((format!("{owner}/{name}"), n))
        }) {
            Some((repo, n)) => self.add(format!("{repo}#{n}"), format!("/pr/{repo}/{n}")),
            None => "a PR".into(),
        }
    }
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// A text's first non-empty line, at most 200 characters.
fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    match line.char_indices().nth(200) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

fn when(ms: i64) -> String {
    ms_iso(ms)[..16].replace('T', " ")
}

fn priority(p: &pb::DashboardIssue) -> &'static str {
    match p.priority.as_known() {
        Some(pb::DashboardPriority::DASHBOARD_PRIORITY_URGENT) => "urgent",
        Some(pb::DashboardPriority::DASHBOARD_PRIORITY_HIGH) => "high",
        _ => "other",
    }
}

fn work_state(s: &pb::WorkItem) -> &'static str {
    match s.state.as_known() {
        Some(pb::WorkState::WORK_STATE_RUNNING) => "running",
        _ => "queued",
    }
}

fn pr_state(s: &pb::SinceItem) -> &'static str {
    match s.pr_state.as_known() {
        Some(pb::SincePrState::SINCE_PR_STATE_OPEN) => "open",
        Some(pb::SincePrState::SINCE_PR_STATE_MERGED) => "merged",
        Some(pb::SincePrState::SINCE_PR_STATE_NONE) | None => "none",
        Some(_) => "closed",
    }
}

fn main_ci(s: &pb::DashboardMainCi) -> &'static str {
    match s.state.as_known() {
        Some(pb::MainCiState::MAIN_CI_STATE_PASSED) => "passed",
        Some(pb::MainCiState::MAIN_CI_STATE_FAILED) => "failed",
        Some(pb::MainCiState::MAIN_CI_STATE_PENDING) => "pending",
        _ => "no run",
    }
}

fn pr_ci(s: &pb::DashboardNow) -> &'static str {
    match s.pr_ci.as_known() {
        Some(pb::PrCiState::PR_CI_STATE_PASSED) => "passed",
        Some(pb::PrCiState::PR_CI_STATE_FAILED) => "failed",
        _ => "no run",
    }
}

/// The report for `window` up to now, as `Stats` counts it; since the last briefing starts at `last_written`.
pub async fn build(
    l: &Local,
    window: Window,
    last_written: Option<i64>,
) -> Result<Report, AppError> {
    let data = l.stats.fresh().await?;
    let now = l.stats.now().await?;
    let from_ms = window.from_ms(now, last_written);
    let label = window.label();
    let dash = stats::build(&data, "", 0, now);
    let issue_events = l.issues.events_since(from_ms).await?;
    let goal_events = l.goals.events_since(from_ms).await?;
    let plan_events = l.issues.plan_events_since(from_ms).await?;
    let ci_runs = l.inbox.ci_since(from_ms).await?;
    let since =
        crate::local::since_report(&l.goals, &l.issues, &l.inbox, &l.terminals, from_ms).await?;
    let mut n = Names {
        keys: data
            .issues
            .issues
            .iter()
            .map(|i| (i.id.clone(), i.key.clone()))
            .collect(),
        slugs: l
            .goals
            .list()
            .await?
            .into_iter()
            .map(|g| (g.id, g.slug))
            .collect(),
        ..Default::default()
    };
    // Issue events carry their key even for an archived issue.
    for e in &issue_events {
        n.keys.entry(e.id.clone()).or_insert_with(|| e.key.clone());
    }
    let repo = |path: &str| match path {
        "" => "no repository".to_owned(),
        p => stats::name_of(p),
    };

    let mut out = format!(
        "Anvil's report for {label}: from {} to {} (UTC). Each issue, goal and PR is named by its reference.\n",
        when(from_ms),
        when(now)
    );

    // The numbers.
    let t = dash.tiles.as_option().cloned().unwrap_or_default();
    let _ = writeln!(
        out,
        "\n# Numbers (all repositories)\nOpen issues {}, in progress {}, queued {}, parked {}. Waiting on the reader: {}. \
         Open PRs {} ({} wait on the reader's review). Sessions running: {}.",
        t.open,
        t.in_progress,
        t.queued,
        t.parked,
        t.needs_you,
        t.prs_open,
        t.prs_review,
        t.sessions_running
    );
    for c in &t.main_ci {
        let _ = writeln!(out, "Main CI of {}: {}.", repo(&c.repo), main_ci(c));
    }
    for w in dash.throughput.iter().rev().take(4).rev() {
        let _ = writeln!(
            out,
            "Week of {}: {} issues created, {} closed, {} PRs merged.",
            &ms_iso(w.week_start_ms)[..10],
            w.created,
            w.closed,
            w.merged
        );
    }

    // What happened, by repository.
    let _ = writeln!(out, "\n# What happened in the window, by repository");
    let mut by_repo: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in issue_events.iter().take(EVENTS) {
        let line = format!(
            "- {} {} {}: {}",
            when(e.at_ms),
            e.who,
            e.action,
            n.issue(&e.id, &e.title)
        );
        by_repo.entry(repo(&e.repo)).or_default().push(line);
    }
    for e in goal_events.iter().take(EVENTS) {
        let what = if e.pr {
            format!("PR {}", e.what)
        } else {
            e.what.clone()
        };
        let line = format!(
            "- {} {} {what}: {}",
            when(e.at_ms),
            e.who,
            n.goal(&e.goal_id, &e.title)
        );
        by_repo.entry(repo(&e.cwd)).or_default().push(line);
    }
    for e in plan_events.iter().take(EVENTS) {
        let what = match e.subject {
            Planned::Lane => "lane",
            Planned::Project => "project",
        };
        let line = format!(
            "- {} {} {}: {what} \"{}\"",
            when(e.at_ms),
            e.who,
            e.action,
            e.name
        );
        by_repo.entry(repo(&e.repo)).or_default().push(line);
    }
    for c in ci_runs.iter().take(EVENTS) {
        let target = match c.target.strip_prefix('#') {
            Some(_) => format!("PR {}", n.pr(&c.url)),
            None => format!("the default branch ({})", c.target),
        };
        let result = if c.passed { "passed" } else { "failed" };
        let line = format!("- {} CI on {target} {result}", when(c.at_ms));
        by_repo.entry(repo(&c.repo)).or_default().push(line);
    }
    for i in &since.items {
        let mut line = format!(
            "- {} queue item {}: {}",
            when(i.at_ms),
            n.issue(&i.issue_id, &i.title),
            match i.ended.as_str() {
                "" => "started".to_owned(),
                e => format!("ended ({e})"),
            }
        );
        if !i.pr_url.is_empty() {
            let _ = write!(line, ", PR {} {}", n.pr(&i.pr_url), pr_state(i));
        }
        by_repo.entry(repo(&i.cwd)).or_default().push(line);
    }
    if by_repo.is_empty() {
        let _ = writeln!(out, "Nothing was recorded.");
    }
    for (name, lines) in &by_repo {
        let _ = writeln!(out, "## {name}\n{}", lines.join("\n"));
    }
    for (what, all) in [
        ("issue", issue_events.len()),
        ("goal", goal_events.len()),
        ("lane and project", plan_events.len()),
        ("CI", ci_runs.len()),
    ] {
        if all > EVENTS {
            let _ = writeln!(
                out,
                "({} older {what} events in the window are not listed.)",
                all - EVENTS
            );
        }
    }
    if !since.decisions.is_empty() {
        let _ = writeln!(out, "## Decisions sessions made in the reader's place");
        // The newest only, each on one line: a decision's feedback can run to a page, and a cut would drop Now and Next.
        let older = since.decisions.len().saturating_sub(EVENTS);
        for d in &since.decisions[older..] {
            let what = match (d.goal_id.is_empty(), d.issue_id.is_empty()) {
                (false, _) => n.goal(&d.goal_id, &d.title),
                (true, false) => n.issue(&d.issue_id, &d.title),
                _ => format!("\"{}\"", d.title),
            };
            let _ = writeln!(
                out,
                "- {} {} for {what}: {}",
                when(d.at_ms),
                d.what,
                first_line(&d.reason)
            );
        }
        if older > 0 {
            let _ = writeln!(
                out,
                "({older} older decisions in the window are not listed.)"
            );
        }
    }

    // Now.
    let _ = writeln!(out, "\n# Now\n## Running goals");
    if dash.now.is_empty() {
        let _ = writeln!(out, "None.");
    }
    for g in &dash.now {
        let mut line = format!(
            "- [{}] {}: group {} of {}, {} of {} steps",
            repo(&g.repo),
            n.goal(&g.goal_id, &g.title),
            g.group_n,
            g.groups,
            g.steps_done,
            g.steps_total
        );
        if g.one_shot {
            line += ", one-shot";
        }
        match (g.session_id.is_empty(), g.waits.as_str()) {
            (true, _) => line += ", no session running",
            (false, "") => line += ", its session works",
            (false, w) => {
                let _ = write!(line, ", its session waits on {w}");
            }
        }
        if !g.pr_url.is_empty() {
            let _ = write!(line, ", PR {} (CI {})", n.pr(&g.pr_url), pr_ci(g));
        }
        let _ = writeln!(out, "{line}");
    }
    let _ = writeln!(out, "## Waiting on the reader");
    if since.waits.is_empty() {
        let _ = writeln!(out, "Nothing.");
    }
    for w in &since.waits {
        let _ = writeln!(
            out,
            "- [{}] {}: {} ({}; waits for {})",
            repo(&w.repo),
            w.kind,
            w.title,
            w.what,
            w.waits
        );
    }
    let _ = writeln!(out, "## Open PRs");
    let mut prs = 0;
    for p in data
        .local_prs
        .iter()
        .filter(|p| p.state == LocalPrState::Open)
    {
        let r = n.pr(&crate::forge::local::pr_url(&p.repo, p.number));
        let _ = writeln!(out, "- {r} \"{}\"", p.title);
        prs += 1;
    }
    // The queue's muted and snoozed PRs are the reader's "not now": the briefing leaves them out.
    for p in data.open_prs.iter().filter(|p| !p.local && !p.hidden) {
        let r = n.pr(&p.url);
        let waits = if p.review_waits {
            " (waits on the reader's review)"
        } else {
            ""
        };
        let _ = writeln!(out, "- {r}{waits}");
        prs += 1;
    }
    if prs == 0 {
        let _ = writeln!(out, "None.");
    }

    // Next.
    let _ = writeln!(out, "\n# Next\n## The work queue, by repository");
    // The whole queue, as its owner published it (the dashboard shows only each repository's next three).
    let queue = &data.work.repositories;
    if queue.iter().all(|r| r.items.is_empty()) {
        let _ = writeln!(out, "Empty.");
    }
    for r in queue.iter().filter(|r| !r.items.is_empty()) {
        let _ = writeln!(out, "### {}", repo(&r.cwd));
        for i in &r.items {
            let what = match i.issue_id.as_str() {
                "" => n.goal(&i.goal_id, &i.title),
                id => n.issue(id, &i.title),
            };
            let _ = writeln!(out, "- {} {what}", work_state(i));
        }
    }
    let _ = writeln!(out, "## Urgent and high open issues not in the queue");
    if dash.priorities.is_empty() {
        let _ = writeln!(out, "None.");
    }
    for i in &dash.priorities {
        let _ = writeln!(
            out,
            "- {} [{}] {}",
            priority(i),
            repo(&i.repo),
            n.issue(&i.id, &i.title)
        );
    }

    if out.len() > LIMIT {
        let mut end = LIMIT;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
        out += "\n(The report was cut at 40,000 characters.)\n";
    }
    Ok(Report {
        text: out,
        refs: n.refs,
        from_ms,
        now,
    })
}
