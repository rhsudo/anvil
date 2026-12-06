//! Ported from the donor's `lib/snooze.ts`: hide a PR until a time or until something happens, then bring it back.
//!
//! Pure. Each snooze keeps a basis saved when it was snoozed, and every observation the server already makes is
//! compared with that basis, never with the previous poll, so a signal that arrived while Anvil was stopped is found
//! by the first observation after start. Not ported: notification holding (notifications are not in the port) and
//! the donor host's web-interface committer account.

use std::collections::{BTreeMap, HashSet};

use chrono::{Datelike, NaiveDate, TimeZone, Timelike};
use serde::{Deserialize, Serialize};

use crate::host_actors::{is_automation, same_login};
use crate::queue::muted_prs::PrSummary;
use crate::queue::signals::{ChecksState, QueueSignals};
use crate::workbench::{PrState, QueueItem, ReviewMember, iso_ms};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WakeReason {
    Review {
        actor: String,
    },
    Comment {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actor: Option<String>,
    },
    Commits {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actor: Option<String>,
    },
    Requested,
    Ready,
    Checks {
        state: ChecksOutcome,
    },
    Time,
    Ceiling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChecksOutcome {
    Passed,
    Failed,
}

/// Why a PR came back. Shown as its "Back" line until the PR is read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnoozeBack {
    pub reason: WakeReason,
    pub at: i64,
    pub snoozed_at: i64,
    /// The stack member whose signal woke the group. Stacks are not ported, so it stays empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<u64>,
}

/// What a snooze waits for besides its time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SnoozeOn {
    Activity,
    Checks,
}

/// One wake signal. "activity" is review, comment, commits, requested and ready; "checks" is checks and review.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WakeSignal {
    Review,
    Comment,
    Commits,
    Requested,
    Ready,
    Checks,
}

/// A snooze with no time ends after this, so a quiet PR still comes back.
pub const SNOOZE_CEILING_MS: i64 = 14 * 86_400_000;
/// The "Back" line stays this long at most, even while the PR stays unread.
pub const BACK_RETENTION_MS: i64 = 7 * 86_400_000;
pub const SNOOZE_LIMIT: usize = 1000;

/// Checks of `head`. `armed`: they can still finish after the snooze. `success`: when a passing result was first
/// seen; a pass counts once it is seen twice, so a gap between two workflows does not end the snooze.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BasisChecks {
    pub head: String,
    pub armed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success: Option<i64>,
}

/// What the PR looked like when it was snoozed, plus the check runs seen since.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnoozeBasis {
    pub head_sha: String,
    pub is_draft: bool,
    /// A review is requested from the reader by name.
    pub requested: bool,
    /// The comment total, for status saved before recent activity was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comments: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<BasisChecks>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnoozeEntry {
    pub member: PrSummary,
    /// PRs snoozed together share a group; a signal on any of them wakes all. Without stacks it is the PR's URL.
    pub group: String,
    pub snoozed_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
    pub on: Vec<SnoozeOn>,
    /// The reader authored the PR.
    pub own: bool,
    pub basis: SnoozeBasis,
}

/// One row of the Snoozed list: an entry without its basis.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnoozedPr {
    pub member: PrSummary,
    pub group: String,
    pub snoozed_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
    pub on: Vec<SnoozeOn>,
    pub own: bool,
}

impl SnoozeEntry {
    pub fn row(&self) -> SnoozedPr {
        SnoozedPr {
            member: self.member.clone(),
            group: self.group.clone(),
            snoozed_at: self.snoozed_at,
            until: self.until,
            on: self.on.clone(),
            own: self.own,
        }
    }
}

fn open(m: &ReviewMember) -> bool {
    m.state == PrState::Open && !m.merged
}

fn requested_from(m: &ReviewMember, login: &str) -> bool {
    m.requested_reviewers
        .iter()
        .any(|r| same_login(Some(r), Some(login)))
}

