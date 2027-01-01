# Goal workflow

How a goal runs, from its issue to the issue's close, steered by the reader or run by the work queue. This doc is the
source of truth for that flow: a change to the flow changes this doc in the same PR, and a diagram that doesn't match
the code is a bug.

## The rule

**One issue, one work session, from the first question to the issue's close.** The session plans, builds, fixes and
owns its PR. Anvil's tools keep the order.

**A goal is the reader's before it is anyone's to build.** Its interview, facts and goal plan are always decided by
the reader, never by the point of contact, and automation builds only a goal whose goal plan the reader approved. The
queue refuses a goal without one. The goal and its design are where an automated run goes most wrong, and a wrong
design built well is still wrong.

From the goal plan's approval on, a steered run and an automated run are the same flow. They differ in two things
only:
- **who answers a build gate** (a departing group plan, a one-shot's plan, a wake after the PR): the reader, or the
  point of contact;
- **web research:** an unattended work session gets none (see [Safety](#safety)).

## Who takes part

| Part | What it is | Decides |
|---|---|---|
| **Reader** | the person | a goal's interview, facts and goal plan, always; every gate when steering; PRs, unless "merges PRs" is on |
| **Point of contact** | the repository session with Orchestrate on (`kit/orchestrator.md`) | build gates in the reader's place, never a goal's setup; merges only with "merges PRs" on, through `merge_pr` |
| **Goals actor** | `crates/server/src/local/goals.rs` and `goals/` | every goal and group state change: one owner, inside its loop |
| **Work queue** | `goals/work.rs` | which queued issue's work session starts next |
| **Work session** | one terminal per issue | nothing: it proposes, builds and reports through Anvil's tools |
| **Plan council** | one terminal per goal, read-only | nothing: its challenges go to the work session, and to the reader with their resolutions |
| **Group review** | one terminal per group, read-only | its findings and a verdict per fact |

## Sessions

| Session | Started by | Lives | Fence |
|---|---|---|---|
| **Work**, one per issue | the reader (`/goal`); the work queue resumes it for a goal the reader set up, or starts it for a one-shot | until the goal ends or its issue closes; at rest (`awaiting`, its CLI stopped) while its PR waits on others, resumed in the same conversation when something needs it | steered: the repository terminal's defaults; unattended: no web research |
| **Group review**, one per group | `finish_group` | until `record_review` | read-only; none of the builder's context |
| **Plan council**, one per goal | the goal's first `propose_plan` that Anvil accepts, before the reader sees the plan | until `record_council`; the reader can stop it, and it ends when its model stays silent through two retries, or at the review time limit | read-only, on the review-session setting's CLI and model; none of the planner's context |
| Goal verify and final review | the work session's `final_gate` | runs with a report, not sessions | none needed |

A goal its repository session sets up has no work session until group 1 starts (Setup from the repository session, below).

A 2-group goal opens 4 terminals: 1 work session, the plan council and 2 group reviews. A one-shot starts its work
session at the group plan: there is no setup, and no council.

Starting a group (the goal page, the work session's own header, `group_start` from a repository session, the queue, or
`finish_group` for the next group) only puts the goal's work session on that group: it is resumed when paused or at
rest, or started in the worktree when it has gone. No other session plans or builds a group. Only a start that makes a
session takes a CLI and a pi model from the reader, and the goal keeps that model; a live session keeps its own.

## Phases of the work session

```mermaid
stateDiagram-v2
    [*] --> Setup
    Setup --> GroupPlan: goal plan approved, PR opens as WIP
    GroupPlan --> WaitPlan: departs from the goal plan
    GroupPlan --> Build: matches the goal plan
    WaitPlan --> Build: approved
    WaitPlan --> GroupPlan: revise
    Build --> Finish: every step passed
    Finish --> Build: findings or failing tests (fix round)
    Finish --> GroupPlan: next group, on the same PR
    Finish --> FinalGate: last group on its PR
    FinalGate --> FinalGate: fix round
    FinalGate --> GroupPlan: described, next group on a PR of its own
    FinalGate --> Ready: clean, WIP removed
    Ready --> Resting: idle for a minute
    Resting --> Fixing: woken (red CI, findings, comment, conflict, message)
    Fixing --> FinalGate: a fix committed
    Fixing --> Resting: nothing to fix
    Resting --> [*]: merged, or issue closed
```

1. **Setup, always with the reader.** The work session restates the goal and grills the reader in its terminal, one
   question at a time, until no open question would change the direction. Then it proposes the interview (the
   independent questions left, all at once; skipped when there are none), the facts and the goal plan, each a card only
   the reader decides. A goal can be queued for an automated build only after this.
   - **The goal does the whole issue** (a lane's goal: every lane issue not closed or running separately). The setup
     never asks whether to do all of it or a part, and asks about scope only where the issue contradicts itself or
     leaves a boundary open. A part the reader takes out themselves is named in the plan as their word.
   - **The design is settled here**, in the grill, the facts and the goal plan. No group's product is a plan, a design or a
     proposal for the reader to approve: a design doc or diagram the issue asks for goes into the goal plan, and a
     group only writes down, as documentation, what was approved.
   - **The grill is never nudged:** the Stop hook sends a setup session back for its next proposal only once it made its
     first.
   - **Any card can be talked through.** "Talk it through" on the interview, the facts or the plan decides nothing: the
     session gets the note and what was filled in as drafts, stops proposing and talks in its terminal, one question at a
     time. The goal shows "talking it through" and the session owes nothing, so it is never nudged, until its next
     proposal, which it makes once the reader says to go on.
   - **Facts can be accepted with feedback.** With every fact decided, a remark (a comment on a fact, or the overall note)
     offers both: accept, and the session follows the remarks in the plan without rewording a fact, or send the facts
     back for revision. A fact not decided yet always sends them back.
   - **An answer decides only the card it was given on.** One sent twice, or arriving once the next card waits, is
     refused, and that card still waits. It holds for every card, a group's plan too, and for the point of contact.
   - **Each fact names the test that will prove it**: a test in any existing suite (Rust, Playwright, unit), by file
     and name, or "checked by hand" for what no test can show (how a screen feels, how a doc reads). The session
     writes the names; the reader approves the facts, not the names. Anvil and the reviews hold the names to account.
   - **Each group leaves the default branch working**, with only it and the groups before it merged. In a plan of two or
     more groups each says how, on a `Leaves main working:` line: `complete`, `unused`, `hidden` or `flag`, then how in
     free words. Anvil refuses the plan without it; a plan of one group needs none.
   - **One PR per group, or one for the goal.** The plan's card offers both when the plan has two or more groups. One per
     group is picked, and is what a plan approved without a choice gets; one for the goal warns from three groups on, and
     never blocks. The goal page shows the choice, and changes it while a group is left to start. A goal approved before
     there was a choice, a one-group goal and a one-shot open one PR.
   - **The plan council** reads the goal plan before the reader does: a read-only session on the review-session
     setting (pick a model other than the builder's there) tries to break it (a missed requirement, a wrong assumption
     about the code, a fact no step proves, a test name that can't prove its fact, a part of the issue left out without
     the reader's word, a group that makes a design for approval, a group whose `Leaves main working:` claim doesn't hold). Its first message names the goal's issues, which it
     reads itself. Its challenges are `propose_plan`'s
     answer, like a refusal; the session revises the plan and proposes it again with a resolution for each, and the
     plan reaches the reader with both. Design is where goals go wrong; this is its gate.
   - **It never holds the plan** once its turn on its model has come (below). A council that is stopped, keeps exiting, stays silent through two stall retries, passes the
     review time limit or can't start sends the plan on, marked "the council did not report". A plan revised after the reader's denial goes straight
     back to the reader: one council per goal.

   Anvil makes the goal's worktree and branch when the goal starts, and the work session runs there from setup on,
   committing nothing until its first group. When the goal plan is approved, the session stays and waits for group
   1's plan, and Anvil opens the PR as `WIP:` with the goal plan as its description.

   **Setup from the repository session.** When the reader settled the design in the repository session's conversation,
   that session can set the goal up itself (`goal_create` with `set_up_here`), and no work session runs:
   - Anvil makes the worktree and branch, and starts nothing in them.
   - The repository session proposes the interview (only for questions left open), the facts and the plan, naming the
     goal on each call. The reader decides each card, on the goal page or beside the terminal, and the answer returns to
     the session that proposed. Nothing said in the conversation decides one. The plan council runs as always.
   - A card can be talked through here too: the talk is in the repository session that proposed it, which the goal page
     opens.
   - Any repository session of the goal's repository may carry the setup on; one card waits per goal.
   - The approved plan makes the goal ready and starts nothing. The reader starts or queues it.
   - Its one work session starts with group 1. The brief of each group has the issue and its comments, and names the
     files with the reader's answers, the accepted facts and the approved plan. The prepare script runs at that start.
   - While it is in setup it doesn't hold the repository's queue: nothing of its own runs.
   - A proposal never drops something the reader asked for: a cost or a difficulty is explained, and the reader decides.

   Anvil runs the repository's `scripts/prepare-worktree.sh` on the Mac, outside any sandbox, once: in a worktree it has
   just cut from the default branch, before any session starts there. It never runs it at a later group's start, nor in
   a worktree cut from an earlier group's branch: a session could have changed the script, or what it runs. A failure is
   noted in the session's first message (a one-shot's brief), and the start goes on.

   A start never takes its commit from a ref's short name. On a forge it asks origin for its default branch and that
   branch's commit (`git ls-remote --symref origin HEAD`), fetches, and starts from that commit. On Local it starts from
   the local default branch's commit. No session can move either ([Who writes git](#who-writes-git)).
2. **Group plan.** The session writes each group's plan against the code as it now is, and proposes it with
   `propose_steps`. Anvil compares its steps and facts with the goal plan's for that group:
   - **the same:** the group is approved at once, recorded on the goal page;
   - **a step added, dropped or changed:** it waits for the reader or the contact;
   - **a fact added, dropped or changed:** that changes the goal's design, so it waits for the reader, even in an
     automated run.

   A one-shot has no goal plan, so its group plan always waits. It has no accepted facts either: facts its plan names
   are its own words, and the reader or the contact decides it. A one-shot's brief has the issue's comments too, read
   when its group starts: they win over the issue's text.
3. **Build.** The session edits files and commits with `commit`. Each step goes through `complete_step`: Anvil runs its
   verify. A step with no command is ticked with the session's report, and Anvil keeps the last `run_tests` made for it
   (started while it was the next step) with its command, result and output; with none, the page says "No test run recorded". A departure is recorded with
   `record_deviation`.
4. **Finish.** `finish_group` (below), until clean. With one PR for the goal, the next group's plan follows, in the same
   session, worktree and branch. With one PR per group, this group's final gate comes first.
5. **Final gate**, after the last group on a PR (below). With one PR per group, `write_pr_description` then starts the next
   group in the same session and worktree:
   - **Its branch** is new, cut from the branch below: the latest earlier group's whose work hasn't merged (its PR open,
     or closed unmerged), else the default branch. The default branch is not merged into it at its start, nor when a later
     group joins it.
   - **Its PR** opens at once as `WIP:`, into the branch below, so it shows this group's work alone.
   - **The gate holds the start** whoever asks for it: `finish_group`, the queue or the reader.
   - **A group cancelled** goes back to its own branch and PR when it starts again.
   - **Changing the choice** reaches the groups not started. To one PR: the groups left share the next one's. To one per
     group: the PR that closed groups share ends there, or with the group that runs, and is gated and described before the
     next branch is cut.
6. **Ready, at rest, woken** (below). The PR waits on CI and the reader, and the session waits with it.

### Who writes git

**A goal's session reads the repository's `.git` and never writes it, nor its worktree's `.git` file.** Every worktree
shares that folder, and Anvil's git and the next goal's prepare script trust it on the Mac, outside any sandbox. Steered
and unattended sessions work the same way.

```mermaid
flowchart LR
    subgraph box [Session's sandbox]
        S[Work session]
    end
    W[Goal's worktree]
    G[(Shared .git)]
    subgraph mac [The Mac, no sandbox]
        A[Anvil's git]
        P[Next goal's prepare script]
    end
    S -->|edits| W
    S -.->|reads only| G
    S -->|commit, merge_main tools| A
    W -->|files| A
    A -->|the only writer| G
    G --> P
```

- **`commit`** takes a message, and paths or everything, and commits as the repository's git identity. It refuses a
  `Co-Authored-By` trailer, conflict markers left by a merge, and a nested git repository the branch doesn't have. A
  refusal changes nothing, the index included.
- **`merge_main`** merges the commit a start would take now. It wants every change committed first. A conflict stays in
  the files: the session resolves it, and `commit` ends the merge.
- **Neither runs** while a verify, `run_tests`, `finish_group` or `final_gate` does: what they test must not change.
- **Other git commands that write** are refused, and the refusal names what to use (`kit/pi/anvil-git.ts`).

### What a goal says it is

The Goals list, the goal, lane and issue pages and `goal_status` show one state (`GoalState`), worked out in Rust. The
stored `progress` stays "ready" from the plan's approval to the merge; the state tells that stretch apart:

- **not started:** no group has started.
- **building:** a group is being planned or built, or the next one is still to start.
- **final checks:** every group is closed; the last PR's final gate hasn't passed, or the PR's description isn't written.
- **waiting on CI:** the PR's CI hasn't passed at the commit the final gate passed at, red CI included. A later fix
  waits again.
- **waiting to merge:** its CI passed there, or there is none to wait for.

With one PR per group, earlier PRs wait for their merge while a later group is built. The state is still "building"; the
goal page and `goal_status` name those PRs, oldest first.

Finer than the state are the goal's **phases**: Interview · Facts · Plan · Council · Your approval · Build · Checks ·
Merge · Done, a card each across the top of the goal page (a one-shot has only the last four). One rule decides them
(`crates/core/src/local/phase.rs`), and the goal page, the board's card and `goal_status` show its words:

- **The current card** says what happens and whose turn it is: "The council is reading the plan. Nothing for you to do
  yet.", "Building group 3 of 11.". Only a line that starts "Your turn:" waits on the reader; it leads to what they
  decide, and only it is marked on the board and listed under the Overview's Needs you.
- **"Queued"** shows only for a goal the work queue holds. An approved goal it doesn't hold is the reader's turn, with
  Orchestrate on too: "Your turn: it isn't queued. Queue it, or start it now."
- **A finished card** says how it ended ("31 facts accepted", "4 challenges, all answered"), one to come what starts it.
- **The plan goes back** to Plan on the council's challenges and on the reader's denial. The council keeps what it said.
- **A stopped phase says so:** a paused or ended session, a paused council, one that never reported.
- **A PR is named and linked:** "Waiting on CI: #298", then "Passed: your point of contact merges #298" or "Your turn:
  merge #298". With one PR per group, Checks or Merge can be lit beside Build.

### Reviews and councils take turns

- **The limit:** group reviews and plan councils on one CLI and model take turns, over every repository: as many run at
  once as Settings › AI's "Calls at once per model" says (1 by default). The others wait (`waiting`) in the order they
  were asked for, with no CLI started. pi's default and the same model by name are one model.
- **What shows:** "Waiting: a review in localdiff uses this model", on the goal page, beside the work session, in the
  dock, and in `goal_status`. Stop ends the wait as it ends a review. `finish_group` or `propose_plan` stays open
  meanwhile.
- **The turn** is free when a session ends, however it ends; the next starts within about 2 seconds. The review time
  limit counts from the turn. Anvil's restart keeps the line; Pair and Quiet mode start nothing.
- **What takes no turn:** work sessions, the point of contact, the reader's own sessions and the AI calls of the model
  queue. A session the reader resumes starts at once, over the limit if need be.

### At rest, and woken

- **It rests** once the PR's description is written, the final gate passed at the branch's head, nothing runs or
  waits for it (a tool, a proposal, an inbox message), its prompt holds no unsent text and its terminal was silent for
  a minute. Its CLI stops and its
  conversation is kept: the dock says "waiting on its pull request" over its last screen. While it waits on a decision during setup or a
  group it keeps running: its tool call is open.
- **What wakes it:** red CI, an AI review with findings, a new comment on the PR, a conflict with the base branch, and
  an inbox message (one that tags it, a reply in a thread it started, the reader's reply in one of theirs it wrote in, an answer to its question). Anvil resumes its
  conversation and types one fixed line naming the event and the tool that reads it, never the comment or the check's
  own text. CI that passed, a review with no findings and its own comments don't wake it.
- **A step can wait on an outside event:** `wait_for` names a pull request to merge, a branch or commit whose CI is to
  pass, or both, in a Local repository too. The wait is kept on the step and ends with it; the session ends its turn and
  the Stop hook lets it. The watcher looks every minute and wakes the session itself, never through the contact, when it
  holds or no longer can: closed without merging, CI failed at a new head, the branch gone, a commit's run cancelled. A
  cancelled run on a branch ends nothing: its next head decides. `group_status` and the goal's history show the wait.
- **The limit:** two work sessions of a CLI work at once. One at rest doesn't count. A wake over the limit waits until
  one of them rests or ends, the longest at rest first, and the dock says "waiting to wake". Resume starts it at once.
- **What it does then:** reads the cause, fixes (a conflict: `merge_main`), commits, calls `final_gate` again (a new commit owes it) and stops.
- **A session the reader paused**, or one that keeps exiting, isn't woken: the line, an inbox message's too, waits for its
  Resume. In Pair and Quiet mode nothing wakes.
- **With one PR per group** the session often builds a later group when an earlier PR needs a fix. Anvil keeps what each
  PR's session has to look at, and tells the session only between groups: before the next group starts, or, at rest, as a
  wake. It then switches the worktree to the oldest such PR's branch and names the event and its tool. `final_gate` ends
  the look, with a fix or with nothing to commit. Anvil merges the fix into the branches above, one after another; it
  leaves a conflict in the files of the first branch that has one, for the session to resolve there. A session that ended
  first, before a look or a group's final gate, still holds the next group: the queue says the goal waits on the reader and
  moves past it, and Resume brings the session back to it.
- **Resume always brings it back while its goal goes on**, also after Cancel ended it or it kept exiting: the final gate and
  the PR are this session's, so no other can take them over.
- **What ends it:** the goal's end. Its PR's merge makes the goal done and closes the session before its worktree
  goes; closing the issue, End goal and Cancel end it too. A PR closed without a merge only puts it to rest, and its
  worktree goes once no group is left to build.
- **Commits the merge left out** (a fix not pushed yet) keep the goal's branch when its worktree goes, and the inbox names
  them.
- **Only a work session** rests, wakes or ends this way: a repository session that drives a goal runs on.

### A failed check, sent to an agent

"Ask an agent to fix it" on a failed check, on a phone and a computer, sends the failure to one session. It runs only when
the reader taps it, and only in Assistant mode; Pair and Quiet mode have no button. The PR server records which session was
asked for which check and attempt (`fix_requests`), so the same failure isn't asked twice while that session is open: the
check links to it instead.

```mermaid
flowchart TD
  T[The reader taps it on a failed check] --> A{Asked already, and that session is still open?}
  A -- yes --> L[The check links to that session]
  A -- no --> G{Did a goal's work session make this PR, and is it open?}
  G -- yes --> W[Wake it: the same path as red CI, which switches to this PR's branch first]
  G -- no --> O{Does an agent session run in the worktree of this PR's branch?}
  O -- yes --> M[Send it the failure as a message from the reader]
  O -- no --> R{Fewer than two working sessions of that CLI?}
  R -- no --> N[Says which sessions run, starts nothing]
  R -- yes --> S[An ordinary session in the branch's worktree, made if missing]
  W --> L
  M --> L
  S --> L
```

- **What is sent** names the pull request, the job and the tools that read them (`ci_status`, `job_log`), never the check's
  name or its log: whoever wrote the workflow wrote those.
- **The wake** is red CI's: a session the reader paused keeps the line for its Resume, and the check says so. With one PR
  per group the PR owes the session a look, which `final_gate` ends.
- **The new session** runs the repository's default agent, or the first one in Settings › Agents when it has none, in the
  worktree that has the branch checked out, or in a new one under `worktrees/prs/`. The branch comes from the forge, unless this clone's has commits of its own. The
  worktree stays when the session ends, and the next request reuses it.
- **The limit** is the work sessions': two of a CLI at once. It counts the running work sessions and the open sessions
  this button started, which hold their place until the reader stops them.
- **It is refused, saying why,** at that limit, with no agent set up or one that can't run, for a repository that isn't
  added here, a fork's branch, and a closed pull request.

### Paused, and reopened

```mermaid
flowchart TD
    R[the reader's Pause] --> P1[paused, no mark] --> RR[only the reader's Resume or Start group reopens it: nothing typed]
    S["the queue's Stop: the running item's work session and reviews"] --> P2[paused, held by the queue]
    M[Pair or Quiet mode: every agent session] --> P3[paused, held by the mode]
    P2 -- Start, or Stop after the current goal --> H{does the other still hold it?}
    P3 -- Assistant mode --> H
    H -- yes --> W[stays paused until that lets go] --> H
    H -- no --> O[reopened in its conversation]
    O --> Q{mid-turn when it was paused?}
    Q -- yes --> C["`continue` typed once its CLI is ready, then any line that waited"]
    Q -- no --> N[comes back as it was, and any line that waited is typed]
```

- **Steered and unattended sessions pause and reopen the same way**, each driven as before. They differ only in who can
  pause them: the queue's Stop reaches only its running item, which is unattended, so a steered goal goes on.
- **The reader wins.** Resume brings any paused session back at once, whatever holds it, and a session the reader paused
  is never reopened by Anvil.
- **The next group waits for Start** when a group closes (with one PR per group: when its PR is described) while its queue is
  stopped or a mode pauses AI. A goal outside the
  queue isn't held by a stopped queue.
- **Never told to continue:** the repository session, and a session that was idle or had a question dialog open.
- **While paused** a wake doesn't reopen it, and a review's time limit stands still. The queue's hold also keeps a wake
  from a session at rest, and its turn from a review that waits for one.

## `finish_group`: a group's gate

```mermaid
flowchart TD
    A[finish_group] --> B{tree clean, steps and conditions done?}
    B -- no --> X[refused, says what is open]
    B -- yes --> H{every bug it fixes has a cause?}
    H -- no --> W[refused, with the merged changes behind the fixed lines: bug_cause, call again]
    H -- yes --> C[touched tests: scripts/test-changed.sh in the container, picked by Anvil]
    C --> D{green at the group's head?}
    D -- no --> Y[failing tests returned: fix, call again]
    D -- yes --> E[group review terminal: diff + facts + steps + group plan + deviations]
    E --> F{findings?}
    F -- yes --> Z[record_verdicts, fix Confirmed and Partly, call again]
    F -- no --> G[group closed: pushed to the WIP PR, no CI]
```

- **A bug's fix names its cause** (`bug_cause`): one merged pull request, one commit pushed straight to the default
  branch, or none with a reason. It is asked for the goal's own issue, a lane group's `Issues:`, and at the goal's last
  group the issues the goal covers. Git lists the candidates; the session, which found the cause, decides. An agent
  closing a bug with `issue_set_state` is asked the same; the reader and a merge never are.
- **The tests are Anvil's choice, not the session's**: the ones the group's diff touches.
- **The group review** reads the group's diff cold, in a dedicated read-only terminal. Its first message holds the
  group's facts, its steps with each check and output, its approval conditions, the approved group plan's decisions,
  scope and what's out of scope, and the deviations recorded for the group. It never reads the builder's notes
  (`brief.md`, progress). It judges the code against the plan as a contract.
- **Every important finding suggests a fix** (`Fix:`, last in its description): the smallest change that solves the cause
  and where it goes, or that the reviewer can't tell. The group review and the built-in AI review share one wording.
- **The session fixes the whole kind of bug**, here and at the final gate: it checks the suggestion against the code,
  fixes every other place in the goal's change with the same cause, and tests the kind of bug, not only the reported
  line. The same bug in code the goal didn't touch is fixed when small and in the way, else it becomes an issue.
- **No CI per group.** The push puts the work off the machine and in front of the reader.

## The final gate, once per PR

```mermaid
flowchart TD
    A[last group on the PR closed: the work session calls final_gate] --> D[goal verify: completeness, every fact's test at the head and at the base, departures]
    D --> B{2 or more groups on this PR?}
    B -- yes --> C[final review, once: the built-in AI review of the PR's whole diff, with the goal plan and what the verify found]
    B -- no --> F
    C --> F{findings?}
    F -- yes --> G[one fix round: verdicts, fixes, final_gate again] --> V[the fixes' touched tests and every fact's test, no second review]
    V --> H
    F -- no --> H[the work session writes the title and description, which takes WIP off]
    H --> I{CI passed at this head already?}
    I -- yes --> K[waits on the reader]
    I -- no --> J[CI runs once: the forge's CI, or local checks for a Local PR]
    J -- red --> L[work session fixes, pushes] --> I
    J -- green --> K
```

- **The work session calls `final_gate`** once the last group on a PR is closed, however it closed; Anvil owes it that call.
- **Each PR has its own gate**, kept apart on the goal page. It covers its groups' facts and steps alone, and its base is
  where its branch left the one it goes into. The goal's last PR stands for the whole goal: its gate also runs every
  earlier fact's test at the head (at the base it reports what that PR's own gate saw, and "not proven" when it merged without one). A goal with one PR has one, over every group. Below, "the goal's" is the PR's.
- **Goal verify**, always and first: the final review is given what it found.
  - *completeness:* every step and approval condition done, every accepted fact assigned to a group;
  - *correctness, checked by code:* every fact's named test exists and passes at the final head, so a later group
    can't break an earlier group's fact unseen; and it fails without the goal's change (Anvil runs the final test
    files against the goal's base code). A test that passes either way proves nothing and is a finding. The command is
    the latest step verify that names the test, else the latest that names its module or file (a browser test's file
    may be filtered by part of its name, `-g "part"`, or by several, `-g "a|b"`), which counts only when its output
    shows the test passing. A shell test script (`bash scripts/x.test.sh`) prints no test names, so how it ends counts
    for all its tests, in a verify joined only by `&&`; at the base it fails only when it is the whole verify and prints
    a `FAIL` line.
    A verify that pipes `cargo test` through a filter is read by all cargo printed, not by what the filter kept.
    "Checked by hand" facts are judged by the final review, when the PR has one;
  - *coherence:* the plan's decisions followed, every departure recorded.
- **Final review:** only for a PR with several groups: the built-in AI review of its whole diff, in the AI review panel,
  with the goal plan, every deviation and the verify's results passed in (its checkout has no `.anvil-goals/`). A PR of
  one group skips it, the goal's last one too: its group review read the same diff, over a base that has the groups
  before it, and a review of what merged already could hold nothing back. The goal verify still runs every fact's test.
  One that can't run (no model) or was stopped
  never holds the goal; the answer and the inbox say why. One that failed (its answer can't be read, its time limit) is not
  done: the next `final_gate` runs it again. When it fails twice in a row, on any head, the PR is held: the gate doesn't pass,
  the inbox tells the reader why, and the session isn't nudged until they have looked.
- **One fix round** for all findings together: verdicts, fixes, then `final_gate` again, which runs the fixes' touched
  tests and every fact's test and starts no second review. Then `write_pr_description` takes `WIP:` off and starts CI.

## The PR and CI

- **A large PR says so, and nothing is held for it.** After each `commit` Anvil counts the PR's changed lines (added plus
  removed, since the branch it goes into), without lockfiles, generated files and fixtures. Over 5,000, the answers of
  `commit` and `complete_step` and the goal page say how many (`anvil_core::diff::size`).
- **The PR opens as `WIP:` when the goal plan is approved**, with the goal plan as its description, and each group's
  close pushes to it. With one PR per group that is group 1's; each later one opens when its group starts. The reader can read and comment on each group as it lands: Anvil tells the work session of a
  comment, waking it when it is at rest, and `pr_comments` reads it.
- **Renaming the issue renames its unfinished goal**, not what exists already: branches, worktrees and open pull requests
  keep their names. A close puts back a missing `WIP:` and leaves the rest of the title alone.
- **No CI runs while the title starts with `WIP:`.** `finish_group` already ran the touched tests.
- **Editing a PR's title or description has no effect on CI**, whatever its state or last result.
- **Anvil starts the one CI run itself:** once `WIP:` is off it adds the label `run-ci`, and the workflow runs on that
  (`docs/continuous-integration.md`). A head that already passed gets no new run; a later push runs by itself.
- **Where a goal's PR opens** is asked once, for its first: in Anvil when the repository has "Keep pull requests in Anvil"
  on (the Local page), else on Forgejo when origin is on the signed-in Forgejo, else in Anvil. Its later PRs open where
  the first did, whatever changed since (`docs/decisions.md`, The goal flow on Local).
- **CI runs once per head, in one place.** A forge PR's CI is the forge's; a Local PR's CI is the local checks. Anvil
  never runs both on one commit, and a head that already passed is not run again.
- **The work session writes the PR's final title and description** (`write_pr_description`) once the final gate passed.
- **Anvil posts "Ready to merge" to the inbox once per PR**, when CI passed at the commit the final gate passed at,
  also after a fix round. Red CI posts nothing: it wakes the session. A goal with no pull request, or a commit with no
  workflow files, has no CI to wait for: it is posted at once. On Local, a repository's saved commands count as CI to
  wait for when the commit has no workflow files. With workflow files but no run on the pull request, it is
  posted at the watcher's second look at that head. A Local PR's own checks gate decides for it, not its listed jobs. The PR watcher
  reports CI's end; the goals actor decides and posts. The thread closes when its PR merges, or at End goal. It
  waits for the reader, except when the contact merges the item: then it only reports, and asks the reader nothing.
- **The merge** is the reader's, or the contact's through `merge_pr` when Orchestrate is on in the repository and its
  work queue is started, "merges PRs" is on, the reader didn't mark the queued item "I merge this one", and every gate
  passes. Only the reader merges past checks that haven't passed ("Merge anyway" on the PR page, `docs/decisions.md`);
  the goal then ends as after any merge. Stopping the queue, at once or after the current goal, keeps Orchestrate on for
  the next Start; until then the contact is woken neither to merge nor to fill the queue. Only "Stop orchestrating"
  turns it off.

### One PR per group: merged oldest first

```mermaid
flowchart TD
    A[the oldest open PR passes its gate and CI] --> B["Ready to merge", for this PR only]
    B --> C[the reader or the contact merges it into the default branch]
    C --> D{is the PR above still being built?}
    D -- no --> E[Anvil merges the landed commit into every finished branch above, oldest first, and pushes them]
    D -- yes --> F[nothing moves under the session: the sync runs when its group closes, before its gate]
    F --> E
    E --> G[the next PR points at the default branch; its CI runs there]
    G --> A
    E -- conflict --> H[the PR above and its branch stay as they were]
```

- **Only the oldest open PR merges.** `merge_pr` takes that one, and its gates read its own groups' findings and head.
  Anvil's PR page refuses a stacked one for the reader too, and names the one that goes first.
- **A PR that owes a fix holds itself and those above it** while the goal's session lives: red CI, an AI review with
  findings, a comment or a conflict. The refusal names it.
- **A PR closed without a merge stops the stack**: nothing above it merges and no group starts. The goal page,
  `goal_status` and the queue name it. Reopening it goes on; End goal leaves the rest to the reader. Group done
  gives it up: its commits land with the next PR, which Anvil points at the branch the given-up one went into once its own
  group is closed. When the given-up one had no gate, the next one's covers its facts and steps too.
- **End goal and Cancel keep what merged.** Those groups stay done, and open PRs stay open and merge on their own from then
  on. The worktree goes once no group's branch needs it.
- **"Ready to merge" waits its turn:** a PR whose gate and CI passed is announced once it is the oldest and up to date.
- **After a merge, each PR above still shows its own group's changes alone**, also where two groups changed the same
  line: the sync takes the squash as the work the branch already holds. Finished and gated heads move with the branch.
- **What is owed is read each time**, from the database, git and the forge: a sync cut short runs again at the next look. One that
  conflicts isn't tried again until a branch it reads moves.
- **On a forge**, a merge can delete the branch below, which closes the PR above. Anvil pushes that branch back, opens the
  PR again and points it at the default branch, then deletes the branch. For a PR being built it keeps the branch until
  its group closes.
- **A merged branch goes** once no open PR is based on it. One with commits its merge left out is kept, and the inbox
  names them.
- **A stacked PR merged on the forge's own page**, into the branch below, counts as part of the PR below: it is done when that
  one merges.
- **The goal is done, and its issue closes, with the last PR.** Earlier descriptions say `Part of`, the last `Closes`. An
  issue the goal is for, or covers, stays open until then, also when one of the PRs is linked to it.
- **In the work queue** the goal holds one slot of the open-PR limit, until none of its PRs is open.

## Flow, steered

One PR for the goal:

```mermaid
sequenceDiagram
    actor R as Reader
    participant W as Work session
    participant A as Anvil
    participant C as Plan council
    participant V as Group review (per group)
    participant F as PR + CI

    R->>A: /goal <issue>
    A->>W: worktree and branch made, work session started in it
    W->>R: restatement, then the grill, in the terminal
    R->>W: answers, one question at a time
    W->>A: interview (if questions are left), facts
    A->>R: cards
    R->>A: approve
    W->>A: propose_plan
    A->>C: facts and plan
    C->>A: record_council
    A->>W: its challenges
    W->>A: propose_plan, a resolution for each
    A->>R: goal plan card, with challenges and resolutions
    R->>A: approve
    A->>F: PR opens as WIP (goal plan as description), no CI
    loop each group
        W->>A: propose_steps
        alt departs from the goal plan
            A->>R: group plan card
            R->>A: approve
        else matches
            A->>A: approved, recorded
        end
        W->>A: complete_step per step
        W->>A: finish_group
        A->>A: touched tests
        A->>V: review
        V->>A: record_review
        W->>A: verdicts, fixes, finish_group until clean
        A->>F: push the group, no CI (WIP)
        F-->>R: reader may read and comment
        R-->>W: a comment wakes the session
    end
    W->>A: final_gate
    A->>A: goal verify, then final review (2 or more groups on the PR)
    W->>A: verdicts, one fix round, final_gate again
    W->>A: write_pr_description
    A->>F: WIP removed, then the label run-ci: CI runs once
    F-->>R: CI, merge state
    A-->>R: "Ready to merge" in the inbox, once CI passed
    W->>W: idle: at rest, its CLI stopped
    F-->>W: red CI, findings, a comment, a conflict: Anvil wakes it
    W->>A: fix, commit, final_gate again
    R->>F: approve, merge
    A->>W: goal done, issue closed: session ends
```

One PR per group, from the goal plan's approval on. Proposals, steps and reviews inside a group are as above:

```mermaid
sequenceDiagram
    actor R as Reader
    participant W as Work session
    participant A as Anvil
    participant P as PRs + CI
    participant M as Default branch

    R->>A: approves the goal plan, one PR per group
    A->>P: group 1's PR opens as WIP
    loop each group
        opt not the first
            A->>P: branch on top of the group before, its PR opens as WIP into that branch
        end
        W->>A: plan, build, finish_group (tests, group review)
        opt the PR below merged meanwhile
            A->>P: brings this branch up to date, points its PR at the default branch
        end
        W->>A: final_gate (this group's facts), one fix round
        opt the last group
            A->>A: every fact's test, then the whole-goal review, once
        end
        W->>A: write_pr_description
        A->>P: WIP comes off, CI runs
        opt an earlier PR owes a fix and a group is left
            A->>W: the worktree on that PR's branch, the event and its tool
            W->>A: fix, commit, final_gate
            A->>P: the fix is merged into the branches above
        end
        A->>W: the next group starts, with no wait for a merge
    end
    W->>W: idle: at rest, woken on the branch of a PR that needs it
    loop oldest first, each once it passes, also while a later group is built
        P-->>R: "Ready to merge", for the oldest
        R->>P: approve, merge
        P->>M: squash
        A->>P: brings the finished branches above up to date, points the next at the default branch, CI runs again
    end
    A->>W: last one merged: goal done, issue closed, session ends
```

## Flow, automated

The same diagrams, with these substitutions:
- **Setup stays steered.** The reader runs the goal's setup in its work session (the diagram up to the goal plan's
  approval). Only then can the goal be queued: a Work or Idea issue never queues as a one-shot, and a bug or a
  correction always can.
- **Reader → point of contact** for every build gate: a departing group plan and a one-shot's plan. Never for a goal's
  interview, facts or goal plan.
- **Anvil's wake → the contact's**, for a session the queue drives: Anvil tells the contact what changed on the PR
  (CI's end, findings, a comment, a conflict), and the contact reports it in the inbox, then wakes the session with a
  message. With no contact that answers everything running, Anvil wakes the session itself, as in a steered run.
- **The work queue resumes the work session** at the plan of the goal's next group not started, instead of the reader
  steering it. A one-shot or a fix for a red main has no setup: the queue starts its work session at the group plan.
  Cancelling the running group takes the item off the queue; queued again, the goal goes on with that group.
- **A red `main` holds the queue until a run passes**: only its fix starts, past the open-PR limit. A run still going
  holds nothing after a green one (`docs/continuous-integration.md`). The running item goes on: its work session is told
  once that `main` is red, so it doesn't chase a failure that isn't its own, and once that it is green, so it takes
  `main` in before its PR is ready. The fix's session is told neither.

One PR per group, automated. Building never waits for a merge, and merging never waits for the last group:

```mermaid
flowchart TD
    Q[The queue starts the approved goal] --> G[Build the next group, on top of the one before]
    G --> CL[finish_group passes: the group closes]
    CL -. it was the last group .-> QN[The queue moves on]
    CL --> GA[Its own final gate, description, CI. The last one's gate has the whole-goal review]
    GA --> N{groups left?}
    N -- no --> WR[The session rests, woken when a PR needs it]
    N -- yes --> FX{does an earlier PR owe a fix?}
    FX -- yes --> FI[The session fixes it on its branch, Anvil carries it up] --> FX
    FX -- no --> G
    GA -. meanwhile .-> L{is the oldest PR up to date, its gates and CI passed?}
    L -- yes --> ME{merges PRs on, and not marked I merge this one?}
    ME -- yes --> CM[The contact merges it]
    ME -- no --> RM[It waits for the reader, building goes on]
    CM --> S[Anvil brings the finished branches above up to date, points the next PR at the default branch]
    RM -- merged --> S
    S -- PRs left --> L
    S -- last one --> E[Goal done, issue closed]
```

## Goal state has one owner

Every change to a goal's or a group's state is a message to the goals actor, applied inside its loop against the state
as it is then. Off-loop jobs (cancelling sessions, reading forges, git) do only the slow I/O and send their result
back as a message. One transition decides a goal's end (done, ended, cancelled), and with it the work session's end
when the issue closes. No job writes `goals` or `goal_groups` from outside the loop.

## Safety

- **Steered:** the work session has the repository terminal's defaults; the reader watches it.
- **Unattended:** the work session gets no web-research servers, so nothing untrusted reaches a session that can
  write. Per-phase process fences (restarting the CLI read-only while planning) would lift this; they are not built.
- Every session keeps the profile rules all sessions have: no credential reads, no disk-wide searches, a network
  allowlist, and the MCP token only in a terminal agent's environment.

## Not part of this flow yet

- Per-phase process fences (see Safety).
- A documentor seat at the goal's end (ANVIL-329).
- Bugs without a goal (ANVIL-354); the reviewer's model differing from the builder's (ANVIL-348); queue policy.
