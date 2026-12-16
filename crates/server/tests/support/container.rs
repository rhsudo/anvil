//! Anvil's tests run only in CI's container (`scripts/in-container.sh`), so none can reach the reader's Claude Code or
//! credentials: every test binary includes this guard, which ends a run outside the container before main.
#![allow(dead_code)]

ctor::declarative::ctor! {
    #[ctor(unsafe)]
    fn refuse_outside_the_container() {
        // Before main: libc only (ctor's README), no std.
        let set = |name: &[u8]| {
            // SAFETY: `name` is NUL-terminated; getenv's result is only read here, before any thread exists.
            let v = unsafe { libc::getenv(name.as_ptr().cast()) };
            !v.is_null() && unsafe { *v } != 0
        };
        if set(b"ANVIL_IN_CONTAINER\0") || set(b"CI\0") {
            return;
        }
        let msg = b"Anvil's tests run only in CI's container, so none can reach the reader's Claude Code or \
credentials. Run them through scripts/in-container.sh (from a session: the run_tests tool). Here ANVIL_IN_CONTAINER \
and CI are both unset.\n";
        // SAFETY: write and _exit have no preconditions; _exit skips destructors, of which there are none yet.
        unsafe {
            libc::write(2, msg.as_ptr().cast(), msg.len());
            libc::_exit(101);
        }
    }
}

/// A check only macOS can make (Seatbelt, sandbox-runtime's allowPty), skipped on this OS: its line goes to
/// `$ANVIL_SKIPPED`, which `scripts/in-container.sh` lists once at the end of the run, or to stderr without it.
pub fn macos_only(check: &str) {
    let line = format!("not tested locally (macOS only): {check}\n");
    let Some(path) = std::env::var_os("ANVIL_SKIPPED") else {
        eprint!("{line}");
        return;
    };
    // One short O_APPEND write per line: parallel tests' lines don't interleave.
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
    if let Err(e) = written {
        panic!("recording a macOS-only skip in {}: {e}", path.display());
    }
}
