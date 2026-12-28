//! The lock that lets one process at a time sync a store (ADR-0009).

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek as _, Write as _};
use std::path::Path;

use crate::{Error, Result, beside, lock_error};

/// What kind of process syncs a store. Displays as the name the user knows it by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    App,
    Server,
}

impl Holder {
    const ALL: [Holder; 2] = [Holder::App, Holder::Server];

    fn key(self) -> &'static str {
        match self {
            Holder::App => "app",
            Holder::Server => "server",
        }
    }
}

impl fmt::Display for Holder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Holder::App => "Merle",
            Holder::Server => "Merle server",
        })
    }
}

/// The right to sync a store, held until it is dropped or the process ends, however it ends.
/// Opening a [`Store`](crate::Store) doesn't need it: a process that only reads or writes drafts
/// works beside the one that syncs.
#[derive(Debug)]
#[must_use = "dropping the lock lets another process sync the store"]
pub struct SyncLock {
    _file: File,
}

impl SyncLock {
    /// Takes `<database>.lock` for this process and writes `holder` and its pid into it. Never
    /// waits: fails with [`Error::InUse`] while another holds it.
    pub fn take(database: &Path, holder: Holder) -> Result<SyncLock> {
        let path = beside(database, ".lock");
        let Some(mut file) = claim(&path).map_err(lock_error)? else {
            return Err(in_use(&path));
        };
        // One write, so a reader never sees half a pid.
        file.write_all(format!("{} {}\n", holder.key(), std::process::id()).as_bytes())
            .and_then(|()| file.stream_position())
            .and_then(|end| file.set_len(end))
            .map_err(lock_error)?;
        Ok(SyncLock { _file: file })
    }
}

/// The lock file at `path`, exclusively ours, or `None` while another holds it. Its content is
/// left alone, as it names the holder when that isn't us.
#[cfg(not(windows))]
fn claim(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// As above. `File::try_lock` on Windows would also keep others from reading who holds the lock, so
/// the claim is the open handle itself, which denies every other open for writing.
#[cfg(windows)]
fn claim(path: &Path) -> io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt as _;

    const FILE_SHARE_READ: u32 = 1;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let opened = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(FILE_SHARE_READ)
        .open(path);
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The error for a lock another holds, which the file at `path` names unless its holder has only
/// just taken it.
fn in_use(path: &Path) -> Error {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| parse(&text))
        .unwrap_or_else(|| Error::Database("another process is syncing this profile".into()))
}

fn parse(text: &str) -> Option<Error> {
    let (key, pid) = text.lines().next()?.split_once(' ')?;
    Some(Error::InUse {
        holder: Holder::ALL.into_iter().find(|holder| holder.key() == key)?,
        pid: pid.parse().ok()?,
    })
}
