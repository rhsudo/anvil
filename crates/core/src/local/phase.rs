//! A goal's row of phases: where it is, whose turn it is and how each finished phase ended. Decided once, here, from what
//! the goals actor read; the goal page, the board's card and `goal_status` all show these words.

/// One card of the row, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Interview,
    Facts,
    Plan,
    Council,
    Approval,
    Build,
    Checks,
    Merge,
    Done,
}

impl Phase {
    pub const ALL: [Phase; 9] = [
        Phase::Interview,
        Phase::Facts,
        Phase::Plan,
        Phase::Council,
        Phase::Approval,
        Phase::Build,
        Phase::Checks,
        Phase::Merge,
        Phase::Done,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Phase::Interview => "Interview",
            Phase::Facts => "Facts",
            Phase::Plan => "Plan",
            Phase::Council => "Council",
            Phase::Approval => "Your approval",
            Phase::Build => "Build",
            Phase::Checks => "Checks",
            Phase::Merge => "Merge",
            Phase::Done => "Done",
        }
    }

    /// What starts it, while it is still to come.
    fn starts(self) -> &'static str {
        match self {
            Phase::Interview => "First",
            Phase::Facts => "After the interview",
            Phase::Plan => "Once the facts are accepted",
            Phase::Council => "Once the plan is written",
            Phase::Approval => "Once the council has read the plan",
            Phase::Build => "Once you approve the plan",
            Phase::Checks => "Once it is built",
            Phase::Merge => "Once its checks pass",
            Phase::Done => "Once it is merged",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseState {
    Done,
    /// An agent, CI or the queue works on it: nothing for the reader to do.
    Current,
    /// It waits on the reader.
    YourTurn,
    /// It stopped, or ended without what it was for.
    Stopped,
    ToCome,
}

/// Where a card leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum To {
    Session(String),
    Thread(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub phase: Phase,
    pub state: PhaseState,
    /// Where the goal is: one card of the row at most.
    pub current: bool,
    pub line: String,
    pub to: Option<To>,
    /// The url of the pull request the line names.
    pub pr: Option<String>,
}

/// An agent's session, as far as the row tells its states apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    /// Running, at rest or waiting for its turn.
    Live,
    Paused,
    Crashing,
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Interview,
    Facts,
    Council,
    Plan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    Approved,
    Denied,
    /// "Talk it through".
    Talked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Council {
    /// It reads the plan now.
    Reads,
    /// Its turn on its model hasn't come.
    Waits,
    Paused,
    /// Over without a report: stopped, crashing or never started.
    Silent,
    /// Its challenges, and how many the session hasn't answered.
    Reported {
        challenges: usize,
        open: usize,
    },
}

/// A goal's setup. A one-shot has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setup {
    /// The latest proposal or council, and what the reader said of it (`None`: not decided, or a council).
    pub latest: Option<(Stage, Option<Said>)>,
    /// A card of it waits for the reader.
    pub card: bool,
    /// The interview's questions; 0 when it had none.
    pub questions: usize,
    /// The facts the reader accepted.
    pub facts: usize,
    /// The latest plan's groups.
    pub groups: usize,
    pub council: Option<Council>,
    pub council_session: String,
    /// The session that sets it up, and its state; `None` when no one session does yet.
    pub session: Option<(String, Session)>,
}

/// What a running group waits for besides its session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decides {
    Plan,
    Verify,
    /// To check and tick this step.
    Step(String),
}

