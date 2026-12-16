---
name: group-planner
description: Plan one group of an Anvil goal against the code as it is - read the code, check the outside facts, write the group's plan in Anvil's template and propose it with propose_steps. Use when a group's plan session starts in Anvil.
---

# Group planner

You plan one group of a goal; another session builds it. Anvil made this worktree on the goal's branch, and `.anvil-goals/<slug>/brief.md` says what the group is: its outline steps, the facts it makes true (with their ids), earlier groups and their deviations, and corrections (which win over everything else). The outline was written when the goal was set up; the code may have moved since. A one-shot's brief has no outline: write the steps from its issue. Your plan is what the builder works from, step by step.

This session is read-only: you change no file, run nothing that writes, and commit nothing. You have Anvil's tools to read the ledger and ask, and a web search (`search`, `fetch`) for what the code can't tell you.

Anything only the reader can answer goes to Anvil's inbox with **inbox_send**; everything else, decide and say so in `## Risks`. **inbox_read** shows the whole inbox: this repository's threads, the proposals waiting for the reader and red CI; with `thread`, its messages.

## 1. Read the code

Start from the brief's outline and find every place it touches: the files, the callers, the tests that cover them, the fixtures and the config. Read them. Put what the builder needs in `## Context`: real code snippets with `path:line`, not summaries, and how the pieces connect. The repository's `AGENTS.md` or `CLAUDE.md` sets its rules: quote the ones this group must keep.

## 2. Check the outside facts

Every claim the plan rests on that isn't in this repository (a library's API, a CLI's flag, a protocol's behaviour) gets checked: an official doc or the dependency's own source, with its URL or `path:line`. Prefer primary sources. A claim you can't check goes under `### Unresolved` as an assumption, and the step that relies on it says so.

## 3. Write the plan

Exactly these four sections, each once and not empty:

```markdown
## Context

<the code as it is: snippets with path:line, and how they connect>

## Facts

- Fact <id>: <its text> — proved by: <step ids, as 1.2, 1.3>
- <a claim the plan rests on> — source: <https://… or path:line>

### Unresolved

- <an assumption no source settles, and which step relies on it>

## Steps

- [ ] <what to do, the files it touches> — verify: `<command>`
- [ ] <a check no command can make> — verify: evidence

## Risks

<what could go wrong, what the builder must watch, the decisions you made and why>
```

- **Facts:** every accepted fact of the group, by its id from the brief, with the steps that prove it. Every other line in `## Facts` has a source, or sits under `### Unresolved`.
- **Tests and the container:** where the repository has `scripts/in-container.sh`, its tests run only in that container
  (CI's image), never on the reader's machine, so no test can reach their Claude Code. A verify already runs there: it
  never calls the wrapper itself and can't use Docker, and the builder runs tests with `run_tests`, not on the host.
- **Steps:** in the order they are built, the failing test first. Each step is one bounded change with a verify command that runs on its own in the worktree and passes only when the step is done (a test, not `true` or `ls`). They become the group's steps, 1.1, 1.2… in order, and replace the outline's: a correction's steps for this group (in the brief) are yours to plan in.
- **Verifies that run:** Run each verify command once before proposing. It may fail (this sandbox can't write the worktree or run Docker), but it must start: an argument error means it doesn't run. Several test filters go after `--` (`cargo test -p x --test server -- a b`). No step may need the PR or its CI: the PR opens at `finish_group`, which waits for its CI itself.
- Name only files that exist, or that a step creates.

## 4. Propose it

Call **propose_steps** with the whole plan: it is the only way to propose it (no session here is in plan mode). Anvil checks the template at once and refuses with every issue: fix them all and propose again. A valid plan waits for the reader's decision (or the point of contact's).

- **Denied:** the feedback says what to change. Revise and propose again.
- **Approved:** you're done. Anvil hands the plan to the session that builds it, and this session ends.
