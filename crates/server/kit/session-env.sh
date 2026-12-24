# Written by Anvil at start; run before each shell command of a session it sandboxes, in bash or zsh, inside the sandbox
# (cli_dirs.rs, `Sandbox`). The session's build tools keep their caches in a folder of their own: the reader's hold
# programs and sources their Mac runs, and cargo doesn't check a cached crate again.
export XDG_CACHE_HOME="$HOME/.cache/anvil-sessions"
export CARGO_HOME="$XDG_CACHE_HOME/cargo"
export GOCACHE="$XDG_CACHE_HOME/go-build"
export npm_config_cache="$XDG_CACHE_HOME/npm"
export npm_config_devdir="$XDG_CACHE_HOME/node-gyp"
# Zig's packages come from hosts the sandbox doesn't allow: link those the reader has (read-only here), and drop the
# links to those they cleared, which would stop Zig from fetching them again.
if [ -d "$HOME/.cache/zig/p" ] || [ -d "$XDG_CACHE_HOME/zig/p" ]; then
  mkdir -p "$XDG_CACHE_HOME/zig/p" 2>/dev/null || true
  for anvil_p in $(ls "$XDG_CACHE_HOME/zig/p" 2>/dev/null); do
    [ -e "$XDG_CACHE_HOME/zig/p/$anvil_p" ] || rm -f "$XDG_CACHE_HOME/zig/p/$anvil_p" 2>/dev/null || true
  done
  for anvil_p in $(ls "$HOME/.cache/zig/p" 2>/dev/null); do
    [ -e "$XDG_CACHE_HOME/zig/p/$anvil_p" ] ||
      ln -s "$HOME/.cache/zig/p/$anvil_p" "$XDG_CACHE_HOME/zig/p/$anvil_p" 2>/dev/null || true
  done
  unset anvil_p
fi