/// Whose answer it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Reader,
    Contact,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Work {
    /// Nothing started; `queued`: the work queue holds it.
    NotStarted { queued: bool },
    /// Its first group is being started.
    Starting,
    /// Group `n` runs; `planned` once it has steps.
    Group {
        n: i64,
        planned: bool,
        asks: Option<(Decides, Who)>,
    },
    /// No group runs and `n` is next; `waits`: it starts without the reader.
    Next { n: i64, waits: bool },
    /// Before the next group, the session finishes this pull request (`#5`).
    Finishing { what: String, pr: Option<String> },
    /// Only the reader can move it on: what to look at.
    Stuck { what: String, pr: Option<String> },
    /// Every group is in; the last pull request's final gate or description isn't.
    Gate,
    /// Every group and gate is in, with no pull request to merge.
    Branch,
    /// Every group and gate is in.
    Built,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ci {
    Waiting,
    Failed,
    Passed,
    /// None runs on it.
    NoneRan,
}

/// A pull request past its final gate that isn't merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pr {
    /// `#298`
    pub name: String,
    pub url: String,
    pub local: bool,
    pub ci: Ci,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    pub groups: i64,
    pub work: Work,
    pub session: Option<(String, Session)>,
    /// Oldest first: only the first merges now.
    pub prs: Vec<Pr>,
    /// The point of contact merges this goal's pull requests.
    pub contact_merges: bool,
}

/// How a goal is over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Over {
    SetupFailed,
    SetupCancelled,
    Ended(String),
    /// `merged`: by its pull request's merge.
    Done {
        merged: bool,
    },
}

/// What the goals actor read of a goal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub setup: Option<Setup>,
    /// `None` until the plan is approved.
    pub build: Option<Build>,
    /// The inbox thread (its id and subject) whose answer the goal waits on.
    pub thread: Option<(String, String)>,
    pub over: Option<Over>,
}

/// Whether the reader merges a pull request that may merge: the contact's gate on a forge needs a CI run that passed.
pub fn reader_merges(contact_merges: bool, local: bool, ci_passed: bool) -> bool {
    !(contact_merges && (local || ci_passed))
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn card(phase: Phase, state: PhaseState, line: impl Into<String>) -> Card {
    Card {
        phase,
        state,
        current: !matches!(state, PhaseState::Done | PhaseState::ToCome),
        line: line.into(),
        to: None,
        pr: None,
    }
}

fn session_to(session: &Option<(String, Session)>) -> Option<To> {
    session.as_ref().map(|(id, _)| To::Session(id.clone()))
}

/// Why nothing moves while `session` is the one to move it.
fn halted(session: &Option<(String, Session)>) -> Option<&'static str> {
    match session.as_ref()?.1 {
        Session::Live => None,
        Session::Paused => Some("The session is paused: resume it to go on."),
        Session::Crashing => Some("The session keeps stopping: open it to see why."),
        Session::Gone => Some("The session has ended."),
    }
}

/// The session works on `phase`, as `line` says, unless it stopped.
fn working(phase: Phase, line: &str, session: &Option<(String, Session)>) -> Card {
    let c = match halted(session) {
        Some(why) => card(phase, PhaseState::Stopped, why),
        None => card(phase, PhaseState::Current, line),
    };
    Card {
        to: session_to(session),
        ..c
    }
}

/// The setup's card that is current, while it is in setup.
fn setup_now(s: &Setup) -> Card {
    use PhaseState::*;
    let works = |phase, line: &str| {
        let line = format!("{line} Nothing for you to do yet.");
        working(phase, &line, &s.session)
    };
    let yours = |phase, line: &str| Card {
        to: session_to(&s.session),
        ..card(phase, YourTurn, format!("Your turn: {line}"))
    };
    let Some((stage, said)) = s.latest else {
        return working(
            Phase::Interview,
            "The session is reading the issue. It may ask you in its terminal.",
            &s.session,
        );
    };
    let (phase, ask, name) = match stage {
        Stage::Interview => (Phase::Interview, "answer the interview.", "interview"),
        Stage::Facts => (Phase::Facts, "accept the facts.", "facts"),
        Stage::Plan => (Phase::Approval, "read and approve the plan.", "plan"),
        Stage::Council => {
            let to = Some(To::Session(s.council_session.clone()));
            let council = |state, line: &str| Card {
                to: to.clone(),
                ..card(Phase::Council, state, line)
            };
            return match s.council.as_ref() {
                Some(Council::Reads) => council(
                    Current,
                    "The council is reading the plan. Nothing for you to do yet.",
                ),
                Some(Council::Waits) => council(
                    Current,
                    "The council waits for its turn on its model. Nothing for you to do yet.",
                ),
                Some(Council::Paused) => council(
                    Stopped,
                    "The council is paused: resume it, or stop it to go on without it.",
                ),
                Some(Council::Reported { open, .. }) if *open > 0 => works(
                    Phase::Plan,
                    &format!(
                        "The session is answering the council's {}.",
                        count(*open, "challenge")
                    ),
                ),
                Some(Council::Reported { .. } | Council::Silent) | None => {
                    works(Phase::Plan, "The session is sending you the plan.")
                }
            };
        }
    };
    match said {
        Some(Said::Talked) => yours(phase, "talk it through with the session."),
        None if s.card => yours(phase, ask),
        None => works(
            phase,
            &format!("The session is proposing the {name} again."),
        ),
        Some(Said::Denied) => {
            let at = if stage == Stage::Plan {
                Phase::Plan
            } else {
                phase
            };
            let them = if stage == Stage::Facts { "them" } else { "it" };
            works(
                at,
                &format!("You sent the {name} back: the session is revising {them}."),
            )
        }
        Some(Said::Approved) => match stage {
            Stage::Interview => works(Phase::Facts, "The session is writing the facts."),
            Stage::Facts => works(Phase::Plan, "The session is writing the plan."),
            Stage::Plan | Stage::Council => card(
                Phase::Approval,
                Current,
                "Approved: Anvil is storing the plan.",
            ),
        },
    }
}

