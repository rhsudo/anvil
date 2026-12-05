# Anvil

Reviews pull requests on Forgejo. One Rust binary serves a Svelte UI over ConnectRPC; open it in a browser tab.

## What it does

- **Queue**: the open PRs you are asked to review, assigned or wrote, with sort, group, filters, stars, mutes and snoozes; briefings on request.
- **Overview**: the same PRs in lanes (Merge, Answer, Review, Fix, Waiting).
- **A PR**: Summary (description and timeline), Changes (the diff with gaps, code structure, quiet changes, comments and drafts), Commits, Checks (jobs and their logs), Guide (pi explains the PR section by section, with pictures if asked), Review (an AI review whose findings land under their lines); merge, close, draft and the reviewer, assignee, label and milestone pickers.
- **Local**: a Guide or review of a local branch, never sending a secret file.
- **Chat**: talk to pi about a PR.

AI work runs through `pi` with your own `~/.pi/agent/models.json`, only when you ask, and every call can be seen and stopped.

## Run

`just` lists every task (`just setup`, `just run`, `just test`, `just lint`, `just ci`). Without `just`:

```sh
cd ui && npm ci && npm run build && cd ..
cargo run -p anvil-server          # http://127.0.0.1:7878
```

| Variable     | Default                          |
| ------------ | -------------------------------- |
| `ANVIL_ADDR` | `127.0.0.1:7878` (localhost only) |
| `ANVIL_DB`   | `<data dir>/anvil/anvil.db` (`~/Library/Application Support` on macOS, `~/.local/share` on Linux) |

UI development: `cargo run -p anvil-server` in one terminal, `cd ui && npm run dev` in another (Vite proxies `/api`).

## Check

```sh
scripts/ci.sh          # what a pull request runs
scripts/ci.sh full     # plus buf breaking
scripts/test-changed.sh -n   # the tests a change touches (drop -n to run them)
just perf               # perf, on request only (docs/continuous-integration.md)
```

Needs Rust (pinned in `rust-toolchain.toml`), Node, `protoc`, and Zig **0.15.2** first on PATH (Ghostty's terminal library builds only with it): `brew install zig@0.15`, then `export PATH="$(brew --prefix zig@0.15)/bin:$PATH"` in a gitignored `.envrc` (direnv) or your shell.

## Layout

```
proto/anvil/v1/   ConnectRPC schema (source of truth); `cd ui && npm run gen` regenerates ui/src/client
crates/core/      domain logic, no I/O; tests/support has the golden-file helpers
crates/server/    axum routes, ConnectRPC controllers, OTP-style actors, SQLite migrations
ui/               SvelteKit, static build embedded in the binary
tests/fixtures/   frozen fixtures from the donor app (MANIFEST.sha256 guards them)
e2e/              Playwright
```

## Third-party notices

Anvil ports code from Gnosis and from Plannotator, both under the MIT License: see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
