//! One game per data folder. The runner takes a [`DataLock`] before the game sees the folder and keeps it until it
//! ends, so a second game on the same folder is refused instead of started.
//!
//! Two games on one folder each take themselves for the only writer of the world databases (the game's own LMDB
//! lock does not reach across processes here) and scramble them: the world then no longer opens.
//!
//! The lock is the operating system's hold on `game.lock` in the folder, so it ends with the process however that
//! goes (a crash too). The file stays behind and means nothing by itself.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// Exit code of `bhpc-run` when another game already uses its data folder: the launcher then says so instead of
/// reporting a crash.
pub const DATA_IN_USE_EXIT: i32 = 4;

/// The lock file below the data folder's root.
pub const LOCK_FILE: &str = "game.lock";

/// Why a data folder could not be locked.
#[derive(Debug)]
pub enum LockError {
    /// Another game holds this folder.
    InUse(PathBuf),
    Io(io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::InUse(dir) => {
                write!(f, "another copy of the game is already using the data folder {}; close it first", dir.display())
            }
            LockError::Io(e) => write!(f, "cannot lock the data folder: {e}"),
        }
    }
}

impl std::error::Error for LockError {}

/// The exclusive hold on a data folder, kept for as long as the value lives.
pub struct DataLock {
    _file: File,
}

impl DataLock {
    /// Takes the data folder `root` (an existing directory) for this process.
    pub fn acquire(root: &Path) -> Result<DataLock, LockError> {
        match Self::open_exclusive(&root.join(LOCK_FILE)) {
            Ok(file) => Ok(DataLock { _file: file }),
            Err(e) if Self::held_elsewhere(&e) => Err(LockError::InUse(root.to_path_buf())),
            Err(e) => Err(LockError::Io(e)),
        }
    }

    #[cfg(unix)]
    fn open_exclusive(path: &Path) -> io::Result<File> {
        use std::os::fd::AsRawFd;
        let file = OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
        // SAFETY: `flock` on a descriptor this function owns; it reads and writes no memory.
        match unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } {
            0 => Ok(file),
            _ => Err(io::Error::last_os_error()),
        }
    }

    #[cfg(unix)]
    fn held_elsewhere(e: &io::Error) -> bool {
        e.kind() == io::ErrorKind::WouldBlock
    }

    /// Windows has the lock in the open itself: others may read the file (a copy of the folder still works) but not
    /// open it for writing, which is what every game does here.
    #[cfg(windows)]
    fn open_exclusive(path: &Path) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        OpenOptions::new().write(true).create(true).truncate(false).share_mode(FILE_SHARE_READ).open(path)
    }

    #[cfg(windows)]
    fn held_elsewhere(e: &io::Error) -> bool {
        const ERROR_SHARING_VIOLATION: i32 = 32;
        e.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
    }
}