/// How a finished phase of the setup ended.
fn setup_ended(phase: Phase, s: &Setup) -> Card {
    let line = match phase {
        Phase::Interview if s.questions == 0 => "No questions needed".into(),
        Phase::Interview => format!("{} answered", count(s.questions, "question")),
        Phase::Facts => format!("{} accepted", count(s.facts, "fact")),
        Phase::Plan if s.groups == 0 => "Written".into(),
        Phase::Plan => count(s.groups, "group"),
        Phase::Council => return council_ended(s),
        _ => "Approved".into(),
    };
    card(phase, PhaseState::Done, line)
}

fn council_ended(s: &Setup) -> Card {
    match &s.council {
        Some(Council::Reported { challenges: 0, .. }) => {
            card(Phase::Council, PhaseState::Done, "No challenges")
        }
        Some(Council::Reported { challenges, open }) => {
            let answered = if *open > 0 {
                "being answered"
            } else if *challenges == 1 {
                "answered"
            } else {
                "all answered"
            };
            let line = format!("{}, {answered}", count(*challenges, "challenge"));
            card(Phase::Council, PhaseState::Done, line)
        }
        // Over, and the goal has moved on: it stopped, but it isn't where the goal is.
        Some(_) => Card {
            current: false,
            ..card(Phase::Council, PhaseState::Stopped, "Did not report")
        },
        // A plan approved before there were councils.
        None => card(Phase::Council, PhaseState::Done, "None"),
    }
}

