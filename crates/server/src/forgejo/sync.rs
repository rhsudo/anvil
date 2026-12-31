//! Reads the queue from Forgejo. Plain async functions over a client and a cache, so tests drive them directly;
//! `QueueActor` owns the schedule and the state.

use std::collections::HashMap;

use anvil_core::host_access::HostFailure;
use anvil_core::host_actors::same_login;
use anvil_core::pr::review_threads::group_threads;
use anvil_core::queue::pr_inactivity::is_pr_recently_updated;
use anvil_core::queue::response_needed::thread_signals;
use anvil_core::queue::signals::{ChecksState, QUEUE_SIGNALS_TTL, QueueSignals};
use anvil_core::workbench::{PrState, ReviewMember, Role};
use forgejo_api::Forgejo;
use futures::{StreamExt, TryStreamExt};

use crate::forgejo::host::{self, Found};

use crate::forgejo::host::CONCURRENCY;

pub use crate::forge::types::{Cached, Prefs};

/// Results of one pass. `warnings` name repositories that could not be read; the rest of the queue still shows.
#[derive(Debug, Default)]
pub struct Pass {
    pub prs: Vec<Cached>,
    pub warnings: Vec<String>,
}

/// Higher wins when a PR turns up in several searches.
fn rank(role: Role) -> u8 {
    match role {
        Role::ReviewRequested => 3,
        Role::Assigned => 2,
        Role::Author => 1,
        Role::Watched => 0,
    }
}

