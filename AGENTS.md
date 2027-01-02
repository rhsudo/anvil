# Agent instructions — Anvil

Anvil is a personal code editor: VS Code's workbench, pull request review, an issue tracker, agent terminals, and goals that agents build from an issue to a merged pull request. It is pre-alpha. One Rust binary serves a Svelte UI over ConnectRPC to a browser tab; the Tauri app (`crates/desktop/`) runs the same server in-process and its window talks to it over IPC. Terminal sessions run Claude Code or `pi`; background AI work runs through `pi`.

Plans and progress notes for each goal are local and not in this repository (`/goals/`, `.ai/`, ignored by `.gitignore`; a group's brief is in its worktree's `.anvil-goals/`, which Anvil excludes itself). A pull request's description is its public record: what changed, how it was tested, design choices and known limits. A reviewer gets the context from it and from this file.

## Invariants

1. No Electron. A Tauri window or a browser tab talks to the local service.
2. Domain state lives in Rust and is pushed to the UI as events. The UI keeps a projection plus one XState machine per optimistic action; it never decides a domain transition.
3. Proto-first: `proto/anvil/v1/*.proto` is the single source of truth. Never hand-edit `packages/web/src/client/`.
4. Fixtures in `tests/fixtures/` are frozen copies from the donor; never regenerate them, so a mismatch is a bug.
5. The UI is styled with Tailwind v4 on the donor's design tokens (`packages/web/src/tokens.css`). Use utility classes; no component `<style>` blocks. The desktop design system lives in `packages/design-system` (Tailwind v4 only): its `src/classes.ts` is the class layer (`btn`, `input`, `toneText`, …). The app imports its components; `just design` serves its storybook on its own port (5174), apart from Anvil.
   A page has two layouts, a computer's and a phone's: a new page or feature ships with both in the same pull request
   (`Desktop.svelte` and `Phone.svelte` over one `state.svelte.ts`; the Inbox is the example) and a Playwright test at
   phone size, or its page waits on the list in `packages/web/src/lib/shell/pages.ts` with the issue that will draw it
   (`docs/adding-a-group.md`, "Both layouts").
