//! The review queue's domain state: what Forgejo reported, plus the user's stars, mutes, snoozes and saved views.
//! `QueueActor` syncs on a timer and on request, persists every change to SQLite, and publishes a whole
//! `QueueSnapshot` on the event bus after each change. The UI only renders snapshots and sends actions.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use anvil_core::ai::overview::{
    OverviewInput, OverviewModel, OverviewReason, OverviewRow, overview_action_groups,
    overview_briefing, overview_count_line, overview_lane_summary, overview_model,
    overview_row_description, overview_stale_label, waiting_label,
};
use anvil_core::host_access::{HostFailure, access_message};
use anvil_core::host_actors::same_login;
use anvil_core::pr::base_ci::BaseCi;
use anvil_core::pr::lifecycle::is_open_pr;
use anvil_core::pr::merge_conflicts::{MergeConflictState, merge_conflict_state, merge_states};
use anvil_core::pr::read_state::{MarkPrReadRequest, ReadStore, unread_description};
use anvil_core::pr::review_status::pr_review_status;
use anvil_core::queue::filters::{
    QueueFilters, clear_queue_filter, count_briefings, describe_queue_filters,
    matches_queue_filters, normalize_queue_filters, with_lane_urls,
};
use anvil_core::queue::focus_refresh::freshness_label;
use anvil_core::queue::groups::group_queue_items_with;
use anvil_core::queue::muted_prs::{MutedPr, summary_of, without_muted_members};
use anvil_core::queue::pr_list_sort::sort_queue_items;
use anvil_core::queue::response_needed::response_needed;
use anvil_core::queue::saved_views::{
    QueueViewAction, QueueViewsState, active_view_filters, apply_view_action, edit_view_filters,
    normalize_views, view_is_modified,
};
use anvil_core::queue::signals::{QueueSignalRequest, QueueSignals, viewer_review};
use anvil_core::queue::snooze::{
    BACK_RETENTION_MS, GroupWake, SNOOZE_LIMIT, SnoozeBack, SnoozeEntries, SnoozeEntry, SnoozeOn,
    back_line, due_wakes, observe_snoozes, preset_detail, snooze_basis, snooze_presets, wakes_line,
};
use anvil_core::queue::starred_prs::StarredPr;
use anvil_core::workbench::{
    OwnReview, PrState, QueueItem, ReviewMember, ReviewSubject, attention_for, iso_ms, ms_iso,
    updated_since_review,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::ai::briefings::BriefState;
use sqlx::SqlitePool;

use crate::actors::{self, AppError, Event, EventBus, Publish};
use crate::ai::briefings::{MemberOf, UpdateBriefs, ViewMembers};
use crate::forge::{Cached, Configured, Forge, ForgeError, Forges, Prefs, RepoForge};
use crate::otp::{Ctx, Flow, GenServer, Handle, HandleCall, HandleCast, INFINITY, Reason, Reply};
use crate::proto::anvil::v1 as pb;
use crate::{casts, requests};

/// Epoch milliseconds. Injected so tests control time.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| chrono::Utc::now().timestamp_millis())
}

/// Converts between core types and proto messages through proto3 JSON: the field names are the same.
pub(crate) fn convert<T: DeserializeOwned + Default>(value: impl Serialize) -> T {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// The Overview as the page shows it: every label and sentence rendered here.
fn overview_proto(model: &OverviewModel) -> pb::Overview {
    let row = |r: &OverviewRow| pb::OverviewRow {
        id: r.id.clone(),
        member: convert::<pb::PullRequest>(&r.focus).into(),
        reasons: r
            .shown
            .iter()
            .map(|&reason| pb::OverviewReason {
                id: convert::<String>(reason),
                label: reason.label().into(),
                tone: reason_tone(reason).into(),
                ..Default::default()
            })
            .collect(),
        person: r.person.clone().unwrap_or_default(),
        merge_notes: r
            .merge
            .iter()
            .flat_map(|m| &m.notes)
            .map(|n| pb::OverviewMergeNote {
                kind: convert::<String>(n.kind),
                text: n.text.clone(),
                ..Default::default()
            })
            .collect(),
        since: r.since,
        since_label: r.source.label().into(),
        waiting: r.waiting.clone(),
        stale: r.stale,
        stale_label: overview_stale_label(r.lane, r.stale)
            .unwrap_or_default()
            .into(),
        stale_title: r.lane.stale_title().into(),
        description: overview_row_description(r),
        title: if r.title == r.focus.title {
            String::new()
        } else {
            r.title.clone()
        },
        link: r.link.clone().unwrap_or_default(),
        // A base-branch row (its own title) is about the branch, not a PR to merge; a parked one is not ready.
        can_merge: r.merge.as_ref().is_some_and(|m| m.ready) && r.title == r.focus.title,
        ..Default::default()
    };
    pb::Overview {
        lanes: model
            .lanes
            .iter()
            .map(|l| pb::OverviewLane {
                id: convert::<String>(l.lane),
                label: l.lane.label().into(),
                count_label: l.lane.count_label().into(),
                empty: l.lane.empty().into(),
                summary: overview_lane_summary(l).join(" · "),
                rows: l.rows.iter().map(row).collect(),
                parked: l.parked.iter().map(row).collect(),
                count: model.counts.get(&l.lane).copied().unwrap_or_default() as u32,
                ..Default::default()
            })
            .collect(),
        actionable: model.actionable as u32,
        parked: model.parked as u32,
        unchecked: model.unchecked as u32,
        briefing: overview_briefing(model),
        count_line: overview_count_line(&model.counts),
        ..Default::default()
    }
}

/// The donor's tone per reason (`lib/interface-icons.ts` attentionIcons; pending reasons are warnings).
fn reason_tone(reason: OverviewReason) -> &'static str {
    use OverviewReason::*;
    match reason {
        ReviewRequested | UpdatedSinceReview => "review",
        ChangesRequested | ChecksFailed | Conflicts | BaseBranchFailing => "danger",
        Replies | UpdateRequired | ReviewPending | ChecksPending => "warning",
        ReadyToMerge => "success",
    }
}

pub fn filters_from_proto(f: &pb::QueueFilters) -> QueueFilters {
    normalize_queue_filters(&serde_json::to_value(f).unwrap_or_default())
}

#[derive(Clone, Debug, Default, PartialEq)]
enum SyncStatus {
    #[default]
    Idle,
    Checking,
    Paused,
    Error,
}

const DAY_MS: i64 = 86_400_000;

#[derive(Default)]
struct SyncState {
    status: SyncStatus,
    checked_at: Option<i64>,
    message: String,
    running: bool,
    again: bool,
    /// Refresh asked for every PR's status now: the next sync reads it however recently it was read.
    force: bool,
}

/// One undoable snooze: the entries and Back reasons it replaced.
struct Undo {
    token: String,
    account: String,
    urls: Vec<String>,
    entries: SnoozeEntries,
    backs: BTreeMap<String, SnoozeBack>,
}

const UNDO_LIMIT: usize = 20;

pub struct QueueActor {
    pool: SqlitePool,
    bus: Handle<EventBus>,
    forges: Handle<Forges>,
    now: Clock,
    sync_every: Duration,
    /// Lowercased login of the account whose state is loaded; empty before the first sign-in.
    account: String,
    login: String,
    cache: HashMap<String, Cached>,
    starred: Vec<StarredPr>,
    /// Full members, so an unmute needs no read.
    muted: Vec<(ReviewMember, MutedPr)>,
    snoozes: SnoozeEntries,
    backs: BTreeMap<String, SnoozeBack>,
    views: QueueViewsState,
    sync: SyncState,
    warnings: Vec<String>,
    undo: VecDeque<Undo>,
    undo_seq: u64,
    /// Which PRs changed since the user last opened them.
    reads: ReadStore,
    /// Base branches after recent merges (plan.md G5): failing ones are Overview Fix rows.
    base_ci: Vec<BaseCi>,
    /// Briefings and the run writing them (G7b).
    pub(crate) briefs: BriefState,
}

