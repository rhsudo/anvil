# Continuous integration

Forgejo Actions runs `scripts/ci.sh`. The workflows in `.forgejo/workflows/` only set up the container (`node:24-bookworm`, the cache, then `scripts/ci-setup.sh`: apt packages, rustup and Zig, each only when the cache didn't bring it; `rust-toolchain.toml` picks the Rust version) and call it. `browser.yml` calls `scripts/ci-browser.sh` instead. Test a workflow locally before pushing: `just act` runs the PR set, `just act push` the full set, `just act schedule` the browser flows (needs Docker and `act`).

| Check                                              | Ready PR (`pr.yml`, light)     | `main` or manual run (`main.yml`, full) |
| -------------------------------------------------- | ------------------------------ | --------------------------------------- |
| Generated TS client matches the proto, `buf lint`  | Yes                            | Yes                                     |
| `cargo fmt`, `clippy -D warnings`, `cargo test`    | Yes                            | Yes                                     |
| `clippy` and tests of the Tauri app (`anvil-app`)  | No                             | Yes                                     |
| `svelte-check`, eslint, UI build                   | Yes                            | Yes                                     |
| `buf breaking` against the previous commit         | No                             | Yes                                     |
| Playwright (quarantined specs skipped)             | No                             | No: every 4 hours (`browser.yml`)       |

A pull request is tested merged with its base branch as the base is at that moment, not as the branch alone (`pr.yml`'s merge step), so a branch made before other PRs merged is tested with them. Main can still go red after a green PR through `buf breaking`, which compares against the previous commit and so runs on `main`, or when another PR merges after this one's run. Fix a red `main`, or revert the change that broke it, before merging anything else.

## Playwright runs on a schedule

A ready pull request never waits on Playwright. Its checks (above) are fast and give the same answer every time; the browser
flows, with their waits on real processes, ran 7 min and failed a green change now and then (run 760 on #132: one
stuck session, three red specs). Decided 2026-12-12 (correction ffa16c74 of goal a3dacb4d):
- **On `main`, every 4 hours** (`browser.yml`, `scripts/ci-browser.sh`): the whole suite, on `main`'s head, skipped when
  that commit already passed. A red run is a bug fixed on `main`, or a flake quarantined.
- **Locally:** a session writes a spec with its feature and runs only the specs it changed, once (`scripts/test-changed.sh`
  plans no other). Never the whole suite.
- **A release** runs `scripts/ci.sh release`: everything `full` runs, and it fails while any spec is quarantined.

*Changed 2026-12-24:* the suite ran in `main`'s own job on every push, about 13 of its 29 minutes, and Anvil's work queue
waited for all of it. The runner takes one job at a time, so a job of its own on every push would still hold up the next
pull request's CI. On a schedule, a pull request waits only when it meets one of six runs a day. The price: a browser
regression can show up about 4 hours after its merge, and one run can cover several merges.

*Changed 2026-12-31 (ANVIL-503):* one spec file at a time, the suite had grown to 56 minutes, and with its set-up a run met
the runner's one-hour limit on a job: cut off, it counts as cancelled and `main` gets no answer. `scripts/ci-browser.sh`
now runs it in two passes, split by one pattern (`alone`), so every test is in exactly one:
- **Three files at once:** every spec but those below. Each has its own server, database and port (`e2e/anvil.ts`).
- **Alone, one worker:** the workbench specs, whose memory climbs until their server stops (measured below);
  `long-log.spec.ts`, which fails when the page's main thread is busy for over 200 ms; and `phone-board.spec.ts`, whose
  swipes depend on their speed. This pass runs after a red first one too.

In the tests' container on the Mac (8 cores, 16 GB) the whole suite took 27 minutes, 476 tests: 19 for the first pass, 8 for the
second, with memory at 9.7 GB at most, and 13 when the workbench specs ran beside others. The runner, which shares its
16 GB with Forgejo, was not measured: its first scheduled run shows it.

A spec that needs a quiet machine, or much memory, goes in `alone`. The runner takes one job at a time, so `main`'s and a
pull request's CI wait for as long as a run takes, twice that when a red one is rerun; two jobs would shorten neither.
When a run nears the hour again, look at its slowest files (the log gives each test's time) before adding workers.

When a red run's automatic rerun passes, Anvil reads that failed attempt's log and records its failing test (or,
when the log couldn't be read, the failed job) as unreliable at that commit in the repository's Orchestration thread
as an info note, so the reader and the point of contact can see it without being asked anything.

Once `main`'s CI is red, Anvil's work queue starts nothing but the fix until a run passes, for any repository, with a
forge or local checks. A run still going holds nothing after a green one, and doesn't release the queue after a red one;
nor does a commit no workflow runs on. What a running session is told: `docs/goal-spec-workflow.md`, Flow, automated.

*Changed 2026-12-27 (ANVIL-471):* a pending run held the queue too, up to 18 minutes after every merge. Each pull request
is already tested merged with `main`, and of 54 runs over three days none failed. The price: an item can start on a
`main` that then turns red.

A run a schedule started never holds the queue (Forgejo's `trigger_event`; its `event` says `push` there). Each
scheduled workflow is followed at the commit its newest run took, also once `main` has moved on: red, it is rerun once,
shown in the inbox and ticketed, and it stays red until a later scheduled run passes, or its workflow file is gone. A
run started by hand (`workflow_dispatch`) counts as a push's does.

### Quarantine

`e2e/quarantine.txt` lists flaky specs, one path per line with its issue on the line above. Playwright skips them
(`playwright.config.ts`) until the cause is fixed and the line removed. A release needs the list empty.

## A `WIP:` pull request runs nothing

*Changed 2026-12-22 (ANVIL-365 group 6):* a draft used to run the tests its change touches (`changed` mode, gone).

A PR whose title starts with `WIP:` (as Anvil opens a goal's PR) or `[WIP]` skips its job: `finish_group` already ran
each group's touched tests in this container before its push. A skipped run is not a pass: `merge_pr` refuses on it, and
no "CI passed" is recorded.

**Editing a pull request's title or description has no effect on CI.** It never starts, repeats or lists a run, so no
workflow here has the `edited` trigger (`scripts/pr-workflow.test.sh` fails on it).

What starts a ready PR's run is the label `run-ci` (`pr.yml` runs on `labeled`, for that label only), with everything in
the table above. Anvil adds it right after the edit that takes `WIP:` off, from `write_pr_description` and from Mark
ready (`PrWrite::Ready`), and makes it in the repository when missing. A head whose checks all passed gets none. A push
to a ready PR runs through `synchronize`.

- **`WIP:` taken off on Forgejo's own page starts nothing:** add `run-ci` there too. When the PR has it already, take it
  off first: adding a label a PR has starts nothing.
- **Another label lists a skipped run.** Anvil keeps showing the run before it, but Forgejo's own commit status shows
  the skipped one.
- **A Local PR needs no label:** Anvil's local checks pass over a `WIP:` one and run once the prefix is off.

A run that passes saves a marker, `ci-passed-light-<head sha>`, in the Actions cache, so a second run on that commit (the
label added again, a reopen) finds it and skips the rest. The lookup needs `zstd` installed first (Cache, below). A marker ignores later changes to the base: `main`'s own
full run after the merge covers those.

The title is untrusted text: only the job's `if` reads it, never a step (`scripts/pr-workflow.test.sh`).

## The Tauri app

`crates/desktop` (`anvil-app`) is a workspace member, but it needs WebKit's development packages to compile on Linux. Light CI leaves it out (`cargo clippy --workspace --exclude anvil-app`), so pull requests don't pay for WebKit; full CI installs `libwebkit2gtk-4.1-dev librsvg2-dev libxdo-dev` (`main.yml`) and runs `cargo clippy -p anvil-app` and its tests. A change that breaks only the app therefore passes a PR and fails on `main`; run `cargo clippy -p anvil-app --all-targets -- -D warnings` locally (macOS has WebKit) when touching it. The `.app` bundle is built locally with `just app`, never in CI.

## Runner

The workflows need a Forgejo repository with Actions enabled and a `forgejo-runner` registered with the `self-hosted` label.

## Workbench server

`scripts/ci.sh` fetches the workbench's server (`scripts/fetch-workbench-server.sh`, docs/decisions.md, Workbench
server) for `crates/server/tests/workbench.rs`. It comes from a Forgejo package that needs a token to read, so the
repository needs an Actions secret `PACKAGES_TOKEN` (a token with `read:package`). It unpacks into `target/`, which
the Rust cache keeps. The job installs `lsof` for the test's no-TCP-port check.

## Cache

`actions/cache` keeps two entries, served by the runner's cache server (`cache:` in the runner's `config.yaml`):

- `rust-v2-<hash of rust-toolchain.toml and Cargo.lock>` (bump `v2` when build settings change, or the old entry keeps matching): `~/.rustup`, `~/.cargo/{bin,registry/index,registry/cache,git}` (not `registry/src`: cargo re-extracts it), `target/`
- `node-<hash of the three package-lock.json files>` (the root's, `packages/web/`'s and `packages/design-system/`'s): `~/.npm`, `~/.cache/ms-playwright`

`browser.yml` restores the Rust entry and never saves it: it builds less than the checks do.

Entries are zstd-compressed: `zstd` is installed before any cache step (in `pr.yml` and `browser.yml`, before the marker's lookup too), without which `actions/cache` falls back to single-core gzip (saving the 4.8 GB Rust entry took over 8 minutes). The compression is part of an entry's version, so a lookup without `zstd` never finds an entry saved with it.

A changed lockfile misses its exact key, restores the newest older entry (`restore-keys`), and saves a new one after the run. `just act` uses act's own local cache, so the first local run is slow and later ones take seconds.

## Local runs

On the Mac, `scripts/test-changed.sh` and `scripts/ci.sh` re-run themselves through `scripts/in-container.sh`, so no test can reach the reader's Claude Code or credentials. It runs a command through act in `anvil-ci:<hash>`: `node:24-bookworm` plus `scripts/ci-setup.sh full` and Playwright's system deps, built once per hash.
- Only the worktree is bound, plus the repository's git dir, read-only.
- Files it copies from the worktree or the build cache are regular files, never through a link, and the workbench server's tarball must match the checksum in `packages/workbench/server.json`. Otherwise it exits 1 and says which file. It also refuses a git dir whose path has a quote, `\`, `:`, `$` or newline, which could add a volume to the workflow it writes.
- Cargo, rustup, npm, Playwright's browsers, each worktree's `target/` and `node_modules` live in Docker volumes, so the Mac's own are left alone.
- Before every command it runs `scripts/prepare-worktree.sh`, so a fresh worktree's volumes get their `node_modules` and the workbench server (a no-op afterwards); a failure is printed and the command runs anyway.
- It needs Docker (Colima) and `act`, and fails at once without them.
- With less than 20 GB free on the Mac it trims Colima's disk once, and if that doesn't free enough it exits 3 before any container starts, naming the free space.
- `scripts/in-container.sh --prune` drops the volumes of worktrees that are gone, as every run does first, then trims Colima's disk (`fstrim`), which otherwise never returns their space to the Mac; with another Docker it says it can't and goes on. Whenever Anvil removes a goal's worktree, it runs that from the main checkout, detached (a dead Docker is only logged). Volumes made before they were labelled (`anvil.worktree`) still need `docker volume rm` by hand.

Tests never run on the Mac: there they could reach the reader's real Claude Code (its config, sign-in and sessions) or
other credentials. Every anvil-server test binary (`crates/server/tests/support/container.rs`) and Playwright
(`e2e/in-container.ts`) refuse to start unless `ANVIL_IN_CONTAINER` (set by the wrapper) or `CI` is set, and say to use
`scripts/in-container.sh`. A session runs tests with Anvil's `run_tests` tool, which runs them in the container outside
its sandbox, and its verifies run there too. Both go through the main checkout's copy of the wrapper, never the
worktree's, which the session could edit or delete: a group that changes the wrapper is tested by the main checkout's
until its change is merged and pulled, and one that adds it runs nothing until the main checkout has it.

A check only macOS can make (Seatbelt, sandbox-runtime's allowPty) is skipped in the container with
`not tested locally (macOS only): <check>`; the wrapper lists those lines once at the end of the run and keeps the
command's exit status.

## Zig

Agent terminals link Ghostty's VT library, which builds from source with exactly Zig 0.15.2. `scripts/ci-setup.sh` downloads it (checksum pinned per architecture) into `~/.cargo/bin/zig-0.15.2`, which the Rust cache keeps, so the workflows run it after that cache is restored (before it, every run downloaded Zig, 2 to 11 minutes; `scripts/pr-workflow.test.sh` checks the order). `scripts/ci.sh` puts it on PATH unless `zig version` already says 0.15.2. Locally, put `zig@0.15` first on PATH (README). The first build after a cache miss also clones Ghostty and fetches its Zig packages into `target/` (docs/decisions.md, Agent terminals).

## Concurrent runs

Job containers share the runner's network, so two runs at once (a push to `main` and a PR, say) see each other's ports. Each spec file's Anvil listens on a port the OS picks (`e2e/anvil.ts`), so runs never share one. Found when `main`'s run and a PR's overlapped on the old fixed port and the second failed with "127.0.0.1:7880 is already used".

They also share its memory: two Rust builds at once ran it out, and the kernel killed `rustc` (`SIGKILL` while compiling `anvil-server`, runs 485 and 489 on 2026-12-06; each passed when rerun alone). The runner now runs one job at a time (`capacity: 1` under `runner:` in its `config.yaml`), so a second run waits instead. A `SIGKILL` from `rustc` in a log means memory, not the change: rerun it. Linking the server's many test binaries at once did it too (`ld terminated with signal 9`, #105), so `scripts/ci.sh` builds four jobs at a time (`CARGO_BUILD_JOBS`). On 2026-12-31 one job alone did it, three times in a day (ANVIL-515): `cargo test` compiles `anvil-server` twice at once, as a library and with its unit tests, the killed one held 7.4 GB, and the VM has about 14 GB free. `scripts/ci.sh` now builds the library first. `rhms`' kernel log names what was killed: `colima ssh -- sudo dmesg -T | grep 'Killed process'`.

## Performance

`e2e/perf.spec.ts` measures the donor's perf checks against large synthetic data it makes itself: a queue of 502 PRs, a PR of 600 files with a 3,000-line file and 50 hunks with crumbs, a timeline of 500 comments, and coming back to that PR after a push that touches every file. It runs only on request, never in CI: a run takes about eight minutes, most of it reading 600 files' structure twice, and timing on a shared runner is noise.

```sh
just perf    # ANVIL_PERF=1 npx playwright test e2e/perf.spec.ts, in the container (scripts/in-container.sh)
```

Each measure prints one line, `[perf] <name>: <value> <unit> (budget <n> <unit>)`, with `over budget (report-only)` when it is. The budgets are the donor's. Nothing fails on a budget; only a broken measurement (not a number) fails. The helpers are in `e2e/perf.ts`:

- input to paint: the Event Timing duration of an input (0 when it painted within 16 ms, the browser's floor);
- long tasks: main-thread tasks over 50 ms while an action ran;
- wall: Node's clock from an action to the paint after it;
- style, layout and heap: from the Chrome DevTools Protocol (`Performance.getMetrics`, `Runtime.getHeapUsage` after garbage collection).

An interaction reports two numbers. `(input to paint)` is the donor's measure and carries its budget; in Anvil a click paints at once and its data arrives later, so it is often 0. `(to content)` is the time until what the reader asked for is on screen (no donor budget). Lines starting `server:` time the backend alone: the first sync of 502 PRs on a new database, and the file parts of the large files (built, then again).

Compare a change's numbers with `main`'s on the same machine, not with the budgets alone; run it twice before trusting one that moved.
