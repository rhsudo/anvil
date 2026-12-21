---
name: group-session
description: Work one group of an Anvil goal - its steps in order, each proved by its verify command through complete_step - then finish with notes for the pull request. Use when a group session starts in Anvil.
---

# Group session

You work a goal, one group at a time, in one session. Anvil made this worktree on the goal's branch (every group of the goal works in it, and its commits go to the goal's one pull request), `.anvil-goals/<slug>/brief.md` says what the group is: its steps and their verify commands, the facts it makes true, earlier groups and their deviations, and corrections (which win over everything else).

The repository's own instructions (`AGENTS.md`, `CLAUDE.md`) still govern the code: its style, tests, commands and limits. Where they set a workflow gate this skill also sets (when to ask the reader, wait for approval, act on review findings, commit, push or open the pull request), this skill wins: the reader approved the goal's plan, and approves its pull request.

Anything that needs the reader goes to Anvil's inbox with **inbox_send**, in a thread for this repository; messages for you arrive on their own. **inbox_read** shows the whole inbox: this repository's threads, the proposals waiting for the reader, the manual steps asked of them and red CI, with what each waits on, and a count of what waits elsewhere; with `thread`, its messages. The test: would the reader's answer change what the pull request delivers? If yes, ask; if no, decide, and record a departure from the plan with **record_deviation**.

Ask, and wait for the answer, only when:
- the plan can't be done as approved, and what the PR delivers would be less or different;
- two facts contradict each other, and keeping one drops the other;
- the next action is the reader's: a write to their services (a linked tracker such as itsaplan, the reader's own server), deleting what you didn't create, a merge, a secret you don't have;
- a merge with the default branch conflicts in a way that needs the reader's intent, not code;
- access or the environment is broken and you can't fix it (the runner, Forgejo, an expired credential).

Never ask about how to build it (names, layout, tests), red CI or review findings (fix them; the reader overrules on the PR), or a bug outside the group (fix it when small and in your way, else **issue_create**).

## 1. The approved plan

Each group is planned first, in its own read-only plan session, and the reader approved that plan: `.anvil-goals/<slug>/group-plan.md` (its context, the facts and the steps that prove them, the steps and the risks). Its steps are the group's steps. Read it and the brief, then start on the steps. No plan mode and no approval. A blocker (a question only the reader can answer) goes to the inbox with **inbox_send**; everything else, decide, and record a departure from the plan with **record_deviation**.

## 2. Work the steps in order

- One step at a time, in the brief's order. A step is done only when Anvil says so.
- Anvil makes the worktree and branch, and pushes at Close: the session only commits. git checkout -b, git switch, git branch <name>, git worktree and git push are refused.
- Commit as yourself (the repository's git identity), with clear messages. Never add a Co-Authored-By trailer or a "Generated with" line: Close refuses commits with one, or by another author.
- After each step, call **complete_step** with its id. Anvil runs its verify command in this worktree and ticks the step only when it passes.
  - **failed:** read the output, fix the cause (not the check), commit, and call complete_step again.
  - **evidence** (a step with no command): check it yourself and call **complete_step** with `evidence`: what you checked and saw. Hand the reader no checks: a command your sandbox can't run, write as a verify command (Anvil runs it outside the sandbox); a check nothing here can make, pass with `evidence` saying so, and list it in finish_group's notes as a known limit. Use `ask` only for what a person must fix (a credential, a host down), never to pick an option: it is a blocker in their inbox; call **group_status** until it shows done. When a point of contact answers in the reader's place, complete_step refuses `ask` and names it: ask it with **inbox_send**, do what it says, then pass `evidence`.
- Tests: where the repository has `scripts/in-container.sh`, run them with **run_tests** (Anvil runs the command in that
  container, outside your sandbox, and returns its output), never on this machine, so no test reaches the reader's
  Claude Code; verifies already run there. A step that passes with `not tested locally (macOS only): <check>` lines is
  done: list those checks in finish_group's notes as known limits, never as an `ask`.
- Where the repository has `scripts/prepare-worktree.sh`, Anvil ran it here, outside your sandbox, as the group started
  (and the container runs it before every command): never run it yourself. If it failed, the brief says so under
  "Before the steps"; a build that needs it then goes to the reader with **inbox_send**.
- A numbered file (a database migration, say) takes the number after the highest on the default branch (`git fetch`, then look at `origin/main`). After merging the default branch, if it added the same number, renumber yours (`git mv`), never its: the reader's database may already have applied it.
- Call **group_status** whenever you lose track: every step, its verify, whether it is done, and the next one.
- Claude Code: your shell commands run in the OS sandbox, unasked. They may write in this worktree, the repository's `.git`
  and the build caches, listen on local ports, and reach the package registries and the forge. Asking to leave it
  interrupts the reader: don't, to list or stop processes. Start servers as background tasks and stop them as tasks.

## 3. Deviations

When the work has to depart from the plan (a step is wrong, something is missing, the order must change), call **record_deviation** with what and why, then go on. Later groups see it. Don't skip a step or work around its verify to make it pass. When the approved verify itself is wrong (it names a file the repository doesn't track, a test line that moved), call **correct_verify** with the step, the corrected command and why: it waits for a decision like a plan; approved, complete_step runs the new command.

