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

On a new Mac, [Setting up a fresh Mac](#setting-up-a-fresh-mac) has the commands for all of these.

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

## Setting up a fresh Mac

For an Apple silicon Mac with nothing on it. Do parts 1 and 2, then part 3 if another Mac of yours has a built Anvil, or
part 4 to build it here.

### 1. The basics

1. Install [Homebrew](https://brew.sh). It installs Apple's Command Line Tools too. At the end it prints a few lines under
   "Next steps": run them, or `brew` isn't found.

   ```sh
   /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"
   ```

2. Install Git, and say who your commits are from:

   ```sh
   brew install git
   git config --global user.name "Your Name"
   git config --global user.email "you@example.com"
   ```

3. Only for the AI features, install [Claude Code](https://code.claude.com/docs/en/setup). Then open a new terminal and run
   `claude` once to sign in.

   ```sh
   curl -fsSL https://claude.ai/install.sh | bash
   ```

### 2. Docker, for checks

Anvil runs a local pull request's checks in containers, from the repository's own workflow files. Without Docker and `act`,
a pull request in a repository that has such files can't be merged. Skip this if none of yours do.

```sh
brew install colima docker act
colima start --cpus 4 --memory 12   # memory in GB: about half of the Mac's
docker info                         # answers when it works
```

Colima doesn't start with the Mac: run `colima start` after a restart. It remembers the sizes. The first checks download
large images, so run some while you have a good connection.

### 3. Copy a built Anvil from another Mac

The app carries everything it needs, so this Mac needs no Rust, Node or Zig. On the other Mac, turn on System Settings ›
General › Sharing › Remote Login. Then, on this one, with your name and the other Mac's address:

```sh
rsync -a you@other-mac:workspace/anvil/target/release/bundle/macos/Anvil.app /Applications/
open /Applications/Anvil.app
```

If macOS refuses to open it, choose Open Anyway in System Settings › Privacy & Security.

This Anvil starts empty. Don't copy the other one's database: both would then build the same queue, and nothing merges two
databases again.

### 4. Or build it here

1. Install the tools:

   ```sh
   brew install node just protobuf jq zig@0.15
   echo 'export PATH="$(brew --prefix zig@0.15)/bin:$PATH"' >> ~/.zprofile
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

2. Open a new terminal. `zig version` must say `0.15.2`.
3. Clone Anvil, and in its folder run `just setup`.
4. Get the VS Code server's archive, one of these ways:
   - copy it from a Mac that has built Anvil: `rsync -a "you@other-mac:.cache/anvil/vscode-reh-darwin-arm64-*" ~/.cache/anvil/`
     (run `mkdir -p ~/.cache/anvil` first);
   - build it, as [Build and run](#build-and-run) says.
5. Run `just signing-cert`, then `just app`.

### Then, in Anvil

On the Local page, **+ Repository** adds a repository by its folder. Local pull requests, checks and merges need no account: leave Forgejo signed out to keep
everything on this Mac.

## Development

Run `just` to list every task. Notes on the code are in [docs](docs/README.md).

## License

Apache-2.0. Ported code is credited in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
