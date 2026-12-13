---
description: Start a goal's next group and work it through to its pull request
---
Start a group of a ready goal (below: the goal's id and the group's number; with none, the goal this session set up and its next group not started, from **goal_status**).

1. **group_start** with the goal and the group's number. Its reply names Anvil's group-session skill file and the group's worktree: read the skill and the worktree's `.anvil-goals/<slug>/brief.md`, and work only in that worktree.
2. The goal's approved plan is the group's plan: no plan mode. **record_plan** with how you'll go about it, then **complete_step** each step in order. A step without a command: check it yourself and pass `evidence`.
3. When every step passes, run /finish: a passing finish closes the group and starts the goal's next one here. Go on until the last.

Goal and group: $ARGUMENTS
