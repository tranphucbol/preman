//! The Windows swap: preman replaces its own `preman.exe` while it runs and starts the new one
//! before it quits (record 146).
//!
//! Windows lets a running program's file be renamed, though not deleted or written. So the app
//! that is about to quit does the whole swap itself: any step that fails is undone while there is
//! still a window to say so in. The new process says that it runs, then waits for the old one to
//! end before it touches the profile, so the two never share the app data.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crate::lifecycle::WORKSPACE_ENV;

/// The directory a payload is staged in, beside the installed app, with a fresh id each time.
pub const STAGING_PREFIX: &str = ".preman-update-";
/// Given to the new version by the one it replaces. Every later version has to understand it.
pub const AFTER_UPDATE_FLAG: &str = "--after-update";
const READY: &str = "ready";
const INCOMING_SUFFIX: &str = ".new";
const BACKUP_SUFFIX: &str = ".old";
/// Held open by the process a staging directory belongs to, so no other one sweeps it away.
const LOCK_FILE: &str = "lock";
/// How long a file another program holds is waited for: an antivirus lets go of a new one soon.
const HELD_FILE_PATIENCE: Duration = Duration::from_secs(5);
const HELD_FILE_POLL: Duration = Duration::from_millis(200);
/// `ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION`, `ERROR_LOCK_VIOLATION`: what Windows answers
/// while another program has the file open.
const HELD_FILE_ERRORS: [i32; 3] = [5, 32, 33];
/// `FILE_SHARE_READ | FILE_SHARE_DELETE`: others may read and rename the file, not write it.
#[cfg(windows)]
const SHARE_READ_AND_DELETE: u32 = 0x1 | 0x4;
/// The first start of a new file is scanned first, which takes a slow machine many seconds.
const START_LIMIT: Duration = Duration::from_secs(30);
const PREDECESSOR_LIMIT: Duration = Duration::from_secs(60);
const SWEEP_ATTEMPTS: u32 = 5;
const SWEEP_PAUSE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The new file moves beside the installed one.
    Place,
    /// The running file moves into the staging directory.
    SetAside,
    /// The new file takes the installed one's name.
    Rename,
    /// The new version starts and says so.
    Start,
}

#[derive(Debug)]
pub struct Failure {
    pub step: Step,
    pub error: io::Error,
    /// Whether the version that was installed has its own name again.
    pub restored: bool,
}

pub struct Plan<'a> {
    /// The installed `preman.exe`, which is running.
    pub target: &'a Path,
    /// The new one, inside `staging`.
    pub staged: &'a Path,
    pub staging: &'a Path,
}

/// `path` with `suffix` after its whole name: `preman.exe.old`.
fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn is_held(error: &io::Error) -> bool {
    cfg!(windows)
        && error
            .raw_os_error()
            .is_some_and(|code| HELD_FILE_ERRORS.contains(&code))
}

fn patiently<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let deadline = Instant::now() + HELD_FILE_PATIENCE;
    loop {
        match attempt() {
            Err(error) if is_held(&error) && Instant::now() < deadline => std::thread::sleep(HELD_FILE_POLL),
            result => return result,
        }
    }
}

/// Opens the staged file to read it. Until it is closed it can be moved and started, not written.
pub fn open_staged(staged: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(SHARE_READ_AND_DELETE);
    }
    patiently(|| options.open(staged))
}

/// Puts the staged version in the installed one's place and starts it. After a failure the
/// installed version is back under its own name and the new one is staged again, unless `restored`
/// says otherwise.
pub fn swap(plan: &Plan, start: impl FnOnce(&Path) -> io::Result<()>) -> Result<(), Failure> {
    swap_with(plan, |from, to| fs::rename(from, to), start)
}

fn swap_with(
    plan: &Plan,
    rename: impl Fn(&Path, &Path) -> io::Result<()>,
    start: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), Failure> {
    let rename = |from: &Path, to: &Path| patiently(|| rename(from, to));
    let target = plan.target;
    let incoming = suffixed(target, INCOMING_SUFFIX);
    let backup = suffixed(
        &plan.staging.join(target.file_name().unwrap_or_default()),
        BACKUP_SUFFIX,
    );
    // Best effort: without the staged file a second try downloads it again.
    let stage_again = || drop(rename(&incoming, plan.staged));

    // First, because it needs what the other two need: a right to change the folder, and nobody
    // holding the new file. While `preman.exe` has no name only one rename is left to do.
    rename(plan.staged, &incoming).map_err(|error| Failure {
        step: Step::Place,
        error,
        restored: true,
    })?;
    if let Err(error) = rename(target, &backup) {
        stage_again();
        return Err(Failure {
            step: Step::SetAside,
            error,
            // Missing after an earlier swap that could not be undone.
            restored: target.exists(),
        });
    }
    if let Err(error) = rename(&incoming, target) {
        let restored = rename(&backup, target).is_ok();
        if restored {
            stage_again();
        }
        return Err(Failure {
            step: Step::Rename,
            error,
            restored,
        });
    }
    if let Err(error) = start(target) {
        let restored = rename(target, &incoming).and_then(|()| rename(&backup, target)).is_ok();
        if restored {
            stage_again();
        }
        return Err(Failure {
            step: Step::Start,
            error,
            restored,
        });
    }
    Ok(())
}

