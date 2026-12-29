//! What the Inbox shows, as one typed list: the Inbox's rows for `inbox_read`, what waited since the reader left, and
//! what a notification can be about (`crate::push`).

use std::collections::HashMap;

use sha2::{Digest, Sha256};

use crate::local::inbox::Author;
use crate::local::mcp::keyed;
use crate::local::proposals::{ProposalKind, readers_alone};
use crate::proto::anvil::v1::{
    InboxCi, InboxStep, InboxThread, Proposal, TerminalSession, WatchInboxResponse,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Message,
    /// A session's question is open.
    Question,
    /// The goal's pull request of this number is ready to merge; `None` is its branch, without one.
    Merge(Option<i64>),
    Proposal(Option<ProposalKind>),
    /// A manual step, by its id.
    Step(String),
    /// Red checks on a pull request.
    PrChecks {
        pr: String,
    },
    /// Red checks on the default branch, or on a workflow a schedule runs there.
    MainChecks {
        target: String,
        sha: String,
    },
}

impl Kind {
    /// As agents read it.
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Message | Kind::Question | Kind::Merge(_) => "thread",
            Kind::Proposal(Some(ProposalKind::Issue)) => "issue proposal",
            Kind::Proposal(Some(ProposalKind::Interview)) => "interview",
            Kind::Proposal(Some(ProposalKind::Facts)) => "facts proposal",
            Kind::Proposal(Some(ProposalKind::Plan | ProposalKind::Draft)) => "plan proposal",
            Kind::Proposal(Some(ProposalKind::Verify)) => "verify correction",
            Kind::Proposal(None) => "proposal",
            Kind::Step(_) => "manual step",
            Kind::PrChecks { .. } | Kind::MainChecks { .. } => "red CI",
        }
    }
}

/// One row of the inbox: what the Inbox page shows, never a body, a key or a token.
pub(crate) struct InboxItem {
    pub repo: String,
    pub kind: Kind,
    /// Its issue, PR or goal.
    pub subject: String,
    pub what: String,
    pub at: String,
    pub waits: String,
    /// It counts in the reader's badge.
    pub waiting: bool,
    /// Its title for the reader, without ids.
    pub title: String,
    /// A thread's subject; empty when its writer gave none and it is the message's own first line.
    pub about: String,
    /// The Inbox page's query that opens it, not encoded (`link` is).
    pub open: String,
    /// The same for as long as it is the same thing waiting, a restart included.
    pub id: String,
    /// The goal and the issue it is about; empty for none.
    pub goal: String,
    pub issue: String,
    /// The session that asks; empty for Anvil.
    pub session: String,
    /// Only the reader may answer it, never the point of contact.
    pub readers: bool,
    /// Red checks' pull request or run.
    pub url: String,
}

impl InboxItem {
    /// Its place in Anvil: a path, encoded.
    pub fn link(&self) -> String {
        let (key, value) = self.open.split_once('=').unwrap_or((&self.open, ""));
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair(key, value)
            .finish();
        format!("/inbox?{query}")
    }
}

/// Every row of the inbox, by repository: open threads, proposals waiting for the reader, manual steps asked of
/// them and red CI cards, oldest first. A proposal's repository is its session's.
pub(crate) fn inbox_items(
    inbox: &WatchInboxResponse,
    proposals: &[Proposal],
    sessions: &[TerminalSession],
    keys: &HashMap<String, String>,
) -> Vec<InboxItem> {
    let proposed = proposals.iter().filter_map(|p| {
        let s = sessions.iter().find(|s| s.id == p.session_id)?;
        Some(proposal(p, s, keys))
    });
    let open = inbox.threads.iter().filter(|t| !t.closed);
    let mut items: Vec<_> = open.map(thread).chain(proposed).collect();
    items.extend(inbox.steps.iter().map(step));
    items.extend(inbox.ci.iter().map(ci));
    items.sort_by(|a, b| a.at.cmp(&b.at));
    items
}