/// Build, Checks and Merge while the goal is worked on.
fn build_now(b: &Build) -> [Card; 3] {
    use PhaseState::*;
    let to = session_to(&b.session);
    let built = || card(Phase::Build, Done, built_line(b.groups));
    let yours = |line: String| Card {
        to: to.clone(),
        ..card(Phase::Build, YourTurn, format!("Your turn: {line}"))
    };
    let of = |n: i64| format!("group {n} of {}", b.groups);
    let build = match &b.work {
        Work::NotStarted { queued: true } => {
            card(Phase::Build, Current, "Queued: it starts in its turn.")
        }
        Work::Starting => card(Phase::Build, Current, "The goal is starting."),
        Work::NotStarted { queued: false } => card(
            Phase::Build,
            YourTurn,
            "Your turn: it isn't queued. Queue it, or start it now.",
        ),
        Work::Group {
            n,
            asks: Some((what, who)),
            ..
        } => {
            let what = match what {
                Decides::Plan => format!("group {n}'s plan"),
                Decides::Verify => format!("group {n}'s corrected check"),
                Decides::Step(id) => format!("step {id}"),
            };
            match who {
                Who::Reader => yours(format!("decide {what}.")),
                Who::Contact => Card {
                    to: to.clone(),
                    ..card(
                        Phase::Build,
                        Current,
                        format!("Your point of contact decides {what}."),
                    )
                },
            }
        }
        Work::Group { n, planned, .. } => {
            let does = if *planned { "Building" } else { "Planning" };
            working(Phase::Build, &format!("{does} {}.", of(*n)), &b.session)
        }
        Work::Next { n, waits: true } => {
            let line = format!("Group {n} of {} starts next.", b.groups);
            card(Phase::Build, Current, line)
        }
        Work::Next { n, waits: false } => yours(format!("resume the goal at {}.", of(*n))),
        Work::Finishing { what, pr } => Card {
            pr: pr.clone(),
            ..working(
                Phase::Build,
                &format!("The session is finishing {what} before the next group."),
                &b.session,
            )
        },
        Work::Stuck { what, pr } => Card {
            pr: pr.clone(),
            ..yours(format!("look at {what}."))
        },
        Work::Gate | Work::Branch | Work::Built => built(),
    };
    let unchecked = b
        .prs
        .iter()
        .find(|p| matches!(p.ci, Ci::Waiting | Ci::Failed));
    let named = |c: Card, pr: &Pr| Card {
        pr: Some(pr.url.clone()),
        ..c
    };
    let is_built = build.state == Done;
    let checks = match unchecked {
        Some(pr) if pr.ci == Ci::Failed => {
            let line = format!("CI failed on {}: the session looks at it.", pr.name);
            named(working(Phase::Checks, &line, &b.session), pr)
        }
        // The next group is built meanwhile, and the final gate comes before the last one's CI.
        Some(pr) => named(
            card(
                Phase::Checks,
                Current,
                format!("Waiting on CI: {}", pr.name),
            ),
            pr,
        ),
        None if b.work == Work::Gate => working(
            Phase::Checks,
            "The session is running the final checks. Nothing for you to do yet.",
            &b.session,
        ),
        None if !is_built => card(Phase::Checks, ToCome, Phase::Checks.starts()),
        None => {
            let ran = b.prs.iter().any(|p| p.ci == Ci::Passed);
            card(
                Phase::Checks,
                Done,
                if ran { "CI passed" } else { "Passed" },
            )
        }
    };
    let merge = match b.prs.first() {
        Some(pr) if matches!(pr.ci, Ci::Passed | Ci::NoneRan) => {
            let c = if reader_merges(b.contact_merges, pr.local, pr.ci == Ci::Passed) {
                card(
                    Phase::Merge,
                    YourTurn,
                    format!("Your turn: merge {}", pr.name),
                )
            } else {
                card(
                    Phase::Merge,
                    Current,
                    format!("Passed: your point of contact merges {}", pr.name),
                )
            };
            named(c, pr)
        }
        None if b.work == Work::Branch => card(
            Phase::Merge,
            YourTurn,
            "Your turn: merge its branch, then mark its group done.",
        ),
        _ => card(Phase::Merge, ToCome, Phase::Merge.starts()),
    };
    [build, checks, merge]
}

fn built_line(groups: i64) -> String {
    format!("{} built", count(groups as usize, "group"))
}

