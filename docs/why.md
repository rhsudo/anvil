# Why Anvil

Anvil is a personal code editor, built by one developer for their own work.

Writing code is getting cheap; judging it and explaining it are not. With agents, the limit is less how much you can
build than how much change you can judge well. That work is scattered across a tracker, a forge, an editor, terminals and
several agent CLIs. Anvil puts it in one place.

## Principles

- **Code runs the fixed steps; AI does the analysis.** Branches, worktrees, pushes, pull requests and CI waits are code.
- **Gates are code too.** A prompt can't stop a model from doing something; a gate can.
- **AI runs only when you ask, and you can see and stop every run** (`AGENTS.md`, invariant 6).
- **It works alone.** With no forge, no tracker and no AI, Anvil still works (`AGENTS.md`, invariant 10). You bring Claude
  Code or pi if you want agents.
- **The best feature is one never added.** A feature earns its place only if it helps you judge change, direct work you
  will judge later, or tell others what you are doing.

## Not in Anvil

- **Agent CLIs:** you install and sign in to Claude Code or pi yourself.
- **A command line:** Anvil is a UI first.
- **Evals:** your recorded decisions are the score for now.
