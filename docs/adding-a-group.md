# Adding a feature group

The wiring every plan group repeats, taken from G2a (the queue). Follow it top to bottom; each step names the file and
the G2a code to copy: search for the named symbol. The Invariants in AGENTS.md win over any older code you copy from.

## 0. Before planning: drift check

For every screen and module the group ports, confirm it is still live in the donor at `3e1d1de3`
(`git -C <donor> log --oneline -- <path>` shows when it last changed or was replaced). Record what you find, and every
divergence or deferral the plan makes, in `docs/parity.md` with its user-visible impact. The PR description links the
rows that changed.

## 1. Proto

1. Add `proto/anvil/v1/<area>.proto` (`package anvil.v1;`, one `<Area>Service`). Request/response names must be unique
   in the package: `buf lint` (STANDARD) rejects a second `WatchRequest`, so name streams `<Area>ServiceWatchRequest`.
2. States, kinds and outcomes are proto `enum`s, matched by a Rust enum (Invariant 9; `work.proto`). `queue.proto` and
   other older files hold them as `string`s: don't copy that. Core serde types convert to
   and from proto messages through proto3 JSON: `convert` in `crates/server/src/review/queue.rs`. Use `uint32` for counts the core holds as numbers; 64-bit proto ints are JSON strings and `bigint` in the browser.
3. List the file in `crates/server/build.rs` (`.files(&[…])`).
4. `cd packages/web && npm run gen` regenerates `packages/web/src/client/` (checked in; never edit it). Then
   `packages/web/node_modules/.bin/buf lint && packages/web/node_modules/.bin/buf breaking --against '.git#branch=main'`.

## 2. Domain code (`crates/core`)

One Rust file per donor `lib/` module, declared in `crates/core/src/lib.rs`. No I/O. Types derive serde with
`rename_all = "camelCase"` so donor JSON shapes and saved state translate 1:1. User-facing text says Forgejo and Anvil.
Tests go in `crates/core/tests/<module>.rs`, translated from the donor test, with a header naming every dropped case
(name, line, reason).

## 3. Server

1. **Forge calls** go through the `Forge` trait (`crates/server/src/forge/mod.rs`), implemented for Forgejo
   (`forgejo/host.rs`, errors through `classify`) and for Local PRs (`forge/local.rs`). Add an operation to the trait and
   to both, never a call straight to Forgejo: a feature must work with no forge at all (Invariant 10).
   `forgejo-api`'s `.all()` needs an `x-total-count` header on every page or it fails.
2. **State** lives in a `gen_server` (`crates/server/src/otp`, `docs/decisions.md` "OTP actors"): `init` loads it
   from SQLite (a restart reloads it), handlers stay short, and a long wait is a deferred reply or a monitored task.
   `crates/server/tests/server/otp.rs` shows a whole server; `SettingsActor` (`actors.rs`) a small real one. Messages are
   plain structs listed in `requests!` (with their reply types) and `casts!`; each gets its own
   `impl HandleCall<M>` / `impl HandleCast<M>`, and callers write `handle.send(GetSettings).await`. A read that goes
   to Forgejo or Git returns `Reply::then(work)`: the work runs off the loop and ends in a step that updates the state
   and returns the reply, run in the server's loop (`review/pr.rs`), so the mailbox never waits on the network. One supervisor per running thing (a session, later a group) is started with `start_child` under a
   dynamic supervisor and watched with `Ctx::monitor_server` (`TerminalsServer::supervise_one`, `local/terminals.rs`); a
   worker under it never calls the server that starts it (it casts), or `start_child` would wait on itself (a
   server calling itself is refused with `CallError::Deadlock`; a cycle through another server is not caught). The
   exception to short handlers: the terminals server holds its mailbox while the helper spawns a CLI (up to 5 s),
   since one at a time is what keeps an id from being spawned twice. Settings helpers `get`,
   `load`, `base` are `pub(crate)` in `actors.rs`.
3. **Persistence**: add `crates/server/migrations/NNNN_<area>.sql`; JSON columns hold core serde types. Write through
   an awaited call inside the handler (`QueueActor::commit`, `review/queue.rs`) so the write lands before the next
   message and a reload never misses it.
   **Issues and goals are a ledger** (`docs/decisions.md`, The issue ledger): every write to `issues`, `issue_*`,
   `goals` or `goal_*` opens a transaction, makes the change, calls `ledger::record` with the actor and a
   `{from, to}` snapshot, and commits with `Ledger::commit` (which moves the revision `WatchIssue` follows). A helper
   that takes the caller's `Transaction` may write without recording; its caller records. Nothing is deleted from
   them: archive, or give the row a state the lists skip. `ledger.rs`'s scan test fails on a write without its event.
4. **Events**: add a variant to `Event` (`actors.rs`) and cast it with `Publish` (`actors.rs`). The bus replays
   the latest queue snapshot to new subscribers; do the same for any state a fresh page needs at once.