/// Starts the new version and waits until it says that it runs. One that is blocked, broken or
/// silent is ended, so its file can be moved away again.
pub fn start(program: &Path) -> io::Result<()> {
    let mut command = Command::new(program);
    command.arg(AFTER_UPDATE_FLAG);
    start_command(&mut command, START_LIMIT)
}

fn start_command(command: &mut Command, limit: Duration) -> io::Result<()> {
    command
        // It opens what the app data says was open, whatever this launch was asked for.
        .env_remove(WORKSPACE_ENV)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = patiently(|| command.spawn())?;
    let (sender, receiver) = channel();
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let ready = BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .any(|line| line.trim_end().ends_with(READY));
            let _ = sender.send(ready);
        });
    }
    match receiver.recv_timeout(limit) {
        Ok(true) => {
            // Closed by this process ending and by nothing earlier: that is what the new version
            // waits for.
            std::mem::forget(child.stdin.take());
            Ok(())
        }
        Ok(false) | Err(RecvTimeoutError::Disconnected) => Err(ended(&mut child)),
        Err(RecvTimeoutError::Timeout) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("it did not answer within {} seconds", limit.as_secs()),
            ))
        }
    }
}

/// The sentence for a process that closed its output without a word.
fn ended(child: &mut Child) -> io::Error {
    let _ = child.kill();
    match child.wait() {
        Ok(status) => io::Error::other(format!("it stopped at once ({status})")),
        Err(error) => error,
    }
}

/// The new version's side: says that it runs, then waits for the one that started it to end.
/// False when that one is still there after a minute.
pub fn wait_for_predecessor() -> bool {
    let mut stdout = io::stdout();
    let _ = writeln!(stdout, "{READY}").and_then(|()| stdout.flush());
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let _ = io::stdin().read_to_end(&mut Vec::new());
        let _ = sender.send(());
    });
    receiver.recv_timeout(PREDECESSOR_LIMIT).is_ok()
}

/// Marks `staging` as in use for as long as the file stays open.
pub fn lock(staging: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    options.open(staging.join(LOCK_FILE))
}

fn is_staging(name: &str) -> bool {
    name.strip_prefix(STAGING_PREFIX)
        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id))
}

/// Removes what earlier updates left beside `target`: the staging directories no process holds,
/// with the replaced version in them. Answers what it removed and whether anything is still there.
fn sweep_once(target: &Path) -> (Vec<String>, bool) {
    let mut removed = Vec::new();
    let mut left = false;
    let entries = target
        .parent()
        .and_then(|parent| fs::read_dir(parent).ok())
        .into_iter()
        .flatten()
        .flatten();
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        // `file_type` does not follow a link, so a linked directory is never emptied.
        if !is_staging(&name) || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let lock = entry.path().join(LOCK_FILE);
        let free = !lock.exists() || fs::remove_file(&lock).is_ok();
        if free && fs::remove_dir_all(entry.path()).is_ok() {
            removed.push(name);
        } else {
            left = true;
        }
    }
    let incoming = suffixed(target, INCOMING_SUFFIX);
    if !left && incoming.is_file() && fs::remove_file(&incoming).is_ok() {
        removed.extend(incoming.file_name().map(|name| name.to_string_lossy().into_owned()));
    }
    (removed, left)
}

