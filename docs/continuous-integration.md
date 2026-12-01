# Continuous integration

Forgejo Actions runs `scripts/ci.sh`. The workflows in `.forgejo/workflows/` only set up the container (`node:24-bookworm`, then `protoc` and rustup; `rust-toolchain.toml` picks the Rust version) and call it. Test a workflow locally before pushing: `just act` runs the PR set, `just act push` the full set (needs Docker and `act`).

| Check                                              | Pull request (`pr.yml`, light) | `main` or manual run (`main.yml`, full) |
| -------------------------------------------------- | ------------------------------ | --------------------------------------- |
| Banned identifiers (`scripts/check-banned.sh`)     | Yes                            | Yes                                     |
| Generated TS client matches the proto, `buf lint`  | Yes                            | Yes                                     |
| `cargo fmt`, `clippy -D warnings`, `cargo test`    | Yes                            | Yes                                     |
| `svelte-check`, eslint, UI build                   | Yes                            | Yes                                     |
| `buf breaking` against the previous commit         | No                             | Yes                                     |
| Playwright                                         | No                             | Yes                                     |

A pull request can merge green and still break `main`, because the heavy checks run there first. Fix a red `main`, or revert the change that broke it, before merging anything else.

## Runner

The workflows need a Forgejo repository with Actions enabled and a `forgejo-runner` registered with the `self-hosted` label.
