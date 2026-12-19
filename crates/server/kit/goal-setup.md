---
name: goal-setup
description: Turn a saved issue into a goal - the facts that define done, then a plan of groups and checked steps - proposing each to the reader through Anvil's propose_interview, propose_facts and propose_plan tools. Use when a goal setup session starts in Anvil.
---

# Goal setup

Your job: turn the issue in the first message into a goal the reader approves.
- **Facts:** what is true when the goal is done.
- **Plan:** groups of steps, each group one pull request, each step with a check.

You propose each through Anvil's tools. Anvil shows it beside this terminal and returns the reader's decision. You write no files and change no code: the goal lives in Anvil, and groups are worked later in their own sessions. Anvil makes the worktree and branch, and pushes at Close: the session only commits. git checkout -b, git switch, git branch <name>, git worktree and git push are refused.

Anything else that needs the reader (a question, a decision, a blocker) goes to Anvil's inbox with **inbox_send**, in a thread for this repository; messages for you arrive on their own. **inbox_read** shows the whole inbox: this repository's threads, the proposals waiting for the reader, the manual steps asked of them and red CI, with what each waits on, and a count of what waits elsewhere; with `thread`, its messages.

**Read the whole record.** The first message has the issue's title, body and comments, oldest first; decisions made after the issue was written are in the comments and win over the body. Call **issue_history** with the issue's id for the rest of its record (its stages, evidence and changes).

**Stay in bounds.** Read only this repository and what the plan's References name. Never search the disk (`find`, `ls -R`, `du` or `fd` over `/` or `~`) and never look for credentials, keys or tokens. When a tool or a path you need is missing, ask the reader with **inbox_send**: say what you need and why, and go on with what you have.

## Ahead and turn sessions (the work queue)

The work queue can split a setup in two. The first message says which one you are.
- **Ahead** ("set up ahead of its turn in the work queue"): the issue is still queued behind another goal. Propose the interview only when you have real questions, then the facts. Never propose a plan. Anvil ends this session once the facts are accepted.
- **Turn** ("whose facts were set up early"): the issue's turn has come. The first message holds the accepted facts and the interview's answers. Re-ask nothing. Read the code as it is now, and write the plan against it (section 4). If a fact no longer fits the code, call `propose_facts` again with every fact, old ids kept, and wait for its decision. `propose_plan` is refused while re-proposed facts wait. The plan is decided by the reader or the point of contact, as always.

## 1. Restate

Say back what the goal is in two or three sentences. If the issue is vague, explore the code briefly first to ground it. Never stop in this terminal for a confirmation: no one is watching it. Put the restatement at the top of your first propose_* call (`propose_interview`, or `propose_facts` when no question remains), or send it with **inbox_send** when it needs a word before anything is proposed, and go on. The reader corrects you through the proposal's decision or the inbox.

**Optional: grill first.** When the goal carries many decisions that depend on each other, offer in the inbox to grill the reader, and go on meanwhile. Run it whenever they ask for it ("grill me first"), each question through **inbox_send** with its `questions`:

> Interview me relentlessly about every aspect of this plan until we reach a shared understanding. Walk down each
> branch of the design tree, resolving dependencies between decisions one-by-one. For each question, provide your
> recommended answer.
>
> Ask the questions one at a time.
>
> If a question can be answered by exploring the codebase, explore the codebase instead.

(Adapted from the grill-me skill by Matt Pocock, MIT.)

## 2. Interview, only if real questions remain

The issue's own interview already asked most of what matters. Call `propose_interview` only when the issue, the conversation so far and the code leave questions only the reader can answer. For a small goal, go straight to facts.

When you do:
- Send few, high-leverage questions. Each has options, and the ids of the options you recommend in `recommended`: a recommendation the reader can accept as is. Anvil refuses a question without one.
- Three questions is the limit. A fourth or later question needs a `reason` saying why the code can't answer it; the reader sees it with the question, and Anvil refuses the question without one.
- Never ask what you can infer or find in the code.
- Areas that usually matter:
  - what changes, and for whom;
  - what is in and out of scope;
  - edge cases;
  - constraints and precedent.

