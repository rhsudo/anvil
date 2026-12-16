//! Time in each state, lead time and cycle time, from a record's state changes.
//!
//! A record's states are its own enum ([`Phase`]): never strings. Their names exist only on the wire (the proto
//! `Stats`), from [`Phase::name`].

/// A record's state as its stats see it.
pub trait Phase: Copy + Eq + std::fmt::Debug {
    /// Its name on the wire (and in `timings`).
    fn name(self) -> String;
    /// It is work on the record: the first entry into one starts the cycle.
    fn working(self) -> bool;
    /// The record has ended: the last entry into one ends lead and cycle time.
    fn done(self) -> bool;
}

/// One stretch in a state: `ended_ms` is `None` while it lasts; a final done state ends where it starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stretch<S> {
    pub state: S,
    pub started_ms: i64,
    pub ended_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stats<S> {
    /// Oldest first; consecutive changes to the same state are one stretch.
    pub timeline: Vec<Stretch<S>>,
    /// Each state once, in order of first entry, with its total time (the current one up to `now_ms`, unless it is done).
    pub totals: Vec<(S, i64)>,
    /// From the first stretch to the last entry into a done state, when the record ends done; else `None`.
    pub lead_ms: Option<i64>,
    /// From the first entry into a working state to the same end; `None` without either.
    pub cycle_ms: Option<i64>,
}

impl<S> Default for Stats<S> {
    fn default() -> Self {
        Stats {
            timeline: vec![],
            totals: vec![],
            lead_ms: None,
            cycle_ms: None,
        }
    }
}

/// `changes` are `(at_ms, state)` oldest first.
pub fn stats<S: Phase>(changes: &[(i64, S)], now_ms: i64) -> Stats<S> {
    let mut timeline: Vec<Stretch<S>> = Vec::new();
    for &(at, state) in changes {
        if timeline.last().is_some_and(|s| s.state == state) {
            continue;
        }
        if let Some(last) = timeline.last_mut() {
            last.ended_ms = Some(at);
        }
        timeline.push(Stretch {
            state,
            started_ms: at,
            ended_ms: None,
        });
    }
    // A final state is a point: the record ended there, so its stretch does not grow with the clock.
    if let Some(last) = timeline.last_mut().filter(|s| s.state.done()) {
        last.ended_ms = Some(last.started_ms);
    }
    let mut totals: Vec<(S, i64)> = Vec::new();
    for s in &timeline {
        let ms = s.ended_ms.unwrap_or(now_ms).max(s.started_ms) - s.started_ms;
        match totals.iter_mut().find(|(state, _)| *state == s.state) {
            Some((_, total)) => *total += ms,
            None => totals.push((s.state, ms)),
        }
    }
    let end = timeline
        .last()
        .filter(|s| s.state.done())
        .map(|s| s.started_ms);
    let first = timeline.first().map(|s| s.started_ms);
    let began = timeline
        .iter()
        .find(|s| s.state.working())
        .map(|s| s.started_ms);
    Stats {
        lead_ms: end.zip(first).map(|(e, f)| e - f),
        cycle_ms: end.zip(began).map(|(e, b)| e - b),
        timeline,
        totals,
    }
}

/// A goal's states: setup until its plan is approved, each group's run, a verifier round, waiting between them (for
/// the reader, or the next start), then done or ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalPhase {
    Setup,
    Waiting,
    Group(i64),
    Done,
    Ended,
}

impl Phase for GoalPhase {
    fn name(self) -> String {
        match self {
            GoalPhase::Setup => "setup".into(),
            GoalPhase::Waiting => "waiting".into(),
            GoalPhase::Group(n) => format!("group {n}"),
            GoalPhase::Done => "done".into(),
            GoalPhase::Ended => "ended".into(),
        }
    }
    fn working(self) -> bool {
        matches!(self, GoalPhase::Group(_))
    }
    fn done(self) -> bool {
        matches!(self, GoalPhase::Done | GoalPhase::Ended)
    }
}

impl Phase for crate::local::issue::State {
    fn name(self) -> String {
        self.as_str().into()
    }
    fn working(self) -> bool {
        self == crate::local::issue::State::InProgress
    }
    fn done(self) -> bool {
        self == crate::local::issue::State::Closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::issue::State::{Closed, InProgress, Open};

    const H: i64 = 3_600_000;

    #[test]
    fn a_closed_issue_has_its_time_in_each_state_and_its_lead_and_cycle_time() {
        let s = stats(&[(0, Open), (48 * H, InProgress), (50 * H, Closed)], 62 * H);
        assert_eq!(
            s.totals,
            vec![(Open, 48 * H), (InProgress, 2 * H), (Closed, 0)]
        );
        assert_eq!(s.lead_ms, Some(50 * H));
        assert_eq!(s.cycle_ms, Some(2 * H));
        assert_eq!(s.timeline[2].ended_ms, Some(50 * H));
    }

    #[test]
    fn a_final_state_is_a_point_and_totals_do_not_grow() {
        let issue = [(0, Open), (H, Closed), (2 * H, Open), (3 * H, Closed)];
        assert_eq!(stats(&issue, 10 * H), stats(&issue, 100 * H));
        assert_eq!(
            stats(&issue, 100 * H).totals,
            vec![(Open, 2 * H), (Closed, H)],
            "the reopened issue keeps its middle closed time"
        );
        let goal = [
            (0, GoalPhase::Setup),
            (H, GoalPhase::Group(1)),
            (2 * H, GoalPhase::Done),
        ];
        assert_eq!(stats(&goal, 10 * H), stats(&goal, 100 * H));
        assert_eq!(stats(&goal, 100 * H).totals[2], (GoalPhase::Done, 0));
    }

    #[test]
    fn a_reopened_issue_adds_up_its_states_and_an_open_one_has_no_lead_time() {
        let s = stats(
            &[
                (0, Open),
                (H, Closed),
                (2 * H, Open),
                (2 * H, Open),
                (5 * H, InProgress),
            ],
            6 * H,
        );
        assert_eq!(s.totals, vec![(Open, 4 * H), (Closed, H), (InProgress, H)]);
        assert_eq!(s.timeline.len(), 4);
        assert_eq!((s.lead_ms, s.cycle_ms), (None, None));
    }

    #[test]
    fn closed_without_working_has_a_lead_time_and_no_cycle_time() {
        let s = stats(&[(0, Open), (3 * H, Closed)], 4 * H);
        assert_eq!((s.lead_ms, s.cycle_ms), (Some(3 * H), None));
        assert_eq!(stats::<GoalPhase>(&[], 0), Stats::default());
    }

    #[test]
    fn a_goals_groups_are_its_cycle() {
        let s = stats(
            &[
                (0, GoalPhase::Setup),
                (H, GoalPhase::Waiting),
                (2 * H, GoalPhase::Group(1)),
                (4 * H, GoalPhase::Group(2)),
                (5 * H, GoalPhase::Done),
            ],
            9 * H,
        );
        assert_eq!((s.lead_ms, s.cycle_ms), (Some(5 * H), Some(3 * H)));
        assert_eq!(GoalPhase::Group(1).name(), "group 1");
    }
}
