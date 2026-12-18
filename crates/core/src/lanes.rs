//! A lane's state, derived from its issues: the reader never sets it.

use crate::local::issue::State;
use crate::stats::{Stats, stats};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneState {
    /// No issue started yet (none, or all open).
    Planned,
    /// An issue in progress or closed, and not all done.
    Active,
    /// Every issue left (parked ones aside) is closed.
    Done,
    /// The reader archived it.
    Archived,
}

impl LaneState {
    pub const ALL: [LaneState; 4] = [
        LaneState::Planned,
        LaneState::Active,
        LaneState::Done,
        LaneState::Archived,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            LaneState::Planned => "planned",
            LaneState::Active => "active",
            LaneState::Done => "done",
            LaneState::Archived => "archived",
        }
    }

    /// The state of a lane, archived or not, holding issues in `issues`' states.
    pub fn of(archived: bool, issues: &[State]) -> LaneState {
        if archived {
            return LaneState::Archived;
        }
        let left: Vec<State> = issues
            .iter()
            .copied()
            .filter(|s| *s != State::Parked)
            .collect();
        if !left.is_empty() && left.iter().all(|s| *s == State::Closed) {
            LaneState::Done
        } else if left
            .iter()
            .any(|s| matches!(s, State::InProgress | State::Closed))
        {
            LaneState::Active
        } else {
            LaneState::Planned
        }
    }
}

/// When work on a lane started: the earliest of its issues' `(at_ms, state)` changes into in progress or closed.
pub fn started(changes: &[(i64, State)]) -> Option<i64> {
    changes
        .iter()
        .filter(|(_, s)| matches!(s, State::InProgress | State::Closed))
        .map(|(at, _)| *at)
        .min()
}

/// Who acted on a lane's issue, as the ledger records them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Person {
    Reader,
    /// An agent session, by its id.
    Session(String),
    /// Anvil on behalf of another system, by its name.
    System(String),
}

impl Person {
    /// From an event's `actor` and `actor_ref` columns; `None` for a kind the ledger doesn't write.
    pub fn parse(actor: &str, actor_ref: &str) -> Option<Person> {
        match actor {
            "reader" => Some(Person::Reader),
            "session" => Some(Person::Session(actor_ref.to_owned())),
            "system" => Some(Person::System(actor_ref.to_owned())),
            _ => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Person::Reader => "reader",
            Person::Session(_) => "session",
            Person::System(_) => "system",
        }
    }

    /// The session id or the system's name; empty for the reader.
    pub fn reference(&self) -> &str {
        match self {
            Person::Reader => "",
            Person::Session(r) | Person::System(r) => r,
        }
    }
}

pub const DAY_MS: i64 = 86_400_000;
const WEEK_MS: f64 = 7.0 * DAY_MS as f64;

/// One day of a burnup: how many issues were in scope and done at its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Day {
    /// The UTC day's start.
    pub day_ms: i64,
    pub scope: u32,
    pub done: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LaneProgress {
    /// One day per UTC day from the lane's making to today.
    pub burnup: Vec<Day>,
    /// Issues done per week over the lane's life; `None` before one is done.
    pub per_week: Option<f64>,
    /// When the rest is done at that pace; `None` without a pace or with nothing left.
    pub finish_ms: Option<i64>,
    /// Each state with its count of the lane's issues (parked included), in `State::ALL`'s order; zeros left out.
    pub states: Vec<(State, u32)>,
    /// Total time per state over the issues; `cycle_ms` is the mean of the closed issues' cycle times.
    pub time: Stats<State>,
    /// Who closed or decided its issues: count and share of all, most first.
    pub people: Vec<(Person, u32, f64)>,
}