impl QueueActor {
    pub fn new(
        pool: SqlitePool,
        bus: Handle<EventBus>,
        forges: Handle<Forges>,
        now: Clock,
        sync_every: Duration,
    ) -> Self {
        QueueActor {
            pool,
            bus,
            forges,
            now,
            sync_every,
            account: String::new(),
            login: String::new(),
            cache: HashMap::new(),
            starred: vec![],
            muted: vec![],
            snoozes: BTreeMap::new(),
            backs: BTreeMap::new(),
            views: QueueViewsState::default(),
            sync: SyncState::default(),
            warnings: vec![],
            undo: VecDeque::new(),
            undo_seq: 0,
            reads: ReadStore::default(),
            base_ci: Vec::new(),
            briefs: BriefState::default(),
        }
    }

    pub(crate) fn publish(&self) {
        let _ = self
            .bus
            .cast(Publish(Event::Queue(Arc::new(self.snapshot((self.now)())))));
    }

    /// A member Anvil knows by URL: from the last sync, else a starred or muted copy.
    pub(crate) fn known(&self, url: &str) -> Option<ReviewMember> {
        self.cache
            .get(url)
            .map(|c| c.member.clone())
            .or_else(|| {
                self.starred
                    .iter()
                    .find(|s| s.member.url == url)
                    .map(|s| s.member.clone())
            })
            .or_else(|| {
                self.muted
                    .iter()
                    .find(|(m, _)| m.url == url)
                    .map(|(m, _)| m.clone())
            })
    }

    fn signals(&self, url: &str) -> Option<&QueueSignals> {
        self.cache.get(url).and_then(|c| c.signals.as_ref())
    }

    fn item(&self, member: &ReviewMember, starred: &HashSet<String>) -> QueueItem {
        let subject = ReviewSubject::single(member.clone());
        let signals = self.signals(&member.url);
        // A Local PR's reviews are the reader's, whatever account they signed in to Forgejo with.
        let reader = match member.is_local() {
            true => LOCAL_LOGIN,
            false => &self.login,
        };
        let mine = viewer_review(signals, reader).map(|r| OwnReview {
            submitted_at: r.submitted_at,
            head_sha: r.head_sha,
            head_committed_at: signals.and_then(|s| s.head_committed_at.clone()),
        });
        let own = move |_: &ReviewMember| mine.clone();
        let since = updated_since_review(&subject, None, Some(&own));
        QueueItem {
            attention: attention_for(&subject, &since),
            since_review: Some(since),
            starred: Some(starred.contains(&member.url)),
            // The starred-only filter reads the URL list, as in the donor.
            starred_urls: starred
                .contains(&member.url)
                .then(|| vec![member.url.clone()]),
            briefing: self.briefs.item(member),
            responses: signals.map(|s| {
                // shortcut: threads resolved in Anvil still count here; join `resolved_threads` if the Answer lane nags.
                let r = response_needed(
                    member.state == PrState::Open && !member.merged,
                    &member.author,
                    &self.login,
                    s.threads.as_ref(),
                    &Default::default(),
                    s.opinions.as_deref().unwrap_or_default(),
                );
                [(member.url.clone(), r)].into()
            }),
            subject,
            ..Default::default()
        }
    }

    /// Every PR the queue may show, before filters: synced PRs plus starred copies, without muted or snoozed PRs.
    fn items(&self, now: i64) -> Vec<QueueItem> {
        let starred: HashSet<String> = self.starred.iter().map(|s| s.member.url.clone()).collect();
        let muted: HashSet<String> = self.muted.iter().map(|(m, _)| m.url.clone()).collect();
        let snoozed: HashSet<String> = self.snoozes.keys().cloned().collect();
        let backs: BTreeMap<String, SnoozeBack> = self
            .backs
            .iter()
            .filter(|(_, b)| now - b.at <= BACK_RETENTION_MS)
            .map(|(u, b)| (u.clone(), b.clone()))
            .collect();
        let mut members: Vec<&ReviewMember> = self.cache.values().map(|c| &c.member).collect();
        members.extend(
            self.starred
                .iter()
                .map(|s| &s.member)
                .filter(|m| !self.cache.contains_key(&m.url)),
        );
        let reads = self.reads.snapshot();
        members
            .into_iter()
            .filter_map(|m| {
                let mut item = self.item(m, &starred);
                if reads.get(&m.url).is_some_and(|r| !r.unread.is_empty()) {
                    item.unread_urls = Some(vec![m.url.clone()]);
                }
                let subject = without_muted_members(&item.subject, &muted)?;
                anvil_core::queue::snooze::apply_snoozes(
                    &QueueItem { subject, ..item },
                    &snoozed,
                    Some(&backs),
                )
            })
            .collect()
    }

    /// Every open PR the queue holds, before its filters, muted and snoozed ones included (the Overview dashboard).
    fn open_prs(&self) -> Vec<OpenPr> {
        let now = (self.now)();
        let all = self.items(now);
        let signal_of = |m: &ReviewMember| self.signals(&m.url);
        let model = overview_model(&OverviewInput {
            items: &all,
            signals: &signal_of,
            login: &self.login,
            now,
            team_requests: false,
            excluded: None,
            base_ci: &self.base_ci,
        });
        let review: HashSet<&String> = model
            .urls
            .get(&anvil_core::ai::overview::OverviewLane::Review)
            .into_iter()
            .flatten()
            .collect();
        let mut seen = HashSet::new();
        let hidden = |url: &String| {
            self.snoozes.contains_key(url) || self.muted.iter().any(|(m, _)| &m.url == url)
        };
        let cached = self.cache.values().map(|c| &c.member);
        let starred = self.starred.iter().map(|s| &s.member);
        let muted = self.muted.iter().map(|(m, _)| m);
        cached
            .chain(starred)
            .chain(muted)
            .filter(|m| is_open_pr(m) && seen.insert(m.url.clone()))
            .map(|m| {
                let local = crate::forge::local::parse_pr_url(&m.url);
                OpenPr {
                    url: m.url.clone(),
                    review_waits: review.contains(&m.url),
                    hidden: hidden(&m.url),
                    repo: local
                        .as_ref()
                        .map_or_else(|| m.repo.clone(), |(path, _)| path.clone()),
                    local: local.is_some(),
                    number: m.number,
                    created_ms: iso_ms(&m.created_at).unwrap_or_default(),
                }
            })
            .collect()
    }

    /// The PRs the queue shows now, in order.
    pub(crate) fn shown_members(&self) -> Vec<ReviewMember> {
        self.snapshot((self.now)())
            .rows
            .iter()
            .filter_map(|r| self.known(&r.member.as_option()?.url))
            .collect()
    }