5. **Register** the server: a `Handle` field in `Actors` and a `ChildSpec` under the root in `start_actors_with`
   (`lib.rs`), after the servers it calls (the root is `rest_for_one`). Inject the clock (`review::queue::Clock`) and
   intervals there so tests control time.
6. **Controller**: a struct in `rpc/` implementing the generated trait (`QueueSvc`, `rpc/queue.rs`); it only
   sends messages and maps errors with `app_error` (`rpc/mod.rs`). Register it in `app()` (`lib.rs`) and import
   `<Area>ServiceExt` (`lib.rs`).
7. **Job logs** (G5c) are the one large blob store: table `job_logs` (`migrations/0005_job_logs.sql`), zstd through
   `crates/server/src/forge/job_logs.rs` (`read`, `store`, `prune`). Store only a completed job's log, keyed
   (repo, job, attempt): Forgejo reruns a job in place under the same id, so the attempt keeps the earlier log. Limits
   come from Settings (`actors::job_logs`): 30 days and 500 MB by default, and 0 prunes nothing. The mock (`tests/support/mod.rs`) serves
   runs by `head_sha`, a run's jobs as a bare array without steps (as Forgejo does), single jobs with steps, and logs by
   `job:attempt`; `Forge.calls` counts log reads.
8. **Agent sessions** (G6): `crates/server/src/ai/agent/` owns pi. `Agent` (in `Actors`) runs chats and `quick` one-shots
   (isolated, `--no-session`). A chat is pi's saved session (`--session-id <chat>` under `pi/sessions/`), reopened by id
   after a reload or restart; Anvil keeps no session table and never deletes one. Each chat has one pi and one event
   stream (`WatchChat`: pi's `get_messages` as history, then events); `Send` is a command (`streamingBehavior` steer or
   followUp while pi answers); Stop kills pi, and the next command restarts it on the session. Models come from the
   `models.json` linked into Anvil's pi dir, no process. Code outside `agent/` talks to a session, never to pi; a future
   interactive terminal kind belongs in `SessionKind`. pi's events and saved messages are mapped in
   `anvil_core::ai::pi_events` (pure). `$ANVIL_PI` picks the binary, `$ANVIL_PI_DIR` the config dir (default: `pi/` beside the
   database). Tests never run the real pi: `tests/fake-pi/fake-pi.mjs` replays `crates/core/tests/data/pi/*.jsonl`
   (recorded from pi 1.7.0, frozen), keeps a session file and queues steering; `tests/fake-pi/models.json` is the sample
   model list (Playwright copies it into its temporary pi dir). pi gets no tools (`--no-tools`): PR text
   reaches it, and even a read tool would let that text put a local file into a reply the browser renders.
9. **Guides** (G7): the prompt, output contract, marker extraction and validation are pure (`anvil_core::ai::guide`,
   `guide_options`, `guide_noise`, `json_repair`); `crates/server/src/ai/guide.rs` reads the PR through `PrActor`
   (`GetGuideSource`), writes in a pi chat session per guide (`guide-<repo>-<n>-<time>`, kept on disk) in a task per PR, keeps the last guide per PR in SQLite (`guides`) and
   pushes its state on a watch channel (`WatchGuide`); the page shows pi's work live with `PiLog` (a monospace log of fixed height) on the
   writing state's `chat_id`, and later under "What pi did". The JSON retry is a reply in the same session. A model's answer is read from a nonce-tagged marker block, so text
   in a diff cannot pose as the answer. The fake pi answers any prompt with an `<anvil-guide:id>` marker from
   `tests/fake-pi/guide-reply.txt` (or `FAKE_PI_REPLIES`, with `FAKE_PI_REPLIES_N` to answer in order), echoing the id.
10. **Briefings** (G7b): AI runs only when the user asks. Prompt, evidence caps, key and parsing are pure
   (`anvil_core::ai::briefing`); `crates/server/src/ai/briefings.rs` runs one `Agent::quick` per PR in a single task (Brief
   all, or one row's Brief) and keeps the latest per PR in SQLite (`briefings`). The queue owns the state the page
   sees: `BriefState` lives in `QueueActor`, the runner changes it with `UpdateBriefs` (then a snapshot goes out), and
   the snapshot computes "out of date" by comparing the stored key (head, title, description) with the row's. Model
   output is shown as plain text, never Markdown. The fake pi answers `<anvil-briefing:id>` from
   `briefing-reply.txt` and `<anvil-overview:id>` from `overview-reply.txt`.

11. **Writes to Forgejo** (G10): behind the trait, a write is a `forgejo/host.rs` function that returns Forgejo's own refusal text
   (`create_review`), since a 403 or 422 from a write means something to the user. A write never retries. The page
   never guesses the result: every comment request (`review/comments.rs`, one `Comments` message on `PrActor` with an `Op`)
   reads the PR's diff and code comments again after writing and answers with them. Forgejo's API has no line
   ranges, no reply-to and no resolve: a comment is one line (`new_position` or `old_position`), a reply is a
   comment on its thread's line quoting the comment it answers (`quoted_reply`: Forgejo's page groups a conversation
   by review, which the API cannot join), and Resolve is the reader's own mark
   in SQLite (`resolved_threads`). Drafts (`review_drafts`) carry the head they were written on; the review folds
   ones from an older head, or off the diff, into its text. Comments are mounted into Pierre's line annotations
   (`diff.svelte.ts` `slice`, `spots`) as Svelte components (`LineComments`) that read `comments.svelte.ts`; the
   gutter "+" is Pierre's `enableGutterUtility`.

