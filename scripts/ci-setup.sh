#!/usr/bin/env bash
# CI's system setup on node:24-bookworm, shared by the workflows and scripts/in-container.sh's image: the apt packages
# (`full` adds WebKit's, for the app's clippy), rustup and Zig 0.15.2. Each is installed only when missing.
set -euo pipefail

pkgs=(zstd protobuf-compiler fonts-dejavu-core lsof bubblewrap)
[ "${1:-}" = full ] && pkgs+=(libwebkit2gtk-4.1-dev librsvg2-dev libxdo-dev)
missing=()
for p in "${pkgs[@]}"; do
  dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q 'ok installed' || missing+=("$p")
done
if [ ${#missing[@]} -gt 0 ]; then
  apt-get update && apt-get install -y --no-install-recommends "${missing[@]}"
fi

[ -x "$HOME/.cargo/bin/rustup" ] ||
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none

# Ghostty's VT library (libghostty-vt, agent terminals) builds only with Zig 0.15.2: kept in ~/.cargo/bin (cached).
zig_dir="$HOME/.cargo/bin/zig-0.15.2"
if [ ! -x "$zig_dir/zig" ]; then
  case "$(uname -m)" in
    x86_64) zig_arch=x86_64 zig_sum=02aa270f183da276e5b5920b1dac44a63f1a49e55050ebde3aecc9eb82f93239 ;;
    aarch64 | arm64) zig_arch=aarch64 zig_sum=958ed7d1e00d0ea76590d27666efbf7a932281b3d7ba0c6b01b0ff26498f667f ;;
    *) echo "No Zig 0.15.2 pinned for $(uname -m)" >&2; exit 1 ;;
  esac
  tarball="$(mktemp)"
  curl --proto '=https' -sSfL "https://ziglang.org/download/0.15.2/zig-$zig_arch-linux-0.15.2.tar.xz" -o "$tarball"
  echo "$zig_sum  $tarball" | sha256sum -c -
  mkdir -p "$zig_dir"
  tar xJf "$tarball" --strip-components=1 -C "$zig_dir"
  rm "$tarball"
fi
