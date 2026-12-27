# Anvil

Personal code editor

**pre-alpha** Things break and change without notice, there aren't any formal releases yet.

## What's in it

- **Editor:** VS Code's workbench, opened on a local repository.
- **Pull requests:** a review queue, diffs, comments, CI checks and merging. Forgejo is the only supported host.
- **Issues and goals:** a local issue tracker, and a way to plan an issue and have an agent build it.
- **Terminals:** Claude Code, pi and plain shells, beside every page.
- **AI help:** reviews, guided walkthroughs and chat. AI is optional and runs only when asked.
- **Agent automation** task-driven ordered agent sessions handling everything in between issue creation to pull request merge.

## Build and run

You need:

- Rust (`rust-toolchain.toml` picks the version)
- Node 24 or later
- `just` and `protoc`
- Zig **0.15.2**, first on your PATH
- Claude Code or [pi](https://github.com/badlogic/pi-mono), only for the AI features

```sh
just setup   # install the packages
just app     # build and open the desktop app
just run     # or build and start the server on http://127.0.0.1:7878
```

To stop macOS asking its privacy questions again after every build, run `just signing-cert` once. It makes a certificate
in your keychain that `just app` and `just update` sign Anvil with. It asks for your Mac password, and the first build
after it asks to use the key: choose **Always Allow**. The first signed build is a new app to macOS, so it asks once more.

Terminals run in a helper that outlives an app restart. One started before the first signed build keeps its old
identity, so its sessions can still raise popups until you restart the Mac.

Anvil runs in two ways, with the same Rust code behind both:

- **Desktop app:** a Tauri window with the server inside it. Apple silicon Macs only.
- **API server:** one binary that serves the web UI and a ConnectRPC API, for a browser or your own client. The API is
  defined in `proto/anvil/v1`. `ANVIL_ADDR` sets the address, and `ANVIL_DB` the database file.

A browser needs a password. Browser access is off until you set one and turn it on, in the app's Settings › Browser access
or, with Anvil running, from a terminal:

```sh
sudo target/debug/anvil access password   # asks for a new password
sudo target/debug/anvil access on
```

Then open the address and sign in. The API listens on this machine only. To use Anvil from an iPhone or another computer,
and for what the password does and doesn't protect, read [Browser access](docs/browser-access.md).

Closing the app's window leaves Anvil running. Open it again from the Dock or the menu bar icon, which also lists your open
terminals. Quit stops it.

Run one at a time: they can't share a database.

The editor and the desktop app also need a VS Code server. To build it on an Apple silicon Mac (40 to 60 minutes, needs `jq`):

1. Run `INSIDE_BUILD=1 scripts/build-workbench-server.sh darwin-arm64`. It leaves a `.tar.gz` in `~/.cache/anvil`.
2. Run `shasum -a 256` on that file, and put the result in `packages/workbench/server.json` under `darwin-arm64`.
3. Run `just workbench-server` to unpack it.

Local pull requests need no account. For Forgejo's, add a token in Settings.

## Development

Run `just` to list every task. Notes on the code are in [docs](docs/README.md).

## License

Apache-2.0. Ported code is credited in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
