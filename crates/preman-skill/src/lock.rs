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
const HELD: &str = "another preman is changing it; try again in a moment";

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
                    return Err(io::Error::new(ErrorKind::WouldBlock, HELD));
                }
                Err(error) => return Err(error),
            }
        }
    }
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

/// Windows locks no folders. A file nobody else can open while it is open does the same, and it is
/// gone when it is closed. After a power cut it stays, and the next process opens it again.
///
/// A link or a file with something in it is not preman's: it is held while preman works and stays as
/// it is. A link is never followed. A folder cannot be opened this way, so it is an error.
#[cfg(windows)]
fn try_lock(dir: &Path) -> io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt;

    const LOCK_FILE: &str = ".preman-skill.lock";
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const DELETE: u32 = 0x0001_0000;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const ERROR_SHARING_VIOLATION: i32 = 32;

    let path = dir.join(LOCK_FILE);
    // preman writes nothing into it, so an empty file is one that was left.
    let ours =
        std::fs::symlink_metadata(&path).map_or(true, |found| found.is_file() && found.len() == 0);
    let (access, on_close) = if ours {
        (GENERIC_WRITE | DELETE, FILE_FLAG_DELETE_ON_CLOSE)
    } else {
        (GENERIC_WRITE, 0)
    };
    let opened = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .access_mode(access)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | on_close)
        .open(&path);
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => {
            Err(ErrorKind::WouldBlock.into())
        }
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("{}: {error}", path.display()),
        )),
    }
}
