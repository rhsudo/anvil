#!/usr/bin/env bash
# Runs the server tests and prints their longest disk syncs and holds of SQLite's write lock: which wait is behind a
# "database is locked". With burners it also loads the CPU (that many busy loops) and the disk (two writers), as a busy
# machine does. Exits with the tests' result. Linux only: run it in the container (run_tests, scripts/in-container.sh).
# STALL_MS=6000 STALL_EVERY=40 makes every 40th sync of a WAL file take 6 s longer.
# Usage: scripts/db-lock-holds.sh <burners> [test filters…]
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "${1:-}" =~ ^[0-9]+$ ]] || { echo "usage: $0 <burners> [test filters…]" >&2; exit 2; }
[ "$(uname)" = Linux ] || { echo "$0: runs only in CI's container" >&2; exit 2; }
burners=$1
shift
tmp="$(mktemp -d)"
pids=()
stop() {
  [ ${#pids[@]} -eq 0 ] || kill "${pids[@]}" 2>/dev/null || true
  wait 2>/dev/null || true
  rm -rf "$tmp"
}
trap stop EXIT
trap 'exit 130' INT TERM HUP

cat > "$tmp/shim.c" <<'C'
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define REPORT_MS 100
#define FILES 65536
// SQLite's WAL write lock: this byte of the -shm file (os_unix.c, UNIX_SHM_BASE).
#define WRITE_LOCK 120

static atomic_long syncs;
static double held_since[FILES];
static __thread double synced;

static double now(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static void path_of(int fd, char *out, size_t size) {
  char link[64];
  snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
  ssize_t n = readlink(link, out, size - 1);
  out[n < 0 ? 0 : n] = 0;
}

static void report(const char *line, int len) {
  int out = open(getenv("LOCK_LOG"), O_WRONLY | O_CREAT | O_APPEND, 0644);
  if (out < 0) return;
  if (write(out, line, len) < 0) perror("db-lock-holds");
  close(out);
}

static int timed_sync(const char *name, int fd) {
  int (*real)(int) = (int (*)(int))dlsym(RTLD_NEXT, name);
  const char *ms = getenv("STALL_MS"), *every = getenv("STALL_EVERY");
  char path[512], line[700];
  path_of(fd, path, sizeof path);
  double from = now();
  if (ms && every && atol(every) > 0 && strstr(path, "-wal") && (atomic_fetch_add(&syncs, 1) + 1) % atol(every) == 0)
    usleep(atol(ms) * 1000);
  int r = real(fd);
  double took = now() - from;
  synced += took;
  if (took >= REPORT_MS) report(line, snprintf(line, sizeof line, "%.0f ms sync %s\n", took, path));
  return r;
}
int fsync(int fd) { return timed_sync("fsync", fd); }
int fdatasync(int fd) { return timed_sync("fdatasync", fd); }

static int timed_lock(int fd, int cmd, void *arg) {
  static int (*real)(int, int, ...);
  if (!real) real = (int (*)(int, int, ...))dlsym(RTLD_NEXT, "fcntl");
  int r = real(fd, cmd, arg);
  if (cmd != F_SETLK || r != 0) return r;
  struct flock *l = arg;
  struct stat s;
  if (l->l_start > WRITE_LOCK || l->l_start + l->l_len <= WRITE_LOCK || fstat(fd, &s) != 0) return r;
  double *since = &held_since[(s.st_ino * 2654435761u) % FILES];
  if (l->l_type == F_WRLCK) {
    *since = now();
    synced = 0;
  } else if (l->l_type == F_UNLCK && *since) {
    double held = now() - *since;
    char path[512], line[700];
    *since = 0;
    path_of(fd, path, sizeof path);
    if (held >= REPORT_MS)
      report(line, snprintf(line, sizeof line, "%.0f ms held, %.0f ms of it in syncs %s\n", held, synced, path));
  }
  return r;
}
int fcntl(int fd, int cmd, ...) {
  va_list a;
  va_start(a, cmd);
  void *arg = va_arg(a, void *);
  va_end(a);
  return timed_lock(fd, cmd, arg);
}
int fcntl64(int fd, int cmd, ...) {
  va_list a;
  va_start(a, cmd);
  void *arg = va_arg(a, void *);
  va_end(a);
  return timed_lock(fd, cmd, arg);
}
C
gcc -shared -fPIC -O2 -Wall -o "$tmp/shim.so" "$tmp/shim.c" -ldl

cargo test -p anvil-server --test server --no-run
if [ "$burners" -gt 0 ]; then
  for _ in $(seq "$burners"); do
    while :; do :; done &
    pids+=($!)
  done
  for i in 1 2; do
    while :; do dd if=/dev/zero of="$tmp/disk$i" bs=1M count=400 conv=fsync status=none; done &
    pids+=($!)
  done
fi

export LOCK_LOG="$tmp/log"
touch "$LOCK_LOG"
rc=0
# In the background and waited for: a signal then runs the trap at once.
env LD_PRELOAD="$tmp/shim.so" cargo test -p anvil-server --test server -- "$@" &
tests=$!
pids+=("$tests")
wait "$tests" || rc=$?

for kind in sync held; do
  echo "--- longest: $kind"
  grep " ms $kind" "$LOCK_LOG" | sort -rn > "$tmp/$kind" || true
  awk '{ n++ } $1 >= 1000 { s++ } $1 >= 5000 { f++ } END { printf "%d of 100 ms or more, %d of 1 s, %d of 5 s\n", n, s, f }' "$tmp/$kind"
  head -10 "$tmp/$kind"
done
exit "$rc"
