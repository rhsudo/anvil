//! Time in each state, lead time and cycle time, from a record's state changes (the ledger's `to_json`).

/// One stretch in a state: `ended_ms` is `None` while it lasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stretch {
    pub state: String,
    pub started_ms: i64,
    pub ended_ms: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Oldest first; consecutive changes to the same state are one stretch.
    pub timeline: Vec<Stretch>,
    /// Each state once, in order of first entry, with its total time (the current one up to `now_ms`).
    pub totals: Vec<(String, i64)>,
    /// From the first stretch to the last entry into a done state, when the record ends done; else `None`.
    pub lead_ms: Option<i64>,
    /// From the first entry into a working state to the same end; `None` without either.
    pub cycle_ms: Option<i64>,
}

/// `changes` are `(at_ms, state)` oldest first. `working` and `done` name the states that start and end the cycle.
pub fn stats(changes: &[(i64, &str)], now_ms: i64, working: &[&str], done: &[&str]) -> Stats {
    let mut timeline: Vec<Stretch> = Vec::new();
    for &(at, state) in changes {
        if timeline.last().is_some_and(|s| s.state == state) {
            continue;
        }
        if let Some(last) = timeline.last_mut() {
            last.ended_ms = Some(at);
        }
        timeline.push(Stretch {
            state: state.to_string(),
            started_ms: at,
            ended_ms: None,
        });
    }
    let mut totals: Vec<(String, i64)> = Vec::new();
    for s in &timeline {
        let ms = s.ended_ms.unwrap_or(now_ms).max(s.started_ms) - s.started_ms;
        match totals.iter_mut().find(|(state, _)| *state == s.state) {
            Some((_, total)) => *total += ms,
            None => totals.push((s.state.clone(), ms)),
        }
    }
    let end = timeline
        .last()
        .filter(|s| done.contains(&s.state.as_str()))
        .map(|s| s.started_ms);
    let first = timeline.first().map(|s| s.started_ms);
    let began = timeline
        .iter()
        .find(|s| working.contains(&s.state.as_str()))
        .map(|s| s.started_ms);
    Stats {
        lead_ms: end.zip(first).map(|(e, f)| e - f),
        cycle_ms: end.zip(began).map(|(e, b)| e - b),
        timeline,
        totals,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3_600_000;

    #[test]
    fn a_closed_issue_has_its_time_in_each_state_and_its_lead_and_cycle_time() {
        let s = stats(
            &[(0, "open"), (48 * H, "in_progress"), (50 * H, "closed")],
            62 * H,
            &["in_progress"],
            &["closed"],
        );
        assert_eq!(
            s.totals,
            vec![
                ("open".into(), 48 * H),
                ("in_progress".into(), 2 * H),
                ("closed".into(), 12 * H)
            ]
        );
        assert_eq!(s.lead_ms, Some(50 * H));
        assert_eq!(s.cycle_ms, Some(2 * H));
        assert_eq!(s.timeline[2].ended_ms, None);
    }

    #[test]
    fn a_reopened_issue_adds_up_its_states_and_an_open_one_has_no_lead_time() {
        let s = stats(
            &[
                (0, "open"),
                (H, "closed"),
                (2 * H, "open"),
                (2 * H, "open"),
                (5 * H, "in_progress"),
            ],
            6 * H,
            &["in_progress"],
            &["closed"],
        );
        assert_eq!(
            s.totals,
            vec![
                ("open".into(), 4 * H),
                ("closed".into(), H),
                ("in_progress".into(), H)
            ]
        );
        assert_eq!(s.timeline.len(), 4);
        assert_eq!((s.lead_ms, s.cycle_ms), (None, None));
    }

    #[test]
    fn closed_without_working_has_a_lead_time_and_no_cycle_time() {
        let s = stats(
            &[(0, "open"), (3 * H, "closed")],
            4 * H,
            &["in_progress"],
            &["closed"],
        );
        assert_eq!((s.lead_ms, s.cycle_ms), (Some(3 * H), None));
        assert_eq!(stats(&[], 0, &[], &[]), Stats::default());
    }
}