    fn snapshot(&self, now: i64) -> pb::QueueSnapshot {
        let all = self.items(now);
        let reads = self.reads.snapshot();
        let filters = active_view_filters(&self.views).clone();
        let signals: Vec<QueueSignals> = self
            .cache
            .values()
            .filter_map(|c| c.signals.clone())
            .collect();
        let requests: Vec<QueueSignalRequest> = all
            .iter()
            .flat_map(|i| &i.subject.members)
            .map(|m| QueueSignalRequest {
                url: m.url.clone(),
                head_sha: m.head_sha.clone(),
            })
            .collect();
        let merge = merge_states(&requests, &signals.iter().collect::<Vec<_>>());
        let login = (!self.login.is_empty()).then_some(self.login.as_str());
        let signal_of = |m: &ReviewMember| self.signals(&m.url);
        // `all` holds no snoozed or muted PRs, so the lanes need no exclusions.
        let model = overview_model(&OverviewInput {
            items: &all,
            signals: &signal_of,
            login: &self.login,
            now,
            team_requests: false,
            excluded: None,
            base_ci: &self.base_ci,
        });
        let action_groups = overview_action_groups(&model);
        let matching = |f: &QueueFilters| -> Vec<QueueItem> {
            // The lane filter resolves to the lane's PRs here, on a copy, so saved filters never hold the URLs.
            let f = with_lane_urls(f, Some(&model.urls));
            all.iter()
                .filter(|i| matches_queue_filters(i, &f, now, login, Some(&merge)))
                .cloned()
                .collect()
        };
        let shown = sort_queue_items(&matching(&filters), &filters.sort, &signals);
        let grouping = group_queue_items_with(&shown, filters.group_by, Some(&action_groups));
        let (shown, groups, group_of) = match grouping {
            Some(g) => (g.items, g.groups, g.group_of),
            None => (shown, vec![], HashMap::new()),
        };
        let rows = shown
            .iter()
            .map(|item| {
                let member = &item.subject.members[0];
                let signals = self.signals(&member.url);
                let status = pr_review_status(member, signals, self.sync.running, now);
                pb::QueueRow {
                    member: convert::<pb::PullRequest>(member).into(),
                    starred: item.starred == Some(true),
                    attention: convert::<String>(item.attention),
                    review_status: convert::<pb::ReviewStatus>(&status).into(),
                    checks: signals.map(|s| convert::<pb::Checks>(&s.checks)).into(),
                    conflict: convert::<String>(match signals {
                        Some(s) if s.head_sha == member.head_sha => merge_conflict_state(Some(s)),
                        _ => MergeConflictState::Unchecked,
                    }),
                    back_line: item
                        .back
                        .as_ref()
                        .and_then(|b| b.get(&member.url))
                        .map(back_line)
                        .unwrap_or_default(),
                    group_key: group_of.get(&item.subject.id).cloned().unwrap_or_default(),
                    unread: reads
                        .get(&member.url)
                        .filter(|r| !r.unread.is_empty())
                        .map(|r| unread_description(&r.unread))
                        .unwrap_or_default(),
                    briefing: self.briefs.row(member).into(),
                    age: iso_ms(&member.updated_at)
                        .map(|updated| waiting_label(updated, now))
                        .unwrap_or_default(),
                    ..Default::default()
                }
            })
            .collect();
        let briefings = self.briefs.status_proto(
            &count_briefings(
                &all,
                &with_lane_urls(&filters, Some(&model.urls)),
                now,
                login,
                Some(&merge),
            ),
            shown
                .iter()
                .filter(|i| self.briefs.needs(&i.subject.members[0]))
                .count(),
        );
        let views = &self.views;
        let saved = pb::SavedViews {
            views: views
                .views
                .iter()
                .map(|v| pb::SavedView {
                    id: v.id.clone(),
                    name: v.name.clone(),
                    filters: convert::<pb::QueueFilters>(&v.filters).into(),
                    draft: convert::<pb::QueueFilters>(&v.draft).into(),
                    ..Default::default()
                })
                .collect(),
            active_id: views.active_id.clone().unwrap_or_default(),
            queue_draft: convert::<pb::QueueFilters>(&views.queue_draft).into(),
            counts: views
                .views
                .iter()
                .map(|v| (v.id.clone(), matching(&v.draft).len() as u32))
                .collect(),
            modified: views
                .views
                .iter()
                .filter(|v| view_is_modified(v, None))
                .map(|v| v.id.clone())
                .collect(),
            ..Default::default()
        };
        let mut options = pb::FilterOptions::default();
        for m in all.iter().flat_map(|i| &i.subject.members) {
            for (list, value) in [
                (&mut options.repos, &m.repo),
                (&mut options.authors, &m.author),
                (&mut options.branches, &m.base_branch),
            ] {
                if !list.contains(value) {
                    list.push(value.clone());
                }
            }
            for label in &m.labels {
                if !options.labels.contains(label) {
                    options.labels.push(label.clone());
                }
            }
        }
        for list in [
            &mut options.repos,
            &mut options.authors,
            &mut options.branches,
            &mut options.labels,
        ] {
            list.sort_by(|a, b| anvil_core::collate::natural_cmp(a, b));
        }
        let tz = chrono::Local;
        let overview = overview_proto(&model);
        pb::QueueSnapshot {
            overview: overview.into(),
            briefings: Some(briefings).into(),
            overview_briefing: Some(self.briefs.overview_proto()).into(),
            sync: pb::SyncStatus {
                status: match self.sync.status {
                    SyncStatus::Idle => "idle",
                    SyncStatus::Checking => "checking",
                    SyncStatus::Paused => "paused",
                    SyncStatus::Error => "error",
                }
                .into(),
                checked_at: self.sync.checked_at.unwrap_or_default(),
                message: if self.sync.message.is_empty() {
                    self.warnings.join("\n")
                } else {
                    self.sync.message.clone()
                },
                freshness: self
                    .sync
                    .checked_at
                    .map(|c| freshness_label(c, now))
                    .unwrap_or_default(),
                ..Default::default()
            }
            .into(),
            login: self.login.clone(),
            rows,
            groups: groups
                .into_iter()
                .map(|g| pb::QueueGroup {
                    key: g.key,
                    label: g.label,
                    count: g.count as u32,
                    ..Default::default()
                })
                .collect(),
            views: saved.into(),
            filters: convert::<pb::QueueFilters>(&filters).into(),
            description: describe_queue_filters(&filters)
                .into_iter()
                .map(|c| c.label)
                .collect::<Vec<_>>()
                .join(" · "),
            chips: describe_queue_filters(&filters)
                .into_iter()
                .map(|c| pb::FilterChip {
                    key: c.key.into(),
                    label: c.label,
                    ..Default::default()
                })
                .collect(),
            snoozed: self
                .snoozes
                .values()
                .map(|e| {
                    let row = e.row();
                    pb::SnoozedPr {
                        member: convert::<pb::PullRequest>(&row.member).into(),
                        snoozed_at: row.snoozed_at,
                        until: row.until.unwrap_or_default(),
                        on: row.on.iter().map(convert::<String>).collect(),
                        wakes: wakes_line(&row, now, &tz),
                        ..Default::default()
                    }
                })
                .collect(),
            muted: self
                .muted
                .iter()
                .map(|(_, m)| pb::MutedPr {
                    member: convert::<pb::PullRequest>(&m.member).into(),
                    muted_at: m.muted_at.clone(),
                    ..Default::default()
                })
                .collect(),
            options: options.into(),
            total: all.len() as u32,
            ..Default::default()
        }
    }

    /// Ends snoozes: removes the entries and records why each PR came back.
    fn wake(&mut self, wakes: Vec<GroupWake>, now: i64) -> bool {
        for w in &wakes {
            for url in &w.urls {
                self.snoozes.remove(url);
                self.backs.insert(
                    url.clone(),
                    SnoozeBack {
                        reason: w.reason.clone(),
                        at: now,
                        snoozed_at: w.snoozed_at,
                        via: None,
                    },
                );
            }
        }
        !wakes.is_empty()
    }