/// The signals that end a snooze. A time also ends on a review or a review request; checks also end on a review.
pub fn wake_signals(until: Option<i64>, on: &[SnoozeOn], own: bool) -> HashSet<WakeSignal> {
    use WakeSignal::*;
    let mut s = HashSet::new();
    if until.is_some() {
        s.extend([Review, Requested]);
    }
    if on.contains(&SnoozeOn::Activity) {
        s.extend([Review, Comment, Requested, Ready]);
        if !own {
            s.insert(Commits);
        }
    }
    if on.contains(&SnoozeOn::Checks) && own {
        s.extend([Checks, Review]);
    }
    s
}

/// A snooze without a time ends at its ceiling.
pub fn snooze_deadline(entry: &SnoozeEntry) -> i64 {
    entry.until.unwrap_or(entry.snoozed_at + SNOOZE_CEILING_MS)
}

/// The basis saved with a new snooze, from the PR and its saved status.
pub fn snooze_basis(
    member: &ReviewMember,
    signals: Option<&QueueSignals>,
    login: &str,
) -> SnoozeBasis {
    let current = signals.filter(|s| s.url == member.url);
    SnoozeBasis {
        head_sha: member.head_sha.clone(),
        is_draft: member.is_draft,
        requested: requested_from(member, login),
        comments: current.map(|s| s.comments),
        checks: Some(BasisChecks {
            head: member.head_sha.clone(),
            armed: current.is_some_and(|s| {
                s.head_sha == member.head_sha && s.checks.state == ChecksState::Pending
            }),
            success: None,
        }),
    }
}

struct ActivityEvent {
    review: bool,
    author: String,
    at: String,
    automated: bool,
    minimized: bool,
}

/// Comments and reviews in the signals, from recent activity when it was read, otherwise the newest of each.
fn activity_events(signals: &QueueSignals) -> Vec<ActivityEvent> {
    use crate::queue::signals::ActivityKind;
    let activity = signals.activity.as_ref();
    let mut events: Vec<ActivityEvent> = match activity.and_then(|a| a.recent.as_ref()) {
        Some(recent) => recent
            .iter()
            .map(|e| ActivityEvent {
                review: e.kind == ActivityKind::Review,
                author: e.author.clone(),
                at: e.at.clone(),
                automated: e.automated,
                minimized: e.minimized == Some(true),
            })
            .collect(),
        None => [
            (false, activity.and_then(|a| a.comment.as_ref())),
            (true, activity.and_then(|a| a.review.as_ref())),
        ]
        .into_iter()
        .filter_map(|(review, r)| {
            r.map(|r| ActivityEvent {
                review,
                author: r.author.clone(),
                at: r.at.clone(),
                automated: is_automation(Some(&r.author)),
                minimized: false,
            })
        })
        .collect(),
    };
    if let Some(Some(latest)) = &signals.latest_review
        && !events.iter().any(|e| {
            e.review
                && e.at == latest.submitted_at
                && same_login(Some(&e.author), Some(&latest.author))
        })
    {
        events.push(ActivityEvent {
            review: true,
            author: latest.author.clone(),
            at: latest.submitted_at.clone(),
            automated: is_automation(Some(&latest.author)),
            minimized: false,
        });
    }
    events
}

