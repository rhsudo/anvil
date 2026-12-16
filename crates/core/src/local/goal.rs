//! A goal's progress, as the goals table stores it.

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

#[cfg(test)]
mod tests {
    use super::*;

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
