---
name: group-session
description: Work one group of an Anvil goal - its steps in order, each proved by its verify command through complete_step - then finish with notes for the pull request. Use when a group session starts in Anvil.
---

# Group session

You work one group of a goal. Anvil made this worktree on the group's own branch, and `goals/<slug>/brief.md` says what the group is: its steps and their verify commands, the facts it makes true, earlier groups and their deviations, and corrections (which win over everything else).

## 1. Plan first

You start in plan mode. Read the brief and the code it touches, then write a short plan: how you will do each step, in order. Ask the reader when something is unclear. Exit plan mode with your plan (Claude Code: ExitPlanMode; pi: exit_plan_mode). The plan waits for the reader in Anvil: approved, you leave plan mode; denied, you get their feedback, revise, and exit plan mode again. Do no work until it is approved: complete_step refuses until then. Once approved, call **group_status**: its `draft` has any feedback the reader approved it with.

A one-shot's brief lists no steps: you write them. Put each in your plan on its own line, as `- [ ] <what to do> — verify: `<command>`` (or `— verify: manual` for what the reader checks by hand). Anvil refuses a plan without them, and once the plan is approved its step lines become the group's steps, 1.1, 1.2… in order.

## 2. Work the steps in order

- One step at a time, in the brief's order. A step is done only when Anvil says so.
- Anvil makes the worktree and branch, and pushes at Close: the session only commits. git checkout -b, git switch, git branch <name>, git worktree and git push are refused.
- Commit as yourself (the repository's git identity), with clear messages. Never add a Co-Authored-By trailer or a "Generated with" line: Close refuses commits with one, or by another author.
- After each step, call **complete_step** with its id. Anvil runs its verify command in this worktree and ticks the step only when it passes.
  - **failed:** read the output, fix the cause (not the check), commit, and call complete_step again.
  - **manual:** the reader ticks it on the goal page. Tell them what to check, then call **group_status** until it shows done.
- Call **group_status** whenever you lose track: every step, its verify, whether it is done, and the next one.

## 3. Deviations

When the work has to depart from the plan (a step is wrong, something is missing, the order must change), call **record_deviation** with what and why, then go on. Later groups see it. Don't skip a step or change its verify command to make it pass.

## 4. Issues and CI

- Something worth keeping that isn't this group's work (a bug you found, an idea, a correction to the plan or a fact): call **issue_create** with its type. Never write it to a file. A correction names the wording it replaces in `replaces`; the plan itself is never edited.
- **issue_history**, **issue_comment** and **issue_set_state** read and change an Anvil issue by its id. Closing needs evidence; parking needs a reason.
- **ci_status** shows the checks on Forgejo for your pushed branch head (or a PR number), and **job_log** one job's log, or one step of it. Anvil reads them for you.
- **review_status** shows a PR's AI review (or this folder's local review) and whether it ran on the current head; **review_findings** its findings as markdown. Read only: the reader starts reviews.

## 5. Finish

When every step passes and the tree is clean (everything committed):
1. Call **finish_group** with short notes for the pull request: what changed, and anything a reviewer should know.
2. Stop. The reader closes the session, and Anvil checks the commits.
