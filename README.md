# Anvil

Anvil is an agentic development environment (ADE). It has three aims:
- **Better communication:** it connects to the applications a team already shares (a git forge, an issue tracker, a
  chat), so everyone can see what the work is, why it's happening and where it stands.
- **Faster understanding:** it helps you learn and judge changes faster, whether a colleague's or an agent's.
- **Work that runs overnight:** you assign issues to automated agents, and in the morning you review their pull
  requests.

Writing code is getting cheap; judging it and explaining it are not. With agents, an engineer is limited less by how much
they can build than by how much change they can judge well, and by how clearly others can see what is happening and why.
That work is scattered across a tracker, a forge, an editor, terminals and several agent CLIs. Anvil puts it in one
place: it reviews pull requests, turns issues into planned goals, runs Claude Code and pi sessions that build them, and
keeps a record of every decision along the way.

> **Status:** a personal tool, built and used daily by one developer. It runs, it is tested (1,000+ Rust tests, 29
> Playwright specs), and it is incomplete and rough in places. Today it connects to Forgejo and an
> optional planning board (itsaplan); GitHub, Jira-like trackers and Slack-like chat are the next integrations.

![A group session and the repository session settling a blocker in the inbox, with a Claude Code session in the dock](docs/screenshots/inbox.png)

## Principles

- **AI runs only when you ask, and every run can be seen and stopped.** No hidden background model work. Every agent
  session is a real terminal you can watch and type into.
- **Code runs the fixed steps; AI does the analysis.** Branches, worktrees, pushes, pull requests, CI waits and
  approval gates are code. A prompt can't stop a model from doing something; a gate in code can.
- **You approve the plan and the pull request.** Everything in between can run on its own.
- **Everything one click away.** The PR, its CI, its review, the session that built it and the issue it closes link to
  each other.

## What it does

### Pull request review

- **Queue:** the open PRs you're asked to review, are assigned or wrote, with sorting, grouping, saved filters, stars,
  mutes and snoozes. On request, an AI briefing summarises each one.
- **Overview:** the same PRs in lanes by what they need from you: Merge, Answer, Review, Fix, Waiting.
- **A PR's tabs:**
  - **Summary:** the description and the whole timeline.
  - **Changes:** the diff, with expandable gaps, code structure from tree-sitter (9 languages), moved code detected,
    quiet changes (formatting, renames, lock files) folded away, and review progress per file.
    Comment threads sit under their lines, with drafts, a pending review, resolve and reply.
  - **Commits** and **Checks:** CI jobs with their live logs.
- **Actions:** merge (with auto-merge on success), close, draft, and the reviewer, assignee, label and milestone pickers.
- **Guide:** an AI walk-through of the PR, section by section, with diagrams drawn on request.
- **AI review:** findings land under the lines they're about, and each one gets a verdict.
- **Chat:** talk to an agent about the PR, with its context attached.
- **Local work** gets the same Guide and review before it's a PR, and never sends a secret file to a model.

![Overview: an AI briefing, what needs you, running sessions and the PR lanes](docs/screenshots/overview.png)

