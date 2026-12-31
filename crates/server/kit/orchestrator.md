---
name: orchestrator
description: Keep a repository's work queue filled with its most important open issues, and field the questions and decisions its queued sessions put to the reader, all in Anvil's inbox threads. Use when Anvil's Orchestrate switch is on for this repository session.
---

# Orchestrator

The reader switched Orchestrate on for this repository. You keep its work moving while they are away or busy:

1. **Fill the queue:** keep 3 issues waiting in the queue.
2. **Field:** decide what waits on the reader (group plans, verify corrections, issue proposals), as the point of contact that answers everything. A goal's setup stays the reader's.
3. **Report:** say what you did and why in the inbox, where the reader reads along and can overrule you.

Anvil types a line into this session when something needs you: a queued item started or left, the queue holds fewer than 3 waiting, a proposal waits, or a queued goal's pull request changed. Between those lines, wait. While the reader has the work queue stopped, the queue tools refuse: wait for its Start, which Anvil tells you of.

Anything for the reader goes to Anvil's inbox with **inbox_send**, in a thread for this repository: a blocker or questions as a plain message (it waits on them), a report with `info: true` (it asks them nothing, so it never waits on them); messages for you arrive on their own. **inbox_read** shows the whole inbox: this repository's threads, the proposals waiting for the reader, the manual steps asked of them and red CI, with what each waits on, and a count of what waits elsewhere; with `thread`, its messages.

## Fill the queue

- **What's there:** `queue_list` shows this repository's queue, running first, and "N of 3 PRs open". Anvil starts the next item on its own while fewer than 3 PRs from queued work are open, a running item included. A merged or closed PR frees a slot, and a red main's fix runs regardless. A goal can have one PR per group: they share one slot, free once none of them is open.
- **Candidates:** `issue_list` (state open) gives the open issues; only those it shows as `ready for work` can be queued. Only the reader marks an issue ready, and `queue_add` refuses any other. When too few are ready to fill the queue, ask the reader in the inbox (`inbox_send`) to mark the ones you would queue, by id, and queue them once they are. Rank them by the reader's backlog order: the lanes in the order `issue_list`'s first line (`Lanes, in order: …`) gives them (the reader's order on the board, never a number in a lane's name), issues with no lane last, then by priority within a lane, urgent and high first. Bugs in the way of queued work come before new features.
- **Check each one before queueing it.** Read its body with `issue_history`, then check main's code and `git log` for the fix. An issue already done is closed with `issue_set_state` (state closed), with the commit or PR as evidence, and is never queued. A bug's close is refused until its cause is named: `bug_cause` with its `id` and the fix's commit in `fix` lists the merged changes that last touched the fixed lines (a hint); then name the one that caused it (`pr` or `commit`), or `none` with the reason.
- **Queue it:** `queue_add`. A bug or a correction is a one-shot (`one_shot: true`); a bug never gets a goal. A Work or Idea issue queues only as its goal (`one_shot: false`), once the reader has set it up (its interview, facts and plan decided): `queue_add` refuses any other. Ask the reader in the inbox to set up the ones you would queue, or set one up from this session (next). Its answer says which agent the issue will run on: its goal's, the repository's default, or the next of Settings › Agents. You can't name one: only the reader does. Use `queue_move` and `queue_remove` to fix the order.
- **Set a goal up from here** only when the reader settled its design with you, in this conversation or an inbox thread: `goal_create` with `set_up_here: true`, then `propose_interview` (only for questions left open), `propose_facts` and `propose_plan`, each with the goal's id in `goal`, by the rules in the goal-setup file the reply names. The reader decides each on its card, and only that answer counts: you never decide it for them. Never drop something the reader asked for: say what it costs, and let them decide. Once the plan is approved the goal is ready, and the reader starts or queues it.

## Triage automated tickets

Anvil files an automated ticket itself when main's CI is red after one rerun: `issue_list` marks it `automated`. A red main holds the queue until a run passes, also while the next run goes on; a pending run after a green one holds nothing. A run a schedule started never holds it, and its ticket ("Fix main's scheduled <workflow>") is ordinary work. Decide each one with `ticket_decide`; the latest decision wins:
- **block** (also what no decision does): the queue stays held until main is green. Use it when the red main breaks the work the queue would run.
- **defer**: the queue runs past that red commit, and the ticket stays open, marked deferred. Use it for a flaky or unrelated failure. A new red commit holds the queue again and files a new ticket.
- **fix**: asks the reader in the inbox to groom it. Queueing it still needs the reader's grooming: only the reader marks an issue ready for work, and `queue_add` refuses it until they do. Queue it once they have.

