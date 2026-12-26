//! Starting Anvil: the database, the lock that keeps a second Anvil off it, the servers and the listener. Server mode
//! (`main.rs`) and the app share this, so both use the same database the same way (goals/tauri, facts 10 and 11).

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::Actors;

/// The database: `ANVIL_DB` when set (pass `std::env::var_os("ANVIL_DB")`), else `<data dir>/anvil/anvil.db`.
pub fn db_path(env: Option<OsString>) -> PathBuf {
    env.map(PathBuf::from).unwrap_or_else(|| {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("anvil")
            .join("anvil.db")
    })
}

/// The PATH macOS gives an app it opens itself (the Dock, Finder, after a restart): nothing the reader installed.
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// How long the reader's shell has to answer before Anvil opens without its PATH.
const SHELL_LIMIT: Duration = Duration::from_secs(10);

/// Opened by macOS itself, Anvil takes the PATH the reader's terminal has, so `claude`, `docker` and the rest are found
/// however it was opened. Started with any other PATH, it keeps that one.
///
/// # Safety
/// Call it before the process starts a thread: it sets an environment variable.
pub unsafe fn adopt_login_path() {
    if std::env::var("PATH").is_ok_and(|p| p != SYSTEM_PATH) {
        return;
    }
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    match login_path(&shell, SHELL_LIMIT) {
        // SAFETY: the caller promises that no other thread runs yet.
        Ok(path) => unsafe { std::env::set_var("PATH", path) },
        Err(e) => eprintln!("anvil: reading PATH from {shell} failed: {e}"),
    }
}