/// The PRs that need the user: their searches by role plus the open PRs of watched repositories, without PRs
/// inactive for longer than `inactivity_days` unless starred.
pub async fn discover(
    forgejo: &Forgejo,
    prefs: &Prefs,
    now: i64,
) -> Result<(Vec<Found>, Vec<ReviewMember>, Vec<String>), HostFailure> {
    let (authored, assigned, requested) = futures::try_join!(
        host::search_prs(forgejo, Role::Author),
        host::search_prs(forgejo, Role::Assigned),
        host::search_prs(forgejo, Role::ReviewRequested),
    )?;
    let mut found: Vec<Found> = vec![];
    for f in authored.into_iter().chain(assigned).chain(requested) {
        match found
            .iter_mut()
            .find(|x| x.repo == f.repo && x.number == f.number)
        {
            Some(x) if rank(f.role) > rank(x.role) => x.role = f.role,
            Some(_) => {}
            None => found.push(f),
        }
    }
    let mut watched = vec![];
    let mut warnings = vec![];
    if prefs.include_watched {
        let lists = futures::stream::iter(
            prefs
                .watched
                .iter()
                .map(|repo| async move { (repo, host::list_open_pulls(forgejo, repo).await) })
                .collect::<Vec<_>>(),
        )
        .buffered(CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
        for (repo, list) in lists {
            match list {
                Ok(list) => watched.extend(list),
                Err(HostFailure::Unauthorized) => return Err(HostFailure::Unauthorized),
                Err(e) => warnings.push(format!(
                    "{repo}: {}",
                    anvil_core::host_access::access_message(&e, Some(repo))
                )),
            }
        }
    }
    watched.retain(|m: &ReviewMember| {
        prefs.starred.contains(&m.url)
            || is_pr_recently_updated(&m.updated_at, prefs.inactivity_days, now)
    });
    // Search hits carry no URL; `refresh` filters them before reading them in full.
    Ok((found, watched, warnings))
}

/// Reads each PR in full where the cache is out of date, and its status where that is stale. A PR that can't be read
/// stays as last read, or shows without a status, and is named in the warnings: it never holds back the others. Only a
/// refused token or no connection fails them all.
pub async fn refresh(
    forgejo: &Forgejo,
    login: &str,
    found: Vec<Found>,
    watched: Vec<ReviewMember>,
    cache: &HashMap<String, Cached>,
    prefs: &Prefs,
    now: i64,
) -> Result<(Vec<Cached>, Vec<String>), HostFailure> {
    // A watched PR is already read in full; a search hit for the same PR keeps its role.
    let mut members: Vec<Result<ReviewMember, Found>> = vec![];
    let mut roles: HashMap<(String, u64), Role> = HashMap::new();
    for f in &found {
        roles.insert((f.repo.to_lowercase(), f.number), f.role);
    }
    for mut m in watched {
        if let Some(role) = roles.remove(&(m.repo.to_lowercase(), m.number)) {
            m.role = role;
        }
        members.push(Ok(m));
    }
    let by_key: HashMap<(String, u64), &Cached> = cache
        .values()
        .map(|c| ((c.member.repo.to_lowercase(), c.member.number), c))
        .collect();
    for f in found {
        let key = (f.repo.to_lowercase(), f.number);
        let is_starred = by_key
            .get(&key)
            .is_some_and(|c| prefs.starred.contains(&c.member.url));
        let active =
            is_starred || is_pr_recently_updated(&f.updated_at, prefs.inactivity_days, now);
        if roles.contains_key(&key) && active {
            members.push(Err(f));
        }
    }
    let read: Vec<(Option<Cached>, Option<String>)> = futures::stream::iter(members)
        .map(|m| async {
            let (repo, number) = match &m {
                Ok(m) => (m.repo.clone(), m.number),
                Err(f) => (f.repo.clone(), f.number),
            };
            let last = by_key.get(&(repo.to_lowercase(), number)).copied();
            let failed = |e: HostFailure, known: Option<Cached>| match e {
                HostFailure::Unauthorized | HostFailure::Network => Err(e),
                e => {
                    let why = anvil_core::host_access::access_message(&e, Some(&repo));
                    let warning = format!("{repo}#{number}: {why}");
                    Ok((last.cloned().or(known), Some(warning)))
                }
            };
            let member = match m {
                Ok(m) => m,
                Err(f) => match last {
                    // Forgejo's `mergeable` is false while it checks for conflicts, and the check finishing leaves
                    // `updated_at` as it was: a PR not mergeable is read again until that settles.
                    Some(c)
                        if c.member.updated_at == f.updated_at
                            && (c.member.mergeable != Some(false) || c.member.is_draft) =>
                    {
                        ReviewMember {
                            role: f.role,
                            ..c.member.clone()
                        }
                    }
                    _ => match host::pull(forgejo, &f.repo, f.number, f.role).await {
                        Ok(member) => member,
                        Err(e) => return failed(e, None),
                    },
                },
            };
            let previous = cache.get(&member.url);
            match read_signals(forgejo, login, &member, previous, now).await {
                Ok(signals) => {
                    let signals = Some(signals);
                    Ok((Some(Cached { member, signals }), None))
                }
                Err(e) => {
                    let signals = None;
                    failed(e, Some(Cached { member, signals }))
                }
            }
        })
        .buffer_unordered(CONCURRENCY)
        .try_collect()
        .await?;
    let (prs, warnings): (Vec<_>, Vec<_>) = read.into_iter().unzip();
    Ok((
        prs.into_iter().flatten().collect(),
        warnings.into_iter().flatten().collect(),
    ))
}

/// Status of one PR. Unchanged PRs (same `updated_at` and head) keep their reviews; CI finishing does not bump
/// `updated_at`, so checks are read again while pending or older than the status TTL.
async fn read_signals(
    forgejo: &Forgejo,
    login: &str,
    member: &ReviewMember,
    previous: Option<&Cached>,
    now: i64,
) -> Result<QueueSignals, HostFailure> {
    let same = previous
        .filter(|p| {
            p.member.updated_at == member.updated_at && p.member.head_sha == member.head_sha
        })
        .and_then(|p| p.signals.as_ref());
    if let Some(old) = same {
        // `mergeable` can settle without `updated_at` changing (see `refresh`): readiness follows it.
        let settled = previous.is_some_and(|p| p.member.mergeable != member.mergeable);
        let stale = settled
            || old.checks.state == ChecksState::Pending
            || now - old.checked_at >= QUEUE_SIGNALS_TTL;
        if !stale {
            return Ok(old.clone());
        }
        let (checks, rules, behind) = futures::try_join!(
            host::combined_status(forgejo, &member.repo, &member.head_sha),
            host::base_rules(forgejo, &member.repo, &member.base_branch),
            async { Ok(host::behind_by(forgejo, member).await) },
        )?;
        let checks = rules.required(checks);
        // The merge state follows the checks and the branch rules, so it is re-derived with them.
        let opinions = old.opinions.as_deref().unwrap_or_default();
        return Ok(QueueSignals {
            readiness: Some(host::readiness(
                member,
                opinions,
                checks.state,
                rules,
                behind,
            )),
            checks,
            checked_at: now,
            ..old.clone()
        });
    }
    let same_head = previous
        .and_then(|p| p.signals.as_ref())
        .filter(|s| s.head_sha == member.head_sha)
        .and_then(|s| {
            Some((
                s.activity.as_ref()?.head.clone()?,
                s.head_committed_at.clone(),
            ))
        });
    let head = async {
        match same_head {
            Some(h) => Ok(h),
            None => host::head_commit(forgejo, &member.repo, &member.head_sha).await,
        }
    };
    // The reader's own open PRs: their code threads, for replies waiting in the Overview's Answer lane.
    let threads = async {
        if member.state != PrState::Open
            || member.merged
            || !same_login(Some(&member.author), Some(login))
        {
            return Ok(None);
        }
        let comments = host::review_comments(forgejo, &member.repo, member.number).await?;
        let threads = group_threads(comments, &Default::default());
        Ok(Some(thread_signals(&threads, login, &member.author)))
    };
    let (reviews, checks, (head, committed), rules, threads, behind) = futures::try_join!(
        host::reviews(forgejo, member, login),
        host::combined_status(forgejo, &member.repo, &member.head_sha),
        head,
        host::base_rules(forgejo, &member.repo, &member.base_branch),
        threads,
        async { Ok(host::behind_by(forgejo, member).await) },
    )?;
    let checks = rules.required(checks);
    let readiness = host::readiness(member, &reviews.opinions, checks.state, rules, behind);
    let mut activity = reviews.activity;
    activity.head = Some(head);
    Ok(QueueSignals {
        url: member.url.clone(),
        head_sha: member.head_sha.clone(),
        checked_at: now,
        comments: (member.comment_count.unwrap_or(0) + member.review_comment_count.unwrap_or(0))
            as u32,
        latest_review: Some(reviews.latest_review),
        opinions: Some(reviews.opinions),
        mine: Some(reviews.mine),
        head_committed_at: committed,
        activity: Some(activity),
        threads,
        readiness: Some(readiness),
        checks,
        author_association: None,
    })
}

/// Base branches after the merges that count (`base_ci::latest_merges`): each branch's head and its combined status.
/// A head already seen passing is not read again. Reads that fail leave that branch out for this pass.
// shortcut: failures are dropped silently (base CI never stops the queue); surface them as warnings if they hide one.
pub async fn base_ci(
    forgejo: &Forgejo,
    login: &str,
    watched: &[String],
    previous: &[anvil_core::pr::base_ci::BaseCi],
    base: &str,
    now: i64,
) -> Vec<anvil_core::pr::base_ci::BaseCi> {
    use anvil_core::pr::base_ci::{BASE_CI_WINDOW_MS, base_ci_of, latest_merges};
    let since = time::OffsetDateTime::from_unix_timestamp((now - BASE_CI_WINDOW_MS) / 1000)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let mut merges = host::searched_merges(forgejo, since)
        .await
        .unwrap_or_default();
    let lists = futures::stream::iter(
        watched
            .iter()
            .map(|repo| host::recent_merges(forgejo, repo))
            .collect::<Vec<_>>(),
    )
    .buffered(CONCURRENCY)
    .collect::<Vec<_>>()
    .await;
    merges.extend(lists.into_iter().flatten().flatten());
    futures::stream::iter(latest_merges(merges, login, watched, now))
        .map(|m| async move {
            let head = host::branch_head(forgejo, &m.member.repo, &m.member.base_branch)
                .await
                .ok()?;
            let passed = previous.iter().find(|p| {
                p.repo == m.member.repo && p.branch == m.member.base_branch && p.head_sha == head
            });
            if let Some(p) = passed.filter(|p| p.state == "success") {
                return Some(p.clone());
            }
            let combined = host::combined_status_json(forgejo, &m.member.repo, &head)
                .await
                .ok()?;
            Some(base_ci_of(&m, &head, &combined, base))
        })
        .buffered(CONCURRENCY)
        .filter_map(|b| async move { b })
        .collect()
        .await
}