/// Sweeps until nothing is left, or a few times: an engine of the version just replaced may take a
/// moment to end. What an MCP bridge still runs from stays for a later start.
pub fn sweep(target: &Path) -> Vec<String> {
    let mut removed = Vec::new();
    for attempt in 1..=SWEEP_ATTEMPTS {
        let (gone, left) = sweep_once(target);
        removed.extend(gone);
        if !left || attempt == SWEEP_ATTEMPTS {
            break;
        }
        std::thread::sleep(SWEEP_PAUSE);
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const OLD: &[u8] = b"old";
    const NEW: &[u8] = b"new";
    const STAGING: &str = ".preman-update-7f3b2a52-9f0e-4f6c-8f5b-0d5a3c1e2b4d";

    struct Install {
        _dir: tempfile::TempDir,
        folder: PathBuf,
        target: PathBuf,
        staging: PathBuf,
        staged: PathBuf,
    }

    fn install() -> Install {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = dir.path().join("Ứng dụng của tôi");
        let staging = folder.join(STAGING);
        fs::create_dir_all(&staging).expect("staging");
        let install = Install {
            target: folder.join("preman.exe"),
            staged: staging.join("preman.exe"),
            staging,
            folder,
            _dir: dir,
        };
        fs::write(&install.target, OLD).expect("old");
        fs::write(&install.staged, NEW).expect("new");
        install
    }

    impl Install {
        fn plan(&self) -> Plan<'_> {
            Plan {
                target: &self.target,
                staged: &self.staged,
                staging: &self.staging,
            }
        }

        fn backup(&self) -> PathBuf {
            self.staging.join("preman.exe.old")
        }

        fn assert_untouched(&self) {
            assert_eq!(fs::read(&self.target).expect("target"), OLD);
            assert_eq!(fs::read(&self.staged).expect("staged"), NEW);
            assert!(!self.backup().exists());
            assert!(!suffixed(&self.target, INCOMING_SUFFIX).exists());
        }
    }

    fn refused() -> io::Error {
        io::Error::other("refused")
    }

    #[test]
    fn given_a_staged_version_when_swapped_then_it_has_the_name_and_the_old_one_is_kept_aside() {
        let install = install();
        swap(&install.plan(), |program| {
            assert_eq!(fs::read(program)?, NEW);
            Ok(())
        })
        .expect("swapped");
        assert_eq!(fs::read(&install.target).expect("target"), NEW);
        assert_eq!(fs::read(install.backup()).expect("backup"), OLD);
        assert!(!install.staged.exists());
    }

    #[test]
    fn given_any_step_that_fails_when_swapped_then_everything_is_where_it_was() {
        for (failing, step) in [(1, Step::Place), (2, Step::SetAside), (3, Step::Rename)] {
            let install = install();
            let count = Cell::new(0);
            let failure = swap_with(
                &install.plan(),
                |from, to| {
                    count.set(count.get() + 1);
                    if count.get() == failing {
                        return Err(refused());
                    }
                    fs::rename(from, to)
                },
                |_| panic!("nothing to start"),
            )
            .expect_err("a failure");
            assert_eq!((failure.step, failure.restored), (step, true));
            install.assert_untouched();
        }
        let install = install();
        let failure = swap(&install.plan(), |_| Err(refused())).expect_err("a failure");
        assert_eq!((failure.step, failure.restored), (Step::Start, true));
        install.assert_untouched();
    }

    #[test]
    fn given_an_old_version_that_cannot_come_back_when_a_step_fails_then_its_file_is_kept_and_said() {
        let install = install();
        let count = Cell::new(0);
        let failure = swap_with(
            &install.plan(),
            |from, to| {
                count.set(count.get() + 1);
                if count.get() > 2 {
                    return Err(refused());
                }
                fs::rename(from, to)
            },
            |_| panic!("nothing to start"),
        )
        .expect_err("a failure");
        assert_eq!((failure.step, failure.restored), (Step::Rename, false));
        assert_eq!(fs::read(install.backup()).expect("backup"), OLD);
    }

    #[test]
    fn given_leftovers_when_swept_then_only_what_an_update_made_is_removed() {
        let install = install();
        let kept = [
            ".preman-update-notes",
            ".preman-update-",
            ".preman-update-7F3B2A52-9F0E-4F6C-8F5B-0D5A3C1E2B4D",
            "cli",
        ];
        fs::remove_dir_all(&install.staging).expect("staging");
        for name in kept {
            fs::create_dir_all(install.folder.join(name)).expect("kept");
        }
        let other = ".preman-update-00000000-0000-4000-8000-000000000001";
        fs::create_dir_all(install.folder.join(other)).expect("leftover");
        fs::write(install.folder.join(other).join("preman.exe"), NEW).expect("leftover");
        fs::write(suffixed(&install.target, INCOMING_SUFFIX), NEW).expect("incoming");
        let mut removed = sweep(&install.target);
        removed.sort();
        assert_eq!(removed, [other, "preman.exe.new"]);
        for name in kept {
            assert!(install.folder.join(name).is_dir(), "{name}");
        }
        assert_eq!(fs::read(&install.target).expect("target"), OLD);
    }

    /// The swap for real: a copy of this test binary is `preman.exe`, and the version that
    /// replaces it is the same file under the same rules, started, answering and waiting.
    #[cfg(windows)]
    mod on_windows {
        use super::*;

        const ROLE: &str = "PREMAN_TEST_SWAP_ROLE";
        const FOLDER: &str = "PREMAN_TEST_SWAP_FOLDER";
        const THIS: &str = "update::in_place::tests::on_windows::given_a_role_when_started_then_it_is_played";
        const LIMIT: Duration = Duration::from_secs(30);

        fn as_role(program: &Path, role: &str, folder: &Path) -> Command {
            let mut command = Command::new(program);
            command
                .args(["--exact", THIS, "--ignored", "--nocapture", "--test-threads=1"])
                .env(ROLE, role)
                .env(FOLDER, folder);
            command
        }

        /// Not a test of its own: what the copies of this binary do.
        #[test]
        #[ignore = "played by the copies the other tests start"]
        fn given_a_role_when_started_then_it_is_played() {
            let folder = PathBuf::from(std::env::var_os(FOLDER).expect("a folder"));
            let staging = folder.join(STAGING);
            match std::env::var(ROLE).expect("a role").as_str() {
                "old" => {
                    let _held = lock(&staging).expect("lock");
                    let target = folder.join("preman.exe");
                    let plan = Plan {
                        target: &target,
                        staged: &staging.join("preman.exe"),
                        staging: &staging,
                    };
                    let _unchanged = open_staged(plan.staged).expect("open");
                    let written = OpenOptions::new().write(true).open(plan.staged);
                    assert!(written.is_err_and(|error| is_held(&error)), "nobody writes to it now");
                    swap(&plan, |program| {
                        start_command(&mut as_role(program, "new", &folder), LIMIT)
                    })
                    .expect("swapped");
                    // The new version may not go on while this one still has work to finish.
                    std::thread::sleep(Duration::from_secs(1));
                    fs::write(folder.join("saved"), "tabs").expect("saved");
                }
                "new" => {
                    let alone = wait_for_predecessor();
                    let saved = fs::read_to_string(folder.join("saved")).unwrap_or_default();
                    fs::write(folder.join("partial"), format!("{alone} {saved}")).expect("seen");
                    fs::rename(folder.join("partial"), folder.join("seen")).expect("seen");
                }
                "silent" => std::thread::sleep(LIMIT),
                other => panic!("no role {other}"),
            }
        }

        fn until<T>(mut ready: impl FnMut() -> Option<T>) -> T {
            let deadline = Instant::now() + LIMIT;
            loop {
                if let Some(value) = ready() {
                    return value;
                }
                assert!(Instant::now() < deadline, "nothing happened in time");
                std::thread::sleep(HELD_FILE_POLL);
            }
        }

        #[test]
        fn given_a_running_program_when_it_swaps_itself_then_the_new_one_runs_after_it_and_sweeps() {
            let install = install();
            let this = std::env::current_exe().expect("exe");
            fs::copy(&this, &install.target).expect("old");
            fs::copy(&this, &install.staged).expect("new");
            // Bytes after the image change the file and not the program.
            let mut new = OpenOptions::new().append(true).open(&install.staged).expect("new");
            new.write_all(NEW).expect("new");
            drop(new);

            let status = as_role(&install.target, "old", &install.folder)
                .stdout(Stdio::null())
                .status()
                .expect("old");
            assert!(status.success());
            let seen = until(|| fs::read_to_string(install.folder.join("seen")).ok());
            assert_eq!(seen, "true tabs");
            assert!(fs::read(&install.target).expect("target").ends_with(NEW));
            assert_eq!(sweep(&install.target), [STAGING]);
        }

        #[test]
        fn given_a_file_that_is_no_program_when_swapped_then_the_running_one_comes_back() {
            let install = install();
            let failure = swap(&install.plan(), start).expect_err("not a program");
            assert_eq!((failure.step, failure.restored), (Step::Start, true));
            install.assert_untouched();
        }

        #[test]
        fn given_a_version_that_never_answers_when_started_then_it_is_ended() {
            let install = install();
            let program = std::env::current_exe().expect("exe");
            let mut silent = as_role(&program, "silent", &install.folder);
            let error = start_command(&mut silent, Duration::from_secs(2)).expect_err("silent");
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }

        #[test]
        fn given_a_file_held_for_a_moment_when_swapped_then_it_is_waited_for() {
            use std::os::windows::fs::OpenOptionsExt;
            let install = install();
            let held = OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&install.staged)
                .expect("held");
            let holder = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(1));
                drop(held);
            });
            swap(&install.plan(), |_| Ok(())).expect("swapped");
            holder.join().expect("holder");
            assert_eq!(fs::read(&install.target).expect("target"), NEW);
        }

        #[test]
        fn given_a_staging_folder_in_use_when_swept_then_it_and_the_incoming_file_stay() {
            let install = install();
            let incoming = suffixed(&install.target, INCOMING_SUFFIX);
            fs::write(&incoming, NEW).expect("incoming");
            let held = lock(&install.staging).expect("lock");
            assert_eq!(sweep_once(&install.target), (vec![], true));
            assert!(install.staged.exists() && incoming.exists());
            drop(held);
            assert_eq!(sweep_once(&install.target).0.len(), 2);
        }
    }
}
