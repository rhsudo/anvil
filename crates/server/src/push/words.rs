//! The words of every notification, in one place. They name the thing and what it waits for, never what a message or a
//! file says: a notification is read on a locked screen.

use crate::local::proposals::ProposalKind;
use crate::local::waits::{InboxItem, Kind};

/// The longest name shown.
const LONGEST: usize = 80;

/// One line, cut.
fn line(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(LONGEST) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text,
    }
}

/// An issue or a goal: "ANVIL-445 Its title".
pub(super) fn named(key: &str, title: &str) -> String {
    line(&format!("{key} {title}"))
}

pub(super) const DONE: &str = "Its goal is finished";

/// What the test button sends.
pub(super) const TEST: (&str, &str) = ("Anvil", "Notifications reach this browser");

/// What waits, in a sentence; `named` says of what.
pub(super) fn sentence(item: &InboxItem) -> String {
    let about = line(&item.about);
    match &item.kind {
        Kind::Message if about.is_empty() => "A message waits for your answer".into(),
        Kind::Message => format!("“{about}” waits for your answer"),
        Kind::Question if about.is_empty() => "A question waits for your answer".into(),
        Kind::Question => format!("A question waits for your answer: “{about}”"),
        Kind::Merge(Some(pr)) => format!("Pull request #{pr} is ready to merge"),
        Kind::Merge(None) => "Its branch is ready to merge".into(),
        Kind::Proposal(kind) => match kind {
            Some(ProposalKind::Issue) => "A new issue waits for you",
            Some(ProposalKind::Interview) => "Its interview waits for you",
            Some(ProposalKind::Facts) => "Its facts wait for you",
            Some(ProposalKind::Plan) => "A plan waits for you",
            Some(ProposalKind::Draft) => "A group's plan waits for you",
            Some(ProposalKind::Verify) => "A step's changed check waits for you",
            None => "A proposal waits for you",
        }
        .into(),
        Kind::Step(id) => format!("Step {id} waits for you to check it"),
        Kind::PrChecks { pr } => format!("Checks failed on pull request {pr}"),
        Kind::MainChecks { target, sha } => {
            let sha: String = sha.chars().take(7).collect();
            format!("Checks failed on {} at {sha}", line(target))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::waits::sample;

    #[test]
    fn every_kind_reads_its_own_way_and_quotes_nothing() {
        let mut kinds = vec![
            Kind::Message,
            Kind::Question,
            Kind::Merge(Some(12)),
            Kind::Merge(None),
            Kind::Proposal(None),
            Kind::Step("2.3".into()),
            Kind::PrChecks { pr: "#12".into() },
            Kind::MainChecks {
                target: "main".into(),
                sha: "1a2b3c4d5e6f".into(),
            },
        ];
        kinds.extend(ProposalKind::ALL.map(|k| Kind::Proposal(Some(k))));
        let said: Vec<String> = kinds.iter().map(|k| sentence(&sample(k.clone()))).collect();
        for (i, s) in said.iter().enumerate() {
            // `sample` fills every text of a row but its subject with this.
            assert!(!s.contains("SECRET"), "{s}");
            assert!(!said[..i].contains(s), "{s}");
        }
        assert_eq!(said[7], "Checks failed on main at 1a2b3c4");
    }

    #[test]
    fn a_name_is_one_short_line() {
        let long = "word \n".repeat(60);
        let name = named("ANVIL-1", &long);
        assert!(name.starts_with("ANVIL-1 word word") && name.ends_with('…'));
        assert!(!name.contains('\n') && name.chars().count() <= LONGEST + 1);
        assert_eq!(named("", "é"), "é");
    }
}
