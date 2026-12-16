# Why Anvil

Anvil is one workspace for an engineer's whole job, from an issue to a merged pull request, that keeps everyone informed along the way. It sits between the tools a team already uses (Jira, GitHub, Forgejo): whatever the team uses gets an integration, and Anvil covers the work that happens in between.

## The problem

Writing code is getting cheap; judging it and explaining it are not. With agents, a senior engineer is limited less by how much they can build than by how much change they can judge well, and by how clearly others can see what they are doing and why. The work is scattered across a tracker, a forge, an editor, terminals and several agent CLIs. VS Code used to hold all of it; it no longer does.

## What Anvil does

1. **Turns a problem into a clear issue.** An interactive session researches the code and asks you one question at a time; you add context at every step, and it files the issue after your yes.
2. **Turns the issue into a goal.** An interview, a fact sheet you accept, and a plan you approve.
3. **Builds the goal one group at a time.** Each group is planned by its own read-only session, built from the plan you approve, and reviewed by a fresh session; it ends with a pull request ready to merge.
4. **Helps you judge every change.** Review, guided review and AI review, for pull requests and for local work. Anvil's review is the judge whenever a person is in the loop.
5. **Keeps a record.** Goals, facts, plans, decisions and your verdicts are stored, so others can read them and later steps can learn from them.

## Principles

- **Code runs the fixed steps; AI does only the analysis.** Branches, worktrees, pushes, pull requests and CI waits are code. AI fills the parts where code would be too complex or too tied to one vendor.
- **Gates are deterministic and rigid.** Prompts and rules cannot stop a model from doing something; a gate in code can.
- **AI runs only when you ask, and you can see and stop every run** (`AGENTS.md`, invariant 6).
- **Self-contained.** Anvil carries the whole process itself: its own screens, its own MCP server for the agents it starts, as few outside processes as practical. You bring Claude Code or pi; Anvil does not install or configure them.
- **The best feature is one never added.** A feature earns its place only if it helps you judge change, direct work you will judge later, or tell others what you are doing.

## Not in Anvil (for now)

- OpenSpec. Anvil tested whether it was needed; the interview, facts, plan and per-group sessions did the job without it. Its workflow engine may return later as one workflow among others.
- Evals, until automated runs (sandboxed containers running pi) replace the person in the loop. Until then your recorded decisions are the score.
- Installing or configuring agent CLIs, and scrubbing their environment: Anvil's terminals are terminals.
- A full VS Code. Anvil will get a file tree and the Monaco editor's basics, not VS Code's workbench.
- A command line. Anvil is a UI first.

## Planned goals, in order

1. **New issue, end to end:** the work record in SQLite, the MCP server's first tools, Plannotator's interview screen in Anvil, and a New issue session in Local.
2. **Goal setup and group sessions** (one goal, `goals/group-sessions`): facts and the plan gate in Anvil, then from the approved plan to a pull request per group.
3. **Files:** a file tree and the Monaco editor, for code and for everything in the work record.
4. **Search:** web search and page fetch as markdown, built into Anvil.

Anvil's predecessor, ida, was a command line that stepped a change through judged gates. What is worth keeping from it (the issue interview, the forge steps, Claude Code sessions, package review, the sandbox later) is ported into these goals as a UI.