    /// Writes the account's stars, mutes, snoozes and views. Small tables: each write replaces the account's rows.
    fn save(&self) -> impl Future<Output = Result<(), sqlx::Error>> + 'static {
        let pool = self.pool.clone();
        let account = self.account.clone();
        let starred: Vec<_> = self
            .starred
            .iter()
            .map(|s| (s.member.url.clone(), json(&s.member), s.starred_at.clone()))
            .collect();
        let muted: Vec<_> = self
            .muted
            .iter()
            .map(|(m, x)| (m.url.clone(), json(m), x.muted_at.clone()))
            .collect();
        let snoozes: Vec<_> = self
            .snoozes
            .iter()
            .map(|(u, e)| (u.clone(), json(e)))
            .collect();
        let backs: Vec<_> = self
            .backs
            .iter()
            .map(|(u, b)| (u.clone(), json(b)))
            .collect();
        let views = json(&self.views);
        let reads = json(&self.reads);
        async move {
            if account.is_empty() {
                return Ok(());
            }
            let mut tx = crate::begin(&pool).await?;
            for table in ["starred_prs", "muted_prs", "snoozed_prs", "snooze_backs"] {
                sqlx::query(&format!("DELETE FROM {table} WHERE account = ?"))
                    .bind(&account)
                    .execute(&mut *tx)
                    .await?;
            }
            for (url, member, at) in starred {
                sqlx::query("INSERT INTO starred_prs (account, url, member, starred_at) VALUES (?, ?, ?, ?)")
                    .bind(&account).bind(url).bind(member).bind(at).execute(&mut *tx).await?;
            }
            for (url, member, at) in muted {
                sqlx::query(
                    "INSERT INTO muted_prs (account, url, member, muted_at) VALUES (?, ?, ?, ?)",
                )
                .bind(&account)
                .bind(url)
                .bind(member)
                .bind(at)
                .execute(&mut *tx)
                .await?;
            }
            for (url, entry) in snoozes {
                sqlx::query("INSERT INTO snoozed_prs (account, url, entry) VALUES (?, ?, ?)")
                    .bind(&account)
                    .bind(url)
                    .bind(entry)
                    .execute(&mut *tx)
                    .await?;
            }
            for (url, back) in backs {
                sqlx::query("INSERT INTO snooze_backs (account, url, back) VALUES (?, ?, ?)")
                    .bind(&account)
                    .bind(url)
                    .bind(back)
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query(
                "INSERT INTO saved_views (account, state) VALUES (?, ?) \
                 ON CONFLICT(account) DO UPDATE SET state = excluded.state",
            )
            .bind(&account)
            .bind(views)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO pr_reads (account, state) VALUES (?, ?) \
                 ON CONFLICT(account) DO UPDATE SET state = excluded.state",
            )
            .bind(&account)
            .bind(reads)
            .execute(&mut *tx)
            .await?;
            tx.commit().await
        }
    }

    fn save_cache(&self) -> impl Future<Output = Result<(), sqlx::Error>> + 'static {
        let pool = self.pool.clone();
        let account = self.account.clone();
        let rows: Vec<_> = self
            .cache
            .values()
            .map(|c| {
                (
                    c.member.url.clone(),
                    json(&c.member),
                    c.signals.as_ref().map(json),
                )
            })
            .collect();
        async move {
            let mut tx = crate::begin(&pool).await?;
            sqlx::query("DELETE FROM pr_cache WHERE account = ?")
                .bind(&account)
                .execute(&mut *tx)
                .await?;
            for (url, member, signals) in rows {
                sqlx::query(
                    "INSERT INTO pr_cache (account, url, member, signals) VALUES (?, ?, ?, ?)",
                )
                .bind(&account)
                .bind(url)
                .bind(member)
                .bind(signals)
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await
        }
    }

    /// Persists and publishes after a user action. The handler waits for the write, so a reload never misses it.
    async fn commit(&mut self) {
        if let Err(e) = self.save().await {
            eprintln!("anvil: saving the queue failed: {e}");
        }
        self.publish();
    }

    /// One sync at a time: a request during a sync queues one more. The sync runs in a monitored task; its result
    /// comes back as `Info::Synced`.
    fn start_sync(&mut self, me: &Ctx<Self>) {
        if self.sync.running {
            self.sync.again = true;
            return;
        }
        self.sync.running = true;
        self.sync.status = SyncStatus::Checking;
        self.publish();
        let (pool, forges) = (self.pool.clone(), self.forges.clone());
        let now = (self.now)();
        let mut cache = self.cache.clone();
        if std::mem::take(&mut self.sync.force) {
            // Out of date as far as the status TTL goes: checks, branch rules and behind are read again.
            for s in cache.values_mut().filter_map(|c| c.signals.as_mut()) {
                s.checked_at = i64::MIN / 2;
            }
        }
        let previous_base = self.base_ci.clone();
        let starred: HashSet<String> = self.starred.iter().map(|s| s.member.url.clone()).collect();
        let include_watched = active_view_filters(&self.views).involvement == Default::default();
        let current = self.account.clone();
        let job = async move {
            let configured = forges
                .send(Configured)
                .await
                .map_err(|e| SyncError::Db(format!("the forges are not running: {e:?}")))?
                .map_err(|e| match e {
                    AppError::Host(_, f) => SyncError::Host(f),
                    e => SyncError::Db(crate::ai::guide::message(e)),
                })?;
            // Every configured forge: Forgejo when signed in, then Local. Local's PRs list signed in or not, and a
            // Forgejo that fails leaves them listed, with its failure as a warning.
            let (mut forgejo, mut local) = (None, None);
            for f in configured {
                match f {
                    RepoForge::Local(_) => local = Some(f),
                    f => forgejo = forgejo.or(Some(f)),
                }
            }
            let settings = actors::load(&pool)
                .await
                .map_err(|e| SyncError::Db(e.to_string()))?;
            let prefs = Prefs {
                watched: settings.watched_repos,
                inactivity_days: settings.pr_inactivity_days,
                include_watched,
                starred,
            };
            let (mut local_prs, mut local_warnings) = (vec![], vec![]);
            if let Some(l) = &local {
                match l.discover(&prefs, now).await {
                    Ok((found, watched, warnings)) => {
                        local_warnings = warnings;
                        // As discover's: Local failing never hides Forgejo's PRs.
                        match l
                            .refresh(LOCAL_LOGIN, found, watched, &HashMap::new(), &prefs, now)
                            .await
                        {
                            Ok((rows, unread)) => {
                                local_prs = rows;
                                local_warnings.extend(unread);
                            }
                            Err(e) => local_warnings.push(format!("Local PRs: {e}")),
                        }
                    }
                    Err(e) => local_warnings.push(format!("Local PRs: {e}")),
                }
            }
            let synced = match &forgejo {
                Some(forge) => {
                    sync_forge(
                        forge,
                        &pool,
                        &current,
                        cache.clone(),
                        &prefs,
                        &previous_base,
                        now,
                    )
                    .await
                }
                None => Err(SyncError::SignedOut),
            };
            match synced {
                Ok(mut done) => {
                    done.prs.extend(local_prs);
                    done.warnings.extend(local_warnings);
                    Ok(done)
                }
                Err(e) if local_prs.is_empty() => Err(e),
                Err(e) => {
                    // Local PRs only: signed out, or Forgejo failed. A failed Forgejo's rows stay as last read.
                    let mut warnings = match &e {
                        SyncError::SignedOut => vec![],
                        e => vec![format!("Forgejo: {}", e.text())],
                    };
                    warnings.extend(local_warnings);
                    let kept = !matches!(e, SyncError::SignedOut) && !current.is_empty();
                    let login = if kept {
                        current.clone()
                    } else {
                        LOCAL_LOGIN.to_owned()
                    };
                    let loaded = match login == current {
                        true => None,
                        false => Some(
                            load_account(&pool, &login)
                                .await
                                .map_err(|e| SyncError::Db(e.to_string()))?,
                        ),
                    };
                    let mut prs: Vec<Cached> = match kept {
                        true => cache
                            .into_values()
                            .filter(|c| !c.member.url.starts_with("local:"))
                            .collect(),
                        false => vec![],
                    };
                    prs.extend(local_prs);
                    Ok(Done {
                        login,
                        loaded,
                        prs,
                        warnings,
                        base_ci: match kept {
                            true => previous_base,
                            false => vec![],
                        },
                        now,
                    })
                }
            }
        };
        me.monitor(tokio::spawn(job), |r| Info::Synced(Box::new(r)));
    }

    async fn synced(&mut self, result: Result<Result<Done, SyncError>, Reason>, me: &Ctx<Self>) {
        let act = self;
        act.sync.running = false;
        {
            match result.unwrap_or_else(|r| Err(SyncError::Db(format!("the sync stopped: {r}")))) {
                Ok(done) => act.finish_sync(done).await,
                Err(SyncError::SignedOut) => {
                    // Signed out: drop the account's rows and state so nothing of it stays on screen or takes actions.
                    // The next sign-in reloads it from the database.
                    let fresh = QueueActor::new(
                        act.pool.clone(),
                        act.bus.clone(),
                        act.forges.clone(),
                        act.now.clone(),
                        act.sync_every,
                    );
                    *act = QueueActor {
                        sync: std::mem::take(&mut act.sync),
                        ..fresh
                    };
                    act.sync.status = SyncStatus::Paused;
                    act.sync.message = "Sign in to load your queue.".into();
                    act.publish();
                }
                Err(SyncError::Host(f)) => {
                    act.sync.status = SyncStatus::Error;
                    act.sync.message = access_message(&f, None);
                    if f == HostFailure::Unauthorized {
                        act.sync.status = SyncStatus::Paused;
                    }
                    act.publish();
                }
                Err(SyncError::Db(e)) => {
                    act.sync.status = SyncStatus::Error;
                    act.sync.message = format!("Anvil could not read its database: {e}");
                    act.publish();
                }
            }
            if std::mem::take(&mut act.sync.again) {
                act.start_sync(me);
            }
        }
    }

    async fn finish_sync(&mut self, done: Done) {
        if let Some(loaded) = done.loaded {
            self.account = done.login.to_lowercase();
            self.starred = loaded.starred;
            self.muted = loaded.muted;
            self.snoozes = loaded.snoozes;
            self.backs = loaded.backs;
            self.views = loaded.views;
            self.reads = loaded.reads;
            self.undo.clear();
        }
        self.login = done.login;
        self.base_ci = done.base_ci;
        self.cache = done
            .prs
            .into_iter()
            .map(|c| (c.member.url.clone(), c))
            .collect();
        // Every synced PR is read state's baseline: only PRs found later are "New PR".
        // Starred PRs that left discovery are still rows (`items`), so they keep read state too, as in the donor.
        let mut members: Vec<ReviewMember> =
            self.cache.values().map(|c| c.member.clone()).collect();
        members.extend(
            self.starred
                .iter()
                .filter(|s| !self.cache.contains_key(&s.member.url))
                .map(|s| s.member.clone()),
        );
        let signals: Vec<QueueSignals> = self
            .cache
            .values()
            .filter_map(|c| c.signals.clone())
            .collect();
        self.reads
            .observe(&self.login, &members, true, false, done.now);
        self.reads.signals(&self.login, &signals);
        // Starred copies follow the PR, so a starred PR that leaves discovery keeps its latest title and state.
        for s in &mut self.starred {
            if let Some(c) = self.cache.get(&s.member.url) {
                s.member = c.member.clone();
            }
        }
        let observations: Vec<(&ReviewMember, Option<&QueueSignals>)> = self
            .snoozes
            .keys()
            .filter_map(|u| self.cache.get(u))
            .map(|c| (&c.member, c.signals.as_ref()))
            .collect();
        let changes = observe_snoozes(&self.snoozes, &observations, &self.login, false);
        for url in &changes.ended {
            self.snoozes.remove(url);
        }
        for entry in changes.updated {
            self.snoozes.insert(entry.member.url.clone(), entry);
        }
        self.wake(changes.wakes, done.now);
        self.wake(due_wakes(&self.snoozes, done.now), done.now);
        self.warnings = done.warnings;
        self.sync.status = if self.warnings.is_empty() {
            SyncStatus::Idle
        } else {
            SyncStatus::Error
        };
        self.sync.message.clear();
        self.sync.checked_at = Some(done.now);
        if let Err(e) = futures::try_join!(self.save(), self.save_cache()) {
            eprintln!("anvil: saving the queue failed: {e}");
        }
        self.publish();
    }
}