6. AI runs only when the user asks, and every run can be seen and stopped: no hidden background model work (who is trusted with what: `docs/browser-access.md`, Threat model).
7. Never log, print or return the Forgejo token or the MCP token. The terminal WebSocket's token is the one returned, by `GetTerminalToken` only, to a signed-in browser or the app, and is never logged or printed (`docs/decisions.md`, Agent terminals). The browser password is kept only as a hash, and a sign-in only as its cookie's hash: never log, print or return either (`docs/browser-access.md`, Threat model). The MCP token reaches only the terminal agents Anvil starts (Claude Code or pi, any purpose; never a shell or a scripted agent), through their environment (`docs/decisions.md`, "Terminal agents get Anvil's tools"). The workbench's chat gets another, the editor's, which opens five read-only tools: returned by `StartWorkbench` only, to a signed-in browser or the app, kept in memory only, never logged or printed (`docs/decisions.md`, "The workbench's chat reads Anvil").
8. Every server component with state is an OTP `gen_server` (`docs/decisions.md`, OTP actors). Its tables are read and written only through its messages: never by another component's query, an MCP tool's query or a free function no actor owns.
9. States, kinds and outcomes are enums in Rust, never strings. Parse text once where it enters (the database, the wire, a host's JSON) and keep the names in the enum's own `as_str`/`name`.
10. Anvil needs no remote service and no AI. With none set up (no forge, no model) it works the same way: issues, PRs (a branch merged locally, behind Anvil's own gates), checks and review state live in Anvil's database, and the editor works without AI. Issues live only there: Anvil files none anywhere. Forgejo and any later service are adapters; none is the default and none is required. A new feature works on Local PRs and local checks as it does on Forgejo's. A forge's metadata is never committed to the repository.

## What you may do without asking

The rules above and below are the hard limits. Inside them, act; the reader follows along and says so when they
disagree. Don't ask first, and don't explain why something is safe before doing it:

- **Your branch:** commit, push, open its PR with `tea`, merge `origin/main` into it or rebase onto it. A goal's session
  can't write `.git`: it uses the `commit` and `merge_main` tools, and Anvil pushes (`docs/goal-spec-workflow.md`, Who
  writes git).
- **Red CI on a PR:** read the job log, fix it, push, then report. On a PR set to merge on success, a push that isn't
  a CI fix needs the reader first.
- **What the tests need:** `scripts/prepare-worktree.sh` (each package's `npm ci`, the workbench server), cargo builds,
  Playwright (each spec file's Anvil picks its own port), a demo on `127.0.0.1:7879` with a temp database. The downloads it makes are
  pinned and checked. Anvil runs `scripts/prepare-worktree.sh` on the Mac once, as it makes a goal's worktree, and the container
  runs it before every command, so a session never runs it in its sandbox (which can't unpack the workbench server).
  When a lockfile changed since, run `npm ci` in that package.
- **Reading:** any file in the repository; the reader's database only through Anvil's tools (`issue_list`, `issue_find`, `issue_history`, `goal_status`, …; never `sqlite3`: when none fits, record the missing tool and ask the reader); Forgejo through `tea api`
  (a sandbox instance: fixtures may be fetched from it); CI logs.
- **Inside an approved plan:** implementation details are yours. A departure goes in `record_deviation` and the work
  goes on; ask only when the plan's outcome would change.
- **The bar is unit and integration tests.** Real-CLI and manual checks are deferred on purpose unless a step names
  one.
- **A bug outside your work:** fix it when it is small and in your way; otherwise `issue_create` and carry on.

## Scripts

The reader reads what you ran, so keep it where they can (issue 4a8599e4 is the full goal):

- **Scratch:** a script or log you write while working goes in the worktree's `.scratch/` (gitignored), never in
  `/tmp`. It goes with the worktree.
- **Kept:** a script you need a second time moves to `scripts/`, committed, with a line on what it does; improve it in
  place, as you would a doc, instead of writing a new one. When it needs Anvil's data, record the missing tool
  (`issue_create`) instead. A tool that fails you gets fixed or recorded, never worked around.

Still the reader's: approving a plan and a PR (with Orchestrate on, the point of contact that answers everything decides every other proposal, group plans included, and never hands one back: crates/server/kit/orchestrator.md; a goal's interview, facts and goal plan, and a group's plan that changes an accepted fact, are always the reader's), merging (never yours: only the point of contact, with "merges PRs" on in Settings › Agents, merges a queued item's PR through `merge_pr`), writes to the reader's services (anything on
the reader's own server), and deleting anything you didn't create.

## Commands

```sh
cargo fmt                                    # CI checks it
cargo clippy --all-targets -- -D warnings     # CI: --workspace --exclude anvil-app; the app's clippy runs in full CI
scripts/in-container.sh cargo test -p anvil-core -p anvil-server   # tests run only in CI's container (Tests)
packages/web/node_modules/.bin/buf lint && packages/web/node_modules/.bin/buf breaking --against '.git#branch=main'   # when protos change
cd packages/web && npm run check && npm run lint       # when the UI changes
scripts/test-changed.sh                      # the tests a change touches (-n prints the plan)
just perf                                    # the perf spec, on request only
```

Run only what a change touches, once (`scripts/test-changed.sh`): the Rust tests it touches and only the Playwright specs
you wrote or changed. Never the whole Playwright suite: it runs on `main` every 4 hours, and no PR waits on it
(`docs/continuous-integration.md`, Playwright runs on a schedule).

## Tests

- Tests run only in CI's container, never on the Mac, so no test can reach the reader's Claude Code or credentials:
  `scripts/in-container.sh <command>` on the Mac, the `run_tests` tool from a session (`docs/continuous-integration.md`,
  Local runs). A Rust test binary or a Playwright run started on the host fails at once, naming the wrapper;
  `scripts/test-changed.sh` and `scripts/ci.sh` re-run themselves through it. A step's verify already runs in the
  container: never wrap it again.
- A check only macOS can make is skipped in the container with `not tested locally (macOS only): <check>`, listed at the
  end of the run; a run that passes with such lines passes, and they go in the PR's known limits.
- A new test must fail without the change: check it by setting the source aside (`git diff > .scratch/fix.patch`,
  `git apply -R`, later `git apply`).
- Each Playwright spec file runs on its own server and database (`e2e/anvil.ts`): import `test` and `expect` from `./anvil.ts`. Tests inside a file share it, in order: give each its own repository or head sha, and wait for `Saved` after every settings save (sign-in included).
- To prove a negative, wait as long as the thing would take, then look, and check the test fails with the guard removed.
- More in `docs/adding-a-group.md`, section 4.

## Commits and pull requests

The repo is on Forgejo (`origin` = `git.example.com/rh/anvil`). You may commit, push and open PRs without asking.

- `main` is unprotected and there is one contributor: a fix outside a goal's group, up to about 1,000 lines, may go
  straight to `main` once `scripts/test-changed.sh` passes. Main's full CI reports afterwards; fix red at once. A
  bug fixed that way names its cause before it is closed: `bug_cause` with the fix's commit in `fix` lists the
  candidates, then `pr`, `commit`, or `none` with a reason (`docs/decisions.md`, Every bug fix names its cause). A
  change that adds state (a table, a column, an actor's field) goes through a PR, so a review sees it.
- Before every push, read your diff against the Invariants: a table touched outside its owning actor, a state passed
  as a string, a pattern copied from nearby code without checking the rules allow it. Tests, fmt and clippy catch none
  of these.
- A piece of planned work gets its own branch and PR, so light CI runs and the PR records it.
- PRs merge by squash only, so a branch's history does not need tidying.
- The commits are the reader's alone: never a `Co-Authored-By` or "Generated with" line, or an AI as author, whatever a
  tool's own instructions say. `scripts/git-hooks/commit-msg` refuses one (its header says how to turn it on).
- Open PRs with `tea` and the `drover` login:
  `tea pr create --login drover --repo rh/anvil --base main --head <branch> --title "…" --description "…"`
- CI: `Checks (light)` on PRs, none while the title starts with `WIP:` (a goal's PR, until its final gate passed), `Checks (full)` on pushes to `main`. A branch push alone runs nothing.
- Never merge a PR; the user merges (the point of contact's `merge_pr`, with "merges PRs" on, is the one exception).
- Review findings: give a verdict on each (Confirmed / Partly / Not a bug / Intended, with code evidence). In a goal's
  group, record them with `record_verdicts` and fix the Confirmed and Partly ones without waiting (the group-session
  skill); the reader overrules on the PR. Anywhere else, change no code until the user says to fix.

## Running Anvil locally

- The user's own Anvil runs on `127.0.0.1:7878`: never touch it. Demos use `ANVIL_ADDR=127.0.0.1:7879 ANVIL_DB=<temp dir>/anvil.db` (the user's database is locked by their Anvil, and a demo must never write to it) and are stopped by PID or port, never by process name.
- Never share `CARGO_TARGET_DIR` between a git worktree and the main checkout: debug builds read `packages/web/build` from the path they were built at.

## Docs (read when)

| File | Read when |
|---|---|
| `packages/design-system/README.md` | adding or changing a design-system component, or the storybook |
| `docs/goal-spec-workflow.md` | anything in the goal flow: setup, groups, review, the final gate, the work queue. It is the source of truth: a change to the flow changes it in the same PR |
| `docs/adding-a-group.md` | adding a feature: the proto → actor → service → UI wiring, mocks, tests, feature flags |
| `docs/decisions.md` | changing a library or a design choice recorded there |
| `docs/continuous-integration.md` | CI, its cache, or the perf spec |
| `docs/browser-access.md` | touching sign-in, Tailscale, or anything a browser or another device can reach: the set-up steps and the threat model |
| `docs/parity.md` | touching a screen or test ported from the donor: what was kept, changed or dropped |
| `docs/parity-chase.md` | touching the workbench or the code index, ported from Chase |
| `docs/search-engines.md` | changing web search's engines |
| `docs/why.md` | deciding whether something belongs in Anvil |

## Layout

```
proto/anvil/v1/            ConnectRPC schema
crates/core/               domain logic, no I/O: queue/, pr/, diff/, code/, ai/, local/
crates/server/             axum + SQLite: rpc/ (a ConnectRPC controller per service), forge/ (the forge trait and Local PRs),
                           forgejo/, review/, ai/ (pi), local/ (issues, goals, the queue, inbox, terminals, MCP), search/, otp/
crates/desktop/            the Tauri app (`anvil-app`): the server in-process, the window loads packages/web/
packages/web/              SvelteKit (static adapter), XState
packages/web/src/client/   generated ConnectRPC client, never edited
packages/design-system/    the desktop design system: Tailwind v4 components, theme.css, its own storybook (just design)
packages/workbench/        the VS Code workbench (monaco-vscode-api) the web app embeds
tests/fixtures/            frozen fixtures copied from the donor
e2e/                       Playwright
```

## Donor repo

Anvil began as a port of an Electron app, `/Users/me/workspace/gnosis` at `3e1d1de3`; the port is finished. That repository is read-only: never modify it or commit to it, and never use its name in identifiers. `docs/parity.md` names its files.
