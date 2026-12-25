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
    Finish --> GroupPlan: next group
    Finish --> FinalGate: last group
    FinalGate --> FinalGate: fix round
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
   - **Each fact names the test that will prove it**: a test in any existing suite (Rust, Playwright, unit), by file
     and name, or "checked by hand" for what no test can show (how a screen feels, how a doc reads). The session
     writes the names; the reader approves the facts, not the names. Anvil and the reviews hold the names to account.
   - **The plan council** reads the goal plan before the reader does: a read-only session on the review-session
     setting (pick a model other than the builder's there) tries to break it (a missed requirement, a wrong assumption
     about the code, a fact no step proves, a test name that can't prove its fact, a part of the issue left out without
     the reader's word, a group that makes a design for approval). Its first message names the goal's issues, which it
     reads itself. Its challenges are `propose_plan`'s
     answer, like a refusal; the session revises the plan and proposes it again with a resolution for each, and the
     plan reaches the reader with both. Design is where goals go wrong; this is its gate.
   - **It never holds the plan** once its turn on its model has come (below). A council that is stopped, keeps exiting, stays silent through two stall retries, passes the
     review time limit or can't start sends the plan on, marked "the council did not report". A plan revised after the reader's denial goes straight
     back to the reader: one council per goal.

   Anvil makes the goal's worktree and branch when the goal starts, and the work session runs there from setup on,
   committing nothing until its first group. When the goal plan is approved, the session stays and waits for group
   1's plan, and Anvil opens the PR as `WIP:` with the goal plan as its description.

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
4. **Finish.** `finish_group` (below), until clean. Then the next group's plan, in the same session and worktree.
5. **Final gate**, after the last group (below).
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
- **final checks:** every group is closed; the final gate hasn't passed, or the PR's description isn't written.
- **waiting on CI:** the PR's CI hasn't passed at the commit the final gate passed at, red CI included. A later fix
  waits again.
- **waiting to merge:** its CI passed there, or there is none to wait for.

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
  an inbox message (one that tags it, a reply in a thread it started, an answer to its question). Anvil resumes its
  conversation and types one fixed line naming the event and the tool that reads it, never the comment or the check's
  own text. CI that passed, a review with no findings and its own comments don't wake it.
- **The limit:** two work sessions of a CLI work at once. One at rest doesn't count. A wake over the limit waits until
  one of them rests or ends, the longest at rest first, and the dock says "waiting to wake". Resume starts it at once.
- **What it does then:** reads the cause, fixes (a conflict: `merge_main`), commits, calls `final_gate` again (a new commit owes it) and stops.
- **A session the reader paused**, or one that keeps exiting, isn't woken: the line, an inbox message's too, waits for its
  Resume. In Pair and Quiet mode nothing wakes.
- **Resume always brings it back while its goal goes on**, also after Cancel ended it or it kept exiting: the final gate and
  the PR are this session's, so no other can take them over.
- **What ends it:** the goal's end. Its PR's merge makes the goal done and closes the session before its worktree
  goes; closing the issue, End goal and Cancel end it too. A PR closed without a merge only puts it to rest, and its
  worktree goes once no group is left to build.
- **Commits the merge left out** (a fix not pushed yet) keep the goal's branch when its worktree goes, and the inbox names
  them.
- **Only a work session** rests, wakes or ends this way: a repository session that drives a goal runs on.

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
- **The next group waits for Start** when a group closes while its queue is stopped or a mode pauses AI. A goal outside the
  queue isn't held by a stopped queue.
- **Never told to continue:** the repository session, and a session that was idle or had a question dialog open.
- **While paused** a wake doesn't reopen it, and a review's time limit stands still. The queue's hold also keeps a wake
  from a session at rest, and its turn from a review that waits for one.

## `finish_group`: a group's gate

```mermaid
flowchart TD
    A[finish_group] --> B{tree clean, steps and conditions done?}
    B -- no --> X[refused, says what is open]
    B -- yes --> C[touched tests: scripts/test-changed.sh in the container, picked by Anvil]
    C --> D{green at the group's head?}
    D -- no --> Y[failing tests returned: fix, call again]
    D -- yes --> E[group review terminal: diff + facts + steps + group plan + deviations]
    E --> F{findings?}
    F -- yes --> Z[record_verdicts, fix Confirmed and Partly, call again]
    F -- no --> G[group closed: pushed to the WIP PR, no CI]
```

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

## The final gate, once

```mermaid
flowchart TD
    A[last group closed: the work session calls final_gate] --> D[goal verify: completeness, every fact's test at the head and at the base, departures]
    D --> B{2 or more groups?}
    B -- yes --> C[final review, once: the built-in AI review of the whole diff, with the goal plan and what the verify found]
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

- **The work session calls `final_gate`** once the last group is closed, however it closed; Anvil owes it that call.
- **Goal verify**, always and first: the final review is given what it found.
  - *completeness:* every step and approval condition done, every accepted fact assigned to a group;
  - *correctness, checked by code:* every fact's named test exists and passes at the final head, so a later group
    can't break an earlier group's fact unseen; and it fails without the goal's change (Anvil runs the final test
    files against the goal's base code). A test that passes either way proves nothing and is a finding. "Checked by
    hand" facts are judged by the final review;
  - *coherence:* the plan's decisions followed, every departure recorded.
- **Final review:** the built-in AI review of the whole goal's diff, in the AI review panel, with the goal plan, every
  deviation and the verify's results passed in (its checkout has no `.anvil-goals/`). A 1-group goal skips it: its
  group review read the same diff. One that can't run never holds the goal; the answer and the inbox say why.
- **One fix round** for all findings together: verdicts, fixes, then `final_gate` again, which runs the fixes' touched
  tests and every fact's test and starts no second review. Then `write_pr_description` takes `WIP:` off.

## The PR and CI

- **The PR opens as `WIP:` when the goal plan is approved**, with the goal plan as its description, and each group's
  close pushes to it. The reader can read and comment on each group as it lands: Anvil tells the work session of a
  comment, waking it when it is at rest, and `pr_comments` reads it.
- **No CI runs while the title starts with `WIP:`.** `finish_group` already ran the touched tests.
- **Removing `WIP:` starts the one CI run** (`pull_request` `edited`; checked on this Forgejo 2026-12-22:
  the `WIP:` run was skipped, and the title edit started one).
- **CI runs once per head, in one place.** A forge PR's CI is the forge's; a Local PR's CI is the local checks. Anvil
  never runs both on one commit, and a head that already passed is not run again.
- **The work session writes the PR's final title and description** (`write_pr_description`) once the final gate passed.
- **Anvil posts "Ready to merge" to the inbox once per goal**, when CI passed at the commit the final gate passed at,
  also after a fix round. Red CI posts nothing: it wakes the session. A goal with no pull request, or a commit with no
  workflow files, has no CI to wait for: it is posted at once. With workflow files but no run on the pull request, it is
  posted at the watcher's second look at that head. A Local PR's own checks gate decides for it, not its listed jobs. The PR watcher
  reports CI's end; the goals actor decides and posts. The thread closes when the goal is done, or at End goal. It
  waits for the reader, except when the contact merges the item: then it only reports, and asks the reader nothing.
- **The merge** is the reader's, or the contact's through `merge_pr` when Orchestrate is on in the repository, "merges
  PRs" is on, the reader didn't mark the queued item "I merge this one", and every gate passes.

## Flow, steered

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
    A->>A: goal verify, then final review (2 or more groups)
    W->>A: verdicts, one fix round, final_gate again
    W->>A: write_pr_description
    A->>F: WIP removed, CI runs once
    F-->>R: CI, merge state
    A-->>R: "Ready to merge" in the inbox, once CI passed
    W->>W: idle: at rest, its CLI stopped
    F-->>W: red CI, findings, a comment, a conflict: Anvil wakes it
    W->>A: fix, commit, final_gate again
    R->>F: approve, merge
    A->>W: goal done, issue closed: session ends
```

## Flow, automated

The same diagram, with two substitutions:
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
