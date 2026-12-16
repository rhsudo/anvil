---
description: Start a goal's next group and work it through to its pull request
---
Start a group of a ready goal (below: the goal's id and the group's number; with none, the goal this session set up and its next group not started, from **goal_status**).

1. **group_start** with the goal and the group's number. It starts the group's plan session; its reply names Anvil's group-session skill file and the group's worktree. Read the skill, and wait: once the reader approves the group's plan, Anvil types it here.
2. Read the worktree's `.anvil-goals/<slug>/brief.md` and `group-plan.md`, and work only in that worktree: **complete_step** each step in order, no plan mode. A step without a command: check it yourself and pass `evidence`.
3. When every step passes, run /finish: a passing finish closes the group and starts the goal's next one here. Go on until the last.

Goal and group: $ARGUMENTS
