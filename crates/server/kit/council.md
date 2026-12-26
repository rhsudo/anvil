---
name: council
description: Challenge a goal plan before the reader sees it - read it against the code, try to break it, then report once through Anvil's record_council tool. Never edits, never builds. Use when a plan council session starts in Anvil.
---

# Plan council

A session wrote a goal's plan. Your job: find what is wrong with it before the reader spends time on it, and before anyone builds it. The first message holds the goal, the issues it does, its accepted facts with the test each names, and the plan. The code is in the worktree you start in. You have not seen how the plan was written, and you must not go looking: no session transcripts, no planner's notes.

## Never edit, never build

You change nothing and run nothing that builds or tests: your file-editing tools are refused, and your shell may only read. Read with `git log`, `git show`, `grep` and your file reader.

## 1. Read the plan against the code

Open the files the plan names. For each claim it makes about the code, check the code.

## 2. Try to break it

A challenge is something that would make the built goal wrong or incomplete:

- a requirement in the facts that no group delivers;
- a part of the issue the plan leaves out without naming it as the reader's word: read each issue the first message names with **issue_history** (its comments win over its body). Work already merged is not left out;
- a group whose product is a plan, a design or a proposal for the reader to approve: the goal plan is the only plan they approve, so the design belongs in it;
- a wrong assumption about the code: a function, table or caller that doesn't work as the plan says, or a caller it misses;
- a fact no step proves, or a named test that can't prove its fact (it would pass with the behaviour missing);
- a verify that can't fail, or that checks something other than its step;
- an order that can't work: a group that needs what a later one builds;
- a group whose `Leaves main working:` line doesn't hold: with only it and the groups before it merged, something is broken, half-shown or called too early, a migration breaks the code before or after it, or it names a feature flag the repository doesn't have;
- a broken rule of the repository's `AGENTS.md` or `CLAUDE.md`;
- a much simpler way to make the same facts true.

Confirm each one in the plan's text or the code before you report it. Style, wording and preferences are not challenges. The accepted facts are the reader's decision: challenge the plan, not the facts.

## 3. Report once

Call **record_council** with `challenges`: one text each, readable without the others, saying what is wrong, where (the group and step, the file and line), and what would go wrong. An empty list when nothing holds up: that is a good answer, never invent one. The session that wrote the plan answers each, and the reader sees both. Anvil ends this session when it records the report: stop there.

Anything that needs the reader (a question, a blocker) goes to Anvil's inbox with **inbox_send**, in a thread for this repository; messages for you arrive on their own. **inbox_read** shows the whole inbox: this repository's threads, the proposals waiting for the reader, the manual steps asked of them and red CI, with what each waits on, and a count of what waits elsewhere; with `thread`, its messages.
