# Continuous integration

Forgejo Actions runs `scripts/ci.sh`. The workflows in `.forgejo/workflows/` only set up the container (`node:24-bookworm`, then `scripts/ci-setup.sh`: apt packages, rustup and Zig; `rust-toolchain.toml` picks the Rust version) and call it. Test a workflow locally before pushing: `just act` runs the PR set, `just act push` the full set (needs Docker and `act`).

| Check                                              | Pull request (`pr.yml`, light) | `main` or manual run (`main.yml`, full) |
| -------------------------------------------------- | ------------------------------ | --------------------------------------- |
| Generated TS client matches the proto, `buf lint`  | Yes                            | Yes                                     |
| `cargo fmt`, `clippy -D warnings`, `cargo test`    | Yes                            | Yes                                     |
| `clippy` on the Tauri app (`anvil-app`)            | No                             | Yes                                     |
| `svelte-check`, eslint, UI build                   | Yes                            | Yes                                     |
| `buf breaking` against the previous commit         | No                             | Yes                                     |
| Playwright (quarantined specs skipped)             | A draft's touched specs only   | Yes, blocking nothing                   |

A pull request is tested merged with its base branch as the base is at that moment, not as the branch alone (`pr.yml`'s merge step), so a branch made before other PRs merged is tested with them. Main can still go red after a green PR through `buf breaking`, which compares against the previous commit and so runs on `main`, or when another PR merges after this one's run. Fix a red `main`, or revert the change that broke it, before merging anything else.

## Playwright runs after merge

A ready pull request never waits on Playwright. Its checks (above) are fast and give the same answer every time; the browser
flows, with their waits on real processes, ran 7 min and failed a green change now and then (run 760 on #132: one
stuck session, three red specs). Decided 2026-12-12 (correction ffa16c74 of goal a3dacb4d):
- **On `main`, after merge:** the whole suite runs on every push and blocks nothing. A red run is a bug fixed on
  `main`, or a flake quarantined.
- **Locally:** a session writes a spec with its feature and runs only the specs it changed, once (`scripts/test-changed.sh`
  plans no other). Never the whole suite.
- **A release** runs `scripts/ci.sh release`: everything `full` runs, and it fails while any spec is quarantined.

### Quarantine

`e2e/quarantine.txt` lists flaky specs, one path per line with its issue on the line above. Playwright skips them
(`playwright.config.ts`) until the cause is fixed and the line removed. A release needs the list empty.

## Draft pull requests: only what changed

A PR whose title starts with `WIP:` (as Anvil opens a goal's PR) or `[WIP]` is a draft. For a draft, `scripts/ci-mode.sh` picks
`changed` mode:
- **The checks above run as usual:** the client diff, `buf lint`, fmt and clippy.
- **Tests:** only the tests the change touches (`scripts/test-changed.sh` against the PR's base), the Playwright specs
  it changed included, plus the UI's check and lint when `packages/web/` or `proto/` changed. The specs are a review session's
  evidence: its sandbox can't start a browser (decisions.md, A group's review is a review session). *Changed 2026-12-13:* a draft ran
  no Playwright (`--no-e2e`).

The title reaches the script through the step's environment (`PR_TITLE`), never pasted into a shell line.

`pr.yml` runs on code only (`opened`, `synchronize`, `reopened`), never on `edited`: a title or description edit,
removing `WIP:` included, changes no code, so it starts no run. *Changed 2026-12-13:* removing `WIP:` used to start a
`light` run at the same commit. A touched-tests run can miss a test the change breaks indirectly; `main`'s full run
after the merge catches it.

A run that passes saves a marker, `ci-passed-<mode>-<head sha>`, in the Actions cache, so a later run of the same
commit in the same mode (a reopened PR) skips every step. A marker ignores later changes to the base: `main`'s own full
run after the merge covers those.

## The Tauri app

`crates/desktop` (`anvil-app`) is a workspace member, but it needs WebKit's development packages to compile on Linux. Light CI leaves it out (`cargo clippy --workspace --exclude anvil-app`), so pull requests don't pay for WebKit; full CI installs `libwebkit2gtk-4.1-dev librsvg2-dev libxdo-dev` (`main.yml`) and runs `cargo clippy -p anvil-app`. A change that breaks only the app therefore passes a PR and fails on `main`; run `cargo clippy -p anvil-app --all-targets -- -D warnings` locally (macOS has WebKit) when touching it. The `.app` bundle is built locally with `just app`, never in CI.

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

Entries are zstd-compressed: the first step installs `zstd`, without which `actions/cache` falls back to single-core gzip (saving the 4.8 GB Rust entry took over 8 minutes). The compression is part of an entry's version, so gzip entries from before never match.

A changed lockfile misses its exact key, restores the newest older entry (`restore-keys`), and saves a new one after the run. `just act` uses act's own local cache, so the first local run is slow and later ones take seconds.

## Local runs

On the Mac, `scripts/test-changed.sh` and `scripts/ci.sh` re-run themselves through `scripts/in-container.sh`, so no test can reach the reader's Claude Code or credentials. It runs a command through act in `anvil-ci:<hash>`: `node:24-bookworm` plus `scripts/ci-setup.sh full` and Playwright's system deps, built once per hash.
- Only the worktree is bound, plus the repository's git dir, read-only.
- Cargo, rustup, npm, Playwright's browsers, each worktree's `target/` and `node_modules` live in Docker volumes, so the Mac's own are left alone.
- Before every command it runs `scripts/prepare-worktree.sh`, so a fresh worktree's volumes get their `node_modules` and the workbench server (a no-op afterwards); a failure is printed and the command runs anyway.
- It needs Docker (Colima) and `act`, and fails at once without them.
- `scripts/in-container.sh --prune` drops the volumes of worktrees that are gone. Whenever Anvil removes a goal's worktree, it runs that from the main checkout, detached (a dead Docker is only logged). Volumes made before they were labelled (`anvil.worktree`) still need `docker volume rm` by hand.

Tests never run on the Mac: there they could reach the reader's real Claude Code (its config, sign-in and sessions) or
other credentials. Every anvil-server test binary (`crates/server/tests/support/container.rs`) and Playwright
(`e2e/in-container.ts`) refuse to start unless `ANVIL_IN_CONTAINER` (set by the wrapper) or `CI` is set, and say to use
`scripts/in-container.sh`. A session runs tests with Anvil's `run_tests` tool, which runs them in the container outside
its sandbox, and its verifies run there too.

A check only macOS can make (Seatbelt, sandbox-runtime's allowPty) is skipped in the container with
`not tested locally (macOS only): <check>`; the wrapper lists those lines once at the end of the run and keeps the
command's exit status.

## Zig

Agent terminals link Ghostty's VT library, which builds from source with exactly Zig 0.15.2. `scripts/ci-setup.sh` downloads it (checksum pinned per architecture) into `~/.cargo/bin/zig-0.15.2`, which the Rust cache keeps, and `scripts/ci.sh` puts it on PATH unless `zig version` already says 0.15.2. Locally, put `zig@0.15` first on PATH (README). The first build after a cache miss also clones Ghostty and fetches its Zig packages into `target/` (docs/decisions.md, Agent terminals).

## Concurrent runs

Job containers share the runner's network, so two runs at once (a push to `main` and a PR, say) see each other's ports. Each spec file's Anvil listens on a port the OS picks (`e2e/anvil.ts`), so runs never share one. Found when `main`'s run and a PR's overlapped on the old fixed port and the second failed with "127.0.0.1:7880 is already used".

They also share its memory: two Rust builds at once ran it out, and the kernel killed `rustc` (`SIGKILL` while compiling `anvil-server`, runs 485 and 489 on 2026-12-06; each passed when rerun alone). The runner now runs one job at a time (`capacity: 1` under `runner:` in its `config.yaml`), so a second run waits instead. A `SIGKILL` from `rustc` in a log means memory, not the change: rerun it. Linking the server's many test binaries at once did it too (`ld terminated with signal 9`, #105), so `scripts/ci.sh` builds four jobs at a time (`CARGO_BUILD_JOBS`).

## Performance

`e2e/perf.spec.ts` measures the donor's perf checks against large synthetic data it makes itself: a queue of 502 PRs, a PR of 600 files with a 3,000-line file and 50 hunks with crumbs, a timeline of 500 comments. It runs only on request, never in CI: a run takes about a minute, and timing on a shared runner is noise.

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