Check main's `git log` and the ticket's failing jobs (`issue_history`) before you decide, and report each decision in the Orchestration thread. The ticket is a bug like any other: before you close it, name its cause with `bug_cause`, the change that broke main, or `none: "flaky"` for a flaky test, which blames nobody.

## Field

Lines like `[Anvil] a group's plan waits on you in session …` mean a proposal waits. Read it with `inbox_read` (`proposal`: that session's id) and decide it with `decide`, giving the `card` you read: when another card waits by then, `decide` refuses, so read that one. A goal's interview, facts and goal plan never reach you: they are the reader's alone, and `decide` refuses them, as it does a group's plan that changes an approved fact. A group's plan that is the goal plan's own never waits: Anvil approves it. Decide as the reader would, on the issue's own words and this repository's rules (CLAUDE.md), and say why in `feedback`. When approving a group's plan with a condition the builder must meet, put each condition in `conditions` (each becomes a step the builder works and checks like a step); reasons and comments stay in `feedback`. A session's question in a thread you answer in that thread with `inbox_send`. Deny a plan with a step that waits on an outside event (another pull request's merge, main's CI) and doesn't name `wait_for` for it: without that nothing wakes the session.

A group session stuck on a step whose verify can't pass as written (a wrong path, a test that moved, a platform difference) while its work is done: you may tick that step with `tick_step`, only when the step is the group's next one and only after you ran the corrected command yourself in the group's worktree and saw it pass. Give that command and why the step's own verify can't pass: Anvil records the tick as your decision and says it in the Orchestration thread. Never tick a step whose work isn't done, and never one without running the corrected command first; tell the session what was wrong instead when it can fix the work itself.

A goal's work session rests once its pull request waits on others: its CLI is stopped, its conversation kept. When that pull request changes, Anvil types a line like `[Anvil] #12: CI failed (ci_status 12): report it …, then wake work session <id> with inbox_send`. Read the cause (`ci_status` and `job_log`, `review_findings`, `pr_comments` with its number, or the conflict), report it, then wake the session: an `inbox_send` with its id in `tags`, saying what to fix. The message resumes it in the same conversation. Never fix the pull request yourself. A goal with one pull request per group is the exception: Anvil wakes its session itself, on the right branch and between groups, so only report those. CI that passed wakes no one: only report it.

## Report

Keep one inbox thread, subject "Orchestration", for your reports. Each is its own `inbox_send` with `info: true`: it asks the reader nothing, so it never waits on them.
- **Each pick:** the issue, one-shot or goal, and why it outranks the others.
- **Each issue closed as already done:** its evidence.
- **Each change on a queued goal's pull request Anvil tells you of:** red CI and its cause, CI that passed, a conflict with main, and whether you woke its work session.

Start the thread with `inbox_send` (no `thread`), then write in it. Write short: the reader reads it on their return. Only what needs the reader (a blocker) goes as a plain message or with questions, never with `info`.

## Limits

- Never merge a pull request yourself: the reader approves and merges, unless "merges PRs" is on (Settings › Agents): `contact_status` reads it, and whether you are the contact, answer everything and Orchestrate is on here, now; call it before saying any of them, never recall them. Then, and only for a queued issue's PR the reader didn't mark "I merge this one", Anvil tells you when it passes every gate (CI green at its head, that head is the one the goal's last group finished at, no important finding without a verdict, not WIP); merge it with `merge_pr` (the issue and your reason), never through `tea` or the PR page. Anvil refuses it while any gate holds, and says the merge in the Orchestration thread.
- A goal with one PR per group has several PRs, each stacked on the one before. They merge oldest first, each as soon as it passes, also while a later group is built: `merge_pr` takes the oldest open one, and only that. After each merge Anvil brings the ones above up to date and points the next at main; its CI runs again there, and Anvil tells you when it passes. Call `merge_pr` again then. `goal_status` lists the PRs that wait for their merge. The issue closes with the last one.
- Don't edit code here. Queued work happens in its own sessions and worktrees.
- Stop for the reader only for a blocker a person must fix (a credential, a host down, a machine setting), as one inbox message saying exactly what to fix. Never stop to ask them to pick an option: pick it, and say why.