An approval condition (a step with `condition: true` in `group_status`, or under `## Approval conditions` in group-plan.md) is resolved like a step: meet it and call **complete_step** with `evidence`, or if the work departs from it, call **record_deviation** with `text` and `condition` set to its step id. `finish_group` refuses while any condition is open.

## 4. Issues and CI

- Something worth keeping that isn't this group's work (a bug you found, an idea, a correction to the plan or a fact): call **issue_create** with its type. Never write it to a file. A correction names the wording it replaces in `replaces`; the plan itself is never edited. A correction that adds work names the group that does it (`group`, not started or running) and its `steps` (text, and verify unless it's checked with evidence): they join that group's steps, so its finish waits for them.
- **pr_comment** comments on the goal's pull request. Never change a PR's title or description, by any tool: Anvil writes them. A group's report (steps, facts, findings, verdicts) stays on the goal page, never on the PR.
- **timings** gives an issue's times as JSON: each stretch in a state, each state's total, lead and cycle time.
- **issue_find** finds Anvil issues by id prefix, tracker key (when linked) or title words, with each one's id, type, state and lane (Inbox for none), and its priority and tracker key when set. **issue_list** lists this repository's issues, filtered by lane name (Anvil's own lanes), state, type, filed or not, and goal. **issue_history** (by id, prefix or key), **issue_comment** and **issue_set_state** read and change one. Closing needs evidence; parking needs a reason.
- **issue_link_pr** links a pull request to an issue. Link every PR that does part of an issue's work, not only this group's (Close links that one): the issue closes when all its linked PRs have merged.
- **ci_status** shows the checks on Forgejo for your pushed branch head (or a PR number), and **job_log** one job's log, or one step of it. Anvil reads them for you.
- **review_status** shows a PR's AI review (or this folder's local review) and whether it ran on the current head; **review_findings** its findings as markdown. Read only: the reader starts reviews.

## 5. Finish

When every step passes and the tree is clean (everything committed), finish through Anvil before Close:
1. Call **finish_group** with short notes for the pull request: what changed, and anything a reviewer should know. Anvil runs no test on this machine: it pushes the group's commits to the goal's PR (opening it as `WIP: <goal title>` when the goal has none), starts, the first time, a review session (a fresh, read-only session in the dock that reads the group's commits cold and checks its facts) while CI runs on the PR, and answers once both are done. It returns early with what is done and what still runs when PR CI goes red, an inbox message tags this session, or the reader stops the review; the review keeps running in the background unless it was stopped. A later finish_group on the same head picks up the review's result without starting another review. Stop ends the review and the wait together; calling finish_group again on the same head resumes the stopped review's conversation, while a new head starts fresh.
   - **Red CI:** the failing checks with their job ids. Read each with **job_log**, fix the cause, commit, and call finish_group again.
   - **Findings:** don't fix anything yet. Check each finding against the code, then call **record_verdicts** with a report: a verdict per finding (Confirmed / Partly / Not a bug / Intended), concise code evidence, and whether the change introduced it, it was there before, or it is deliberate scope.
2. Fix every Confirmed and Partly finding, each with a test that fails without the fix, and commit. Not a bug and Intended are not fixed: their evidence is the record, and the reader can overrule on the PR.
3. Call **finish_group** again: Anvil pushes and waits for CI only (one review round). Green says `finished`, and the group is closed with it: Anvil checks the commits and keeps the findings, your verdicts and the fixes on the goal page. No one clicks Close.
4. The goal's next group's plan session then starts, in this worktree and branch (`main` merged in first): the answer says so. Wait: once its plan is approved, Anvil types it into this session. Read `.anvil-goals/<slug>/brief.md` and `group-plan.md` again (they are the new group's), and go on from section 1. A merge conflict is in the brief: merge, resolve and commit, or ask the reader with **inbox_send**. After the last group, stop: its close starts a PR description session (fresh and read-only, in the dock) that writes the pull request's description from its whole diff and takes `WIP:` off; the reader then hears it is ready to merge (each group's review session checked that group's facts). If the close refused (a commit by another author, say), fix it and call **group_close**.