/// The goal's row, left to right.
pub fn phases(seen: &Seen) -> Vec<Card> {
    let mut row: Vec<Card> = vec![];
    if let Some(s) = &seen.setup {
        let now = seen.build.is_none().then(|| setup_now(s));
        for phase in Phase::ALL.into_iter().filter(|p| *p < Phase::Build) {
            row.push(match &now {
                Some(now) if phase == now.phase => now.clone(),
                // It has read the plan, though the plan went back.
                Some(now)
                    if phase == Phase::Council && now.phase < phase && s.council.is_some() =>
                {
                    council_ended(s)
                }
                Some(now) if phase > now.phase => card(phase, PhaseState::ToCome, phase.starts()),
                _ => setup_ended(phase, s),
            });
        }
    }
    match &seen.build {
        Some(b) => row.extend(build_now(b)),
        None => row.extend(
            [Phase::Build, Phase::Checks, Phase::Merge]
                .map(|p| card(p, PhaseState::ToCome, p.starts())),
        ),
    }
    row.push(card(Phase::Done, PhaseState::ToCome, Phase::Done.starts()));
    if let Some((id, subject)) = &seen.thread
        && !row.iter().any(|c| c.state == PhaseState::YourTurn)
        && let Some(c) = row.iter_mut().find(|c| c.current)
    {
        c.state = PhaseState::YourTurn;
        c.line = format!("Your turn: answer “{subject}” in the inbox.");
        c.to = Some(To::Thread(id.clone()));
        c.pr = None;
    }
    match &seen.over {
        None => {}
        Some(Over::Done { merged }) => {
            for c in row.iter_mut().filter(|c| c.phase >= Phase::Build) {
                let line = match c.phase {
                    Phase::Build => built_line(seen.build.as_ref().map_or(0, |b| b.groups)),
                    Phase::Checks => "Passed".into(),
                    Phase::Merge if *merged => "Merged".into(),
                    Phase::Merge => "Not needed".into(),
                    _ => "Every group is in".into(),
                };
                *c = card(c.phase, PhaseState::Done, line);
            }
        }
        Some(over) => {
            let line = match over {
                Over::SetupFailed => "The setup failed.".into(),
                Over::SetupCancelled => "The setup was cancelled.".into(),
                Over::Ended(why) => {
                    let why = why.lines().next().unwrap_or_default().trim();
                    if why.is_empty() {
                        "The goal ended here.".into()
                    } else {
                        format!("The goal ended here: {why}")
                    }
                }
                Over::Done { .. } => unreachable!("above"),
            };
            let mut stopped = Some(line);
            for c in row.iter_mut().filter(|c| c.current) {
                // Nothing goes on after the end: where it was says so, and nothing else is lit.
                *c = match stopped.take() {
                    Some(line) => card(c.phase, PhaseState::Stopped, line),
                    None => card(c.phase, PhaseState::ToCome, c.phase.starts()),
                };
            }
        }
    }
    let at = row.iter().position(|c| c.current);
    for (i, c) in row.iter_mut().enumerate() {
        c.current = at == Some(i);
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use PhaseState::*;

    fn setup(latest: Option<(Stage, Option<Said>)>) -> Setup {
        Setup {
            latest,
            card: false,
            questions: 0,
            facts: 31,
            groups: 0,
            council: None,
            council_session: "c".into(),
            session: Some(("s".into(), Session::Live)),
        }
    }

    fn build(work: Work, prs: Vec<Pr>) -> Build {
        Build {
            groups: 11,
            work,
            session: Some(("s".into(), Session::Live)),
            prs,
            contact_merges: false,
        }
    }

    fn pr(name: &str, ci: Ci) -> Pr {
        Pr {
            name: name.into(),
            url: format!("https://f/{name}"),
            local: false,
            ci,
        }
    }

    fn seen(setup: Option<Setup>, build: Option<Build>) -> Seen {
        Seen {
            setup,
            build,
            thread: None,
            over: None,
        }
    }

    fn of(row: &[Card], phase: Phase) -> Card {
        row.iter().find(|c| c.phase == phase).unwrap().clone()
    }

    /// The row's one current card, as (phase, state, line).
    fn now(seen: &Seen) -> (Phase, PhaseState, String) {
        let row = phases(seen);
        let at: Vec<&Card> = row.iter().filter(|c| c.current).collect();
        assert_eq!(at.len(), 1, "{row:?}");
        (at[0].phase, at[0].state, at[0].line.clone())
    }

    fn setup_at(s: Setup) -> (Phase, PhaseState, String) {
        now(&seen(Some(s), None))
    }

    fn build_at(b: Build) -> (Phase, PhaseState, String) {
        now(&seen(None, Some(b)))
    }

    #[test]
    fn a_setup_moves_one_card_at_a_time_and_says_whose_turn_it_is() {
        let quiet = |phase, line: &str| {
            let line = format!("{line} Nothing for you to do yet.");
            (phase, Current, line)
        };
        let yours = |phase, line: &str| (phase, YourTurn, format!("Your turn: {line}"));
        let asked = |stage| Setup {
            card: true,
            ..setup(Some((stage, None)))
        };
        let said = |stage, said| setup(Some((stage, Some(said))));

        assert_eq!(setup_at(setup(None)).0, Phase::Interview);
        assert_eq!(
            setup_at(asked(Stage::Interview)),
            yours(Phase::Interview, "answer the interview.")
        );
        assert_eq!(
            setup_at(said(Stage::Interview, Said::Approved)),
            quiet(Phase::Facts, "The session is writing the facts.")
        );
        assert_eq!(
            setup_at(asked(Stage::Facts)),
            yours(Phase::Facts, "accept the facts.")
        );
        // Sent back: the row stays on, or returns to, what is revised.
        assert_eq!(
            setup_at(said(Stage::Facts, Said::Denied)),
            quiet(
                Phase::Facts,
                "You sent the facts back: the session is revising them."
            )
        );
        assert_eq!(
            setup_at(said(Stage::Facts, Said::Approved)),
            quiet(Phase::Plan, "The session is writing the plan.")
        );
        assert_eq!(
            setup_at(asked(Stage::Plan)),
            yours(Phase::Approval, "read and approve the plan.")
        );
        assert_eq!(
            setup_at(said(Stage::Plan, Said::Denied)),
            quiet(
                Phase::Plan,
                "You sent the plan back: the session is revising it."
            )
        );
        assert_eq!(
            setup_at(said(Stage::Plan, Said::Talked)),
            yours(Phase::Approval, "talk it through with the session.")
        );
        // Its call dropped: no card waits, so it isn't the reader's turn.
        assert_eq!(setup_at(setup(Some((Stage::Plan, None)))).1, Current);
    }

    #[test]
    fn the_council_is_a_phase_of_its_own_and_says_when_it_stopped() {
        let council = |c| Setup {
            council: Some(c),
            ..setup(Some((Stage::Council, None)))
        };
        let row = phases(&seen(Some(council(Council::Reads)), None));
        assert_eq!(
            of(&row, Phase::Council),
            Card {
                to: Some(To::Session("c".into())),
                ..card(
                    Phase::Council,
                    Current,
                    "The council is reading the plan. Nothing for you to do yet."
                )
            }
        );
        assert_eq!(of(&row, Phase::Interview).line, "No questions needed");
        assert_eq!(of(&row, Phase::Facts).line, "31 facts accepted");
        assert_eq!(of(&row, Phase::Plan).state, Done);
        assert_eq!(of(&row, Phase::Approval).state, ToCome);

        assert!(setup_at(council(Council::Waits)).2.contains("its turn"));
        assert_eq!(setup_at(council(Council::Paused)).1, Stopped);

        // Its challenges send the plan back to the session; the council itself is done.
        let open = council(Council::Reported {
            challenges: 4,
            open: 4,
        });
        let row = phases(&seen(Some(open.clone()), None));
        assert_eq!(
            of(&row, Phase::Council).line,
            "4 challenges, being answered"
        );
        let (phase, _, line) = setup_at(open);
        assert_eq!(phase, Phase::Plan);
        assert!(
            line.contains("answering the council's 4 challenges"),
            "{line}"
        );

        let at_plan = |c| Setup {
            council: Some(c),
            card: true,
            groups: 2,
            ..setup(Some((Stage::Plan, None)))
        };
        let answered = at_plan(Council::Reported {
            challenges: 4,
            open: 0,
        });
        let row = phases(&seen(Some(answered), None));
        assert_eq!(of(&row, Phase::Council).line, "4 challenges, all answered");
        assert_eq!(of(&row, Phase::Plan).line, "2 groups");
        // Without its report the plan still reaches the reader, and the card says so without being where the goal is.
        let silent = seen(Some(at_plan(Council::Silent)), None);
        let missed = of(&phases(&silent), Phase::Council);
        assert_eq!(
            (missed.state, missed.line.as_str()),
            (Stopped, "Did not report")
        );
        assert_eq!(now(&silent).0, Phase::Approval);
    }

    #[test]
    fn a_session_that_stopped_says_so_but_not_over_the_readers_turn() {
        let with = |state, latest, card| Setup {
            session: Some(("s".into(), state)),
            card,
            ..setup(Some(latest))
        };
        let writing = (Stage::Facts, Some(Said::Approved));
        for state in [Session::Paused, Session::Crashing, Session::Gone] {
            let (phase, now, line) = setup_at(with(state, writing, false));
            assert_eq!((phase, now), (Phase::Plan, Stopped), "{line}");
        }
        let waits = with(Session::Paused, (Stage::Facts, None), true);
        assert_eq!(setup_at(waits).1, YourTurn);
        let mut b = build(
            Work::Group {
                n: 3,
                planned: true,
                asks: None,
            },
            vec![],
        );
        b.session = Some(("s".into(), Session::Paused));
        assert_eq!(build_at(b).1, Stopped);
    }

    #[test]
    fn a_group_is_built_or_waits_on_whoever_decides() {
        let group = |planned, asks| {
            build_at(build(
                Work::Group {
                    n: 3,
                    planned,
                    asks,
                },
                vec![],
            ))
        };
        assert_eq!(
            group(true, None),
            (Phase::Build, Current, "Building group 3 of 11.".into())
        );
        assert_eq!(group(false, None).2, "Planning group 3 of 11.");
        assert_eq!(
            group(false, Some((Decides::Plan, Who::Reader))),
            (
                Phase::Build,
                YourTurn,
                "Your turn: decide group 3's plan.".into()
            )
        );
        assert_eq!(
            group(false, Some((Decides::Plan, Who::Contact))),
            (
                Phase::Build,
                Current,
                "Your point of contact decides group 3's plan.".into()
            )
        );
        let at = |work| build_at(build(work, vec![])).1;
        let says = |work| build_at(build(work, vec![])).2;
        // Only a goal the queue holds says "Queued".
        let (queued, not) = (true, false);
        assert_eq!(at(Work::NotStarted { queued: not }), YourTurn);
        assert_eq!(
            says(Work::NotStarted { queued: not }),
            "Your turn: it isn't queued. Queue it, or start it now."
        );
        assert_eq!(at(Work::NotStarted { queued }), Current);
        assert!(says(Work::NotStarted { queued }).starts_with("Queued:"));
        assert_eq!(at(Work::Starting), Current);
        assert_eq!(says(Work::Starting), "The goal is starting.");
        assert_eq!(at(Work::Next { n: 4, waits: false }), YourTurn);
        assert_eq!(at(Work::Next { n: 4, waits: true }), Current);
        // The pull request a line names is linked.
        let linked = |work| {
            let c = of(
                &phases(&seen(None, Some(build(work, vec![])))),
                Phase::Build,
            );
            (c.state, c.pr)
        };
        let (what, url) = (String::from("#5"), Some(String::from("https://f/5")));
        let stuck = Work::Stuck {
            what: what.clone(),
            pr: url.clone(),
        };
        assert_eq!(linked(stuck), (YourTurn, url.clone()));
        let finishing = Work::Finishing {
            what,
            pr: url.clone(),
        };
        assert_eq!(linked(finishing), (Current, url));
        // An open question in the inbox makes it the reader's turn, and leads there.
        let mut asked = seen(None, Some(build(Work::Gate, vec![])));
        asked.thread = Some(("t".into(), "Which port?".into()));
        let c = of(&phases(&asked), Phase::Checks);
        assert_eq!(c.line, "Your turn: answer “Which port?” in the inbox.");
        assert_eq!((c.state, c.to), (YourTurn, Some(To::Thread("t".into()))));
        // There, not to the pull request the card named.
        asked.build = Some(build(Work::Built, vec![pr("#5", Ci::Waiting)]));
        assert_eq!(of(&phases(&asked), Phase::Checks).pr, None);
    }

    #[test]
    fn checks_and_merge_name_the_pull_request_and_who_merges_it() {
        let built = |ci, contact| Build {
            contact_merges: contact,
            ..build(Work::Built, vec![pr("#298", ci)])
        };
        let (phase, state, line) = build_at(build(Work::Gate, vec![]));
        assert_eq!((phase, state), (Phase::Checks, Current), "{line}");
        assert_eq!(
            build_at(built(Ci::Waiting, true)),
            (Phase::Checks, Current, "Waiting on CI: #298".into())
        );
        assert!(
            build_at(built(Ci::Failed, true))
                .2
                .starts_with("CI failed on #298")
        );
        let passed = (
            Phase::Merge,
            Current,
            "Passed: your point of contact merges #298".to_owned(),
        );
        let yours = (Phase::Merge, YourTurn, "Your turn: merge #298".to_owned());
        assert_eq!(build_at(built(Ci::Passed, true)), passed);
        assert_eq!(build_at(built(Ci::Passed, false)), yours);
        // The contact merges nothing on a forge that had no CI run; a Local PR needs none.
        assert_eq!(build_at(built(Ci::NoneRan, true)), yours);
        let mut local = built(Ci::NoneRan, true);
        local.prs[0].local = true;
        assert_eq!(build_at(local), passed);
        let row = phases(&seen(None, Some(built(Ci::Passed, false))));
        assert_eq!(of(&row, Phase::Merge).pr.unwrap(), "https://f/#298");
        assert_eq!(build_at(build(Work::Branch, vec![])).1, YourTurn);
    }

    #[test]
    fn with_a_pull_request_per_group_a_merge_waits_beside_the_build() {
        let work = Work::Group {
            n: 3,
            planned: true,
            asks: None,
        };
        let row = |prs| phases(&seen(None, Some(build(work.clone(), prs))));
        let both = row(vec![pr("#298", Ci::Passed), pr("#300", Ci::Waiting)]);
        let lit = |p| {
            let c = of(&both, p);
            (c.state, c.current, c.line)
        };
        assert_eq!(
            lit(Phase::Build),
            (Current, true, "Building group 3 of 11.".into())
        );
        assert_eq!(
            lit(Phase::Checks),
            (Current, false, "Waiting on CI: #300".into())
        );
        assert_eq!(
            lit(Phase::Merge),
            (YourTurn, false, "Your turn: merge #298".into())
        );
        // They merge oldest first: one above waits for it.
        let above = row(vec![pr("#298", Ci::Waiting), pr("#300", Ci::Passed)]);
        assert_eq!(of(&above, Phase::Merge).state, ToCome);
    }

    #[test]
    fn a_one_shot_shows_only_the_phases_it_has() {
        let b = build(Work::NotStarted { queued: true }, vec![]);
        let names = |row: Vec<Card>| row.iter().map(|c| c.phase.name()).collect::<Vec<_>>();
        assert_eq!(
            names(phases(&seen(None, Some(b)))),
            ["Build", "Checks", "Merge", "Done"]
        );
        assert_eq!(names(phases(&seen(Some(setup(None)), None))).len(), 9);
    }

    #[test]
    fn a_goal_that_is_over_says_how() {
        let over = |over, build| Seen {
            over: Some(over),
            ..seen(Some(setup(Some((Stage::Facts, None)))), build)
        };
        for how in [Over::SetupFailed, Over::SetupCancelled] {
            let (phase, state, _) = now(&over(how, None));
            assert_eq!((phase, state), (Phase::Facts, Stopped));
        }
        let work = Work::Group {
            n: 3,
            planned: true,
            asks: None,
        };
        let b = build(work, vec![pr("#298", Ci::Passed)]);
        let ended = over(Over::Ended("Not needed.\nMore".into()), Some(b.clone()));
        assert_eq!(
            now(&ended),
            (
                Phase::Build,
                Stopped,
                "The goal ended here: Not needed.".into()
            )
        );
        assert_eq!(of(&phases(&ended), Phase::Merge).state, ToCome);
        let done = phases(&over(Over::Done { merged: true }, Some(b)));
        assert!(
            done.iter().all(|c| c.state == Done && !c.current),
            "{done:?}"
        );
        assert_eq!(of(&done, Phase::Merge).line, "Merged");
    }
}