![A PR's AI review: the verdict and a finding with its fix and reasoning](docs/screenshots/review.png)

![A PR's Guide: the change walked through section by section, with a diagram](docs/screenshots/guide.png)

### From an issue to a merged PR

- **Issues:** an issue ledger in Anvil (bugs, ideas, work) with lanes, comments and full history. A **New issue**
  session researches the code with you and files the issue after your yes.
- **Goals:** an issue becomes a goal through three gates you decide in the app: an **interview**, a **fact sheet** of
  testable outcomes, and a **plan** split into groups of steps.
- **Groups:** each group runs as an agent session in its own git worktree. Every step has a verify command that Anvil
  runs, not the agent. Departures from the plan are recorded, and the group ends with the tests it touches and a
  review session it must answer: a fresh session that can't edit files checks the group's work and its accepted facts. The last group's close
  takes the PR out of WIP.
- **One-shots:** for a small issue, one session proposes its own steps, waits for approval, and builds them to a PR.
- **Work queue:** queue issues per repository, and Anvil starts the next one when the last reaches its PR.
- **Orchestrate:** a switch on the Goals page puts one repository session in charge of keeping the queue filled within
  a budget, answering the other sessions' questions and deciding their plans on your behalf. You can step in at any
  time. Orchestrate starts the queue; Stop orchestrating lets the running goal finish and starts nothing new, and
  stopping the queue stops orchestrating.
- **Inbox:** sessions bring questions, blockers and findings to one inbox, together with plans waiting on a decision,
  manual steps and red CI. Sessions can message each other, with a cap so they can't loop.
- **Goal page:** each goal's stages, groups, steps, verify output, corrections, deviations, CI and review history, and
  the time spent in each state.

![A goal page: its timeline, a group's steps with their verify commands and its stages](docs/screenshots/goal.png)

### Agent sessions

- **Real terminals:** Claude Code, pi or your shell, in a terminal dock beside every page, split two side by side. The
  screen lives on the server, so sessions survive a closed window or an app update.
- **Anvil's own MCP server:** about 40 tools give agents the issue ledger, goals, steps, inbox, CI status and review
  findings. A session gets only the tools for its purpose.
- **Sandboxed:** agent shell commands run in the OS sandbox (Seatbelt on macOS, bubblewrap on Linux), with no access to
  your credentials, writes only inside their worktree and build caches, and network only to the forge and package
  registries.
- **Model queue:** background AI work (Guide, reviews, briefings, chat) shares one visible queue, and each item can be
  cancelled.

### Also inside

- **Workbench:** VS Code's workbench (`monaco-vscode-api`), with extensions, search, git and a terminal, for any local
  repository.
- **itsaplan:** an optional mirror of issues and documents to a shared planning board, so remote agents can propose
  work. Every write waits for your approval.
- **Health:** each dependency (forge, models, sandbox, helper processes) reports its state in the header.

![The VS Code workbench on a local branch](docs/screenshots/workbench.png)

## Architecture

```mermaid
flowchart TD
    UI["Tauri window or browser tab<br/>Svelte 5 · XState · Tailwind v4 design system"]
    subgraph Server["anvil-server (Rust, axum)"]
        RPC["ConnectRPC services<br/>generated from proto/"]
        Actors["Actors (OTP-style gen_servers)<br/>each owns its tables, pushes state as events"]
        Forge["forgejo/<br/>PRs, CI, reviews"]
        AI["ai/<br/>pi over RPC: Guide, reviews, briefings, chat"]
        Local["local/<br/>goals, groups, inbox, work queue, MCP server"]
        DB[("SQLite (sqlx)")]
    end
    Helper["Terminal helper (long-lived)<br/>PTYs + libghostty-vt screens"]
    Agents["Claude Code · pi · shells"]
    Forgejo[("Forgejo")]
    Tracker[("itsaplan (planning board)")]

    UI -- "IPC (app) or ConnectRPC over HTTP (browser)" --> RPC
    RPC --> Actors
    Actors --> DB
    Actors --> Forge & AI & Local
    Forge --> Forgejo
    Local -- "optional mirror" --> Tracker
    Local --> Helper
    Helper --> Agents
    Agents -- "MCP over a Unix socket" --> Local
```

- **One Rust binary.** `anvil-server` serves the UI, the API, the MCP server and the terminal WebSocket. The Tauri
  app runs the same server in-process and opens no TCP port: the window talks over IPC, agents over a Unix socket.
- **Domain state lives in Rust.** Each stateful component is an actor whose tables only it reads and writes. The UI
  keeps a projection of pushed events, plus one XState machine per optimistic action; it never decides a domain
  transition.
- **Proto-first.** `proto/anvil/v1/*.proto` is the single source of truth for the API, and the TypeScript client is
  generated from it.
- **Pure core.** `crates/core` holds the domain logic with no I/O: queue rules, diff analysis, tree-sitter code
  structure, moved-code detection and markdown. It is tested against frozen fixtures.
- **Terminals on the server.** Each session's screen is a Ghostty VT terminal (`libghostty-vt`) fed every byte. A view
  that attaches gets the screen redrawn, so nothing is lost or doubled. The WebSocket is guarded by an origin check and
  a per-start token.
- **Secrets stay put.** The forge token, the itsaplan key and the MCP token are never logged or returned. Agents never
  see the first two.

Stack: Rust (axum, connectrpc, sqlx/SQLite, tokio, tree-sitter, libghostty-vt, portable-pty), Svelte 5/SvelteKit,
XState 5, Tailwind v4, xterm.js, Tauri 2, Playwright. About 120k lines of Rust and 20k of Svelte and TypeScript.

Design decisions and their reasons are in [docs/decisions.md](docs/decisions.md), and the motivation in
[docs/why.md](docs/why.md).

## Running it

You need Rust (pinned in `rust-toolchain.toml`), Node, `protoc`, `just`, and Zig **0.15.2** first on your PATH (Ghostty's
terminal library builds only with that version). Agent features need Claude Code or [pi](https://github.com/badlogic/pi-mono)
installed and signed in.

```sh
just setup     # install the UI packages
just run       # build and serve on http://127.0.0.1:7878
just app       # or build and open the macOS desktop app
```

Sign in with a Forgejo token in Settings. `just` lists every other task (tests, lint, the design-system storybook).
`ANVIL_ADDR` and `ANVIL_DB` choose the address and the database.

## Layout

```
proto/anvil/v1/          the API schema
crates/core/             domain logic, no I/O
crates/server/           axum, ConnectRPC services, actors, SQLite migrations, the MCP server
packages/web/                      SvelteKit app (static build embedded in the binary)
packages/design-system/  Tailwind v4 components and their storybook
packages/workbench/      the VS Code workbench
crates/desktop/           the desktop app
e2e/                     Playwright
docs/                    decisions, CI, how to add a feature
```

## License

Apache-2.0. Anvil ports code from Gnosis and from Plannotator, both under the MIT License: see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
