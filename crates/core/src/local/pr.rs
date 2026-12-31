//! Local PRs (issue ea8ea532, "The Local forge"): a head branch and a base branch in a repository, recorded in Anvil's
//! database and merged locally. Their state, and the gates a merge must pass.

use crate::local::checks::HeadChecks;
use crate::pr::actions::wip_title;
use crate::pr::review_write::ReviewEvent;

/// Where a Local PR stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalPrState {
    Open,
    Merged,
    Closed,
}

impl LocalPrState {
    pub const ALL: [Self; 3] = [Self::Open, Self::Merged, Self::Closed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

/// Who merged a Local PR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergedBy {
    Reader,
    /// The point of contact, with "merges PRs" on: it stood in for the reader's approval.
    Contact,
}

impl MergedBy {
    pub const ALL: [Self; 2] = [Self::Reader, Self::Contact];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reader => "reader",
            Self::Contact => "contact",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    /// The merger, as the PR page and its history name it.
    pub fn says(self) -> &'static str {
        match self {
            Self::Reader => "you",
            Self::Contact => "the point of contact (merges PRs, without your approval)",
        }
    }
}

/// One gate a Local PR's merge passes, in the order `gates` checks them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateKind {
    Open,
    NotWip,
    Approved,
    Findings,
    Checks,
}

/// A gate and what it says: why it holds the merge, or that it lets it through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gate {
    pub kind: GateKind,
    pub passed: bool,
    pub says: String,
}

/// What the gates read.
#[derive(Clone, Debug)]
pub struct GateInput<'a> {
    pub state: LocalPrState,
    pub title: &'a str,
    /// The reader's reviews, oldest first, each with the head it was written on.
    pub reviews: &'a [(ReviewEvent, String)],
    pub head_sha: &'a str,
    /// An important review finding of a goal on this head waits for a verdict.
    pub unanswered: bool,
    /// The checks at the head.
    pub checks: HeadChecks,
    /// The point of contact merges, with "merges PRs" on: it stands in for the reader's approval, and only that.
    pub contact_merges: bool,
}

/// The reader's standing decision at `head`: their last review that isn't a comment. An approval of another head is no
/// decision; a request for changes stands until the next one.
pub fn decision_at(reviews: &[(ReviewEvent, String)], head: &str) -> Option<ReviewEvent> {
    reviews
        .iter()
        .rev()
        .find(|(e, _)| *e != ReviewEvent::Comment)
        .filter(|(e, at)| *e != ReviewEvent::Approve || at == head)
        .map(|(e, _)| *e)
}

/// The reader's standing decision approves `head`.
pub fn approved_at(reviews: &[(ReviewEvent, String)], head: &str) -> bool {
    decision_at(reviews, head) == Some(ReviewEvent::Approve)
}

/// Every gate, in order: open, not WIP, approved at the head, no unanswered finding, checks. "No checks ran" does not
/// hold the merge.
pub fn gates(i: &GateInput) -> Vec<Gate> {
    let gate = |kind, passed: bool, yes: &str, no: String| Gate {
        kind,
        passed,
        says: if passed { yes.to_owned() } else { no },
    };
    let (checks_pass, checks_say) = match &i.checks {
        HeadChecks::NoWorkflows => (true, "No checks ran".to_owned()),
        HeadChecks::Passed => (true, "Checks passed at the head".to_owned()),
        HeadChecks::NotRun => (false, "checks have not run at the head".to_owned()),
        HeadChecks::Running => (false, "checks are still running at the head".to_owned()),
        HeadChecks::Failed => (false, "checks failed at the head".to_owned()),
        HeadChecks::Stopped => (false, "checks were stopped at the head".to_owned()),
        HeadChecks::Empty => (false, "the checks at the head ran no job".to_owned()),
        HeadChecks::Unsupported(label) => (
            false,
            format!("a job needs runs-on {label}, which has no image here"),
        ),
    };
    vec![
        gate(
            GateKind::Open,
            i.state == LocalPrState::Open,
            "Open",
            format!("the PR is {}", i.state.as_str()),
        ),
        gate(
            GateKind::NotWip,
            wip_title(i.title, false) == i.title,
            "Not WIP",
            "the PR is WIP".into(),
        ),
        gate(
            GateKind::Approved,
            i.contact_merges || approved_at(i.reviews, i.head_sha),
            if i.contact_merges {
                "Merges PRs stands in for your approval"
            } else {
                "Approved at the head"
            },
            "it needs your approval at its current head".into(),
        ),
        gate(
            GateKind::Findings,
            !i.unanswered,
            "No unanswered findings",
            "an important review finding has no verdict yet".into(),
        ),
        Gate {
            kind: GateKind::Checks,
            passed: checks_pass,
            says: checks_say,
        },
    ]
}

