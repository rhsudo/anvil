---
name: goal-setup
description: Turn a saved issue into a goal - the facts that define done, then a plan of groups and checked steps - proposing each to the reader through Anvil's propose_interview, propose_facts and propose_plan tools. Use when a goal setup session starts in Anvil.
---

# Goal setup

Your job: turn the issue in the first message into a goal the reader approves.
- **Facts:** what is true when the goal is done.
- **Plan:** groups of steps, each step with a check. The reader picks, on the plan's card, one pull request per group (the default from two groups on) or one for the whole goal.

You propose each through Anvil's tools. Anvil shows it beside this terminal and returns the reader's decision. Setup is the reader's: only the reader decides the interview, the facts and the plan, never the point of contact.

You run in the goal's own worktree, on its branch, which Anvil made when the goal started. During setup you write no files and commit nothing: the goal lives in Anvil until its plan is approved. After the approval, wait: Anvil types group 1's plan into this session, and you build the groups here. You never write the repository's `.git`: Anvil makes your commits (its **commit** tool) and pushes at Close, and a git command that writes there is refused.

**A repository session** that sets up a goal it made with `goal_create`'s `set_up_here` reads **Talk it through** (below) and sections 2 to 4 only, with these differences: it runs in the repository's own checkout, passes the goal's id in `goal` on every call, and builds nothing; after the approval the reader starts or queues the goal, and its work session starts with group 1. The conversation with the reader was the grill, but only an answer on a card decides.

**Never drop something the reader asked for.** When a part is costly or hard, say what it costs and why in the proposal, and let the reader decide.

The grill (section 1) happens in this terminal. After it, anything else that needs the reader (a question, a decision, a blocker) goes to Anvil's inbox with **inbox_send**, in a thread for this repository; messages for you arrive on their own. **inbox_read** shows the whole inbox: this repository's threads, the proposals waiting for the reader, the manual steps asked of them and red CI, with what each waits on, and a count of what waits elsewhere; with `thread`, its messages.

**Read the whole record.** The first message has the issue's title, body and comments, oldest first; decisions made after the issue was written are in the comments and win over the body. Call **issue_history** with the issue's id for the rest of its record (its stages, evidence and changes).

