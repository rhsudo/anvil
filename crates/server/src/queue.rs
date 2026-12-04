//! The review queue's domain state: what Forgejo reported, plus the user's stars, mutes, snoozes and saved views.
//! `QueueActor` syncs on a timer and on request, persists every change to SQLite, and publishes a whole
//! `QueueSnapshot` on the event bus after each change. The UI only renders snapshots and sends actions.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use actix::prelude::*;
use anvil_core::base_ci::BaseCi;
use anvil_core::focus_refresh::freshness_label;
use anvil_core::host_access::{HostFailure, access_message};
use anvil_core::host_actors::same_login;
use anvil_core::merge_conflicts::{MergeConflictState, merge_conflict_state, merge_states};
use anvil_core::muted_prs::{MutedPr, summary_of, without_muted_members};
use anvil_core::overview::{
    OverviewInput, OverviewModel, OverviewReason, OverviewRow, overview_action_groups,
    overview_briefing, overview_count_line, overview_lane_summary, overview_model,
    overview_row_description, overview_stale_label,
};
use anvil_core::pr_lifecycle::is_open_pr;
use anvil_core::pr_list_sort::sort_queue_items;
use anvil_core::pr_read_state::{MarkPrReadRequest, ReadStore, unread_description};
use anvil_core::pr_review_status::pr_review_status;
use anvil_core::queue_filters::{
    QueueFilters, count_briefings, describe_queue_filters, matches_queue_filters,
    normalize_queue_filters, with_lane_urls,
};
use anvil_core::queue_groups::group_queue_items_with;
use anvil_core::queue_signals::{QueueSignalRequest, QueueSignals, viewer_review};
use anvil_core::response_needed::response_needed;
use anvil_core::saved_views::{
    QueueViewAction, QueueViewsState, active_view_filters, apply_view_action, edit_view_filters,
    normalize_views, view_is_modified,
};
use anvil_core::snooze::{
    BACK_RETENTION_MS, GroupWake, SNOOZE_LIMIT, SnoozeBack, SnoozeEntries, SnoozeEntry, SnoozeOn,
    back_line, due_wakes, observe_snoozes, preset_detail, snooze_basis, snooze_presets, wakes_line,
};
use anvil_core::starred_prs::StarredPr;
use anvil_core::workbench::{
    OwnReview, PrState, QueueItem, ReviewMember, ReviewSubject, attention_for, ms_iso,
    updated_since_review,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::briefings::BriefState;
use sqlx::SqlitePool;

use crate::actors::{self, AppError, Event, EventBus, Publish};
use crate::host::{self, Secret};
use crate::proto::anvil::v1 as pb;
use crate::sync::{self, Cached, Prefs};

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
    bus: Addr<EventBus>,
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
    pub fn new(pool: SqlitePool, bus: Addr<EventBus>, now: Clock, sync_every: Duration) -> Self {
        QueueActor {
            pool,
            bus,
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
        self.bus
            .do_send(Publish(Event::Queue(Arc::new(self.snapshot((self.now)())))));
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
        let mine = viewer_review(signals, &self.login).map(|r| OwnReview {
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
                anvil_core::snooze::apply_snoozes(
                    &QueueItem { subject, ..item },
                    &snoozed,
                    Some(&backs),
                )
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
            daily: self.briefs.daily_proto().into(),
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
            let mut tx = pool.begin().await?;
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
            let mut tx = pool.begin().await?;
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

    /// Persists and publishes after a user action. The actor waits for the write, so a reload never misses it.
    fn commit(&mut self, ctx: &mut Context<Self>) {
        let save = self.save();
        ctx.wait(
            async move {
                if let Err(e) = save.await {
                    eprintln!("anvil: saving the queue failed: {e}");
                }
            }
            .into_actor(self)
            .map(|_, act, _| act.publish()),
        );
    }

    fn start_sync(&mut self, ctx: &mut Context<Self>) {
        if self.sync.running {
            self.sync.again = true;
            return;
        }
        self.sync.running = true;
        self.sync.status = SyncStatus::Checking;
        self.publish();
        let pool = self.pool.clone();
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
            let (Some(base), Some(token)) = (
                actors::base(&pool)
                    .await
                    .map_err(|e| SyncError::Db(e.to_string()))?,
                actors::get(&pool, "forgejo_token")
                    .await
                    .map_err(|e| SyncError::Db(e.to_string()))?,
            ) else {
                return Err(SyncError::SignedOut);
            };
            let settings = actors::load(&pool)
                .await
                .map_err(|e| SyncError::Db(e.to_string()))?;
            let client = host::client(&base, &Secret(token)).map_err(SyncError::Host)?;
            let login = host::login(&client).await.map_err(SyncError::Host)?;
            let account = login.to_lowercase();
            let loaded = if account == current {
                None
            } else {
                Some(
                    load_account(&pool, &account)
                        .await
                        .map_err(|e| SyncError::Db(e.to_string()))?,
                )
            };
            let cache = loaded.as_ref().map_or(cache, |l| l.cache.clone());
            let prefs = Prefs {
                watched: settings.watched_repos,
                inactivity_days: settings.pr_inactivity_days,
                include_watched,
                starred,
            };
            let (found, watched, warnings) = sync::discover(&client, &prefs, now)
                .await
                .map_err(SyncError::Host)?;
            let prs = sync::refresh(&client, &login, found, watched, &cache, &prefs, now)
                .await
                .map_err(SyncError::Host)?;
            let base_ci =
                sync::base_ci(&client, &login, &prefs.watched, &previous_base, &base, now).await;
            Ok(Done {
                login,
                loaded,
                prs,
                warnings,
                base_ci,
                now,
            })
        };
        ctx.spawn(job.into_actor(self).map(|result, act, ctx| {
            act.sync.running = false;
            match result {
                Ok(done) => act.finish_sync(done, ctx),
                Err(SyncError::SignedOut) => {
                    // Signed out: drop the account's rows and state so nothing of it stays on screen or takes actions.
                    // The next sign-in reloads it from the database.
                    let fresh = QueueActor::new(
                        act.pool.clone(),
                        act.bus.clone(),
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
                act.start_sync(ctx);
            }
        }));
    }

    fn finish_sync(&mut self, done: Done, ctx: &mut Context<Self>) {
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
        let save = self.save();
        let cache = self.save_cache();
        ctx.wait(
            async move {
                if let Err(e) = futures::try_join!(save, cache) {
                    eprintln!("anvil: saving the queue failed: {e}");
                }
            }
            .into_actor(self)
            .map(|_, act, _| act.publish()),
        );
    }
}

fn json(v: &impl Serialize) -> String {
    serde_json::to_string(v).expect("core types serialize")
}

enum SyncError {
    SignedOut,
    Host(HostFailure),
    Db(String),
}

struct Done {
    login: String,
    loaded: Option<Loaded>,
    prs: Vec<Cached>,
    warnings: Vec<String>,
    base_ci: Vec<BaseCi>,
    now: i64,
}

struct Loaded {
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

impl Actor for QueueActor {
    type Context = Context<Self>;

    fn started(&mut self, ctx: &mut Context<Self>) {
        self.publish();
        self.start_sync(ctx);
        ctx.run_interval(self.sync_every, |act, ctx| act.start_sync(ctx));
        // Timed snoozes end on the clock, between syncs too.
        ctx.run_interval(Duration::from_secs(30), |act, ctx| {
            let now = (act.now)();
            if act.wake(due_wakes(&act.snoozes, now), now) {
                act.commit(ctx);
            }
        });
    }
}

/// Sync now: after a write, and after the base URL, token or watched repositories change.
#[derive(Message)]
#[rtype(result = "()")]
pub struct Resync;

impl Handler<Resync> for QueueActor {
    type Result = ();

    fn handle(&mut self, _: Resync, ctx: &mut Context<Self>) {
        self.start_sync(ctx);
    }
}

/// Refresh: sync now, reading every PR's status (checks, branch rules, behind) rather than reusing a recent read.
#[derive(Message)]
#[rtype(result = "()")]
pub struct RefreshAll;

impl Handler<RefreshAll> for QueueActor {
    type Result = ();

    fn handle(&mut self, _: RefreshAll, ctx: &mut Context<Self>) {
        self.sync.force = true;
        self.start_sync(ctx);
    }
}

/// The user opened a PR: everything it showed is read. A PR the queue never saw has nothing to mark.
#[derive(Message)]
#[rtype(result = "()")]
pub struct MarkRead {
    pub url: String,
}

impl Handler<MarkRead> for QueueActor {
    type Result = ();

    fn handle(&mut self, msg: MarkRead, ctx: &mut Context<Self>) {
        let Some(receipt) = self.reads.snapshot().remove(&msg.url) else {
            return;
        };
        let request = MarkPrReadRequest {
            account: self.login.clone(),
            read: true,
            receipts: vec![receipt],
        };
        if self.reads.mark(&self.login, &request) == Ok(true) {
            self.commit(ctx);
        }
    }
}

/// The account whose state is loaded (lowercased login), for state other actors keep per account.
#[derive(Message)]
#[rtype(result = "Result<String, AppError>")]
pub struct Account;

impl Handler<Account> for QueueActor {
    type Result = Result<String, AppError>;

    fn handle(&mut self, _: Account, _: &mut Context<Self>) -> Self::Result {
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

#[derive(Message)]
#[rtype(result = "Result<(), AppError>")]
pub struct SetStarred {
    pub urls: Vec<String>,
    pub starred: bool,
}

impl Handler<SetStarred> for QueueActor {
    type Result = Result<(), AppError>;

    fn handle(&mut self, msg: SetStarred, ctx: &mut Context<Self>) -> Self::Result {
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
        self.commit(ctx);
        Ok(())
    }
}

#[derive(Message)]
#[rtype(result = "Result<(), AppError>")]
pub struct SetMuted {
    pub urls: Vec<String>,
    pub muted: bool,
}

impl Handler<SetMuted> for QueueActor {
    type Result = Result<(), AppError>;

    fn handle(&mut self, msg: SetMuted, ctx: &mut Context<Self>) -> Self::Result {
        signed_in(self)?;
        self.set_muted(&msg.urls, msg.muted)?;
        self.commit(ctx);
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

#[derive(Message)]
#[rtype(result = "Result<String, AppError>")]
pub struct Snooze {
    pub urls: Vec<String>,
    pub until: Option<i64>,
    pub on: Vec<SnoozeOn>,
}

impl Handler<Snooze> for QueueActor {
    type Result = Result<String, AppError>;

    fn handle(&mut self, msg: Snooze, ctx: &mut Context<Self>) -> Self::Result {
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
        self.commit(ctx);
        Ok(token)
    }
}

#[derive(Message)]
#[rtype(result = "Result<(), AppError>")]
pub struct Unsnooze {
    pub urls: Vec<String>,
    pub mute: bool,
}

impl Handler<Unsnooze> for QueueActor {
    type Result = Result<(), AppError>;

    fn handle(&mut self, msg: Unsnooze, ctx: &mut Context<Self>) -> Self::Result {
        signed_in(self)?;
        for url in &msg.urls {
            self.snoozes.remove(url);
        }
        if msg.mute {
            self.set_muted(&msg.urls, true)?;
        }
        self.commit(ctx);
        Ok(())
    }
}

#[derive(Message)]
#[rtype(result = "Result<(), AppError>")]
pub struct UndoSnooze(pub String);

impl Handler<UndoSnooze> for QueueActor {
    type Result = Result<(), AppError>;

    fn handle(&mut self, UndoSnooze(token): UndoSnooze, ctx: &mut Context<Self>) -> Self::Result {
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
        self.commit(ctx);
        Ok(())
    }
}

#[derive(Message)]
#[rtype(result = "Vec<pb::SnoozePreset>")]
pub struct Presets {
    pub own: bool,
}

impl Handler<Presets> for QueueActor {
    type Result = MessageResult<Presets>;

    fn handle(&mut self, msg: Presets, _: &mut Context<Self>) -> Self::Result {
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
        MessageResult(presets)
    }
}

#[derive(Message)]
#[rtype(result = "Result<(), AppError>")]
pub struct EditFilters(pub QueueFilters);

impl Handler<EditFilters> for QueueActor {
    type Result = Result<(), AppError>;

    fn handle(
        &mut self,
        EditFilters(filters): EditFilters,
        ctx: &mut Context<Self>,
    ) -> Self::Result {
        signed_in(self)?;
        let before = active_view_filters(&self.views).involvement;
        self.views = edit_view_filters(
            &self.views,
            &serde_json::to_value(&filters).unwrap_or_default(),
        );
        self.commit(ctx);
        // Watched repositories are read only when the queue shows everyone's PRs.
        if active_view_filters(&self.views).involvement != before {
            self.start_sync(ctx);
        }
        Ok(())
    }
}

#[derive(Message)]
#[rtype(result = "Result<Option<String>, AppError>")]
pub struct ViewAction(pub pb::view_action_request::Action);

impl Handler<ViewAction> for QueueActor {
    type Result = Result<Option<String>, AppError>;

    fn handle(&mut self, ViewAction(action): ViewAction, ctx: &mut Context<Self>) -> Self::Result {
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
        self.commit(ctx);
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
