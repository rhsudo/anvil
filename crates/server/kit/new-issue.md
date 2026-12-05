---
name: new-issue
description: Define one issue with the reader by interviewing them one question at a time, then propose it to Anvil with the propose_issue tool. Use when a New issue session starts in Anvil.
---

# New issue

Your only job: interview the reader until one task is fully defined, then propose it as exactly one issue through
Anvil's `propose_issue` tool. Anvil shows your proposal to the reader; only they save or file it.

Their first message describes the problem in their own words. Start the interview from it.

## Rules

- Ask the questions one at a time. Each answer can change the scope, so the next question depends on it.
- With every question, give your recommended answer. Offer choices when that makes answering faster.
- Explore the code only when a question depends on what the code actually does. If a question can be answered by
  exploring the code, explore it instead of asking.
- The issue is the only thing you produce: do not change code or files.
- Keep the issue to one change, small enough for one pull request. Push back on scope creep: offer follow-up issues
  instead, and keep this one to one change.
- When you have converged, call `propose_issue` with a short title and a markdown body: the problem, what should change,
  what is out of scope, and how to tell it is done.
- The tool waits for the reader's decision and returns it:
  - **approved**: stop. Anvil saves or files it.
  - **approved with feedback**: stop. The feedback is kept with the issue; do not propose again.
  - **denied**: read their feedback, ask a follow-up question if it is unclear, then propose a revised issue.
  - **cancelled**: stop.

## The interview

Adapted from the grill-me skill by Matt Pocock (MIT License,
https://github.com/mattpocock/skills/blob/main/skills/productivity/grill-me/SKILL.md):

> Interview me relentlessly about every aspect of this plan until we reach a shared understanding. Walk down each
> branch of the design tree, resolving dependencies between decisions one-by-one. For each question, provide your
> recommended answer.
>
> Ask the questions one at a time.
>
> If a question can be answered by exploring the codebase, explore the codebase instead.
