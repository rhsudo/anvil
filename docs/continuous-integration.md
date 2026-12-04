# Continuous integration

Forgejo Actions runs `scripts/ci.sh`. The workflows in `.forgejo/workflows/` only set up the container (`node:24-bookworm`, then `protoc` and rustup; `rust-toolchain.toml` picks the Rust version) and call it. Test a workflow locally before pushing: `just act` runs the PR set, `just act push` the full set (needs Docker and `act`).

| Check                                              | Pull request (`pr.yml`, light) | `main` or manual run (`main.yml`, full) |
| -------------------------------------------------- | ------------------------------ | --------------------------------------- |
| Banned identifiers (`scripts/check-banned.sh`)     | Yes                            | Yes                                     |
| Generated TS client matches the proto, `buf lint`  | Yes                            | Yes                                     |
| `cargo fmt`, `clippy -D warnings`, `cargo test`    | Yes                            | Yes                                     |
| `svelte-check`, eslint, UI build                   | Yes                            | Yes                                     |
| `buf breaking` against the previous commit         | No                             | Yes                                     |
| Playwright                                         | Yes                            | Yes                                     |

A pull request can merge green and still break `main` only through `buf breaking`, which compares against the previous commit and so runs on `main`. Fix a red `main`, or revert the change that broke it, before merging anything else.

## Runner

The workflows need a Forgejo repository with Actions enabled and a `forgejo-runner` registered with the `self-hosted` label.

## Cache

`actions/cache` keeps two entries, served by the runner's cache server (`cache:` in the runner's `config.yaml`):

- `rust-v2-<hash of rust-toolchain.toml and Cargo.lock>` (bump `v2` when build settings change, or the old entry keeps matching): `~/.rustup`, `~/.cargo/{bin,registry/index,registry/cache,git}` (not `registry/src`: cargo re-extracts it), `target/`
- `node-<hash of both package-lock.json files>`: `~/.npm`, `~/.cache/ms-playwright`

Entries are zstd-compressed: the first step installs `zstd`, without which `actions/cache` falls back to single-core gzip (saving the 4.8 GB Rust entry took over 8 minutes). The compression is part of an entry's version, so gzip entries from before never match.

A changed lockfile misses its exact key, restores the newest older entry (`restore-keys`), and saves a new one after the run. `just act` uses act's own local cache, so the first local run is slow and later ones take seconds.

## Concurrent runs

Job containers share the runner's network, so two runs at once (a push to `main` and a PR, say) see each other's ports. `scripts/ci.sh` gives Playwright a random port per run (`ANVIL_E2E_PORT`, 20000–39999); locally it stays 7880. Found when `main`'s run and a PR's overlapped and the second failed with "127.0.0.1:7880 is already used".