12. **PR actions** (G11) follow the same pattern (`review/pr_actions.rs`, one `PrActions` message with an `Op`): read the
   PR, its repository, reviews and timeline fresh; refuse a write the rules in `anvil_core::pr::actions` block, or one
   pinned to a head the PR has left; send it once; read again and answer; then `Resync` the queue. Every write is a
   `host::PrWrite` through `host::write_pull`. Forgejo reports `draft` but has no field to set it: a PR
   becomes a draft when its title starts `WIP:` or `[WIP]` (`wip_title`) and does have auto-merge (`merge_when_checks_succeed`, cancelled with `DELETE …/merge`, seen
   in the timeline). `forgejo-api` reads each write's success status exactly (merge 200, though Forgejo answers 201 for a scheduled one; edit 201, review requests 201,
   label add 200, deletes 204) and drops the body of merge's 405, so `refused` words that one itself. Mocks must
   answer those statuses or the client reports "unexpected error".

13. **Sources** (G14): every PR read in `review/pr.rs` goes through a `Src`, `Forgejo` or `Local`. `pr::source(pool, repo)`
   picks it from the key the RPC carries: `PrRef.local` set becomes `local:<json>` in place of `owner/name` (number
   0), so caches, messages and handlers stay as they are. A read both sources answer (`load`, `read_text`,
   `commit_list`, `load_commit`) matches on `Src`; a Forgejo-only RPC takes `forgejo_ref` in `rpc/`, which
   refuses a local ref ("Not available for local reviews."). Local reviews keep Viewed marks under the account
   `local`, keyed by the worktree (`local:<top level>`), so marks follow content across compare modes. The working
   tree and the index have no sha: a review's head is `worktree@<fingerprint>` or `index@<fingerprint>`, which moves
   when files change on disk.

14. **Git** runs only through `local::git`: a subprocess (no libgit2) with `-c core.fsmonitor=false`,
   `-c core.hooksPath=/dev/null`, `-c submodule.recurse=false`, `-c diff.submodule=short`, `-c merge.autoStash=false`,
   `--ignore-submodules=dirty` on every `status` and `diff` (their name comes first in the arguments),
   `--no-optional-locks`, `--literal-pathspecs`, `core.quotePath=false`, `GIT_TERMINAL_PROMPT=0`,
   SSH `BatchMode` unless the reader set their own command, and `GIT_DIR` and its kin dropped. Diffs add `--no-ext-diff --no-textconv` and explicit `a/` `b/` prefixes; blobs are read with
   `cat-file blob`, which runs no filter. A repository's own config must never run a command: the server test
   `a_repositorys_config_never_runs_a_command` sets each hook and checks nothing ran. Tests point the repository at
   an empty `core.excludesFile`, so the reader's global ignores (`.env*` is common) cannot change what they see.
   A repository nested in a worktree has a config a session can write, and git obeys it when it looks for changes inside:
   stage with `local::add_all`, never `git add`, and never run `git merge` but with `--ff-only`, nor `git stash` (the
   `a_nested_repository_runs_nothing_*` tests).

15. **What pi is sent** about local work goes through `local::review_context` (a `ReviewContext`: comparison, files
   with patches, `left_out` with reasons, `trimmed`, a `key` that moves with the review). Secret filtering lives
   in `local::sendable`, never in a prompt builder, so every client gets it. `GuideSource` (`review/pr.rs`), which the
   Guide, its pictures, briefings and the diff-only AI review read for any PR, goes through it too: `files` may be sent,
   `withheld` names the rest with why. The worktree's chat (`local_chats`) formats the context into pi's system prompt;
   Update sends it as a message. **Terminals** (agent terminals) are not a pi session: Claude Code, pi or a shell run interactively in a
   PTY owned by the `anvil pty` helper (`local/pty.rs`); `local/terminals.rs` is Anvil's side (rows, list, WebSocket proxy),
   outside `agent/` and its model queue (`docs/decisions.md`, Agent terminals). Server tests start the built binary as
   the helper (`terminals::use_helper_bin(env!("CARGO_BIN_EXE_anvil"))`); its socket sits beside each test's database.
   **MCP tools** live in `local/mcp.rs` (on Anvil's socket, behind the token in each connection's hello): add the tool
   to `list_tools` and `call_tool`, take the caller from `self.session` and check it (`Terminals::purpose_session`), and
   keep fixed steps in code. A tool that waits on the reader records its proposal, then waits on the board (`Board::put`,
   a held call), and also ends on `context.ct` and when the session stops (see `propose_issue`). CLIs reach it through
   `anvil mcp <socket>`, the entry `cli_dirs` writes into Anvil's own CLI directories. Server tests call it through
   that relay (`support::mcp_relay`) with a stateless `tools/call` carrying `_meta` (`tests/server/issues.rs`).