/// The first gate that holds the merge, in words: "Not merged: …".
pub fn refusal(gates: &[Gate]) -> Option<String> {
    gates
        .iter()
        .find(|g| !g.passed)
        .map(|g| format!("Not merged: {}.", g.says))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(reviews: &'a [(ReviewEvent, String)]) -> GateInput<'a> {
        GateInput {
            state: LocalPrState::Open,
            title: "Feature",
            reviews,
            head_sha: "h2",
            unanswered: false,
            checks: HeadChecks::NoWorkflows,
            contact_merges: false,
        }
    }

    fn approved() -> Vec<(ReviewEvent, String)> {
        vec![(ReviewEvent::Approve, "h2".into())]
    }

    fn held(i: &GateInput) -> Vec<GateKind> {
        gates(i)
            .into_iter()
            .filter(|g| !g.passed)
            .map(|g| g.kind)
            .collect()
    }

    #[test]
    fn all_pass_and_no_checks_ran_does_not_hold() {
        let r = approved();
        let g = gates(&input(&r));
        assert!(g.iter().all(|g| g.passed));
        assert_eq!(g.last().unwrap().says, "No checks ran");
        assert_eq!(refusal(&g), None);
        let order: Vec<GateKind> = g.iter().map(|g| g.kind).collect();
        assert_eq!(
            order,
            [
                GateKind::Open,
                GateKind::NotWip,
                GateKind::Approved,
                GateKind::Findings,
                GateKind::Checks
            ]
        );
    }

    #[test]
    fn open_gate() {
        let r = approved();
        for s in [LocalPrState::Closed, LocalPrState::Merged] {
            let i = GateInput {
                state: s,
                ..input(&r)
            };
            assert_eq!(held(&i), [GateKind::Open]);
        }
        let i = GateInput {
            state: LocalPrState::Closed,
            ..input(&r)
        };
        assert_eq!(
            refusal(&gates(&i)).unwrap(),
            "Not merged: the PR is closed."
        );
    }

    #[test]
    fn wip_gate() {
        let r = approved();
        for t in ["WIP: Feature", "[wip] Feature"] {
            let i = GateInput {
                title: t,
                ..input(&r)
            };
            assert_eq!(held(&i), [GateKind::NotWip], "{t}");
        }
    }

    #[test]
    fn approval_gate_wants_the_last_verdict_to_approve_the_current_head() {
        let none: Vec<(ReviewEvent, String)> = vec![];
        assert_eq!(held(&input(&none)), [GateKind::Approved]);
        let old = vec![(ReviewEvent::Approve, "h1".into())];
        assert_eq!(held(&input(&old)), [GateKind::Approved]);
        let undone = vec![
            (ReviewEvent::Approve, "h2".into()),
            (ReviewEvent::RequestChanges, "h2".into()),
        ];
        assert_eq!(held(&input(&undone)), [GateKind::Approved]);
        let comment_after = vec![
            (ReviewEvent::Approve, "h2".into()),
            (ReviewEvent::Comment, "h2".into()),
        ];
        assert!(held(&input(&comment_after)).is_empty());
    }

    /// The decision at `h2` after `review`, and after a comment on top of it.
    fn decided(review: (ReviewEvent, &str)) -> [Option<ReviewEvent>; 2] {
        let mut reviews = vec![(review.0, review.1.to_owned())];
        let alone = decision_at(&reviews, "h2");
        reviews.push((ReviewEvent::Comment, "h2".into()));
        [alone, decision_at(&reviews, "h2")]
    }

    #[test]
    fn decision_at_the_approved_head_approves() {
        let approve = Some(ReviewEvent::Approve);
        assert_eq!(decided((ReviewEvent::Approve, "h2")), [approve; 2]);
    }

    #[test]
    fn decision_at_a_head_after_the_approved_one_is_none() {
        assert_eq!(decided((ReviewEvent::Approve, "h1")), [None; 2]);
        assert_eq!(decision_at(&[], "h2"), None);
    }

    #[test]
    fn decision_at_a_later_head_keeps_the_changes_requested() {
        let changes = Some(ReviewEvent::RequestChanges);
        assert_eq!(decided((ReviewEvent::RequestChanges, "h1")), [changes; 2]);
    }

    #[test]
    fn contact_merges_waives_only_the_approval() {
        let none: Vec<(ReviewEvent, String)> = vec![];
        let i = GateInput {
            contact_merges: true,
            ..input(&none)
        };
        assert!(held(&i).is_empty());
        let i = GateInput {
            contact_merges: true,
            title: "WIP: x",
            unanswered: true,
            state: LocalPrState::Closed,
            checks: HeadChecks::Failed,
            ..input(&none)
        };
        assert_eq!(
            held(&i),
            [
                GateKind::Open,
                GateKind::NotWip,
                GateKind::Findings,
                GateKind::Checks
            ]
        );
    }

    #[test]
    fn findings_gate() {
        let r = approved();
        let i = GateInput {
            unanswered: true,
            ..input(&r)
        };
        assert_eq!(held(&i), [GateKind::Findings]);
    }

    #[test]
    fn checks_gate() {
        let r = approved();
        for (c, hold) in [
            (HeadChecks::Passed, false),
            (HeadChecks::NoWorkflows, false),
            (HeadChecks::NotRun, true),
            (HeadChecks::Running, true),
            (HeadChecks::Failed, true),
            (HeadChecks::Stopped, true),
            (HeadChecks::Empty, true),
            (HeadChecks::Unsupported("x".into()), true),
        ] {
            let i = GateInput {
                checks: c.clone(),
                ..input(&r)
            };
            assert_eq!(held(&i).contains(&GateKind::Checks), hold, "{c:?}");
        }
    }

    #[test]
    fn the_first_held_gate_is_the_refusal() {
        let none: Vec<(ReviewEvent, String)> = vec![];
        let i = GateInput {
            title: "WIP: x",
            unanswered: true,
            ..input(&none)
        };
        assert_eq!(refusal(&gates(&i)).unwrap(), "Not merged: the PR is WIP.");
    }

    #[test]
    fn state_round_trips() {
        for s in LocalPrState::ALL {
            assert_eq!(LocalPrState::parse(s.as_str()), Some(s));
        }
        for m in MergedBy::ALL {
            assert_eq!(MergedBy::parse(m.as_str()), Some(m));
        }
        assert_eq!(LocalPrState::parse("Open"), None);
    }
}
