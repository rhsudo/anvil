//! The file that holds the reader's Forgejo access token, beside the database and readable by their account only. Its
//! name and content don't say so, since both are found by searching; this module and `docs/decisions.md` ("Token
//! storage") do. Only `SettingsActor` calls it, and agent sessions are denied it (`cli_dirs::private_paths`).

use std::fs::Permissions;
use std::io::{ErrorKind, Result, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::forge::Secret;

/// The file, and the name a new one is written under before it replaces it: both can hold the token.
pub const FILE: &str = "state.dat";
pub const UNFINISHED: &str = "state.dat.new";

/// The token's file beside one database.
pub struct StateFile {
    file: PathBuf,
    unfinished: PathBuf,
}

impl StateFile {
    /// Clears what an interrupted write left. The mode the file was left with isn't trusted.
    pub fn open(db: &Path) -> Result<Self> {
        let this = Self {
            file: db.with_file_name(FILE),
            unfinished: db.with_file_name(UNFINISHED),
        };
        remove(&this.unfinished)?;
        match std::fs::set_permissions(&this.file, Permissions::from_mode(0o600)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(this),
        }
    }

    /// The token; none when there is no file.
    pub fn read(&self) -> Result<Option<Secret>> {
        match std::fs::read_to_string(&self.file) {
            Ok(token) => Ok(Some(Secret(token))),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Replaces the file whole, on the disk before it returns: a crash leaves the old one or the new one.
    pub fn write(&self, token: &Secret) -> Result<()> {
        remove(&self.unfinished)?;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.unfinished)?;
        f.write_all(token.0.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&self.unfinished, &self.file)?;
        self.sync_folder()
    }

    pub fn clear(&self) -> Result<()> {
        remove(&self.unfinished)?;
        remove(&self.file)?;
        self.sync_folder()
    }

    /// A rename or a removal lasts through a power cut only once its folder is written.
    fn sync_folder(&self) -> Result<()> {
        let dir = self.file.parent().filter(|d| !d.as_os_str().is_empty());
        std::fs::File::open(dir.unwrap_or(Path::new(".")))?.sync_all()
    }
}

fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
