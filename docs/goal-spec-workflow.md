# Goal workflow

How a goal runs, from its issue to the issue's close, steered by the reader or run by the work queue. This doc is the
source of truth for that flow: a change to the flow changes this doc in the same PR, and a diagram that doesn't match
the code is a bug.

*Status (2026-12-21): written ahead of the code. The goal that builds it is the first to follow it. Until it merges,
Anvil runs the previous flow, which is in this file's git history.*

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
| **Group review** | one terminal per group, read-only | its findings and a verdict per fact |

## Sessions

| Session | Started by | Lives | Fence |
|---|---|---|---|
| **Work**, one per issue | the reader (`/goal`); the work queue resumes it for a goal the reader set up, or starts it for a one-shot | until the issue closes; paused when idle, resumed in the same conversation (`--resume`) | steered: the repository terminal's defaults; unattended: no web research |
| **Group review**, one per group | `finish_group` | until `record_review` | read-only; none of the builder's context |
| Plan council | the goal plan's proposal, before the reader sees it | a run with a report, not a session; a different model from the builder | none needed |
| Final review and verify | the final gate | a run with a report, not a session | none needed |

A 2-group goal opens 3 terminals: 1 work session and 2 group reviews. A one-shot starts its work session at the group
plan: there is no setup.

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
    Ready --> Paused: waits on CI, review, reader
    Paused --> Fixing: woken (red CI, comments, conflict)
    Fixing --> Paused: pushed
    Paused --> [*]: issue closed
```

1. **Setup, always with the reader.** The work session grills the reader, then proposes the interview, the facts and
   the goal plan, each a card only the reader decides. A goal can be queued for an automated build only after this.
   - **Each fact names the test that will prove it**: a test in any existing suite (Rust, Playwright, unit), by file
     and name, or "checked by hand" for what no test can show (how a screen feels, how a doc reads). The session
     writes the names; the reader approves the facts, not the names. Anvil and the reviews hold the names to account.
   - **The plan council** reads the goal plan before the reader does: a different model from the builder tries to
     break it (a missed requirement, a wrong assumption about the code, a fact no step proves, a test name that
     can't prove its fact). The session resolves each challenge, and the plan reaches the reader with the council's
     notes and their resolutions. Design is where goals go wrong; this is its gate.

   When the goal plan is approved, Anvil makes group 1's worktree and branch, moves the session into it, and opens
   the PR as `WIP:` with the goal plan as its description.
2. **Group plan.** The session writes each group's plan against the code as it now is, and proposes it with
   `propose_steps`. Anvil compares its steps and facts with the goal plan's for that group:
   - **the same:** the group is approved at once, recorded on the goal page;
   - **a step added, dropped or changed:** it waits for the reader or the contact;
   - **a fact added, dropped or changed:** that changes the goal's design, so it waits for the reader, even in an
     automated run.

   A one-shot has no goal plan, so its group plan always waits.
3. **Build.** Each step through `complete_step`: Anvil runs its verify. A departure is recorded with
   `record_deviation`.
4. **Finish.** `finish_group` (below), until clean. Then the next group's plan, in the same session and worktree.
5. **Final gate**, after the last group (below).
6. **Ready, paused, woken.** The PR waits on the reader. The session stays, paused, until the issue closes. Anything
   that needs a fix wakes it in the same conversation: red CI, review findings, the reader's comments, a conflict
   with main.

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
- **No CI per group.** The push puts the work off the machine and in front of the reader.

## The final gate, once

```mermaid
flowchart TD
    A[last group closed] --> B{2 or more groups?}
    B -- yes --> C[final review: built-in Local changes review of the whole diff, with the goal plan and deviations]
    B -- no --> D
    C --> D[goal verify: completeness, every fact against the whole diff, plan decisions followed]
    D --> F{findings?}
    F -- yes --> G[one fix round for everything] --> C
    F -- no --> H[WIP removed from the PR title]
    H --> I{CI passed at this head already?}
    I -- yes --> K[waits on the reader]
    I -- no --> J[CI runs once: the forge's CI, or local checks for a Local PR]
    J -- red --> L[work session fixes, pushes] --> I
    J -- green --> K
```

- **Final review:** the built-in Local changes review of the whole goal's diff, with the goal plan and every
  deviation passed in (its checkout has no `.anvil-goals/`). A 1-group goal skips it: its group review read the same
  diff.
- **Goal verify**, always, as a run with a report:
  - *completeness:* every step and approval condition done, every accepted fact assigned to a group;
  - *correctness, checked by code:* every fact's named test exists and passes at the final head, so a later group
    can't break an earlier group's fact unseen; and it fails without the goal's change (Anvil runs the final test
    files against the goal's base code). A test that passes either way proves nothing and is a finding. "Checked by
    hand" facts are judged by the final review;
  - *coherence:* the plan's decisions followed, every departure recorded.
- **One fix round** for all findings together, then `WIP:` comes off.

## The PR and CI

- **The PR opens as `WIP:` when the goal plan is approved**, with the goal plan as its description, and each group's
  close pushes to it. The reader can read and comment on each group as it lands; a comment wakes the work session.
- **No CI runs while the title starts with `WIP:`.** `finish_group` already ran the touched tests.
- **Removing `WIP:` starts the one CI run** (`pull_request` `edited`). *Experiment:* if Forgejo doesn't start a run
  on the title edit, Anvil pushes an empty commit after removing `WIP:`.
- **CI runs once per head, in one place.** A forge PR's CI is the forge's; a Local PR's CI is the local checks. Anvil
  never runs both on one commit, and a head that already passed is not run again.
- **The work session writes the PR's final description** at the final gate. There is no separate description
  session.
- **The merge** is the reader's, or the contact's through `merge_pr` when "merges PRs" is on and every gate passes.

## Flow, steered

```mermaid
sequenceDiagram
    actor R as Reader
    participant W as Work session
    participant A as Anvil
    participant V as Group review (per group)
    participant F as PR + CI

    R->>W: /goal <issue>
    W->>A: interview, facts, goal plan
    A->>R: cards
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
    A->>A: final gate (review, verify)
    W->>A: one fix round
    A->>F: WIP removed, CI runs once
    F-->>R: CI, merge state
    R->>W: wake: fix
    R->>F: approve, merge
    A->>W: issue closed: session ends
```

## Flow, automated

The same diagram, with two substitutions:
- **Setup stays steered.** The reader runs the goal's setup in its work session (the first four lines of the
  diagram). Only then can the goal be queued.
- **Reader → point of contact** for every build gate: a departing group plan, a one-shot's plan, and every wake after
  the PR (it reports red CI and the merge state in the inbox, then wakes the work session). Never for a goal's
  interview, facts or goal plan.
- **The work queue resumes the work session** at group 1's plan, instead of the reader steering it. A one-shot or a
  fix for a red main has no setup: the queue starts its work session at the group plan.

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

## Open

- **Does a paused work session count against the 2-Claude limit?** Proposed: no. A wake that would exceed the limit
  waits its turn.
