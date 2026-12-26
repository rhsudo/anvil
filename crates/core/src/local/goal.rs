//! A goal's progress and owner, as the goals table stores them.

/// Where a goal is: set up, ready to work its groups, or over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Setup,
    SetupFailed,
    SetupCancelled,
    Ready,
    Done,
    Ended,
}

impl Progress {
    pub const ALL: [Progress; 6] = [
        Progress::Setup,
        Progress::SetupFailed,
        Progress::SetupCancelled,
        Progress::Ready,
        Progress::Done,
        Progress::Ended,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Progress::Setup => "setup",
            Progress::SetupFailed => "setup_failed",
            Progress::SetupCancelled => "setup_cancelled",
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

    /// The words for a message: "setup failed", not "setup_failed".
    pub fn words(self) -> &'static str {
        match self {
            Progress::SetupFailed => "setup failed",
            Progress::SetupCancelled => "setup cancelled",
            p => p.as_str(),
        }
    }
}

/// Where a goal is, as the reader sees it: its progress, with a ready goal's told apart by its groups, final gate and PR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalState {
    Setup,
    /// In setup, its last card answered with "Talk it through": until the next one, the session waits on the reader.
    Talking,
    SetupFailed,
    SetupCancelled,
    NotStarted,
    Building,
    FinalChecks,
    WaitingOnCi,
    WaitingToMerge,
    Done,
    Ended,
}

impl GoalState {
    pub const ALL: [GoalState; 11] = [
        GoalState::Setup,
        GoalState::Talking,
        GoalState::SetupFailed,
        GoalState::SetupCancelled,
        GoalState::NotStarted,
        GoalState::Building,
        GoalState::FinalChecks,
        GoalState::WaitingOnCi,
        GoalState::WaitingToMerge,
        GoalState::Done,
        GoalState::Ended,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            GoalState::Setup => "setup",
            GoalState::Talking => "talking_it_through",
            GoalState::SetupFailed => "setup_failed",
            GoalState::SetupCancelled => "setup_cancelled",
            GoalState::NotStarted => "not_started",
            GoalState::Building => "building",
            GoalState::FinalChecks => "final_checks",
            GoalState::WaitingOnCi => "waiting_on_ci",
            GoalState::WaitingToMerge => "waiting_to_merge",
            GoalState::Done => "done",
            GoalState::Ended => "ended",
        }
    }

    pub fn parse(s: &str) -> Option<GoalState> {
        GoalState::ALL.into_iter().find(|g| g.as_str() == s)
    }

    /// The words for a message: "waiting on CI", not "waiting_on_ci".
    pub fn words(self) -> &'static str {
        match self {
            GoalState::Talking => "talking it through",
            GoalState::SetupFailed => "setup failed",
            GoalState::SetupCancelled => "setup cancelled",
            GoalState::NotStarted => "not started",
            GoalState::FinalChecks => "final checks",
            GoalState::WaitingOnCi => "waiting on CI",
            GoalState::WaitingToMerge => "waiting to merge",
            g => g.as_str(),
        }
    }
}

/// How many pull requests a goal opens: one per group, or one for the whole goal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prs {
    PerGroup,
    WholeGoal,
}

impl Prs {
    pub const ALL: [Prs; 2] = [Prs::PerGroup, Prs::WholeGoal];

    pub fn as_str(self) -> &'static str {
        match self {
            Prs::PerGroup => "per_group",
            Prs::WholeGoal => "whole_goal",
        }
    }

    pub fn parse(s: &str) -> Option<Prs> {
        Prs::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

/// Who sets a goal up, chosen as it is created: its interview, facts and plan come from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupBy {
    /// The goal's own work session, from its first question on.
    WorkSession,
    /// A session of its repository: the goal has no work session until a group starts.
    Repository,
}

impl SetupBy {
    pub const ALL: [SetupBy; 2] = [SetupBy::WorkSession, SetupBy::Repository];

    pub fn as_str(self) -> &'static str {
        match self {
            SetupBy::WorkSession => "work_session",
            SetupBy::Repository => "repository",
        }
    }

    pub fn parse(s: &str) -> Option<SetupBy> {
        SetupBy::ALL.into_iter().find(|b| b.as_str() == s)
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
        assert_eq!(Progress::SetupFailed.words(), "setup failed");
        assert_eq!(Progress::parse("shaping"), None);
    }

    #[test]
    fn each_setup_owner_round_trips() {
        for b in SetupBy::ALL {
            assert_eq!(SetupBy::parse(b.as_str()), Some(b));
        }
        assert_eq!(SetupBy::parse("contact"), None);
    }

    #[test]
    fn each_goal_state_has_its_own_words() {
        for g in GoalState::ALL {
            assert_eq!(GoalState::parse(g.as_str()), Some(g));
            assert_eq!(g.words().to_lowercase(), g.as_str().replace('_', " "));
        }
        assert_eq!(GoalState::WaitingOnCi.words(), "waiting on CI");
    }
}
