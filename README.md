# Anvil

Reviews pull requests on Forgejo. One Rust binary serves a Svelte UI over ConnectRPC; open it in a browser tab.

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
scripts/ci.sh full     # plus buf breaking and Playwright
```

Needs Rust (pinned in `rust-toolchain.toml`), Node, and `protoc`.

## Layout

```
proto/anvil/v1/   ConnectRPC schema (source of truth); `cd ui && npm run gen` regenerates ui/src/client
crates/core/      domain logic, no I/O; tests/support has the golden-file helpers
crates/server/    axum routes, ConnectRPC controllers, actix actors, SQLite migrations
ui/               SvelteKit, static build embedded in the binary
tests/fixtures/   frozen fixtures from the donor app (MANIFEST.sha256 guards them)
e2e/              Playwright
```

## Third-party notices

Anvil ports code from Gnosis and from Plannotator, both under the MIT License: see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
