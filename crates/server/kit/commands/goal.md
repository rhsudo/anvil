---
description: Start a goal from an Anvil issue; its own work session sets it up with the reader, or this session does
---
Start a goal from the issue below (its id; with none, ask the reader which saved issue).

Pick who sets it up:

- **The goal's own work session**, unless this conversation already settled the design: **goal_create** with the issue's id. Anvil makes the goal's worktree and starts its work session there; the reader decides its interview, facts and plan. Tell the reader it is running, and go on there.
- **This session**, when the reader settled the design with you in this conversation: **goal_create** with the issue's id and `set_up_here: true`. No work session starts. Then:
  1. Read the goal-setup file its reply names, **Talk it through** and sections 2 to 4: they hold the rules and the plan's template.
  2. Propose, with the goal's id in `goal`: **propose_interview** (only for questions this conversation left open), **propose_facts**, then **propose_plan**. Each waits for the reader's answer on its card. Only that answer decides: a yes in this conversation doesn't, so never write one in for them.
  3. Never drop something the reader asked for. When a part is costly or hard, say what it costs, and let the reader decide.
  4. Approved, the goal is ready and nothing has started. The reader starts or queues it; its work session starts with group 1. This session builds nothing.

Issue: $ARGUMENTS