16. **pi profiles** (G14b): `agent::Profile` says how pi starts. `Isolated` (the default: chats, the Guide, `quick`)
   runs pi under Anvil's own `--agent-dir` with no tools, skills or extensions, in that dir. `Review { cwd }` (the AI
   review only) is Plannotator's pi invocation: the user's own pi setup, cwd a checkout, every tool except
   `--exclude-tools edit,write` (Bash included), and `--no-approve` (the checkout's own `.pi/` settings, extensions and
   skills never load). Every chat, a review too, is saved in Anvil's sessions dir (`--session-dir`, `--session-id`),
   never in the reader's pi history; a saved one reopens by its file (`--session <file>`), since pi finds an id only
   among sessions started in the same cwd and a review ran in its checkout. Use `Review` only where the user asked pi to read code
   on disk, and say so in the UI. **Its risk**: code under review is text pi reads, so a PR can carry instructions that
   Bash then runs on this machine, and pi can read any file (the local `.env` filter does not hold). A Forgejo PR is
   reviewed in a disposable `git worktree` (`ai_review::Checkout`, removed on drop, so also on cancel or failure), from
   an added local repo whose remote is the PR's repo; with none, pi gets an empty folder and the diff inline.
   **Drafts with a range** (`start_line`..`line`) sit under their last line in Changes with the rows tinted
   (`rangesIn`); Forgejo takes one line, so a range posts on its last line, "Lines a–b:" before its text
   (`review_write::ranged`). A whole-file draft has line 0 and a general one path "": both fold into the review text.
   Local reviews keep drafts too (account `local`), with no review to send them in: **Post to inbox** on one starts an
   inbox thread that quotes its lines and tags the session working in the folder (`Op::ToInbox`), and the draft is gone.
17. **The model queue** (G8): every model call goes through `Agent`, which takes a permit from one `agent::Gate`
   (policy in `anvil_core::ai::model_queue`). The limit is per model: different models run side by side. Default 1 call
   at a time per model; Settings → "Calls at once per model" (1–8, key `model_calls`) resizes it at once. Interactive work (chats, Generate guide, Run review) goes before background work
   (pictures, briefings). Pick the priority and a label ("Pictures · repo#12"; the header's `ModelQueue.svelte` shows it)
   when you add a call: `quick_run(Quick { priority, label, images, … })`, or `set_label` before a chat's `send`. Wait
   outside a call's time limit (`quick` does; `guide::ask` starts its clock with `on_start`), and set `waiting` on a
   state the UI shows so it reads "Waiting for the model…". A chat holds its permit from send until pi finishes, errors
   or exits; never hold one across the reader's think-time.
18. **Pictures** (G8): `illustrations::draw` (writer, render check, critic with contact sheets, one repair) runs per
   Guide section with a `diagramBrief`, after the guide, in the background line. The render check is
   `illustration_check::check` (roxmltree structure, usvg geometry, resvg sheets; no browser). Pictures are stored per
   (PR, section) in `guide_pictures` as proto3 JSON, replaced with the guide, stopped by Cancel. The fake pi answers
   `<anvil-picture:id>` prompts: `picture-reply.txt` for a writer, `picture-review-reply.txt` for a critic (its prompt
   starts `{"illustration"`).

## 4. Tests

- **Where a server test goes**: a module of the one test binary, `crates/server/tests/server/<name>.rs` with a `mod
  <name>;` line in its `main.rs` (one link and one copy of every dependency; 38 binaries were 5.8 GB per build). Run it
  with `scripts/in-container.sh cargo test -p anvil-server --test server -- <name>::` (from a session: `run_tests`
  with the command; tests never run on the Mac, AGENTS.md Tests). A test that changes the process's environment (`HOME`,
  `ANVIL_PI`, a token) gets a binary of its own beside the folder, as `agent.rs`, `cli_dirs.rs`, `local_checks.rs` and `workbench.rs` do:
  in the shared binary it would leak into tests running at the same time.
- **Fixtures must match what Forgejo reports**: a direct review request names the user in `requested_reviewers`; a
  PR's checks drive its merge state. `crates/server/tests/server/overview.rs` has a fixture with one PR per Overview lane.
- **Server against a mock Forgejo**: `crates/server/tests/support/mod.rs`. `start()` is a stateful axum
  Forgejo that records every path; `anvil()` starts Anvil with a test clock; `Anvil::snapshot`
  waits for an event as the UI would get it; `Anvil::call` posts to the ConnectRPC JSON API. Restart survival:
  start a second `anvil()` on the same database file.