fn json(v: &impl Serialize) -> String {
    serde_json::to_string(v).expect("core types serialize")
}

pub enum SyncError {
    SignedOut,
    Host(HostFailure),
    Db(String),
}

/// The queue's account when only Local PRs are synced.
const LOCAL_LOGIN: &str = "local";

/// One forge's sync: its account (and that account's stored queue when it is another), its PRs, warnings and base CI.
async fn sync_forge(
    forge: &RepoForge,
    pool: &SqlitePool,
    current: &str,
    cache: HashMap<String, Cached>,
    prefs: &Prefs,
    previous_base: &[BaseCi],
    now: i64,
) -> Result<Done, SyncError> {
    let login = forge.account().await.map_err(SyncError::forge)?;
    let account = login.to_lowercase();
    let loaded = if account == current {
        None
    } else {
        Some(
            load_account(pool, &account)
                .await
                .map_err(|e| SyncError::Db(e.to_string()))?,
        )
    };
    let cache = loaded.as_ref().map_or(cache, |l| l.cache.clone());
    let (found, watched, mut warnings) =
        forge.discover(prefs, now).await.map_err(SyncError::forge)?;
    let (prs, unread) = forge
        .refresh(&login, found, watched, &cache, prefs, now)
        .await
        .map_err(SyncError::forge)?;
    warnings.extend(unread);
    let base_ci = forge
        .base_ci(&login, &prefs.watched, previous_base, now)
        .await;
    Ok(Done {
        login,
        loaded,
        prs,
        warnings,
        base_ci,
        now,
    })
}

impl SyncError {
    /// In words, for a warning.
    fn text(&self) -> String {
        match self {
            Self::SignedOut => "Sign in to load your queue.".into(),
            Self::Host(f) => access_message(f, None),
            Self::Db(s) => s.clone(),
        }
    }

    fn forge(e: ForgeError) -> Self {
        match e {
            ForgeError::Host(f) => Self::Host(f),
            ForgeError::Refused(s) => Self::Db(s),
        }
    }
}

pub struct Done {
    login: String,
    loaded: Option<Loaded>,
    prs: Vec<Cached>,
    warnings: Vec<String>,
    base_ci: Vec<BaseCi>,
    now: i64,
}

pub struct Loaded {
    cache: HashMap<String, Cached>,
    starred: Vec<StarredPr>,
    muted: Vec<(ReviewMember, MutedPr)>,
    snoozes: SnoozeEntries,
    backs: BTreeMap<String, SnoozeBack>,
    views: QueueViewsState,
    reads: ReadStore,
}