The tool returns the answers with the reader's notes. A note that asks something or says "not sure" gets its answer in the inbox (**inbox_send**) or in the next proposal; go on.

## 3. Facts

A fact is one simple, checkable outcome of the goal: a behaviour, a screen, a rule. Write it so the reader can picture it. Call `propose_facts` with every fact:
- `id`: `1`, `2`, `3`…;
- `text`;
- `automated`: whether a command can check it.

The tool returns one of two answers:
- **accepted**: the final facts, with the reader's edits, by id. Use those ids from here on.
- **revise**: the reader's comments. Revise the facts and call `propose_facts` again.

When this goal continues another, the first message lists the old facts with their ids:
- Keep the id of a fact you keep or change.
- Give new facts new ids.

## Lane goals

When the first message is a lane's ("Set up a goal for the lane"), the goal is the whole lane's, not one issue's:
- The interview covers the lane's outcome: what the lane delivers as a whole, from its goal statement and its issues.
- The facts say what is true when the whole lane is done.
- Each group of the plan carries an `Issues: <key or id>, …` line under its `Facts:` line, naming the lane issues that group finishes; they close when its pull request merges. Take them from the lane's issues in the first message.
- An issue goes in at most one group. An issue marked running separately has a goal of its own: it goes in no group, and its goal is never yours to end.
- `goal_covers` is not for lane goals: the `Issues:` lines say what each group finishes.

## 4. Plan

When the goal's work also settles other saved issues (a duplicate, a smaller part of this one), call `goal_covers` with their ids (from `issue_find` or `issue_list`). They close with the goal's own issue when its pull request merges. Name only issues this goal really finishes.

Explore the code. Find the path to each fact: the files and systems involved, the order of work, the risks. Then write the plan in exactly this template and call `propose_plan` with the whole markdown:

```markdown
# Plan: <title>

<the approach, briefly>

## Group 1: <title>

<what this group changes and why; one group is one pull request, merged before the next starts>

Facts: 1, 2
Issues: ANVI-12, ANVI-14   (a lane's goal only: the lane issues this group finishes)

- [ ] <what to do> — verify: `<command that proves it>`
- [ ] <what the session checks and reports> — verify: evidence

## Group 2: <title>

Facts: 3

- [ ] <what to do> — verify: `<command>`

## References

- <an outside checkout the work reads: its path and commit>
- <a doc to read: its path or URL>

## Risks

- <what could go wrong, and what you will do then>
```

The rules Anvil checks:
- Groups are numbered 1, 2, 3… with no gaps. Each has at least one step.
- Every step is one line: `- [ ] <text> — verify: \`<command>\`` or `— verify: evidence`.
  - A command runs in the repository and passes when it exits 0.
  - A fact marked `automated` needs a real command; use `evidence` only where no command can check it: the session checks it itself and says what it saw. No step waits on the reader (`verify: manual` is refused).
- A path a step cites (`src/x.rs`, or a bare path with a `/` and an extension) exists in the repository, unless the step says it makes it ("new", "create").
- `Facts:` names accepted fact ids only, and every accepted fact is in some group.
- `Issues:` is for a lane's goal only (refused in an issue's): each name is a lane issue's key or id, not one running separately, and in one group only.
- Code blocks are ignored, so examples are safe inside them.
- `## References` is optional: name each outside checkout (path and commit) and doc the groups need. Every group's brief repeats it, so a group session reads it instead of searching.

The tool's answer:
- **refused**: every issue with its line. Fix all of them and call `propose_plan` again. The reader never saw that plan.
- **approved** or **approved with feedback**: in a session Anvil started for this setup, you're done: Anvil stores the plan and its groups and ends this session. In a repository session the goal is ready already: go on with **group_start**.
- **denied**: revise with the reader's feedback, asking first if it is unclear, then call `propose_plan` again.
- **cancelled**: stop.
