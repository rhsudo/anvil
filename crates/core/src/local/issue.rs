//! An issue's life in the ledger (goals/workflow-in-app): its type, its state, and which changes of state are
//! allowed. A close needs evidence and a park a reason; everything else in Anvil reads these fixed values, never a
//! display name.

/// What an issue is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Bug,
    Idea,
    Correction,
    Work,
}

impl Type {
    pub const ALL: [Type; 4] = [Type::Bug, Type::Idea, Type::Correction, Type::Work];

    pub fn as_str(self) -> &'static str {
        match self {
            Type::Bug => "bug",
            Type::Idea => "idea",
            Type::Correction => "correction",
            Type::Work => "work",
        }
    }

    pub fn parse(s: &str) -> Option<Type> {
        Type::ALL.into_iter().find(|t| t.as_str() == s)
    }
}

/// Where an issue is. A proposal (drafted or approved) has none yet; Save makes it open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    InProgress,
    Closed,
    Parked,
}

impl State {
    pub const ALL: [State; 4] = [State::Open, State::InProgress, State::Closed, State::Parked];

    pub fn as_str(self) -> &'static str {
        match self {
            State::Open => "open",
            State::InProgress => "in_progress",
            State::Closed => "closed",
            State::Parked => "parked",
        }
    }

    pub fn parse(s: &str) -> Option<State> {
        State::ALL.into_iter().find(|t| t.as_str() == s)
    }

    /// The words for a message: "in progress", not "in_progress".
    pub fn words(self) -> &'static str {
        match self {
            State::InProgress => "in progress",
            s => s.as_str(),
        }
    }
}

/// How soon an issue matters. Text from the wire, the database or a host is parsed once, here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Urgent,
    High,
    Medium,
    Low,
}

impl Priority {
    pub const ALL: [Priority; 4] = [
        Priority::Urgent,
        Priority::High,
        Priority::Medium,
        Priority::Low,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Urgent => "urgent",
            Priority::High => "high",
            Priority::Medium => "medium",
            Priority::Low => "low",
        }
    }

    /// Trimmed, in any case: "High " is `High`.
    pub fn parse(s: &str) -> Option<Priority> {
        let s = s.trim();
        Priority::ALL
            .into_iter()
            .find(|p| p.as_str().eq_ignore_ascii_case(s))
    }
}

/// What a close rests on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Evidence {
    /// The reader's own words.
    Note(String),
    /// A pull request, by its url.
    Pr(String),
    /// A plan step whose verify command passed, by its id.
    Verify(String),
    /// A commit on a repository's default branch, by its url.
    Commit(String),
}

impl Evidence {
    pub fn kind(&self) -> &'static str {
        match self {
            Evidence::Note(_) => "note",
            Evidence::Pr(_) => "pr",
            Evidence::Verify(_) => "verify",
            Evidence::Commit(_) => "commit",
        }
    }

    /// The text or reference it carries.
    pub fn text(&self) -> &str {
        match self {
            Evidence::Note(s) | Evidence::Pr(s) | Evidence::Verify(s) | Evidence::Commit(s) => s,
        }
    }
}

/// Whether `from` may become `to`. A close needs evidence that says something; a park needs a reason. The error is
/// the reader's message.
pub fn transition(
    from: State,
    to: State,
    reason: &str,
    evidence: Option<&Evidence>,
) -> Result<(), String> {
    use State::*;
    if from == to {
        return Err(format!("The issue is already {}.", to.words()));
    }
    let allowed = match to {
        Open => true,
        InProgress => from == Open,
        Closed | Parked => matches!(from, Open | InProgress),
    };
    if !allowed {
        return Err(format!(
            "An issue can't go from {} to {}.",
            from.words(),
            to.words()
        ));
    }
    match to {
        Closed if evidence.is_none_or(|e| e.text().trim().is_empty()) => {
            Err("Closing needs evidence: a note, or the pull request that fixed it.".into())
        }
        Parked if reason.trim().is_empty() => Err("Parking needs a reason.".into()),
        _ => Ok(()),
    }
}

/// The issue keys a commit or PR title names in parentheses: `(ANVI-130)`, `(ANVI-130, ANVI-136)`. A key outside
/// parentheses, or a group holding anything else (`(#121)`, `(see ANVI-1)`), names none. A revert names none: it undoes
/// the work it quotes.
pub fn title_keys(title: &str) -> Vec<String> {
    if title.starts_with("Revert ") {
        return vec![];
    }
    let key = |s: &str| {
        let (project, n) = s.split_once('-').unwrap_or_default();
        project.starts_with(|c: char| c.is_ascii_uppercase())
            && project
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
    };
    let mut keys: Vec<String> = vec![];
    for group in title
        .split('(')
        .skip(1)
        .filter_map(|g| g.split_once(')').map(|(g, _)| g))
    {
        let parts: Vec<&str> = group.split(',').map(str::trim).collect();
        if parts.iter().all(|p| key(p)) {
            for p in parts {
                if !keys.iter().any(|k| k == p) {
                    keys.push(p.to_owned());
                }
            }
        }
    }
    keys
}

/// The PR a squash merge's title names last, `(#121)`.
pub fn title_pr(title: &str) -> Option<u64> {
    title
        .split("(#")
        .skip(1)
        .filter_map(|g| g.split_once(')')?.0.parse().ok())
        .last()
}