- **Playwright**: a `node:http` mock Forgejo in the spec (`e2e/queue.spec.ts`); strip the `?` forgejo-api appends
  and send `x-total-count` on lists. Each spec file starts on its own server and database (`e2e/anvil.ts`), so each
  signs in itself.
- **Diffs in mocks**: the server reads hunks from `GET /repos/{o}/{r}/pulls/{n}.diff` and file text from
  `GET /repos/{o}/{r}/raw/{path}?ref={sha}` (forgejo-api sends `/` in `path` as `%2F`; Forgejo accepts it). The
  axum mock takes `{n}` as a string and branches on `.diff` (`/pulls/{n}` and `/pulls/{n}.diff` clash otherwise);
  `Forge.diffs` and `Forge.files` hold the bodies. `e2e/pr.spec.ts` serves the frozen `tests/fixtures/diff-gaps.ts`.
- **Code structure in mocks**: `GetFileParts` with `structure: true` reads the head text (and the old side at the PR's
  `merge_base` for a delete-only hunk); give the mock PR a `merge_base` and serve `raw` at it. `Forge.reads` records
  each raw read as `sha:path`. `crates/server/tests/server/structure.rs` reuses the core syntax-scope fixture.
- **Comments in mocks**: `Forge.review_comments` (by review id) serves `/pulls/{n}/reviews/{id}/comments`; a
  review lists only reviews with `comments_count` > 0. `POST /pulls/{n}/reviews` records into `Forge.posts` and adds
  the review and its comments, as Forgejo would. Sync reads code comments for the reader's own open PRs only.
- **Summary in mocks**: `Forge.timeline` and `Forge.commits` serve `/issues/{n}/timeline` and `/pulls/{n}/commits`.
- **Commit diffs**: `GetFileParts` and `SetViewed` take an optional `commit` (full sha). A commit's `Loaded` (its diff against its first parent, `head_sha` = the commit, `merge_base` = the parent) lives in `PrActor.commits`, never in `diffs`, so it cannot replace the PR's. Its marks are `commit:["sha","key"]` and `commit-viewed:sha` in `viewed`. In the UI, `ChangesDiff` / `DiffFileHeader` with `commit` keep their state locally and never touch the path-keyed `review` store. The mock serves `/git/commits/{sha}.diff` from `Forge.commit_diffs`.
  `tests/data/forgejo-timeline.json` and `forgejo-pr-commits.json` are a real capture of this repository's PR #9
  (pushes, a force push, the merge; a push's `body` is `{"is_force_push":…,"commit_ids":[…]}`); a one-person repo
  has no reviews, so tests add review items in the same shape.
- **Viewed in mocks**: `crates/server/tests/server/viewed.rs` ticks through `PrService/SetViewed` and reads marks back with
  `GetPr`; a restart is a second `anvil()` on the same database. Symbol ticks need the file's structure first
  (`GetFileParts` with `structure: true`), as the UI does. In Playwright, wait for a tick's response before a reload:
  the browser drops a request still queued behind the structure requests.
- **Pierre renders in a shadow root**: Playwright's `locator('[data-line]')` pierces it, but a failure's
  `error-context.md` snapshot leaves it out, so debug with `el.shadowRoot` in `evaluate`. `pre[data-diff-type="split" | "single"]` tells the layout.
- **One server per spec file** (`e2e/anvil.ts`, issue ee9eb70d): import `test` and `expect` from `./anvil.ts`, never
  from `@playwright/test`. A file's first test starts a fresh Anvil (its own port, database and data folder:
  `ANVIL_E2E_DATA`), and the next file gets another, so nothing a file leaves behind reaches the next. After a failed
  test Playwright restarts its worker, which starts a fresh server too. Browser access is on there, and every context and request client a test
  makes is signed in; Node's own `fetch` sends `cookieHeader()`. Tests inside one file still share their
  server, in order:
  - Give each test its own repository or head sha. Anvil keeps a PR's diff until its head moves, so two tests with
    `team/app` #1 at `head1` read each other's diff.
  - Wait for `Saved` after every settings save, sign-in included: the token is checked against the base URL the server
    holds, which is the previous test's closed fake until the save lands.
  - The UI and the server are built once, in global setup (`e2e/build.ts`).
- **Prove a negative**: wait as long as the thing would take, then look (`waitForTimeout` before `toHaveCount(0)`), and
  check the test fails with the guard removed. A route that never matches, or an element that is never on the page,
  passes silently.
- **At phone size**: a page or a feature has a test there too (section 5, "Both layouts"): `Phone.svelte` is a layout of its
  own, which the desktop's specs never draw.
- **Perf**: `e2e/perf.spec.ts`, on request only; see `docs/continuous-integration.md`, Performance.

### CI in another repository Anvil works on

Anvil keeps a goal's PR as `WIP:` until the goal is done, and `finish_group` runs `scripts/test-changed.sh <base>` when
the repository has one. So its CI should skip a `WIP:` PR and run when Anvil adds the label `run-ci`, which it does right
after taking the prefix off. A title or description edit should start nothing, so no `edited`. In its pull request
workflow:

```yaml
on:
  pull_request:
    types: [opened, synchronize, reopened, labeled]

jobs:
  checks:
    if: ${{ !startsWith(github.event.pull_request.title, 'WIP:') && !startsWith(github.event.pull_request.title, '[WIP]') && (github.event.action != 'labeled' || github.event.label.name == 'run-ci') }}
```

Every job of the workflow needs the `if`. Without these lines CI runs on each group's push: slower, never wrong.

## 5. UI

1. One line in `packages/web/src/lib/api.ts` (`queue`).
2. Streams: a `$state` store fed by one `for await` loop that reconnects (`packages/web/src/lib/queue.svelte.ts`).
3. Optimistic actions: one XState actor per action (`packages/web/src/lib/optimistic.ts`). It shows the expected value,
   settles when a snapshot reflects it, reverts on error, and never decides a domain result. An action whose own
   response is the answer (Viewed) uses `requestMachine` / `startRequest` in the same file
   (`packages/web/src/lib/review.svelte.ts`).
   Every other button that calls Anvil: `onclick={press(() => view.queue())}`, a form's `onsubmit` too
   (`packages/design-system/src/press.ts`). The pressed button spins and takes no second press until the action's promise
   ends. End it when the page shows the result, not at the server's answer: `await shown(() => …)`
   (`packages/web/src/lib/shown.svelte.ts`, 10 s at most). A `busy` flag turns off the buttons that conflict with it.
   `source-guards.test.ts` fails on a button without `press`, and lists the exceptions with their reasons.
   Keyboard shortcuts: a `<svelte:window onkeydown>` on the page that owns them (the PR page's `v` / `n`); skip keys
   typed into inputs and keys with Ctrl / Meta / Alt.
4. Styling: Tailwind v4 utilities on the donor's tokens (`packages/web/src/app.css`, `packages/web/src/tokens.css`), shared control classes
   and components from `@anvil/design-system` (`classes.ts`: `btn`, `input`, `textarea`, `toneText`). No component `<style>` blocks. Look at how the donor styles the screen first.
5. Shared pieces: `SyncLine.svelte` (sync state + Refresh), `SnoozeMenu.svelte` (snooze presets for one PR), `toneText` in
   `@anvil/design-system`. A screen that reads the queue stream calls `watchQueue` in `onMount`, as `/queue` and
   `/overview` do; `hidden(url)` hides PRs with a mute or snooze in flight.
6. Diffs: `packages/web/src/lib/diff.svelte.ts` `slice()` is a Svelte attachment that renders one patch string with Pierre's
   `FileDiff` and cleans up when its inputs change. The server does the parsing, gaps and slicing (`PrService.GetFileParts`);
   the UI only sends gap clicks back. Pierre's CSS goes through `unsafeCSS`, not a `<style>` block.
   Marking rows after a render (dimmed quiet or moved lines): `slice()` takes them as space-separated `a12` / `b7` keys
   and sets row attributes in `onPostRender`, as `here.ts` marks rows; CSS for those attributes goes in `CHANGES_CSS`.
   Notes under a line (move notes) are Pierre `lineAnnotations` with `renderAnnotation`. Pass a slice's inputs as
   strings: the attachment redraws when an input changes identity, and strings compare by value.
7. Markdown (PR descriptions, comment bodies) is rendered and sanitized on the server by `anvil_core::markdown::render`
   (`pulldown-cmark` + `ammonia`) and shown with one `{@html}` behind an `eslint-disable-next-line
   svelte/no-at-html-tags` comment naming that function; descendant styles live in `packages/web/src/app.css` (`.anvil-markdown`).
   Never `{@html}` anything else.
8. PR page tabs are a `?tab=` query on the same route (`tabHref` in the PR page; links resolve the route, so a
   lint disable names that). Every tab stays mounted and is hidden with a class, so its state and scroll survive a
   switch; key handlers check the tab first.
9. Links to a PR use `resolve('/pr/[owner]/[repo]/[index]', prParams(repo, number))` (`packages/web/src/lib/links.ts`).
10. Lint rules to expect: `svelte/no-navigation-without-resolve` (use `resolve()` from `$app/paths`; external Forgejo
   links get a disable comment), and wrapping `<label>`s pull option text into accessible names, so give controls an
   explicit `aria-label`.
11. Diagrams in markdown (G8): the server leaves ```d2 / ```mermaid as `<pre><code class="language-…">`; add
   `{@attach fences}` (`packages/web/src/lib/diagrams/fences.ts`) to the element holding the `{@html}` and the blocks render
   (d2 wasm and mermaid load lazily). A diagram is drawn and shown in sandboxed frames, never in the page, as its CSS is
   untrusted (`docs/decisions.md`, Diagrams are drawn and shown in sandboxed frames); a test finds it with
   `frameLocator('iframe')`. The diagram mounts inside the `<pre>`, so it stays within `{@html}`'s nodes. A
   picture plays in a sandboxed iframe too (`packages/web/src/lib/illustration/document.ts`); model SVG never enters the
   page. UI unit tests: `npm run test` (`node --test`, `src/**/*.test.ts`).

### Both layouts

A page or a feature ships with its desktop and its phone layout **in the same pull request**, and with a Playwright test
at phone size. A window under 640 px wide or 480 px high gets the phone's (`packages/web/src/lib/phone.ts`). The Inbox is
the example, `packages/web/src/lib/inbox/`:

| File | Holds |
|---|---|
| `state.svelte.ts` | All behaviour, once: a class with what shows, what is typed, and every call to the server |
| `machine.ts` | What the reader does in steps, as an XState machine, tested without a browser |
| `Desktop.svelte`, `Phone.svelte` | The two layouts: they draw the class they are given and call its methods, nothing else |
| `packages/web/src/routes/inbox/+page.svelte` | Makes the class, then `{#if phoneWindow()}<Phone … />{:else}<Desktop … />{/if}` |

- **To split a page:** move its script into `state.svelte.ts` and its markup into `Desktop.svelte`, with its desktop specs
  unedited and passing. Then draw `Phone.svelte`. The class is made in the page, so a resize keeps what was typed; keep it
  over a sign-in that ends with `keepTyped` / `takeTyped` (`packages/web/src/lib/signIn.ts`).
- **The phone's controls** are the design system's mobile domain (`packages/design-system/README.md`): `PhoneRow`,
  `PhoneSheet`, `PhoneSelect` and the class strings under `phone.`. Pages side by side, as the board's columns, are a
  `PhonePager`: the one box `fits` lets scroll sideways, beside a table, code and a diagram. A phone page puts its buttons
  in the top bar with `TopBar.svelte`. It loads no Monaco, terminal or VS Code: a text is a `PhoneTextField`. Only a
  session's own page loads the terminal.
- **The keyboard** covers the end of the window and resizes nothing. The page's frame and every `PhoneSheet` stay above it
  by themselves (`aboveKeyboard`, `packages/web/src/lib/phone.svelte.ts`); a test raises it with `keyboard` (`e2e/phone.ts`).
- **The Work tab's pages** are `issues-page/`, `lane-page/`, `issue-page/`, `goal-page/`, `goals-page/` and `work-page/` in
  `packages/web/src/lib/`, each with the files above. The tab opens on the section used last (`shell/Phone.svelte`).
- **The sessions' classes** are in `packages/web/src/lib/terminal/`: `session.svelte.ts` is a session's page, `list.svelte.ts` the
  Sessions tab, `newSession.svelte.ts` starting one, and `view.svelte.ts` the terminal itself, which `PhoneTerminal.svelte`
  draws. `typing.ts` turns what a phone's keyboard does into what the program is sent (`docs/decisions.md`, "A phone types
  into a terminal live"). Pair, its chat and web search are `pairChat.svelte.ts`, `chatRun.svelte.ts` and
  `searchState.svelte.ts`, one folder up; the phone opens them in the Sessions tab's address (`openInSessions` in `pages.ts`).
- **More's pages** are `overview-page/`, `local-page/`, `files-page/` and `settings-page/` in `packages/web/src/lib/`. More
  itself (`packages/web/src/routes/more/`) is the phone's alone. A new page without a tab gets a row there.
- **A new setting** is a `oneof` case of `ChangeSetting` (`proto/anvil/v1/settings.proto`), saved by itself as it changes:
  a `Setting` (`settings-page/setting.svelte.ts`) in its section's class, drawn in `Desktop.svelte` and in `Phone.svelte`.
  `e2e/phone-settings.spec.ts` fails when the phone lacks a control the desktop has. What belongs to one browser, as its
  notifications do, has calls of its own instead (`PushService`).
- **The list of pages** is `packages/web/src/lib/shell/pages.ts`: each has its tab, its name and its `layout`: `ready`, or
  the issue that will draw it. A page with an issue there says that it has no phone layout yet, and offers its desktop
  version. None waits now, and VS Code never gets one. **To take a page off the list**, draw its `Phone.svelte` and set its `layout` to `ready`. A new page goes on
  the list only when its phone layout has an issue of its own.
- **A pull request's tabs** (`PR_TABS`, in the same file) each have a `Phone<Tab>.svelte`. Two pages show them:
  `packages/web/src/lib/pr/Phone.svelte`, and a local review's `packages/web/src/lib/local-review/Phone.svelte`, which has no
  Summary. What the two share is the class `Tabbed` (`packages/web/src/lib/pr/tabs.svelte.ts`), and a tab's component takes
  that. A phone mounts only the tab that shows: what must outlive a change of tab (what is set up, how far a list was
  scrolled) lives in the tab's class, which the page makes.
- **Its test** uses `test.use({ ...devices['iPhone 15'] })` and `.tap()`, as `e2e/phone-inbox.spec.ts` does, and calls
  `fits(page, '…')` (`e2e/phone.ts`) on each screen: at three sizes, everything tapped is at least 44 px, nothing scrolls
  sideways and a field's text is at least 16 px. `above(page, '…', field, button)` checks that the keyboard hides neither.

Three checks in `packages/web/src/lib/source-guards.test.ts` fail otherwise: a file named `Desktop….svelte` or
`Phone….svelte` that calls the server, a page with neither a phone layout nor a place on the list, and a pull request's tab
with no phone layout.

## 6. Feature flags

A flag says **which code is wired in**. It lets half-built work merge without changing what Anvil does: the code is always
compiled in, and the reader switches it in Settings › Features while Anvil runs. Flags are for Anvil's own code; a
repository Anvil works on brings its own.

| | Answers | Example |
|---|---|---|
| Flag | Is this code wired in? | GitHub, while it is being built |
| Setting | How does a wired-in feature behave? | The review time limit |
| Policy | Who may do what, and what is required? | "The point of contact may merge PRs" |

**When a group needs one:** it merges before its feature is finished, and a reader could reach the unfinished part.
**When it doesn't:** a small finished change, a fix, or code nothing calls yet. Don't add a flag to those.

### Off means unreachable

A flag is read at a **doorway**, once, and never in the logic behind it:

| Doorway | Off |
|---|---|
| A page, a menu entry, a panel on a shared page | Not shown |
| A server call | Refused (`AppError::Precondition`) |
| An agent tool (`local/mcp.rs`) | Left out of `list_tools`, and refused by `call` |
| A background job | The round does nothing |

Two tests fail when a flag is read anywhere else: `flags_are_read_only_at_doorways`
(`crates/server/tests/server/flags.rs`, the `DOORWAYS` list) and "feature flags are read only at doorways"
(`packages/web/src/lib/source-guards.test.ts`, `FLAG_DOORWAYS`). Add a file to a list only when it is a doorway. They read
source text, so they can't tell a good check from a bad one inside a listed file: a review does.

**Replacing a behaviour** is not an `if` in each place it differs. Put the old and the new behind one trait (or one
component), and pick one at the doorway; the code after it calls what it was handed.

### Adding one: `github`

1. **Proto** (`proto/anvil/v1/settings.proto`): a value in `Flag`, `FLAG_GITHUB = 1;`, then `npm run gen` (section 1).
2. **Rust** (`crates/server/src/flags.rs`): a variant, `Flag::Github`, in `Flag::ALL`, with its id (`github`), its one
   line for the reader, its default and its wire value. A flag that hides unfinished work is off by default. The compiler
   names every `match` to fill in. Settings › Features then lists it: no UI change.
3. **UI doorway**: `flagOn` (`packages/web/src/lib/flags.svelte.ts`), once, where the feature shows. Settings › Adapters
   (`packages/web/src/lib/settings-page/state.svelte.ts`):

   ```ts
   ...(flagOn(Flag.GITHUB) ? [{ id: 'github', name: 'GitHub', … }] : []),
   ```

4. **Server doorway**: `github` has none yet. The first feature with one gives its service or server a clone of
   `Actors.flags` (a `watch::Receiver<Flags>`, as `TerminalSvc` has) and reads it once, at the start:

   ```rust
   let flags = self.flags.borrow().clone(); // the snapshot: pass it along, never read again further in
   if !flags.on(crate::flags::Flag::Github) { // in rpc/, plain `Flag` is the wire enum
       return Err(app_error(AppError::Precondition("GitHub is switched off in Settings › Features.".into())));
   }
   ```

5. **Tests**: the feature with its flag on, and its doorway closed with it off. `e2e/flags.spec.ts` switches `github` both ways.
   `github_is_the_only_flag_and_is_off_by_default` lists every flag: add yours.

**Migrations** run whether a flag is on or off, so each must be safe with the code on both sides of it.

### A switch flipped while Anvil runs

1. Pages and menus change at once in every window: the flags come on the terminals stream, as the mode does.
2. A call or a run already underway finishes with the snapshot it started with.
3. An agent session gets its new tool list when it next starts. A tool whose flag is now off is refused at once, even in a
   running session: `call` takes its own snapshot.
4. A background job takes a new snapshot at the start of each round.
5. Data stays. Off hides what a feature saved; on shows it again.

Only 1 and the snapshot itself have tests so far. The first flag on a server call, a tool or a job tests its own rule.

### Removing one

When the feature is finished (or dropped), its flag goes in one change with the code that lost:

1. In the proto, delete the value and reserve it: `reserved 1; reserved "FLAG_GITHUB";`. Then `npm run gen`.
2. In `flags.rs`, delete the variant. The build now stops at each place that still names it, `Flag::Github` in Rust and
   `Flag.GITHUB` in `npm run check`.
3. At each stop, keep the winning side and delete the check and the losing code. Take the file off its guard's list when it
   reads no other flag.

The reader's stored switch needs no migration: an id Anvil doesn't know is ignored, and gone at the next switch. Its ledger
entries stay.