/// A lane's progress from its issues' `(at_ms, state)` changes (each oldest first) and the acts (closes and decisions)
/// on them. An issue last parked is out of scope.
pub fn progress(
    created_ms: i64,
    issues: &[Vec<(i64, State)>],
    acts: &[Person],
    now_ms: i64,
) -> LaneProgress {
    let all: Vec<Stats<State>> = issues.iter().map(|c| stats(c, now_ms)).collect();
    let last = |s: &Stats<State>| s.timeline.last().map(|t| t.state);
    let scoped: Vec<&Stats<State>> = all
        .iter()
        .filter(|s| last(s) != Some(State::Parked))
        .collect();
    // An issue's state at `at`: its last stretch started by then.
    let at = |s: &Stats<State>, at: i64| {
        s.timeline
            .iter()
            .rev()
            .find(|t| t.started_ms <= at)
            .map(|t| t.state)
    };
    let count = |at_ms: i64| Day {
        day_ms: at_ms - at_ms.rem_euclid(DAY_MS),
        scope: scoped.iter().filter(|s| at(s, at_ms).is_some()).count() as u32,
        done: scoped
            .iter()
            .filter(|s| at(s, at_ms) == Some(State::Closed))
            .count() as u32,
    };
    let first_day = created_ms - created_ms.rem_euclid(DAY_MS);
    let mut burnup: Vec<Day> = (0..)
        .map(|n| first_day + n * DAY_MS)
        .take_while(|d| d + DAY_MS <= now_ms)
        .map(|d| count(d + DAY_MS - 1))
        .collect();
    burnup.push(count(now_ms));
    let now = burnup.last().cloned().unwrap_or(Day {
        day_ms: 0,
        scope: 0,
        done: 0,
    });
    let life = (now_ms - created_ms).max(DAY_MS) as f64;
    let per_week = (now.done > 0).then(|| now.done as f64 / (life / WEEK_MS));
    let left = now.scope.saturating_sub(now.done);
    let finish_ms = per_week
        .filter(|_| left > 0)
        .map(|p| now_ms + (left as f64 / p * WEEK_MS) as i64);
    let states = State::ALL
        .into_iter()
        .map(|st| {
            (
                st,
                all.iter().filter(|s| last(s) == Some(st)).count() as u32,
            )
        })
        .filter(|(_, n)| *n > 0)
        .collect();
    let mut time = Stats::<State>::default();
    for s in &all {
        for &(st, ms) in &s.totals {
            match time.totals.iter_mut().find(|(t, _)| *t == st) {
                Some((_, total)) => *total += ms,
                None => time.totals.push((st, ms)),
            }
        }
    }
    let cycles: Vec<i64> = all.iter().filter_map(|s| s.cycle_ms).collect();
    time.cycle_ms = (!cycles.is_empty()).then(|| cycles.iter().sum::<i64>() / cycles.len() as i64);
    let mut people: Vec<(Person, u32, f64)> = vec![];
    for p in acts {
        match people.iter_mut().find(|(q, _, _)| q == p) {
            Some((_, n, _)) => *n += 1,
            None => people.push((p.clone(), 1, 0.0)),
        }
    }
    for (_, n, share) in &mut people {
        *share = *n as f64 / acts.len() as f64;
    }
    // Most first; a tie keeps the order of first act.
    people.sort_by(|a, b| b.1.cmp(&a.1));
    LaneProgress {
        burnup,
        per_week,
        finish_ms,
        states,
        time,
        people,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use State::*;

    #[test]
    fn lanes_with_no_issue_or_all_open_are_planned() {
        assert_eq!(LaneState::of(false, &[]), LaneState::Planned);
        assert_eq!(LaneState::of(false, &[Open, Open]), LaneState::Planned);
        assert_eq!(LaneState::of(false, &[Parked]), LaneState::Planned);
    }

    #[test]
    fn lanes_with_work_started_are_active() {
        assert_eq!(LaneState::of(false, &[Open, InProgress]), LaneState::Active);
        assert_eq!(LaneState::of(false, &[Open, Closed]), LaneState::Active);
    }

    #[test]
    fn lanes_all_closed_but_parked_are_done() {
        assert_eq!(
            LaneState::of(false, &[Closed, Parked, Closed]),
            LaneState::Done
        );
    }

    #[test]
    fn lanes_archived_wins() {
        assert_eq!(LaneState::of(true, &[Open]), LaneState::Archived);
        assert_eq!(LaneState::of(true, &[Closed]), LaneState::Archived);
    }

    #[test]
    fn lanes_names_are_distinct() {
        let names: Vec<&str> = LaneState::ALL.map(LaneState::as_str).to_vec();
        assert_eq!(names, ["planned", "active", "done", "archived"]);
    }

    #[test]
    fn lanes_started_is_the_earliest_working_change() {
        assert_eq!(started(&[]), None);
        assert_eq!(started(&[(1, Open), (2, Parked)]), None);
        assert_eq!(
            started(&[(1, Open), (9, Closed), (5, InProgress), (7, InProgress)]),
            Some(5)
        );
    }

    const D: i64 = DAY_MS;

    #[test]
    fn lanes_progress_counts_days_pace_and_finish() {
        // Made at day 0, 06:00; issue a from day 0, closed day 1; issue b from day 1, open. Now: day 3, 12:00.
        let made = 6 * 3_600_000;
        let issues = vec![
            vec![(made + 1, Open), (D + 10, Closed)],
            vec![(D + 20, Open)],
        ];
        let now = 3 * D + 12 * 3_600_000;
        let p = progress(made, &issues, &[Person::Reader], now);
        let days: Vec<(i64, u32, u32)> = p
            .burnup
            .iter()
            .map(|d| (d.day_ms, d.scope, d.done))
            .collect();
        assert_eq!(days, [(0, 1, 0), (D, 2, 1), (2 * D, 2, 1), (3 * D, 2, 1)]);
        let life_weeks = (now - made) as f64 / (7 * D) as f64;
        assert_eq!(p.per_week, Some(1.0 / life_weeks));
        assert_eq!(p.finish_ms, Some(now + (now - made)));
        assert_eq!(p.states, [(Open, 1), (Closed, 1)]);
    }

    #[test]
    fn lanes_progress_a_reopened_issue_leaves_done() {
        let issues = vec![vec![(0, Open), (D / 2, Closed), (D + 1, Open)]];
        let p = progress(0, &issues, &[], 2 * D + 5);
        let done: Vec<u32> = p.burnup.iter().map(|d| d.done).collect();
        assert_eq!(done, [1, 0, 0]);
        assert_eq!(p.per_week, None);
    }

    #[test]
    fn lanes_progress_a_parked_issue_leaves_scope() {
        let issues = vec![vec![(0, Open), (5, Parked)], vec![(0, Open)]];
        let p = progress(0, &issues, &[], 10);
        assert_eq!(
            p.burnup,
            [Day {
                day_ms: 0,
                scope: 1,
                done: 0
            }]
        );
        assert_eq!(p.states, [(Open, 1), (Parked, 1)]);
    }

    #[test]
    fn lanes_progress_without_done_has_no_pace_or_finish() {
        let p = progress(0, &[vec![(0, Open)]], &[], 3 * D);
        assert_eq!((p.per_week, p.finish_ms), (None, None));
    }

    #[test]
    fn lanes_progress_with_no_issues_is_one_empty_day() {
        let p = progress(D + 5, &[], &[], D + 10);
        assert_eq!(
            p.burnup,
            [Day {
                day_ms: D,
                scope: 0,
                done: 0
            }]
        );
        assert!(p.states.is_empty() && p.people.is_empty() && p.time.totals.is_empty());
        assert_eq!(
            (p.per_week, p.finish_ms, p.time.cycle_ms),
            (None, None, None)
        );
    }

    #[test]
    fn lanes_progress_sums_time_and_averages_cycle() {
        let issues = vec![
            vec![(0, Open), (10, InProgress), (30, Closed)],
            vec![(0, Open), (20, InProgress), (60, Closed)],
            vec![(0, Open)],
        ];
        let p = progress(0, &issues, &[], 100);
        assert_eq!(
            p.time.totals,
            [(Open, 10 + 20 + 100), (InProgress, 20 + 40), (Closed, 0)]
        );
        assert_eq!(p.time.cycle_ms, Some((20 + 40) / 2));
    }

    #[test]
    fn lanes_progress_people_by_count_with_shares() {
        let s = Person::Session("s1".into());
        let p = progress(
            0,
            &[],
            &[
                Person::Reader,
                s.clone(),
                s.clone(),
                Person::Reader,
                s.clone(),
            ],
            1,
        );
        assert_eq!(p.people, [(s, 3, 0.6), (Person::Reader, 2, 0.4)]);
    }

    #[test]
    fn lanes_person_parses_the_ledgers_kinds_only() {
        assert_eq!(Person::parse("reader", ""), Some(Person::Reader));
        let s = Person::parse("session", "abc").unwrap();
        assert_eq!((s.kind(), s.reference()), ("session", "abc"));
        assert_eq!(Person::parse("system", "forgejo").unwrap().kind(), "system");
        assert_eq!(Person::parse("robot", "x"), None);
    }
}