/// PATH in a new terminal of the reader's: their shell as a login and interactive one, since either file may set it.
fn login_path(shell: &str, limit: Duration) -> io::Result<String> {
    const MARK: &[u8] = b"anvil-path:";
    let mut child = Command::new(shell)
        // `sh` prints it, so the shell's own syntax (fish, tcsh) doesn't matter.
        .args(["-i", "-l", "-c", "/bin/sh -c 'echo \"anvil-path:$PATH\"'"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > limit {
            child.kill()?;
            child.wait()?;
            return Err(io::Error::other(format!("no answer in {limit:?}")));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if !status.success() {
        return Err(io::Error::other(status.to_string()));
    }
    // Up to the marked line only: something the shell's files left running may hold the pipe open.
    child
        .stdout
        .take()
        .into_iter()
        .flat_map(|out| BufReader::new(out).split(b'\n'))
        .map_while(Result::ok)
        .find_map(|line| Some(String::from_utf8_lossy(line.strip_prefix(MARK)?).into_owned()))
        .filter(|path| !path.is_empty())
        .ok_or_else(|| io::Error::other("it printed no PATH"))
}

/// Held while this Anvil uses its database; dropping it lets another start. The file is opened close-on-exec (Rust's
/// default), so the terminal helper, which outlives Anvil, never inherits it.
pub struct Lock {
    _file: File,
}

/// Takes `<db>.lock` for `who` ("the server at 127.0.0.1:7878"), or refuses, naming the Anvil that holds it.
pub fn lock(db: &Path, who: &str) -> io::Result<Lock> {
    if let Some(dir) = db.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut path = db.as_os_str().to_owned();
    path.push(".lock");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(PathBuf::from(path))?;
    match file.try_lock() {
        Ok(()) => {
            file.set_len(0)?;
            file.rewind()?;
            write!(file, "{who}, pid {}", std::process::id())?;
            Ok(Lock { _file: file })
        }
        Err(TryLockError::WouldBlock) => {
            let mut holder = String::new();
            file.read_to_string(&mut holder)?;
            Err(io::Error::other(format!(
                "Anvil is already running on this database: {}. Stop it first, or set ANVIL_DB to use another \
                 database.",
                holder.trim()
            )))
        }
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// A started Anvil: its servers, its listener (not yet serving) and the database lock, held as long as this is.
pub struct Started {
    pub actors: Actors,
    pub lock: Lock,
}

/// Locks the database (before anything writes to it), opens it, starts the servers and the socket the agent CLIs
/// reach Anvil on (`local::mcp`), and points Anvil's CLI directories at that socket. No TCP port: server mode binds
/// its own for the browser.
pub async fn start(db: &Path, who: &str) -> io::Result<Started> {
    raise_open_files();
    let lock = lock(db, who)?;
    let pool = crate::open_db(db).await.map_err(io::Error::other)?;
    let mut actors = crate::start_actors(pool, Duration::from_secs(1))
        .await
        .map_err(|e| io::Error::other(format!("starting Anvil's servers failed: {e}")))?;
    actors
        .access
        .send(crate::access::Uses(
            crate::access::tailscale::Tailscale::of_this_build(),
        ))
        .await
        .map_err(|e| io::Error::other(e.to_string()))?;
    // pi's config directory sits beside the database, so a copy of the database gets its own.
    if let Some(dir) = db.parent() {
        actors.set_agent(
            actors
                .agent
                .with_config(crate::ai::agent::PiConfig::new(dir)),
        );
    }
    let socket = crate::local::mcp::socket_path(db);
    crate::local::mcp::serve(&socket, &actors)?;
    // Best effort: a file there that Anvil does not own (Claude Code's `.claude.json`, say) must never stop Anvil.
    if let Err(e) = actors.terminals.cli().write(&socket) {
        eprintln!("anvil: setting up the CLI directories failed: {e}");
    }
    // The reader's essentials in those directories: installed if missing, in the background (Settings shows how it
    // went). `ANVIL_SESSION_TOOLS=off` skips it, for the e2e server, whose sessions run a fake CLI.
    if std::env::var("ANVIL_SESSION_TOOLS").as_deref() != Ok("off") {
        let tools = actors.session_tools.clone();
        tokio::spawn(async move {
            if let Err(e) = tools.run(false).await {
                eprintln!("anvil: installing the session tools failed: {e:?}");
            }
        });
    }
    Ok(Started { actors, lock })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_database_is_anvil_db_unless_set() {
        assert_eq!(
            db_path(Some("/tmp/x.db".into())),
            PathBuf::from("/tmp/x.db")
        );
        assert!(db_path(None).ends_with("anvil/anvil.db"));
    }

    fn fake_shell(dir: &Path, startup_file: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let shell = dir.join("shell");
        // Called as `shell -i -l -c <command>`.
        std::fs::write(
            &shell,
            format!("#!/bin/sh\n{startup_file}\nexec /bin/sh -c \"$4\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        shell.to_str().unwrap().to_owned()
    }

    #[test]
    fn the_readers_path_is_read_past_what_their_shell_prints_and_leaves_running() {
        let dir = tempfile::tempdir().unwrap();
        let shell = fake_shell(
            dir.path(),
            "echo 'Welcome back'\nsleep 30 &\nexport PATH=\"/my tools/bin:$PATH\"",
        );
        let started = Instant::now();
        let path = login_path(&shell, Duration::from_secs(20)).unwrap();
        assert!(path.starts_with("/my tools/bin:"), "{path}");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn a_shell_that_never_answers_does_not_keep_anvil_from_opening() {
        let dir = tempfile::tempdir().unwrap();
        let shell = fake_shell(dir.path(), "exec sleep 30");
        let refused = login_path(&shell, Duration::from_millis(200)).unwrap_err();
        assert!(refused.to_string().contains("no answer"), "{refused}");
    }

    #[test]
    fn a_second_anvil_on_one_database_is_refused_naming_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("anvil.db");
        let first = lock(&db, "the server at A").unwrap();
        let refused = lock(&db, "the app").err().unwrap().to_string();
        assert!(
            refused.contains(&format!(
                "already running on this database: the server at A, pid {}",
                std::process::id()
            )),
            "{refused}"
        );
        // Another database is its own.
        lock(&dir.path().join("other.db"), "the app").unwrap();
        drop(first);
        // A child another test spawns at this moment can hold the lock's descriptor until its exec closes it: the
        // lock is free once it does.
        let mut again = lock(&db, "the app");
        for _ in 0..50 {
            if again.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            again = lock(&db, "the app");
        }
        again.unwrap();
    }
}

/// Raises this process's open-file limit to its hard limit. A Mac app starts at launchd's 256, which every verify
/// and touched-test command Anvil runs would inherit: a test suite that opens more fails with "Too many open files".
pub fn raise_open_files() {
    // shortcut: the hard limit, else 10240 (macOS refuses more than OPEN_MAX); a failure leaves the limit as it was.
    let mut l = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit and setrlimit only read and write `l`.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) != 0 || l.rlim_cur >= l.rlim_max {
            return;
        }
        let soft = l.rlim_cur;
        l.rlim_cur = l.rlim_max;
        if libc::setrlimit(libc::RLIMIT_NOFILE, &l) != 0 {
            l.rlim_cur = l.rlim_max.min(10240).max(soft);
            libc::setrlimit(libc::RLIMIT_NOFILE, &l);
        }
    }
}

#[cfg(test)]
mod open_files_tests {
    #[test]
    fn the_open_file_limit_rises_to_at_least_10240_when_the_hard_limit_allows() {
        let mut l = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // Not lowered first: the other tests in this process share the limit.
        super::raise_open_files();
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) };
        assert!(l.rlim_cur >= l.rlim_max.min(10240), "{}", l.rlim_cur);
    }
}