/// An account's saved state. Unreadable rows are skipped: a lost snooze shows a PR, it never hides one.
async fn load_account(pool: &SqlitePool, account: &str) -> Result<Loaded, sqlx::Error> {
    let rows = |sql: &'static str| {
        sqlx::query_as::<_, (String, String, Option<String>)>(sql)
            .bind(account.to_owned())
            .fetch_all(pool)
    };
    let parse = |s: &str| serde_json::from_str::<ReviewMember>(s).ok();
    let cache = rows("SELECT url, member, signals FROM pr_cache WHERE account = ?")
        .await?
        .into_iter()
        .filter_map(|(url, m, s)| {
            Some((
                url,
                Cached {
                    member: parse(&m)?,
                    signals: s.and_then(|s| serde_json::from_str(&s).ok()),
                },
            ))
        })
        .collect();
    let starred =
        rows("SELECT url, member, starred_at FROM starred_prs WHERE account = ? ORDER BY rowid")
            .await?
            .into_iter()
            .filter_map(|(_, m, at)| {
                Some(StarredPr {
                    member: parse(&m)?,
                    starred_at: at.unwrap_or_default(),
                })
            })
            .collect();
    let muted =
        rows("SELECT url, member, muted_at FROM muted_prs WHERE account = ? ORDER BY rowid")
            .await?
            .into_iter()
            .filter_map(|(_, m, at)| {
                let member = parse(&m)?;
                let row = MutedPr {
                    member: summary_of(&member),
                    muted_at: at.unwrap_or_default(),
                };
                Some((member, row))
            })
            .collect();
    let snoozes = rows("SELECT url, entry, NULL FROM snoozed_prs WHERE account = ?")
        .await?
        .into_iter()
        .filter_map(|(url, e, _)| Some((url, serde_json::from_str::<SnoozeEntry>(&e).ok()?)))
        .collect();
    let backs = rows("SELECT url, back, NULL FROM snooze_backs WHERE account = ?")
        .await?
        .into_iter()
        .filter_map(|(url, b, _)| Some((url, serde_json::from_str::<SnoozeBack>(&b).ok()?)))
        .collect();
    let views: Option<String> =
        sqlx::query_scalar("SELECT state FROM saved_views WHERE account = ?")
            .bind(account)
            .fetch_optional(pool)
            .await?;
    let views = views
        .and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok())
        .map(|v| normalize_views(&v, None))
        .unwrap_or_default();
    let reads: Option<String> = sqlx::query_scalar("SELECT state FROM pr_reads WHERE account = ?")
        .bind(account)
        .fetch_optional(pool)
        .await?;
    // Unreadable progress starts over quietly: the next sync is its baseline, so nothing turns unread by mistake.
    let reads = reads
        .and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default();
    Ok(Loaded {
        cache,
        starred,
        muted,
        snoozes,
        backs,
        views,
        reads,
    })
}

/// Every open PR the queue holds (`QueueActor::open_prs`).
pub struct OpenPrs;

/// An open PR, for the Overview dashboard.
#[derive(Clone, Debug)]
pub struct OpenPr {
    pub url: String,
    /// A forge PR's `owner/name`; a Local PR's main checkout.
    pub repo: String,
    pub number: u64,
    pub created_ms: i64,
    /// A Local PR.
    pub local: bool,
    /// In the Overview's Review lane: it waits on the reader's review.
    pub review_waits: bool,
    /// Muted or snoozed: the queue hides it, so the briefing leaves it out (the dashboard still counts it).
    pub hidden: bool,
}

/// The PRs the reader set aside, snoozed or muted, by url: every snooze the queue holds, discovered now or not.
pub struct SetAside;

impl HandleCall<SetAside> for QueueActor {
    async fn handle_call(&mut self, _: SetAside, _: &Ctx<Self>) -> Reply<Self, SetAside> {
        Reply::now(
            self.snoozes
                .keys()
                .cloned()
                .chain(self.muted.iter().map(|(m, _)| m.url.clone()))
                .collect(),
        )
    }
}

impl HandleCall<OpenPrs> for QueueActor {
    async fn handle_call(&mut self, _: OpenPrs, _: &Ctx<Self>) -> Reply<Self, OpenPrs> {
        Reply::now(self.open_prs())
    }
}

// The queue's messages. Resync and MarkRead are casts: nobody waits for them.
requests!(QueueActor, Call {
    RefreshAll => ();
    Account => Result<String, AppError>;
    SetStarred => Result<(), AppError>;
    SetMuted => Result<(), AppError>;
    Snooze => Result<String, AppError>;
    Unsnooze => Result<(), AppError>;
    UndoSnooze => Result<(), AppError>;
    Presets => Vec<pb::SnoozePreset>;
    EditFilters => Result<(), AppError>;
    ClearFilter => Result<(), AppError>;
    ViewAction => Result<Option<String>, AppError>;
    // A timed-out change is still applied later: wait, so a caller never acts as if it was not.
    UpdateBriefs => (), timeout = INFINITY;
    ViewMembers => Vec<ReviewMember>;
    MemberOf => Option<ReviewMember>;
    OpenPrs => Vec<OpenPr>;
    SetAside => HashSet<String>;
});

casts!(QueueActor, Cast { Resync, MarkRead });
pub enum Info {
    /// Boxed: a sync's result is large, and a message is as large as its server's largest.
    Synced(Box<Result<Result<Done, SyncError>, Reason>>),
    /// Sync on the timer.
    Every,
    /// Timed snoozes end on the clock, between syncs too.
    Wake,
}

/// The queue's database, the bus it publishes on, its clock and its sync interval.
pub type QueueArgs = (
    SqlitePool,
    Handle<EventBus>,
    Handle<Forges>,
    Clock,
    Duration,
);

const WAKE_EVERY: Duration = Duration::from_secs(30);

impl GenServer for QueueActor {
    type Args = QueueArgs;
    type Call = Call;
    type Cast = Cast;
    type Info = Info;

    /// Starts empty, with the briefings from SQLite; the first sync loads the account. A restart does the same.
    async fn init(
        (pool, bus, forges, now, sync_every): QueueArgs,
        me: &Ctx<Self>,
    ) -> Result<Self, String> {
        let mut q = QueueActor::new(pool, bus, forges, now, sync_every);
        match crate::ai::briefings::stored(&q.pool).await {
            Ok((stored, overview)) => {
                q.briefs.stored = stored;
                q.briefs.overview = overview;
            }
            Err(e) => eprintln!("anvil: reading briefings failed: {e:?}"),
        }
        q.publish();
        q.start_sync(me);
        me.send_after(sync_every, Info::Every);
        me.send_after(WAKE_EVERY, Info::Wake);
        Ok(q)
    }

    async fn handle_info(&mut self, msg: Info, me: &Ctx<Self>) -> Flow {
        match msg {
            Info::Synced(result) => self.synced(*result, me).await,
            Info::Every => {
                self.start_sync(me);
                me.send_after(self.sync_every, Info::Every);
            }
            Info::Wake => {
                let now = (self.now)();
                if self.wake(due_wakes(&self.snoozes, now), now) {
                    self.commit().await;
                }
                me.send_after(WAKE_EVERY, Info::Wake);
            }
        }
        Flow::Continue
    }
}

impl HandleCall<RefreshAll> for QueueActor {
    async fn handle_call(&mut self, m: RefreshAll, me: &Ctx<Self>) -> Reply<Self, RefreshAll> {
        self.refresh_all(m, me).await;
        Reply::now(())
    }
}

