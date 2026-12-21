//! A goal's progress and owner, as the goals table stores them.

/// Where a goal is: set up, ready to work its groups, or over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Setup,
    SetupFailed,
    SetupCancelled,
    /// An ahead setup's facts were accepted; its plan waits for the issue's turn in the queue.
    FactsAccepted,
    Ready,
    Done,
    Ended,
}

impl Progress {
    pub const ALL: [Progress; 7] = [
        Progress::Setup,
        Progress::SetupFailed,
        Progress::SetupCancelled,
        Progress::FactsAccepted,
        Progress::Ready,
        Progress::Done,
        Progress::Ended,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Progress::Setup => "setup",
            Progress::SetupFailed => "setup_failed",
            Progress::SetupCancelled => "setup_cancelled",
            Progress::FactsAccepted => "facts_accepted",
            Progress::Ready => "ready",
            Progress::Done => "done",
            Progress::Ended => "ended",
        }
    }

    pub fn parse(s: &str) -> Option<Progress> {
        Progress::ALL.into_iter().find(|p| p.as_str() == s)
    }

    /// Where the goal is over: done or ended.
    pub fn finished(self) -> bool {
        matches!(self, Progress::Done | Progress::Ended)
    }

    /// Where the goal still waits, or runs: every progress but the finished ones.
    pub fn unfinished(self) -> bool {
        !self.finished()
    }

    /// The words for a message: "facts accepted", not "facts_accepted".
    pub fn words(self) -> &'static str {
        match self {
            Progress::SetupFailed => "setup failed",
            Progress::SetupCancelled => "setup cancelled",
            Progress::FactsAccepted => "facts accepted",
            p => p.as_str(),
        }
    }
}

/// Whose goal it is: one issue's, or a lane's (its issues, group by group). The goals table keeps exactly one of
/// `issue_id` and `lane_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    Issue(String),
    Lane(i64),
}

impl Owner {
    /// The row's two columns; `None` for neither or both (the table's CHECK refuses them).
    pub fn of(issue_id: Option<String>, lane_id: Option<i64>) -> Option<Owner> {
        match (issue_id, lane_id) {
            (Some(i), None) => Some(Owner::Issue(i)),
            (None, Some(l)) => Some(Owner::Lane(l)),
            _ => None,
        }
    }

    /// The owning issue, for an issue's goal.
    pub fn issue(&self) -> Option<&str> {
        match self {
            Owner::Issue(i) => Some(i),
            Owner::Lane(_) => None,
        }
    }

    pub fn lane(&self) -> Option<i64> {
        match self {
            Owner::Lane(l) => Some(*l),
            Owner::Issue(_) => None,
        }
    }
}

/// A lane issue's mark on the lane page, against the lane's goal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneMark {
    /// A group of the goal's plan names it.
    Covered,
    /// It joined the lane after the plan, which names it nowhere.
    AddedAfter,
    /// It has a live goal of its own.
    RunningSeparately,
}

impl LaneMark {
    pub fn as_str(self) -> &'static str {
        match self {
            LaneMark::Covered => "covered",
            LaneMark::AddedAfter => "added_after",
            LaneMark::RunningSeparately => "running_separately",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_lane_mark_has_its_own_name() {
        let names = [
            LaneMark::Covered,
            LaneMark::AddedAfter,
            LaneMark::RunningSeparately,
        ]
        .map(LaneMark::as_str);
        assert_eq!(names, ["covered", "added_after", "running_separately"]);
    }

    #[test]
    fn every_progress_round_trips_and_an_unknown_one_is_none() {
        for p in Progress::ALL {
            assert_eq!(Progress::parse(p.as_str()), Some(p));
        }
        assert_eq!(
            Progress::parse("facts_accepted"),
            Some(Progress::FactsAccepted)
        );
        assert_eq!(Progress::FactsAccepted.words(), "facts accepted");
        assert_eq!(Progress::parse("shaping"), None);
    }
}