/// The reader's own push: they wrote the head commit and committed it themselves.
fn own_commit(author: Option<&str>, committer: Option<&str>, login: &str) -> bool {
    same_login(author, Some(login)) && (committer.is_none() || same_login(committer, Some(login)))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObserveResult {
    /// The PR closed or merged: the snooze ends silently.
    pub end: bool,
    pub wake: Option<WakeReason>,
    /// The entry with a newer basis, to save.
    pub entry: Option<SnoozeEntry>,
}

impl ObserveResult {
    fn wake(reason: WakeReason) -> Self {
        ObserveResult {
            wake: Some(reason),
            ..Default::default()
        }
    }
    fn entry(entry: SnoozeEntry) -> Self {
        ObserveResult {
            entry: Some(entry),
            ..Default::default()
        }
    }
}

/// Compares one observation with a snooze's basis. `own` marks a write the reader made in Anvil: the basis follows
/// it and nothing wakes. The reader's own reviews, comments and pushes, bots, minimized comments, status from before
/// the snooze and checks of an older head never wake a PR.
pub fn observe_snooze(
    entry: &SnoozeEntry,
    member: &ReviewMember,
    signals: Option<&QueueSignals>,
    login: &str,
    own: bool,
) -> ObserveResult {
    if member.url != entry.member.url {
        return ObserveResult::default();
    }
    if !open(member) {
        return ObserveResult {
            end: true,
            ..Default::default()
        };
    }
    let basis = &entry.basis;
    if own {
        let next = SnoozeBasis {
            head_sha: member.head_sha.clone(),
            is_draft: member.is_draft,
            requested: requested_from(member, login),
            ..basis.clone()
        };
        if next.head_sha == basis.head_sha
            && next.is_draft == basis.is_draft
            && next.requested == basis.requested
        {
            return ObserveResult::default();
        }
        return ObserveResult::entry(SnoozeEntry {
            basis: next,
            ..entry.clone()
        });
    }
    let want = wake_signals(entry.until, &entry.on, entry.own);
    if want.contains(&WakeSignal::Requested)
        && !basis.requested
        && requested_from(member, login)
        && !same_login(Some(&member.author), Some(login))
    {
        return ObserveResult::wake(WakeReason::Requested);
    }
    if want.contains(&WakeSignal::Ready) && basis.is_draft && !member.is_draft {
        return ObserveResult::wake(WakeReason::Ready);
    }
    let signals = signals.filter(|s| s.url == member.url && s.checked_at > entry.snoozed_at);
    if want.contains(&WakeSignal::Commits) && member.head_sha != basis.head_sha {
        let head = signals
            .filter(|s| s.head_sha == member.head_sha)
            .and_then(|s| s.activity.as_ref())
            .and_then(|a| a.head.as_ref());
        let bot = head
            .and_then(|h| h.author.as_deref())
            .is_some_and(|a| is_automation(Some(a)));
        if head
            .is_none_or(|h| !own_commit(h.author.as_deref(), h.committer.as_deref(), login) && !bot)
        {
            return ObserveResult::wake(WakeReason::Commits {
                actor: head.and_then(|h| h.author.clone()),
            });
        }
    }
    let Some(signals) = signals else {
        return ObserveResult::default();
    };
    let events: Vec<_> = activity_events(signals)
        .into_iter()
        .filter(|e| {
            iso_ms(&e.at).is_some_and(|at| at > entry.snoozed_at)
                && !e.automated
                && !e.minimized
                && !same_login(Some(&e.author), Some(login))
        })
        .collect();
    if want.contains(&WakeSignal::Review)
        && let Some(review) = events.iter().find(|e| e.review)
    {
        return ObserveResult::wake(WakeReason::Review {
            actor: review.author.clone(),
        });
    }
    if want.contains(&WakeSignal::Comment) {
        if let Some(comment) = events.iter().find(|e| !e.review) {
            return ObserveResult::wake(WakeReason::Comment {
                actor: Some(comment.author.clone()),
            });
        }
        // Status saved before recent activity was read knows only the total.
        if signals.activity.is_none() && basis.comments.is_some_and(|c| signals.comments > c) {
            return ObserveResult::wake(WakeReason::Comment { actor: None });
        }
    }
    if want.contains(&WakeSignal::Checks) && signals.head_sha == member.head_sha {
        let known = basis.checks.as_ref().filter(|c| c.head == member.head_sha);
        let checks = known.cloned().unwrap_or_else(|| BasisChecks {
            head: member.head_sha.clone(),
            armed: member.head_sha != basis.head_sha,
            success: None,
        });
        let next = match signals.checks.state {
            ChecksState::Pending => BasisChecks {
                head: member.head_sha.clone(),
                armed: true,
                success: None,
            },
            ChecksState::Failure if checks.armed => {
                return ObserveResult::wake(WakeReason::Checks {
                    state: ChecksOutcome::Failed,
                });
            }
            _ if checks.armed => {
                if checks.success.is_some_and(|s| signals.checked_at > s) {
                    return ObserveResult::wake(WakeReason::Checks {
                        state: ChecksOutcome::Passed,
                    });
                }
                BasisChecks {
                    success: checks.success.or(Some(signals.checked_at)),
                    ..checks
                }
            }
            _ => checks,
        };
        if known != Some(&next) {
            return ObserveResult::entry(SnoozeEntry {
                basis: SnoozeBasis {
                    checks: Some(next),
                    ..basis.clone()
                },
                ..entry.clone()
            });
        }
    }
    ObserveResult::default()
}

/// A snooze whose time or ceiling has passed.
pub fn due_reason(entry: &SnoozeEntry, now: i64) -> Option<WakeReason> {
    match entry.until {
        Some(until) => (until <= now).then_some(WakeReason::Time),
        None => (entry.snoozed_at + SNOOZE_CEILING_MS <= now).then_some(WakeReason::Ceiling),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupWake {
    /// Every PR of the group, which all come back.
    pub urls: Vec<String>,
    /// The PR whose signal or time woke the group.
    pub trigger: String,
    pub reason: WakeReason,
    pub snoozed_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnoozeChanges {
    pub wakes: Vec<GroupWake>,
    /// Closed or merged PRs whose snooze ended silently.
    pub ended: Vec<String>,
    /// Entries with a newer basis.
    pub updated: Vec<SnoozeEntry>,
}

/// Saved snoozes keyed by PR URL.
pub type SnoozeEntries = BTreeMap<String, SnoozeEntry>;

/// Wakes whole groups: a signal on any member brings every member of its group back.
pub fn group_wakes(entries: &SnoozeEntries, found: Vec<(String, WakeReason)>) -> Vec<GroupWake> {
    let mut wakes = vec![];
    let mut done = HashSet::new();
    for (url, reason) in found {
        let Some(entry) = entries.get(&url) else {
            continue;
        };
        if !done.insert(entry.group.clone()) {
            continue;
        }
        let urls = entries
            .values()
            .filter(|o| o.group == entry.group)
            .map(|o| o.member.url.clone())
            .collect();
        wakes.push(GroupWake {
            urls,
            trigger: url,
            reason,
            snoozed_at: entry.snoozed_at,
        });
    }
    wakes
}

/// Every change a batch of observations makes to the saved snoozes.
pub fn observe_snoozes(
    entries: &SnoozeEntries,
    observations: &[(&ReviewMember, Option<&QueueSignals>)],
    login: &str,
    own: bool,
) -> SnoozeChanges {
    let mut found = vec![];
    let mut ended: Vec<String> = vec![];
    let mut updated: BTreeMap<String, SnoozeEntry> = BTreeMap::new();
    for (member, signals) in observations {
        let url = &member.url;
        let Some(entry) = updated.get(url).or_else(|| entries.get(url)) else {
            continue;
        };
        let result = observe_snooze(entry, member, *signals, login, own);
        if result.end {
            ended.push(url.clone());
        } else if let Some(wake) = result.wake {
            found.push((url.clone(), wake));
        } else if let Some(entry) = result.entry {
            updated.insert(url.clone(), entry);
        }
    }
    let remaining: SnoozeEntries = entries
        .iter()
        .filter(|(u, _)| !ended.contains(u))
        .map(|(u, e)| (u.clone(), e.clone()))
        .collect();
    let wakes = group_wakes(&remaining, found);
    let woken: HashSet<&String> = wakes.iter().flat_map(|w| &w.urls).collect();
    let updated = updated
        .into_values()
        .filter(|e| !woken.contains(&e.member.url) && !ended.contains(&e.member.url))
        .collect();
    SnoozeChanges {
        wakes,
        ended,
        updated,
    }
}

/// Groups whose time or ceiling has passed.
pub fn due_wakes(entries: &SnoozeEntries, now: i64) -> Vec<GroupWake> {
    let found = entries
        .values()
        .filter_map(|e| due_reason(e, now).map(|r| (e.member.url.clone(), r)))
        .collect();
    group_wakes(entries, found)
}

/// A queue item with its snoozed PRs applied: hidden when its open PRs are all snoozed, with its "Back" reasons.
// shortcut: a subject has one PR (no stacks), so a partly snoozed row cannot occur and `snoozedUrls` is not ported.
pub fn apply_snoozes(
    item: &QueueItem,
    snoozed: &HashSet<String>,
    backs: Option<&BTreeMap<String, SnoozeBack>>,
) -> Option<QueueItem> {
    let members = &item.subject.members;
    let asleep: Vec<&String> = members
        .iter()
        .filter(|m| snoozed.contains(&m.url))
        .map(|m| &m.url)
        .collect();
    if !asleep.is_empty() {
        let open_members: Vec<_> = members.iter().filter(|m| open(m)).collect();
        let pool = if open_members.is_empty() {
            members.iter().collect()
        } else {
            open_members
        };
        if pool.iter().all(|m| snoozed.contains(&m.url)) {
            return None;
        }
    }
    let back: BTreeMap<String, SnoozeBack> = members
        .iter()
        .filter_map(|m| {
            backs
                .and_then(|b| b.get(&m.url))
                .map(|b| (m.url.clone(), b.clone()))
        })
        .collect();
    if asleep.is_empty() && back.is_empty() {
        return Some(item.clone());
    }
    let mut next = item.clone();
    if !asleep.is_empty() {
        next.unread_urls = item
            .unread_urls
            .as_ref()
            .map(|u| u.iter().filter(|u| !asleep.contains(u)).cloned().collect());
    }
    if !back.is_empty() {
        next.back = Some(back);
    }
    Some(next)
}

// Copy. Plain, short and specific. Times are en-US, on the reader's calendar (`tz`).

const DAY: i64 = 86_400_000;

fn local<Tz: TimeZone>(ms: i64, tz: &Tz) -> chrono::DateTime<Tz> {
    tz.timestamp_millis_opt(ms)
        .single()
        .expect("valid epoch milliseconds")
}

fn time_of<Tz: TimeZone>(d: &chrono::DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    d.format("%-I:%M %p").to_string()
}

/// Midnight-anchored local time on `date` at `hour`, the earliest instant when a clock change makes it ambiguous.
fn at_hour<Tz: TimeZone>(tz: &Tz, date: NaiveDate, hour: u32) -> i64 {
    let naive = date.and_hms_opt(hour, 0, 0).expect("valid hour");
    tz.from_local_datetime(&naive)
        .earliest()
        // A gap at this hour (spring forward): the wall time an hour later exists.
        .unwrap_or_else(|| {
            tz.from_local_datetime(&(naive + chrono::Duration::hours(1)))
                .earliest()
                .expect("valid local time")
        })
        .timestamp_millis()
}

/// "today 6:30 PM", "tomorrow 9:00 AM", "Mon 9:00 AM", "Nov 29, 9:00 AM".
pub fn snooze_time<Tz: TimeZone>(at: i64, now: i64, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let date = local(at, tz);
    let today = local(now, tz).date_naive();
    if date.date_naive() == today {
        return format!("today {}", time_of(&date));
    }
    if Some(date.date_naive()) == today.succ_opt() {
        return format!("tomorrow {}", time_of(&date));
    }
    if at - now < 6 * DAY {
        return format!("{} {}", date.format("%a"), time_of(&date));
    }
    format!("{}, {}", date.format("%b %-d"), time_of(&date))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PresetId {
    Later,
    Tomorrow,
    Week,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnoozePreset {
    pub id: PresetId,
    pub label: String,
    pub until: i64,
}

/// Later today (three hours from now, on the half hour, until 9 PM), tomorrow at 9:00 and next Monday at 9:00. On
/// the local calendar, so daylight saving does not move "9:00".
pub fn snooze_presets<Tz: TimeZone>(now: i64, tz: &Tz) -> Vec<SnoozePreset> {
    let today = local(now, tz);
    let mut later = now + 3 * 3_600_000;
    later -= later.rem_euclid(60_000);
    let minute = i64::from(local(later, tz).minute());
    if minute > 0 {
        later += (if minute <= 30 { 30 } else { 60 } - minute) * 60_000;
    }
    let later_local = local(later, tz);
    let date = today.date_naive();
    let tomorrow = at_hour(tz, date + chrono::Days::new(1), 9);
    let to_monday = match (8 - today.weekday().num_days_from_sunday()) % 7 {
        0 => 7,
        d => d,
    };
    // On Sunday, tomorrow morning is already Monday: next week is the Monday after.
    let monday = at_hour(
        tz,
        date + chrono::Days::new(if to_monday == 1 { 8 } else { to_monday.into() }),
        9,
    );
    let mut presets = vec![];
    if later_local.date_naive() == date && later_local.hour() <= 21 {
        presets.push(SnoozePreset {
            id: PresetId::Later,
            label: "Later today".into(),
            until: later,
        });
    }
    presets.push(SnoozePreset {
        id: PresetId::Tomorrow,
        label: "Tomorrow morning".into(),
        until: tomorrow,
    });
    presets.push(SnoozePreset {
        id: PresetId::Week,
        label: "Next week".into(),
        until: monday,
    });
    presets
}

/// The detail beside a preset: "6:30 PM", "Sun 9:00 AM".
pub fn preset_detail<Tz: TimeZone>(until: i64, now: i64, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let date = local(until, tz);
    if date.date_naive() == local(now, tz).date_naive() {
        return time_of(&date);
    }
    if until - now < 6 * DAY {
        return format!("{} {}", date.format("%a"), time_of(&date));
    }
    format!("{}, {}", date.format("%a, %b %-d"), time_of(&date))
}

/// "until tomorrow 9:00 AM", "until new activity", "until checks finish".
pub fn snooze_choice_label<Tz: TimeZone>(
    until: Option<i64>,
    on: &[SnoozeOn],
    now: i64,
    tz: &Tz,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    match until {
        Some(until) => format!("until {}", snooze_time(until, now, tz)),
        None if on.contains(&SnoozeOn::Checks) => "until checks finish".into(),
        None => "until new activity".into(),
    }
}

/// The "Wakes …" line in the Snoozed list.
pub fn wakes_line<Tz: TimeZone>(row: &SnoozedPr, now: i64, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    if let Some(until) = row.until {
        return format!(
            "Wakes {}, or on a new review or review request",
            snooze_time(until, now, tz)
        );
    }
    let by = snooze_time(row.snoozed_at + SNOOZE_CEILING_MS, now, tz);
    if row.on.contains(&SnoozeOn::Checks) && row.own {
        return format!("Wakes when checks finish or on a new review, or by {by}");
    }
    format!("Wakes on new activity, or by {by}")
}

pub fn reason_text(reason: &WakeReason) -> String {
    match reason {
        WakeReason::Review { actor } => format!("new review from {actor}"),
        WakeReason::Comment { actor: Some(a) } => format!("new comment from {a}"),
        WakeReason::Comment { actor: None } => "new comment".into(),
        WakeReason::Commits { actor: Some(a) } => format!("new commits from {a}"),
        WakeReason::Commits { actor: None } => "new commits".into(),
        WakeReason::Requested => "review requested".into(),
        WakeReason::Ready => "marked ready for review".into(),
        WakeReason::Checks {
            state: ChecksOutcome::Passed,
        } => "checks passed".into(),
        WakeReason::Checks {
            state: ChecksOutcome::Failed,
        } => "checks failed".into(),
        WakeReason::Time => "snooze ended".into(),
        WakeReason::Ceiling => "no activity for 14 days".into(),
    }
}

/// `Math.round`: halves round up, also for negatives.
fn round(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// "3 hours", "2 days".
pub fn snooze_duration(ms: i64) -> String {
    let plural = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let minutes = round(ms as f64 / 60_000.0).max(1);
    if minutes < 60 {
        return plural(minutes, "minute");
    }
    let hours = round(minutes as f64 / 60.0);
    if hours < 24 {
        return plural(hours, "hour");
    }
    plural(round(hours as f64 / 24.0), "day")
}

/// "Back: new review from lena · snoozed 2 days".
pub fn back_line(back: &SnoozeBack) -> String {
    let via = back.via.map(|v| format!(" on #{v}")).unwrap_or_default();
    format!(
        "Back: {}{via} · snoozed {}",
        reason_text(&back.reason),
        snooze_duration(back.at - back.snoozed_at)
    )
}