impl HandleCall<Account> for QueueActor {
    async fn handle_call(&mut self, m: Account, _: &Ctx<Self>) -> Reply<Self, Account> {
        Reply::now(self.account(m).await)
    }
}

impl HandleCall<SetStarred> for QueueActor {
    async fn handle_call(&mut self, m: SetStarred, _: &Ctx<Self>) -> Reply<Self, SetStarred> {
        Reply::now(self.set_starred(m).await)
    }
}

impl HandleCall<SetMuted> for QueueActor {
    async fn handle_call(&mut self, m: SetMuted, _: &Ctx<Self>) -> Reply<Self, SetMuted> {
        Reply::now(self.mute(m).await)
    }
}

impl HandleCall<Snooze> for QueueActor {
    async fn handle_call(&mut self, m: Snooze, _: &Ctx<Self>) -> Reply<Self, Snooze> {
        Reply::now(self.snooze(m).await)
    }
}

impl HandleCall<Unsnooze> for QueueActor {
    async fn handle_call(&mut self, m: Unsnooze, _: &Ctx<Self>) -> Reply<Self, Unsnooze> {
        Reply::now(self.unsnooze(m).await)
    }
}

impl HandleCall<UndoSnooze> for QueueActor {
    async fn handle_call(&mut self, m: UndoSnooze, _: &Ctx<Self>) -> Reply<Self, UndoSnooze> {
        Reply::now(self.undo_snooze(m).await)
    }
}

impl HandleCall<Presets> for QueueActor {
    async fn handle_call(&mut self, m: Presets, _: &Ctx<Self>) -> Reply<Self, Presets> {
        Reply::now(self.presets(m).await)
    }
}

impl HandleCall<EditFilters> for QueueActor {
    async fn handle_call(&mut self, m: EditFilters, me: &Ctx<Self>) -> Reply<Self, EditFilters> {
        Reply::now(self.edit_filters(m, me).await)
    }
}

impl HandleCall<ClearFilter> for QueueActor {
    async fn handle_call(
        &mut self,
        ClearFilter(key): ClearFilter,
        me: &Ctx<Self>,
    ) -> Reply<Self, ClearFilter> {
        let filters = clear_queue_filter(active_view_filters(&self.views), &key);
        Reply::now(self.edit_filters(EditFilters(filters), me).await)
    }
}

impl HandleCall<ViewAction> for QueueActor {
    async fn handle_call(&mut self, m: ViewAction, _: &Ctx<Self>) -> Reply<Self, ViewAction> {
        Reply::now(self.view_action(m).await)
    }
}

impl HandleCast<Resync> for QueueActor {
    async fn handle_cast(&mut self, m: Resync, me: &Ctx<Self>) -> Flow {
        self.resync(m, me).await;
        Flow::Continue
    }
}

impl HandleCast<MarkRead> for QueueActor {
    async fn handle_cast(&mut self, m: MarkRead, _: &Ctx<Self>) -> Flow {
        self.mark_read(m).await;
        Flow::Continue
    }
}

/// Sync now: after a write, and after the base URL, token or watched repositories change.
pub struct Resync;

impl QueueActor {
    async fn resync(&mut self, _: Resync, me: &Ctx<Self>) {
        self.start_sync(me);
    }
}

/// Refresh: sync now, reading every PR's status (checks, branch rules, behind) rather than reusing a recent read.
pub struct RefreshAll;

impl QueueActor {
    async fn refresh_all(&mut self, _: RefreshAll, me: &Ctx<Self>) {
        self.sync.force = true;
        self.start_sync(me);
    }
}

/// The user opened a PR: everything it showed is read. A PR the queue never saw has nothing to mark.
pub struct MarkRead {
    pub url: String,
}

impl QueueActor {
    async fn mark_read(&mut self, msg: MarkRead) {
        let Some(receipt) = self.reads.snapshot().remove(&msg.url) else {
            return;
        };
        let request = MarkPrReadRequest {
            account: self.login.clone(),
            read: true,
            receipts: vec![receipt],
        };
        if self.reads.mark(&self.login, &request) == Ok(true) {
            self.commit().await;
        }
    }
}

/// The account whose state is loaded (lowercased login), for state other actors keep per account.
pub struct Account;

impl QueueActor {
    async fn account(&mut self, _: Account) -> Result<String, AppError> {
        signed_in(self)?;
        Ok(self.account.clone())
    }
}

fn signed_in(act: &QueueActor) -> Result<(), AppError> {
    if act.account.is_empty() {
        return Err(AppError::Precondition(
            "Sign in to load your queue first.".into(),
        ));
    }
    Ok(())
}

pub struct SetStarred {
    pub urls: Vec<String>,
    pub starred: bool,
}

impl QueueActor {
    async fn set_starred(&mut self, msg: SetStarred) -> Result<(), AppError> {
        signed_in(self)?;
        let at = ms_iso((self.now)());
        for url in &msg.urls {
            let exists = self.starred.iter().any(|s| &s.member.url == url);
            match (msg.starred, exists) {
                (true, false) => {
                    let member = self
                        .known(url)
                        .ok_or_else(|| AppError::Invalid(format!("Unknown PR: {url}")))?;
                    self.starred.push(StarredPr {
                        member,
                        starred_at: at.clone(),
                    });
                }
                (false, true) => self.starred.retain(|s| &s.member.url != url),
                _ => {}
            }
        }
        self.commit().await;
        Ok(())
    }
}

pub struct SetMuted {
    pub urls: Vec<String>,
    pub muted: bool,
}

impl QueueActor {
    async fn mute(&mut self, msg: SetMuted) -> Result<(), AppError> {
        signed_in(self)?;
        self.set_muted(&msg.urls, msg.muted)?;
        self.commit().await;
        Ok(())
    }
}

impl QueueActor {
    fn set_muted(&mut self, urls: &[String], muted: bool) -> Result<(), AppError> {
        let at = ms_iso((self.now)());
        for url in urls {
            let exists = self.muted.iter().any(|(m, _)| &m.url == url);
            match (muted, exists) {
                (true, false) => {
                    let member = self
                        .known(url)
                        .ok_or_else(|| AppError::Invalid(format!("Unknown PR: {url}")))?;
                    let row = MutedPr {
                        member: summary_of(&member),
                        muted_at: at.clone(),
                    };
                    self.muted.push((member, row));
                }
                (false, true) => self.muted.retain(|(m, _)| &m.url != url),
                _ => {}
            }
        }
        Ok(())
    }
}

pub struct Snooze {
    pub urls: Vec<String>,
    pub until: Option<i64>,
    pub on: Vec<SnoozeOn>,
}