fn thread(t: &InboxThread) -> InboxItem {
    let goal = t.messages.iter().find(|m| !m.goal_id.is_empty());
    let last = t.messages.last();
    let by = last.map_or(String::new(), |m| match m.author.as_str() {
        "reader" => "the reader".to_owned(),
        _ => m.sender.clone(),
    });
    let reader = |a: &str| Author::parse(a) == Some(Author::Reader);
    let since = t.messages.rsplit(|m| reader(&m.author)).next();
    let since = since.unwrap_or_default();
    // What it has waited on since: the first that asks something, or an older question still open.
    let open = |q: &crate::proto::anvil::v1::InboxQuestion| q.answer.is_empty();
    let asked = since.iter().find(|m| !m.info).or_else(|| {
        let mut all = t.messages.iter();
        all.find(|m| m.held || m.questions.iter().any(open))
    });
    let anvils = asked.is_some_and(|m| Author::parse(&m.author) == Some(Author::Anvil));
    let kind = match t.merge_pr {
        _ if t.messages.iter().any(|m| m.questions.iter().any(open)) => Kind::Question,
        Some(pr) if anvils => Kind::Merge((pr > 0).then_some(pr)),
        _ => Kind::Message,
    };
    InboxItem {
        repo: t.repo.clone(),
        kind,
        subject: goal.map_or("no goal".to_owned(), |m| {
            format!("goal {} ({})", m.goal_title, m.goal_id)
        }),
        what: format!(
            "{} · {} · {} messages · last: {by}",
            t.id,
            t.subject,
            t.messages.len()
        ),
        at: last.map_or(t.updated_at.clone(), |m| m.at.clone()),
        waits: match t.waiting {
            true => "the reader's reply".to_owned(),
            false if last.is_some_and(|m| m.info) => {
                "no one: the last message asks nothing".to_owned()
            }
            false => "no one: the reader wrote last".to_owned(),
        },
        waiting: t.waiting,
        title: t.subject.clone(),
        about: match t.messages.first() {
            Some(m) if m.body.trim().starts_with(&t.subject) => String::new(),
            _ => t.subject.clone(),
        },
        open: format!("thread={}", t.id),
        id: format!("thread {} {}", t.id, asked.map_or("", |m| &m.id)),
        goal: match t.goal_id.is_empty() {
            true => goal.map_or(String::new(), |m| m.goal_id.clone()),
            false => t.goal_id.clone(),
        },
        issue: String::new(),
        session: since
            .iter()
            .rfind(|m| !m.info)
            .or(asked)
            .map_or(String::new(), |m| m.session_id.clone()),
        // A held message waits for their OK.
        readers: t.messages.iter().any(|m| m.held),
        url: String::new(),
    }
}

fn proposal(p: &Proposal, s: &TerminalSession, keys: &HashMap<String, String>) -> InboxItem {
    let kind = ProposalKind::of(p);
    let subject = match kind {
        Some(ProposalKind::Issue) | None => format!("issue {}", keyed(&p.issue_id, keys)),
        Some(_) => format!("goal {}", p.goal_id),
    };
    let from = match s.title.is_empty() {
        true => s.id.clone(),
        false => s.title.clone(),
    };
    // shortcut: a proposal sent back and proposed again word for word is the same thing, until proposals keep an id.
    let mut said = Sha256::new();
    for part in [&p.title, &p.body, &p.json] {
        said.update((part.len() as u64).to_be_bytes());
        said.update(part);
    }
    let said: String = said.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    InboxItem {
        repo: s.repo.clone(),
        kind: Kind::Proposal(kind),
        subject,
        what: format!("{} (from {from}, session {})", p.title, p.session_id),
        at: p.at.clone(),
        waits: "the reader's decision on the Inbox page".to_owned(),
        waiting: true,
        title: p.title.clone(),
        about: String::new(),
        open: format!("proposal={}", p.session_id),
        id: format!("proposal {} {} {said}", p.session_id, p.kind),
        goal: p.goal_id.clone(),
        issue: p.issue_id.clone(),
        session: p.session_id.clone(),
        readers: readers_alone(p),
        url: String::new(),
    }
}

