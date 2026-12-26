//! One process at a time in a skills folder. The system gives the lock back when its holder ends,
//! however it ends, so a killed preman never leaves one behind.

use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Many times what a swap takes; whoever still holds the lock then is stuck.
const PATIENCE: Duration = Duration::from_secs(3);
const PAUSE: Duration = Duration::from_millis(20);
/// Only Windows needs it.
const LOCK_FILE: &str = ".preman-skill.lock";

/// Held until it is dropped.
pub(crate) struct Lock {
    _file: Option<File>,
}

impl Lock {
    /// Locks `dir`, which exists, and waits a moment for another holder.
    pub fn take(dir: &Path) -> io::Result<Self> {
        let start = Instant::now();
        loop {
            match try_lock(dir) {
                Ok(file) => return Ok(Self { _file: file }),
                Err(error) if may_pass(&error) && start.elapsed() < PATIENCE => sleep(PAUSE),
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    return Err(io::Error::new(ErrorKind::WouldBlock, held(dir)));
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn held(dir: &Path) -> String {
    let held = "another preman is changing it; try again in a moment";
    if cfg!(windows) {
        // A power cut can leave the file, and a person can have made one.
        let file = dir.join(LOCK_FILE);
        return format!("{held}, or delete {} if none is", file.display());
    }
    held.to_owned()
}

/// Windows also denies a file that is on its way out while a virus scanner still reads it.
fn may_pass(error: &io::Error) -> bool {
    error.kind() == ErrorKind::WouldBlock
        || cfg!(windows) && error.kind() == ErrorKind::PermissionDenied
}

/// The folder itself is locked, so nothing is written for it.
#[cfg(unix)]
fn try_lock(dir: &Path) -> io::Result<Option<File>> {
    let folder = File::open(dir)?;
    match folder.try_lock() {
        Ok(()) => Ok(Some(folder)),
        Err(std::fs::TryLockError::WouldBlock) => Err(ErrorKind::WouldBlock.into()),
        // Some network disks have no locks. An install there is worth more than the guard.
        Err(std::fs::TryLockError::Error(error)) if error.kind() == ErrorKind::Unsupported => {
            Ok(None)
        }
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// Windows locks no folders. A file that exists while it is open does the same. It is always a new
/// one: opening what is there would follow a link, and closing it would delete a file of somebody's.
#[cfg(windows)]
fn try_lock(dir: &Path) -> io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt;

    const GENERIC_WRITE: u32 = 0x4000_0000;
    const DELETE: u32 = 0x0001_0000;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let opened = File::options()
        .write(true)
        .create_new(true)
        .access_mode(GENERIC_WRITE | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(dir.join(LOCK_FILE));
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(ErrorKind::WouldBlock.into()),
        Err(error) => Err(error),
    }
}