impl QueueActor {
    async fn snooze(&mut self, msg: Snooze) -> Result<String, AppError> {
        signed_in(self)?;
        let now = (self.now)();
        if msg.urls.is_empty() || msg.urls.len() > SNOOZE_LIMIT {
            return Err(AppError::Invalid(format!(
                "Snooze 1 to {SNOOZE_LIMIT} PRs."
            )));
        }
        let mut on = msg.on.clone();
        on.dedup();
        if msg.until.is_some_and(|u| u <= now) || (on.is_empty() && msg.until.is_none()) {
            return Err(AppError::Invalid(
                "Choose a time in the future or what to wait for.".into(),
            ));
        }
        // Snapshots render the time on the calendar, so it must stay within range.
        if msg.until.is_some_and(|u| u > now + 10 * 365 * DAY_MS) {
            return Err(AppError::Invalid("Choose a time within ten years.".into()));
        }
        let members: Vec<ReviewMember> = msg
            .urls
            .iter()
            .filter_map(|u| self.known(u))
            .filter(is_open_pr)
            .collect();
        if members.len() != msg.urls.len() {
            return Err(AppError::Invalid(
                "These PRs are closed or no longer in your queue.".into(),
            ));
        }
        if self.snoozes.len()
            + members
                .iter()
                .filter(|m| !self.snoozes.contains_key(&m.url))
                .count()
            > SNOOZE_LIMIT
        {
            return Err(AppError::Invalid(format!(
                "Snooze at most {SNOOZE_LIMIT} PRs."
            )));
        }
        self.undo_seq += 1;
        let token = format!("{now:x}-{}", self.undo_seq);
        self.undo.push_back(Undo {
            token: token.clone(),
            account: self.account.clone(),
            urls: msg.urls.clone(),
            entries: msg
                .urls
                .iter()
                .filter_map(|u| Some((u.clone(), self.snoozes.get(u)?.clone())))
                .collect(),
            backs: msg
                .urls
                .iter()
                .filter_map(|u| Some((u.clone(), self.backs.get(u)?.clone())))
                .collect(),
        });
        while self.undo.len() > UNDO_LIMIT {
            self.undo.pop_front();
        }
        for member in members {
            let entry = SnoozeEntry {
                member: summary_of(&member),
                group: member.url.clone(),
                snoozed_at: now,
                until: msg.until,
                on: on.clone(),
                own: same_login(Some(&member.author), Some(&self.login)),
                basis: snooze_basis(&member, self.signals(&member.url), &self.login),
            };
            self.backs.remove(&member.url);
            self.snoozes.insert(member.url.clone(), entry);
        }
        self.commit().await;
        Ok(token)
    }
}

pub struct Unsnooze {
    pub urls: Vec<String>,
    pub mute: bool,
}

impl QueueActor {
    async fn unsnooze(&mut self, msg: Unsnooze) -> Result<(), AppError> {
        signed_in(self)?;
        for url in &msg.urls {
            self.snoozes.remove(url);
        }
        if msg.mute {
            self.set_muted(&msg.urls, true)?;
        }
        self.commit().await;
        Ok(())
    }
}

pub struct UndoSnooze(pub String);

impl QueueActor {
    async fn undo_snooze(&mut self, UndoSnooze(token): UndoSnooze) -> Result<(), AppError> {
        let gone = || AppError::Invalid("This change can no longer be undone.".into());
        let at = self
            .undo
            .iter()
            .position(|u| u.token == token && u.account == self.account)
            .ok_or_else(gone)?;
        let undo = self.undo.remove(at).ok_or_else(gone)?;
        for url in &undo.urls {
            self.snoozes.remove(url);
            self.backs.remove(url);
        }
        self.snoozes.extend(undo.entries);
        self.backs.extend(undo.backs);
        self.commit().await;
        Ok(())
    }
}

pub struct Presets {
    pub own: bool,
}

impl QueueActor {
    async fn presets(&mut self, msg: Presets) -> Vec<pb::SnoozePreset> {
        let now = (self.now)();
        let tz = chrono::Local;
        let mut presets: Vec<pb::SnoozePreset> = snooze_presets(now, &tz)
            .into_iter()
            .map(|p| pb::SnoozePreset {
                id: convert::<String>(p.id),
                detail: preset_detail(p.until, now, &tz),
                label: p.label,
                until: p.until,
                ..Default::default()
            })
            .collect();
        presets.push(pb::SnoozePreset {
            id: "activity".into(),
            label: "Until new activity".into(),
            on: vec!["activity".into()],
            ..Default::default()
        });
        if msg.own {
            presets.push(pb::SnoozePreset {
                id: "checks".into(),
                label: "Until checks finish".into(),
                on: vec!["checks".into()],
                ..Default::default()
            });
        }
        presets
    }
}

pub struct EditFilters(pub QueueFilters);

/// A chip's key, or empty for every filter (`clear_queue_filter`).
pub struct ClearFilter(pub String);

impl QueueActor {
    async fn edit_filters(
        &mut self,
        EditFilters(filters): EditFilters,
        me: &Ctx<Self>,
    ) -> Result<(), AppError> {
        signed_in(self)?;
        let before = active_view_filters(&self.views).involvement;
        self.views = edit_view_filters(
            &self.views,
            &serde_json::to_value(&filters).unwrap_or_default(),
        );
        self.commit().await;
        // Watched repositories are read only when the queue shows everyone's PRs.
        if active_view_filters(&self.views).involvement != before {
            self.start_sync(me);
        }
        Ok(())
    }
}

pub struct ViewAction(pub pb::view_action_request::Action);

impl QueueActor {
    async fn view_action(
        &mut self,
        ViewAction(action): ViewAction,
    ) -> Result<Option<String>, AppError> {
        signed_in(self)?;
        let action = view_action(&self.views, action);
        let mut created = None;
        let base = (self.now)();
        let mut n = 0;
        let mut new_id = || {
            n += 1;
            let id = format!("v{base:x}{n}");
            created = Some(id.clone());
            id
        };
        self.views =
            apply_view_action(&self.views, &action, &mut new_id).map_err(AppError::Invalid)?;
        self.commit().await;
        Ok(created)
    }
}

/// The proto view action as the core action. `Move` by an offset becomes "before this view".
fn view_action(views: &QueueViewsState, a: pb::view_action_request::Action) -> QueueViewAction {
    use pb::view_action_request::Action;
    match a {
        Action::Create(c) => QueueViewAction::Create {
            name: c.name.clone(),
        },
        Action::Activate(id) => QueueViewAction::Activate {
            id: (!id.is_empty()).then_some(id),
            filters: None,
        },
        Action::Update(id) => QueueViewAction::Update { id },
        Action::Reset(id) => QueueViewAction::Reset { id },
        Action::Delete(id) => QueueViewAction::Delete { id },
        Action::Duplicate(id) => QueueViewAction::Duplicate { id },
        Action::Rename(r) => QueueViewAction::Rename {
            id: r.id.clone(),
            name: r.name.clone(),
        },
        Action::Move(m) => {
            let at = views.views.iter().position(|v| v.id == m.id).unwrap_or(0) as i64;
            let target = (at + i64::from(m.offset) + i64::from(m.offset > 0)).max(0) as usize;
            QueueViewAction::Move {
                id: m.id.clone(),
                before_id: views.views.get(target).map(|v| v.id.clone()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anvil_core::ai::overview::{OverviewLaneState, OverviewMerge};

    #[test]
    fn only_a_ready_merge_row_about_its_pr_offers_merge() {
        let merge = |ready| {
            Some(OverviewMerge {
                member: Default::default(),
                notes: vec![],
                ready,
            })
        };
        let row = |id: &str, title: &str, merge| OverviewRow {
            id: id.into(),
            title: title.into(),
            merge,
            ..Default::default()
        };
        let model = OverviewModel {
            lanes: vec![OverviewLaneState {
                rows: vec![
                    row("ready", "", merge(true)),
                    row("branch", "main is failing after #2 merged", merge(true)),
                    row("review", "", None),
                ],
                parked: vec![row("parked", "", merge(false))],
                ..Default::default()
            }],
            ..Default::default()
        };
        let lane = &overview_proto(&model).lanes[0];
        let can: Vec<bool> = lane
            .rows
            .iter()
            .chain(&lane.parked)
            .map(|r| r.can_merge)
            .collect();
        assert_eq!(can, [true, false, false, false]);
    }
}
