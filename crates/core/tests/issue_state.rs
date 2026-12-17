use anvil_core::local::issue::{Evidence, Priority, State, Type, title_keys, title_pr, transition};

fn note(s: &str) -> Evidence {
    Evidence::Note(s.into())
}

#[test]
fn types_and_states_read_only_their_fixed_names() {
    for t in Type::ALL {
        assert_eq!(Type::parse(t.as_str()), Some(t));
    }
    for s in State::ALL {
        assert_eq!(State::parse(s.as_str()), Some(s));
    }
    assert_eq!(Type::parse("Bug"), None);
    assert_eq!(State::parse("in progress"), None);
}

#[test]
fn work_moves_forward_and_can_be_reopened() {
    use State::*;
    assert_eq!(transition(Open, InProgress, "", None), Ok(()));
    assert_eq!(
        transition(InProgress, Closed, "", Some(&note("fixed in #3"))),
        Ok(())
    );
    assert_eq!(
        transition(
            Open,
            Closed,
            "",
            Some(&Evidence::Pr("https://f/x/pulls/3".into()))
        ),
        Ok(())
    );
    assert_eq!(transition(Open, Parked, "not now", None), Ok(()));
    assert_eq!(transition(InProgress, Parked, "blocked", None), Ok(()));
    for from in [InProgress, Closed, Parked] {
        assert_eq!(transition(from, Open, "", None), Ok(()), "{from:?}");
    }
}

#[test]
fn a_close_needs_evidence_and_a_park_a_reason() {
    use State::*;
    for evidence in [None, Some(note("")), Some(note("  "))] {
        let err = transition(Open, Closed, "", evidence.as_ref()).unwrap_err();
        assert!(err.contains("evidence"), "{err}");
    }
    assert_eq!(
        transition(Open, Parked, " ", None),
        Err("Parking needs a reason.".into())
    );
}

#[test]
fn a_closed_or_parked_issue_only_reopens() {
    use State::*;
    for from in [Closed, Parked] {
        for to in [InProgress, Closed, Parked] {
            if from == to {
                continue;
            }
            assert!(
                transition(from, to, "why", Some(&note("n"))).is_err(),
                "{from:?} → {to:?}"
            );
        }
    }
    assert_eq!(
        transition(Open, Open, "", None),
        Err("The issue is already open.".into())
    );
    assert!(transition(InProgress, InProgress, "", None).is_err());
}

#[test]
fn title_keys_single_several_bare_pr_and_mixed() {
    assert_eq!(title_keys("Sign in (ANVI-130)"), ["ANVI-130"]);
    assert_eq!(
        title_keys("Fix both (ANVI-130, ANVI-136)"),
        ["ANVI-130", "ANVI-136"]
    );
    assert!(title_keys("ANVI-130 bare").is_empty());
    assert!(title_keys("Squashed (#121)").is_empty());
    assert!(title_keys("Mixed (see ANVI-1) (ANVI-1, #2) (anvi-3)").is_empty());
    assert_eq!(
        title_keys("Sign in (ANVI-130) (#121) (ANVI-130)"),
        ["ANVI-130"]
    );
    assert_eq!(title_keys("Two (A1-2) and (B-3)"), ["A1-2", "B-3"]);
}

#[test]
fn title_keys_pr_is_the_last_hash_group() {
    assert_eq!(title_pr("Sign in (ANVI-130) (#121)"), Some(121));
    assert_eq!(title_pr("Revert \"x (#3)\" (#9)"), Some(9));
    assert_eq!(title_pr("No PR (ANVI-130) #4 (#x)"), None);
}

#[test]
fn title_keys_none_for_a_revert() {
    assert!(title_keys("Revert \"Sign in (ANVI-130) (#121)\" (#122)").is_empty());
    assert!(title_keys("Revert \"Sign in (ANVI-130)\"").is_empty());
}

#[test]
fn priority_parses_once() {
    for p in Priority::ALL {
        assert_eq!(Priority::parse(p.as_str()), Some(p));
    }
    assert_eq!(Priority::parse(" High "), Some(Priority::High));
    assert_eq!(Priority::parse("URGENT"), Some(Priority::Urgent));
    assert_eq!(Priority::parse(""), None);
    assert_eq!(Priority::parse("soon"), None);
}
