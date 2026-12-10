//! Starting Anvil: the database, the lock that keeps a second Anvil off it, the servers and the listener. Server mode
//! (`main.rs`) and the app share this, so both use the same database the same way (goals/tauri, facts 10 and 11).

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    /// The workbench's server, started on first use and stopped with Anvil.
    pub workbench: crate::workbench::Workbench,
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
    // pi's config directory sits beside the database, so a copy of the database gets its own.
    if let Some(dir) = db.parent() {
        actors.set_agent(
            actors
                .agent
                .with_config(crate::ai::agent::PiConfig::new(dir)),
        );
    }
    let socket = crate::local::mcp::socket_path(db);
    crate::local::mcp::serve(
        &socket,
        actors.issues.clone(),
        actors.goals.clone(),
        actors.terminals.clone(),
        actors.pr.clone(),
        actors.ai_reviews.clone(),
        crate::itsaplan::Itsaplan::new(actors.pool.clone()),
    )?;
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
    let workbench = crate::workbench::Workbench::new(
        db.parent().unwrap_or(Path::new(".")),
        crate::workbench::default_server(),
    );
    Ok(Started {
        actors,
        lock,
        workbench,
    })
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
        lock(&db, "the app").unwrap();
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