fn step(st: &InboxStep) -> InboxItem {
    InboxItem {
        repo: st.repo.clone(),
        kind: Kind::Step(st.step_id.clone()),
        subject: format!("goal {} ({})", st.goal_title, st.goal_id),
        what: format!("step {} of group {}: {}", st.step_id, st.group_n, st.text),
        at: st.at.clone(),
        waits: "the reader to check it and tick it".to_owned(),
        waiting: true,
        title: st.text.clone(),
        about: String::new(),
        open: format!("step={} {}", st.goal_id, st.step_id),
        id: format!("step {} {} {}", st.goal_id, st.step_id, st.at),
        goal: st.goal_id.clone(),
        issue: String::new(),
        session: st.session_id.clone(),
        readers: false,
        url: String::new(),
    }
}

fn ci(c: &InboxCi) -> InboxItem {
    let pr = c.target.starts_with('#');
    let checks: Vec<&str> = c.failures.iter().map(|f| f.check.as_str()).collect();
    InboxItem {
        repo: c.repo.clone(),
        kind: match pr {
            true => Kind::PrChecks {
                pr: c.target.clone(),
            },
            false => Kind::MainChecks {
                target: c.target.clone(),
                sha: c.sha.clone(),
            },
        },
        subject: match pr {
            true => format!("PR {} ({})", c.target, c.url),
            false => format!("branch {} ({})", c.target, c.url),
        },
        what: format!("{} failing: {}", c.failures.len(), checks.join(", ")),
        at: c.at.clone(),
        waits: match c.rerun {
            true => "a Rerun: every failure is a known flake".to_owned(),
            false => "a fix".to_owned(),
        },
        waiting: true,
        title: format!("CI on {}", c.target),
        about: String::new(),
        open: format!("ci={}", c.id),
        id: format!("ci {} {}", c.id, c.sha),
        goal: String::new(),
        issue: String::new(),
        session: String::new(),
        readers: false,
        url: c.url.clone(),
    }
}

/// A row of this kind that says SECRET wherever a message's or a file's words could be.
#[cfg(test)]
pub(crate) fn sample(kind: Kind) -> InboxItem {
    let secret = || "SECRET".to_owned();
    InboxItem {
        repo: "/r".into(),
        kind,
        subject: secret(),
        what: secret(),
        at: String::new(),
        waits: secret(),
        waiting: true,
        title: secret(),
        about: String::new(),
        open: "thread=t".into(),
        id: "i".into(),
        goal: String::new(),
        issue: String::new(),
        session: String::new(),
        readers: false,
        url: secret(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::anvil::v1::{InboxMessage, InboxQuestion};

    fn says(id: &str, author: Author) -> InboxMessage {
        InboxMessage {
            id: id.into(),
            author: author.as_str().into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_thread_is_the_same_wait_until_the_reader_writes() {
        let mut t = InboxThread {
            id: "t".into(),
            messages: vec![says("m1", Author::Session)],
            ..Default::default()
        };
        let first = thread(&t);
        assert_eq!(first.kind, Kind::Message);
        t.messages.push(says("m2", Author::Session));
        assert_eq!(thread(&t).id, first.id);
        t.messages.push(says("m3", Author::Reader));
        t.messages.push(says("m4", Author::Session));
        assert_eq!(thread(&t).id, "thread t m4");
    }

    #[test]
    fn a_question_and_a_merge_are_told_from_a_message() {
        let mut t = InboxThread {
            id: "t".into(),
            merge_pr: Some(12),
            messages: vec![says("m1", Author::Anvil)],
            ..Default::default()
        };
        assert_eq!(thread(&t).kind, Kind::Merge(Some(12)));
        t.merge_pr = Some(0);
        assert_eq!(thread(&t).kind, Kind::Merge(None));
        t.messages.push(says("m2", Author::Reader));
        t.messages.push(says("m3", Author::Session));
        assert_eq!(thread(&t).kind, Kind::Message);
        // An open question waits even when the reader wrote after it.
        t.messages[2].questions = vec![InboxQuestion::default()];
        t.messages.push(says("m4", Author::Reader));
        assert_eq!(thread(&t).kind, Kind::Question);
        assert_eq!(thread(&t).id, "thread t m3");
    }

    #[test]
    fn a_link_is_encoded() {
        let c = InboxCi {
            id: "o/r:main (browser.yml)".into(),
            target: "main (browser.yml)".into(),
            ..Default::default()
        };
        assert_eq!(ci(&c).link(), "/inbox?ci=o%2Fr%3Amain+%28browser.yml%29");
    }
}