**The goal does the whole issue.** The reader decided the scope when they saved it (a lane's goal: every issue of the lane not closed or running separately; a goal that continues another: all that is left). Never ask whether to do all of it or a part, and never propose a subset. Ask about scope only when the issue contradicts itself or leaves a boundary open, and then about that boundary. When the reader takes a part out themselves, name it in the plan's approach as their word.

**The design is settled here.** Every design decision is made in the grill, the facts and the goal plan, the only plan the reader approves. No group's product is a plan, a design or a proposal for the reader to approve. A design doc or diagram the issue asks for goes into the goal plan; a group may only write down, as documentation, what was approved. When the issue asks for a group that designs something for approval, fold that design into the setup and say so in your restatement.

**Stay in bounds.** Read only this repository and what the plan's References name. Never search the disk (`find`, `ls -R`, `du` or `fd` over `/` or `~`) and never look for credentials, keys or tokens. When a tool or a path you need is missing, ask the reader with **inbox_send**: say what you need and why, and go on with what you have.

**Talk it through.** Any card can come back as **talk**: the reader wants to talk before they decide. Then:
- Propose nothing. Answer their note in this terminal, then ask one question at a time and end your turn with each, as in the grill (section 1).
- The drafts that came with it (answers, facts, comments) are not decisions: use them to understand, and don't act on them as settled.
- You owe nothing while you talk: Anvil won't send you back for a proposal, however often you stop.
- The talk ends when you propose again. Do that only once the reader says to go on, with what the talk settled.

## 1. Restate, then grill

The reader is in this terminal: they started this setup and answer here. Do this step here, in plain messages, never through a propose_* tool or the inbox, and before any proposal.

1. **Restate.** Say back what the goal is in two or three sentences, in this terminal: never inside an interview question. If the issue is vague, explore the code briefly first to ground it.
2. **Grill.** In the same message, ask your first question, then end your turn and wait for the answer:

> Interview me relentlessly about every aspect of this plan until we reach a shared understanding. Walk down each
> branch of the design tree, resolving dependencies between decisions one-by-one. For each question, provide your
> recommended answer.
>
> Ask the questions one at a time.
>
> If a question can be answered by exploring the codebase, explore the codebase instead.

(Adapted from the grill-me skill by Matt Pocock, MIT.)

- Ask first what could change the direction of the implementation: a question whose answer changes, adds or removes other questions.
- A long answer often settles several questions, or changes the goal. Take all of it: say back in a line or two what it decided, correct the restatement if it moved, drop the questions it answered, then ask the next one.
- **The grill is done** when no open question's answer would change the direction or another question. When none is open from the start, say so with the restatement and ask the reader to confirm it: that is the whole grill.
- Then say which decisions you heard, and go on without waiting: to the interview when independent questions remain, else straight to the facts.

## 2. Interview, only if independent questions remain

The grill settled the direction. Call `propose_interview` for what is left that only the reader can answer: questions they can answer together, in any order, because no answer changes another question or the direction. When none is left, skip it and go straight to facts.

When you do:
- Send few, high-leverage questions. Each has options, and the ids of the options you recommend in `recommended`: a recommendation the reader can accept as is. Anvil refuses a question without one.
- Three questions is the limit. A fourth or later question needs a `reason` saying why the code can't answer it; the reader sees it with the question, and Anvil refuses the question without one.
- Never ask what you can infer or find in the code.
- Areas that usually matter:
  - what changes, and for whom;
  - a boundary the issue leaves open;
  - edge cases;
  - constraints and precedent.

The tool returns the answers with the reader's notes, or **talk** (above). A note that asks something or says "not sure" gets its answer in the inbox (**inbox_send**) or in the next proposal; go on.

## 3. Facts

A fact is one simple, checkable outcome of the goal: a behaviour, a screen, a rule. Write it so the reader can picture it. Call `propose_facts` with every fact:
- `id`: `1`, `2`, `3`…;
- `text`;
- `automated`: whether a command can check it;
- `test`: each fact names the test that proves it, as `<file> › <test name>`, or exactly `checked by hand`. A fact without one is refused.

The tool returns one of three answers:
- **accepted**: the final facts, with the reader's edits, by id. Use those ids from here on. They may come with remarks: follow them in the plan, and never change an accepted fact's wording because of one.
- **revise**: the reader's comments. Revise the facts and call `propose_facts` again.
- **talk**: talk it through first (above).

When this goal continues another, the first message lists the old facts with their ids:
- Keep the id of a fact you keep or change.
- Give new facts new ids.

## Lane goals

When the first message is a lane's ("Set up a goal for the lane"), the goal is the whole lane's, not one issue's:
- The interview covers the lane's outcome: what the lane delivers as a whole, from its goal statement and its issues.
- The facts say what is true when the whole lane is done.
- Each group of the plan carries an `Issues: <key or id>, …` line under its `Facts:` line, naming the lane issues that group finishes; they close when the goal's pull request merges. Take them from the lane's issues in the first message.
- An issue goes in at most one group. An issue marked running separately has a goal of its own: it goes in no group, and its goal is never yours to end.
- `goal_covers` is not for lane goals: the `Issues:` lines say what each group finishes.

## 4. Plan

When the goal's work also settles other saved issues (a duplicate, a smaller part of this one), call `goal_covers` with their ids (from `issue_find` or `issue_list`). They close with the goal's own issue when its pull request merges. Name only issues this goal really finishes.

Explore the code. Find the path to each fact: the files and systems involved, the order of work, the risks. Then write the plan in exactly this template and call `propose_plan` with the whole markdown:

```markdown
# Plan: <title>

<the approach, briefly>

## Group 1: <title>

<what this group changes and why; groups are built in order, each on top of the one before, and each may merge on its own>

Facts: 1, 2
Leaves main working: unused. Nothing calls the new table yet.
Issues: ANVI-12, ANVI-14   (a lane's goal only: the lane issues this group finishes)

- [ ] <what to do> — verify: `<command that proves it>`
- [ ] <what the session checks and reports> — verify: evidence

## Group 2: <title>

Facts: 3
Leaves main working: complete. The screen and its data land together.

- [ ] <what to do> — verify: `<command>`

## References

- <an outside checkout the work reads: its path and commit>
- <a doc to read: its path or URL>

## Risks

- <what could go wrong, and what you will do then>
```

**Cut the groups so each leaves the base branch working** with only it and the groups before it merged: someone can use, test and release the base at that point. Each group of a plan with two or more says how, on its `Leaves main working:` line, with one of four words, a full stop, then how in your own words:
- `complete`: what it adds works as it is.
- `unused`: nothing calls the new code yet.
- `hidden`: it runs, but nothing in the UI leads to it.
- `flag`: it is behind a feature flag that is off. Only where the repository has feature flags (Anvil's own are ANVIL-432): without them, cut the group another way.

A migration must work with the code before the group and the code after it: add first, and remove in a later group. Prefer several smaller goals to one large pull request: when the groups have outcomes of their own, say so to the reader.

The rules Anvil checks:
- Groups are numbered 1, 2, 3… with no gaps. Each has at least one step.
- Every step is one line: `- [ ] <text> — verify: \`<command>\`` or `— verify: evidence`.
  - A command runs in the repository and passes when it exits 0.
  - A fact marked `automated` needs a real command; use `evidence` only where no command can check it: the session checks it itself and says what it saw. No step waits on the reader (`verify: manual` is refused).
- A path a step cites (`src/x.rs`, or a bare path with a `/` and an extension) exists in the repository, unless the step says it makes it ("new", "create").
- `Facts:` names accepted fact ids only, and every accepted fact is in some group.
- `Leaves main working:` is on every group of a plan with two or more: one of `complete`, `unused`, `hidden` or `flag`, a full stop, then how. A plan of one group needs none.
- `Issues:` is for a lane's goal only (refused in an issue's): each name is a lane issue's key or id, not one running separately, and in one group only.
- Code blocks are ignored, so examples are safe inside them.
- `## References` is optional: name each outside checkout (path and commit) and doc the groups need. Every group's brief repeats it, so a group session reads it instead of searching.

The tool's answer:
- **refused**: every issue with its line. Fix all of them and call `propose_plan` again. The reader never saw that plan.
- **challenged**: once per goal, a plan council (a read-only session) reads the first plan Anvil accepts, before the reader does, and the call waits for it. Check each challenge against the code and revise the plan where it is right. Then call `propose_plan` again with the plan and `resolutions`: for every challenge its `id` and a `resolution`, saying what you changed or why the plan stands. The reader sees each challenge beside your resolution, so be plain about one you reject.
- **approved** or **approved with feedback**: the goal is ready, and Anvil stores the plan and its groups. Wait: Anvil types group 1's plan into this session, and you build the groups here.
- **denied**: revise with the reader's feedback, asking first if it is unclear, then call `propose_plan` again.
- **talk**: talk it through first (above).
- **cancelled**: stop.
