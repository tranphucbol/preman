//! The update state machine: port of `updater.ts`.
//!
//! One check or download at a time; every change of phase is reported to the host, which forwards
//! it to the window. The payload is verified against the signed manifest's hash before anything
//! is unpacked, and staged beside the installed app so the swap is a rename on one volume.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use protocol::update::{Ineligibility, UpdateStatus};
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

use crate::update::eligibility::{Facts, update_eligibility};
use crate::update::in_place::{self, STAGING_PREFIX, Step};
use crate::update::manifest::{Manifest, Rejection, Trust, compare_versions, verify_manifest};
use crate::update::swap::{SCRIPT_FILE, SwapPlan, launcher, swap_script};
use crate::update::{Platform, Target};

/// Where the macOS zip is written before it is unpacked; removed whatever happens.
const ASSET_FILE: &str = "preman-update.zip";
const SIGNATURE_SUFFIX: &str = ".sig";
const BUNDLE_SUFFIX: &str = ".app";
pub const CHECK_INTERVAL: Duration = Duration::from_secs(2 * 60 * 60);
pub const FIRST_CHECK_DELAY: Duration = Duration::from_secs(10);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const CHUNK_BYTES: usize = 64 * 1024;
#[cfg(unix)]
const EXECUTABLE_MODE: u32 = 0o755;
const EXTRACTOR: &str = "ditto";

pub const UNEXPECTED_FAILURE: &str = "The update could not be fetched.";
pub const UNVERIFIED_UPDATE: &str = "This update could not be verified.";
pub const UNPACKABLE_UPDATE: &str = "This update could not be unpacked.";
const HASH_MISMATCH: &str = "The download did not match the signed manifest.";
const NO_BUNDLE: &str = "The archive held no application bundle.";

const DISK_FULL: &str = "There is not enough free space on the disk for the update.";
const DISK_FULL_ADVICE: &str = "Free some space, then try again.";
const NOT_WRITTEN: &str = "The update could not be saved in the folder preman is installed in.";
const INSTALLER_ADVICE: &str =
    "Try again, or run the installer from the release page. Your tabs and settings stay as they are.";
const RUN_THE_INSTALLER: &str =
    "Run the installer from the release page before you close preman. Your tabs and settings stay as they are.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// The reader asked: a failure is shown.
    Manual,
    /// The schedule asked: a failure is logged and the status goes back to idle.
    Automatic,
}

/// The version a restart was about to bring, kept in the app data until a start settles it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unfinished {
    pub version: String,
    pub notes_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// A response the host opened: its declared length, if any, and the body.
pub struct Download {
    pub length: Option<u64>,
    pub body: Box<dyn Read + Send>,
}

/// What the updater needs from the app around it.
pub trait Host: Send + Sync + 'static {
    /// A GET of `url`; an answer other than 2xx is an error naming the status.
    fn open(&self, url: &str) -> Result<Download, String>;
    /// The facts eligibility is decided from, gathered now: the install may have moved.
    fn facts(&self) -> Facts;
    fn report(&self, status: &UpdateStatus);
    fn note(&self, level: Level, line: &str);
    fn skipped_version(&self) -> Option<String>;
    fn skip_version(&self, version: &str);
    fn mark_checked(&self);
    /// Starts `program` detached, so it outlives this process.
    fn launch(&self, program: &str, args: &[String]) -> Result<(), String>;
    /// Starts the new version in this one's place and waits until it says that it runs (Windows).
    fn succeed(&self, program: &Path) -> io::Result<()>;
    fn unfinished(&self) -> Option<Unfinished>;
    fn set_unfinished(&self, unfinished: Option<Unfinished>);
}

pub struct Settings {
    pub manifest_url: String,
    pub current_version: String,
    pub target: Target,
    pub trust: Trust,
    /// Where the macOS zip and the swap script are written.
    pub temp_dir: PathBuf,
}

/// The directory a payload is staged in. On Windows it is held, so no other preman sweeps it.
struct Staging {
    dir: PathBuf,
    held: Option<File>,
}

#[derive(Default)]
struct State {
    status: Option<UpdateStatus>,
    busy: bool,
    offered: Option<Manifest>,
    staging: Option<Staging>,
    staged: Option<PathBuf>,
}

pub struct Updater<H: Host> {
    host: H,
    settings: Settings,
    state: Mutex<State>,
    /// Held while preman replaces itself in place, so a window that closes meanwhile waits for it.
    swapping: Mutex<()>,
    /// Bumped by every `schedule` and `stop`; a timer thread exits when it moves.
    generation: Mutex<u64>,
    wake: Condvar,
}

/// Why a download stopped: the status to show and, if any, the line for the log.
struct Failure {
    message: &'static str,
    detail: String,
    log: Option<String>,
    /// What to do about it, for a failure that keeps being shown until the reader acts.
    advice: Option<&'static str>,
}

impl Failure {
    fn unexpected(sentence: String) -> Failure {
        Failure {
            message: UNEXPECTED_FAILURE,
            log: Some(format!("the update download failed: {sentence}")),
            detail: sentence,
            advice: None,
        }
    }

    /// This machine would not keep the file. Another try on its own would only fail again.
    fn disk(platform: Option<Platform>, error: &io::Error) -> Failure {
        let failure = Failure::unexpected(io_sentence(error));
        if platform != Some(Platform::Windows) {
            return failure;
        }
        let (message, advice) = match error.kind() {
            io::ErrorKind::StorageFull => (DISK_FULL, DISK_FULL_ADVICE),
            _ => (NOT_WRITTEN, INSTALLER_ADVICE),
        };
        Failure {
            message,
            advice: Some(advice),
            ..failure
        }
    }
}

fn io_sentence(error: &io::Error) -> String {
    error.to_string()
}

/// What a step that failed means to the reader. `version` is the new one.
fn swap_sentence(step: Step, gone: bool, version: &str) -> String {
    let reason = match step {
        _ if gone => "the downloaded file is not there any more. An antivirus may have removed it",
        Step::Place => {
            "the new file could not be moved into preman's folder. Another program, such as an antivirus, may be using it, or you may not have the right to change that folder"
        }
        Step::SetAside => {
            "the running preman.exe could not be moved aside. Another program, such as an antivirus, may be using it"
        }
        Step::Rename => {
            "the new file could not take the place of preman.exe. Another program, such as an antivirus, may be using it"
        }
        Step::Start => "the new version did not start",
    };
    format!("preman {version} was not installed: {reason}.")
}

fn file_digest(file: &mut File) -> io::Result<String> {
    let mut hash = Context::new(&SHA256);
    let mut chunk = vec![0; CHUNK_BYTES];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => return Ok(sha256_hex(hash)),
            Ok(read) => hash.update(&chunk[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn sha256_hex(context: Context) -> String {
    context
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl<H: Host> Updater<H> {
    pub fn new(host: H, settings: Settings) -> Arc<Updater<H>> {
        Arc::new(Updater {
            host,
            settings,
            state: Mutex::new(State::default()),
            swapping: Mutex::new(()),
            generation: Mutex::new(0),
            wake: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn status(&self) -> UpdateStatus {
        self.lock().status.clone().unwrap_or(UpdateStatus::Idle)
    }

    pub fn current_version(&self) -> &str {
        &self.settings.current_version
    }

    fn set(&self, status: UpdateStatus) {
        self.lock().status = Some(status.clone());
        self.host.report(&status);
    }

    /// Takes the one slot a check or a download runs in, or says another holds it.
    fn begin(&self) -> bool {
        let mut state = self.lock();
        if state.busy {
            return false;
        }
        state.busy = true;
        true
    }

    fn end(&self) {
        self.lock().busy = false;
    }

    fn ineligibility(&self) -> Option<Ineligibility> {
        update_eligibility(&self.host.facts())
    }

    fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        let mut download = self.host.open(url)?;
        let mut bytes = Vec::new();
        download
            .body
            .read_to_end(&mut bytes)
            .map_err(|error| io_sentence(&error))?;
        Ok(bytes)
    }

    /// `check`: fetch and verify the manifest, then say what it means for this install.
    pub fn check(&self, trigger: Trigger) {
        if !self.begin() {
            return;
        }
        if trigger == Trigger::Automatic {
            match self.status() {
                UpdateStatus::Ready { version } => {
                    self.end();
                    return self.check_past(&version);
                }
                // A failure the reader has to act on is not replaced by the same offer again.
                UpdateStatus::NotInstalled { .. } => return self.end(),
                _ => {}
            }
        }
        self.set(UpdateStatus::Checking);
        match self.latest(trigger) {
            Ok(manifest) => self.offer(manifest),
            Err(status) => self.set(status),
        }
        self.end();
    }

    /// The automatic check while `ready` is downloaded: only a newer version takes its place, since
    /// offering the same one again would download it again. It asks without the slot, so that a
    /// restart pressed meanwhile does not wait for the network.
    fn check_past(&self, ready: &str) {
        let Ok(manifest) = self.latest(Trigger::Automatic) else {
            return;
        };
        if !compare_versions(ready, &manifest.version).is_lt() || !self.begin() {
            return;
        }
        {
            let _swapping = self.swapping.lock().unwrap_or_else(PoisonError::into_inner);
            let waiting = matches!(self.status(), UpdateStatus::Ready { version } if version == ready);
            if waiting && self.lock().staged.is_some() {
                self.discard_staging();
                self.offer(manifest);
            }
        }
        self.end();
    }

    fn offer(&self, manifest: Manifest) {
        let status = UpdateStatus::Available {
            version: manifest.version.clone(),
            notes_url: manifest.notes_url.clone(),
            size_bytes: manifest.asset.size_bytes,
        };
        self.lock().offered = Some(manifest);
        self.set(status);
    }

    /// The published version when this install can be offered it, or what to say instead.
    fn latest(&self, trigger: Trigger) -> Result<Manifest, UpdateStatus> {
        let url = &self.settings.manifest_url;
        let signature_url = format!("{url}{SIGNATURE_SUFFIX}");
        let (body, signature) = std::thread::scope(|scope| {
            let signature = scope.spawn(|| self.fetch(&signature_url));
            let body = self.fetch(url);
            let signature = signature
                .join()
                .unwrap_or_else(|_| Err("the signature request panicked".to_owned()));
            (body, signature)
        });
        let (body, signature) = match (body, signature) {
            (Ok(body), Ok(signature)) => (body, signature),
            (Err(sentence), _) | (_, Err(sentence)) => {
                self.host
                    .note(Level::Warn, &format!("the update check did not complete: {sentence}"));
                if let Some(reason) = self.ineligibility() {
                    return Err(UpdateStatus::Unsupported { reason });
                }
                return Err(match trigger {
                    Trigger::Manual => UpdateStatus::Failed {
                        message: UNEXPECTED_FAILURE.to_owned(),
                        details: vec![sentence],
                    },
                    Trigger::Automatic => UpdateStatus::Idle,
                });
            }
        };
        self.host.mark_checked();
        let settings = &self.settings;
        let manifest = match verify_manifest(
            &body,
            &signature,
            &settings.current_version,
            settings.target,
            &settings.trust,
        ) {
            Ok(manifest) => manifest,
            Err(rejected) if rejected.reason == Rejection::NotNewer => return Err(UpdateStatus::Current),
            Err(rejected) => {
                let level = if rejected.reason == Rejection::Signature {
                    Level::Error
                } else {
                    Level::Warn
                };
                self.host.note(
                    level,
                    &format!(
                        "the update manifest was rejected as {}: {}",
                        rejected.reason.as_str(),
                        rejected.detail
                    ),
                );
                return Err(UpdateStatus::Failed {
                    message: UNVERIFIED_UPDATE.to_owned(),
                    details: vec![rejected.detail],
                });
            }
        };
        if self.host.skipped_version().as_deref() == Some(manifest.version.as_str()) {
            return Err(UpdateStatus::Current);
        }
        match self.ineligibility() {
            Some(Ineligibility::PackageManaged) => Err(UpdateStatus::Released {
                version: manifest.version,
                notes_url: manifest.notes_url,
            }),
            Some(reason) => Err(UpdateStatus::Unsupported { reason }),
            None => Ok(manifest),
        }
    }

    /// `download`: fetch the offered payload, verify it, and stage it beside the installed app.
    pub fn download(&self) {
        let Some(manifest) = self.lock().offered.clone() else {
            return;
        };
        if !self.begin() {
            return;
        }
        let version = manifest.version.clone();
        self.set(UpdateStatus::Downloading {
            version: version.clone(),
            received_bytes: 0,
            total_bytes: manifest.asset.size_bytes,
        });
        let status = match self.staged(&manifest) {
            Ok(staged) => {
                self.lock().staged = Some(staged);
                UpdateStatus::Ready { version }
            }
            Err(failure) => {
                if let Some(line) = &failure.log {
                    self.host.note(Level::Error, line);
                }
                self.discard_staging();
                match failure.advice {
                    Some(advice) => UpdateStatus::NotInstalled {
                        version,
                        notes_url: manifest.notes_url,
                        message: failure.message.to_owned(),
                        details: vec![advice.to_owned(), failure.detail],
                    },
                    None => UpdateStatus::Failed {
                        message: failure.message.to_owned(),
                        details: vec![failure.detail],
                    },
                }
            }
        };
        self.set(status);
        self.end();
    }

    fn staged(&self, manifest: &Manifest) -> Result<PathBuf, Failure> {
        let install = PathBuf::from(self.host.facts().install_path);
        let platform = self.settings.target.kind();
        self.discard_staging();
        if platform == Some(Platform::Mac) {
            let asset = self.settings.temp_dir.join(ASSET_FILE);
            let result = self.unpacked(manifest, &install, &asset);
            let _ = fs::remove_file(&asset);
            return result;
        }
        let staging = self.new_staging(&install)?;
        let name = install
            .file_name()
            .ok_or_else(|| Failure::unexpected("the installed app has no file name".to_owned()))?;
        let staged = staging.join(name);
        self.fetch_asset(manifest, &staged)?;
        mark_executable(&staged).map_err(|error| Failure::unexpected(io_sentence(&error)))?;
        Ok(staged)
    }

    /// The macOS payload: a zip of the `.app`, unpacked with `ditto` as Finder would.
    fn unpacked(&self, manifest: &Manifest, install: &Path, asset: &Path) -> Result<PathBuf, Failure> {
        self.fetch_asset(manifest, asset)?;
        let staging = self.new_staging(install)?;
        let extracted = Command::new(EXTRACTOR)
            .args(["-x", "-k"])
            .arg(asset)
            .arg(&staging)
            .output()
            .map_err(|error| io_sentence(&error))
            .and_then(|output| {
                if output.status.success() {
                    Ok(())
                } else {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                    Err(if stderr.is_empty() {
                        format!("{EXTRACTOR} exited with {}", output.status)
                    } else {
                        stderr
                    })
                }
            });
        if let Err(sentence) = extracted {
            return Err(Failure {
                message: UNPACKABLE_UPDATE,
                log: Some(format!("the update could not be unpacked: {sentence}")),
                detail: sentence,
                advice: None,
            });
        }
        let bundle = fs::read_dir(&staging)
            .map_err(|error| Failure::unexpected(io_sentence(&error)))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| path.to_string_lossy().ends_with(BUNDLE_SUFFIX));
        bundle.ok_or_else(|| Failure {
            message: UNPACKABLE_UPDATE,
            detail: NO_BUNDLE.to_owned(),
            log: None,
            advice: None,
        })
    }

    fn new_staging(&self, install: &Path) -> Result<PathBuf, Failure> {
        let parent = install
            .parent()
            .ok_or_else(|| Failure::unexpected("the installed app has no parent folder".to_owned()))?;
        let platform = self.settings.target.kind();
        let dir = parent.join(format!("{STAGING_PREFIX}{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).map_err(|error| Failure::disk(platform, &error))?;
        let mut staging = Staging {
            dir: dir.clone(),
            held: None,
        };
        let held = (platform == Some(Platform::Windows)).then(|| in_place::lock(&dir));
        let held = held.transpose().map(|held| staging.held = held);
        self.lock().staging = Some(staging);
        held.map_err(|error| Failure::disk(platform, &error))?;
        Ok(dir)
    }

    /// Streams the payload to `into`, hashing as it goes; a payload whose hash is not the signed
    /// one is removed before anything reads it.
    fn fetch_asset(&self, manifest: &Manifest, into: &Path) -> Result<(), Failure> {
        let result = self.write_asset(manifest, into);
        match result {
            Ok(digest) if digest == manifest.asset.sha256 => Ok(()),
            Ok(_) => {
                let _ = fs::remove_file(into);
                Err(Failure {
                    message: UNVERIFIED_UPDATE,
                    detail: HASH_MISMATCH.to_owned(),
                    log: Some("the update payload did not match the hash the signed manifest names".to_owned()),
                    advice: None,
                })
            }
            Err(failure) => {
                let _ = fs::remove_file(into);
                Err(failure)
            }
        }
    }

    fn write_asset(&self, manifest: &Manifest, into: &Path) -> Result<String, Failure> {
        let not_kept = |error: io::Error| Failure::disk(self.settings.target.kind(), &error);
        let mut download = self.host.open(&manifest.asset.url).map_err(Failure::unexpected)?;
        let total = download.length.unwrap_or(manifest.asset.size_bytes);
        let mut file = File::create(into).map_err(not_kept)?;
        let mut hash = Context::new(&SHA256);
        let mut chunk = vec![0; CHUNK_BYTES];
        let mut received = 0u64;
        let mut reported = Instant::now();
        loop {
            let read = match download.body.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(Failure::unexpected(io_sentence(&error))),
            };
            hash.update(&chunk[..read]);
            file.write_all(&chunk[..read]).map_err(not_kept)?;
            received += read as u64;
            if reported.elapsed() >= PROGRESS_INTERVAL {
                reported = Instant::now();
                self.set(UpdateStatus::Downloading {
                    version: manifest.version.clone(),
                    received_bytes: received,
                    total_bytes: total,
                });
            }
        }
        file.sync_all().map_err(not_kept)?;
        Ok(sha256_hex(hash))
    }

    fn discard_staging(&self) {
        let staging = {
            let mut state = self.lock();
            state.staged = None;
            state.staging.take()
        };
        if let Some(staging) = staging {
            drop(staging.held);
            let _ = fs::remove_dir_all(staging.dir);
        }
    }

    /// `install`: true when the new version takes over, and the app should quit. `saved` is whether
    /// the page could save its tabs and drafts first; only the page on Windows says so.
    pub fn install(&self, saved: bool) -> bool {
        if self.settings.target.kind() == Some(Platform::Windows) {
            return self.install_in_place(saved);
        }
        self.hand_over()
    }

    fn install_in_place(&self, saved: bool) -> bool {
        if !self.begin() {
            return false;
        }
        if self.lock().staged.is_none() {
            // "Try again" after a failure that left nothing to install.
            self.end();
            self.check(Trigger::Manual);
            return false;
        }
        if self.swap_in_place(saved) {
            // Still busy: nothing may start in an app that is about to quit.
            return true;
        }
        self.end();
        false
    }

    fn swap_in_place(&self, saved: bool) -> bool {
        let _swapping = self.swapping.lock().unwrap_or_else(PoisonError::into_inner);
        let (offered, staging, staged) = {
            let mut state = self.lock();
            // Out of the state: `stop` must not remove what the swap is moving.
            (state.offered.clone(), state.staging.take(), state.staged.take())
        };
        let (Some(offered), Some(staging), Some(staged)) = (offered, staging, staged) else {
            return false;
        };
        let version = offered.version;
        let notes_url = offered.notes_url;
        let current = &self.settings.current_version;
        let still_here = format!("You still have preman {current} and can go on working.");
        let not_installed = |message: String, details: Vec<String>| UpdateStatus::NotInstalled {
            version: version.clone(),
            notes_url: notes_url.clone(),
            message,
            details,
        };
        if !saved {
            self.host.note(
                Level::Error,
                "the update was not installed: the tabs could not be saved",
            );
            self.keep_staged(staging, staged);
            self.set(not_installed(
                format!("preman {version} was not installed: your open tabs and drafts could not be saved first."),
                vec![still_here, INSTALLER_ADVICE.to_owned()],
            ));
            return false;
        }
        self.set(UpdateStatus::Installing {
            version: version.clone(),
        });
        // The download may have lain there for days: what is started is what was signed.
        let checked = in_place::open_staged(&staged).and_then(|mut file| Ok((file_digest(&mut file)?, file)));
        if let Ok((digest, _)) = &checked
            && *digest != offered.asset.sha256
        {
            self.host.note(
                Level::Error,
                "the update was not installed: the staged file is not the one that was verified",
            );
            drop(checked);
            drop(staging.held);
            let _ = fs::remove_dir_all(staging.dir);
            self.set(not_installed(
                UNVERIFIED_UPDATE.to_owned(),
                vec![still_here, INSTALLER_ADVICE.to_owned(), HASH_MISMATCH.to_owned()],
            ));
            return false;
        }
        self.host.set_unfinished(Some(Unfinished {
            version: version.clone(),
            notes_url: notes_url.clone(),
        }));
        self.host
            .note(Level::Info, &format!("replacing preman {current} with {version}"));
        let target = PathBuf::from(self.host.facts().install_path);
        let plan = in_place::Plan {
            target: &target,
            staged: &staged,
            staging: &staging.dir,
        };
        // The file stays open until the new version runs, so nothing can write to it on the way.
        let swapped = match checked {
            Ok((_, _unchanged)) => in_place::swap(&plan, |program| self.host.succeed(program)),
            Err(error) => Err(in_place::Failure {
                step: Step::Place,
                error,
                restored: true,
            }),
        };
        let failure = match swapped {
            Ok(()) => {
                self.host.note(Level::Info, &format!("preman {version} runs, quitting"));
                return true;
            }
            Err(failure) => failure,
        };
        self.host.set_unfinished(None);
        self.host.note(
            Level::Error,
            &format!(
                "the update failed at {:?}: {} (the running version is {}back in place)",
                failure.step,
                failure.error,
                if failure.restored { "" } else { "not " }
            ),
        );
        let gone = failure.step == Step::Place && failure.error.kind() == io::ErrorKind::NotFound;
        let mut details = if failure.restored {
            vec![still_here, INSTALLER_ADVICE.to_owned()]
        } else {
            vec![
                format!("This window works until you close it, but preman {current} could not be put back."),
                RUN_THE_INSTALLER.to_owned(),
            ]
        };
        details.push(format!("Windows said: {}", failure.error));
        if failure.restored {
            self.keep_staged(staging, staged);
        }
        // Not restored: the staging directory holds the only copy of the old version, so it stays.
        self.set(not_installed(swap_sentence(failure.step, gone, &version), details));
        false
    }

    /// Puts a staged version back for another try, or clears up after one that is gone.
    fn keep_staged(&self, staging: Staging, staged: PathBuf) {
        let there = staged.is_file();
        let mut state = self.lock();
        state.staging = Some(staging);
        state.staged = there.then_some(staged);
    }

    /// Says once what became of the restart the last run began.
    pub fn settle(&self) {
        if !self.begin() {
            return;
        }
        if let Some(Unfinished { version, notes_url }) = self.host.unfinished() {
            self.host.set_unfinished(None);
            let current = &self.settings.current_version;
            if compare_versions(current, &version).is_lt() {
                self.host.note(
                    Level::Error,
                    &format!("the update to {version} did not finish: this is still {current}"),
                );
                self.set(UpdateStatus::NotInstalled {
                    message: format!("preman {version} was not installed: the update stopped before it was done."),
                    details: vec![
                        format!("You still have preman {current} and can go on working."),
                        INSTALLER_ADVICE.to_owned(),
                    ],
                    version,
                    notes_url,
                });
            } else {
                self.host.note(Level::Info, &format!("updated to preman {current}"));
            }
        }
        self.end();
    }

    /// Hands over to the swap script, which waits for this process to end.
    fn hand_over(&self) -> bool {
        let _swapping = self.swapping.lock().unwrap_or_else(PoisonError::into_inner);
        let (staged, staging) = {
            let state = self.lock();
            match (&state.staged, &state.staging) {
                (Some(staged), Some(staging)) => (staged.clone(), staging.dir.clone()),
                _ => return false,
            }
        };
        let plan = SwapPlan {
            pid: std::process::id(),
            install_path: self.host.facts().install_path,
            staged_path: staged.to_string_lossy().into_owned(),
            staging_path: staging.to_string_lossy().into_owned(),
        };
        let platform = self.settings.target.kind();
        let Some(text) = platform.and_then(|platform| swap_script(platform, &plan)) else {
            return false;
        };
        let script = self.settings.temp_dir.join(SCRIPT_FILE);
        let written = fs::write(&script, text)
            .and_then(|()| mark_executable(&script))
            .map_err(|error| io_sentence(&error));
        let (program, args) = launcher(&script);
        if let Err(sentence) = written.and_then(|()| self.host.launch(&program, &args)) {
            self.host.note(
                Level::Error,
                &format!("the update swap script could not start: {sentence}"),
            );
            return false;
        }
        self.host.note(Level::Info, "handing over to the update swap script");
        // The script owns the staging directory now: `stop` on the way out must not remove it.
        let mut state = self.lock();
        state.staging = None;
        state.staged = None;
        true
    }

    /// `skip`: never offer `version` again; a later one is offered as usual.
    pub fn skip(&self, version: &str) {
        self.host.skip_version(version);
        self.lock().offered = None;
        self.discard_staging();
        self.set(UpdateStatus::Current);
    }

    /// `schedule`: a check ten seconds from now and every two hours after, or none.
    pub fn schedule(self: &Arc<Self>, enabled: bool) {
        let generation = self.next_generation();
        if !enabled {
            return;
        }
        let updater = Arc::clone(self);
        std::thread::Builder::new()
            .name("update-schedule".to_owned())
            .spawn(move || {
                let mut delay = FIRST_CHECK_DELAY;
                while updater.sleep(generation, delay) {
                    updater.check(Trigger::Automatic);
                    delay = CHECK_INTERVAL;
                }
            })
            .ok();
    }

    /// `stop`: no more checks, and nothing staged left beside the installed app.
    pub fn stop(&self) {
        self.next_generation();
        let _swapping = self.swapping.lock().unwrap_or_else(PoisonError::into_inner);
        self.discard_staging();
        // On macOS the app outlives its window: the next one must not offer a restart into nothing.
        let mut state = self.lock();
        if matches!(state.status, Some(UpdateStatus::Ready { .. })) {
            state.status = Some(UpdateStatus::Idle);
        }
    }

    fn next_generation(&self) -> u64 {
        let mut generation = self.generation.lock().unwrap_or_else(PoisonError::into_inner);
        *generation += 1;
        self.wake.notify_all();
        *generation
    }

    /// Waits `delay`; false when the schedule changed meanwhile.
    fn sleep(&self, generation: u64, delay: Duration) -> bool {
        let deadline = Instant::now() + delay;
        let mut current = self.generation.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if *current != generation {
                return false;
            }
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            current = self
                .wake
                .wait_timeout(current, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

#[cfg(unix)]
fn mark_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(EXECUTABLE_MODE))
}

#[cfg(not(unix))]
fn mark_executable(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::manifest::tests::{MAC, Signer};
    use serde_json::json;
    use std::collections::HashMap;

    const MANIFEST_URL: &str = "https://example.test/update-manifest.json";
    const ASSET_URL: &str = "https://example.test/payload";

    #[derive(Default)]
    struct Fake {
        answers: Mutex<HashMap<String, Result<Vec<u8>, String>>>,
        facts: Mutex<Option<Facts>>,
        reports: Mutex<Vec<UpdateStatus>>,
        notes: Mutex<Vec<(Level, String)>>,
        skipped: Mutex<Option<String>>,
        launched: Mutex<Vec<(String, Vec<String>)>>,
        starts: Mutex<Vec<io::Result<()>>>,
        /// Run once, while the next request is on its way.
        meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        unfinished: Mutex<Option<Unfinished>>,
    }

    impl Host for Arc<Fake> {
        fn open(&self, url: &str) -> Result<Download, String> {
            let meanwhile = self.meanwhile.lock().expect("meanwhile").take();
            if let Some(meanwhile) = meanwhile {
                meanwhile();
            }
            let answer = self
                .answers
                .lock()
                .expect("answers")
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(format!("{url} answered 404")));
            answer.map(|bytes| Download {
                length: Some(bytes.len() as u64),
                body: Box::new(io::Cursor::new(bytes)),
            })
        }
        fn facts(&self) -> Facts {
            self.facts.lock().expect("facts").clone().expect("facts set")
        }
        fn report(&self, status: &UpdateStatus) {
            self.reports.lock().expect("reports").push(status.clone());
        }
        fn note(&self, level: Level, line: &str) {
            self.notes.lock().expect("notes").push((level, line.to_owned()));
        }
        fn skipped_version(&self) -> Option<String> {
            self.skipped.lock().expect("skipped").clone()
        }
        fn skip_version(&self, version: &str) {
            *self.skipped.lock().expect("skipped") = Some(version.to_owned());
        }
        fn mark_checked(&self) {}
        fn launch(&self, program: &str, args: &[String]) -> Result<(), String> {
            self.launched
                .lock()
                .expect("launched")
                .push((program.to_owned(), args.to_vec()));
            Ok(())
        }
        fn succeed(&self, _: &Path) -> io::Result<()> {
            assert!(self.unfinished().is_some(), "written down before anything runs");
            self.starts.lock().expect("starts").pop().unwrap_or(Ok(()))
        }
        fn unfinished(&self) -> Option<Unfinished> {
            self.unfinished.lock().expect("unfinished").clone()
        }
        fn set_unfinished(&self, unfinished: Option<Unfinished>) {
            *self.unfinished.lock().expect("unfinished") = unfinished;
        }
    }

    struct Rig {
        fake: Arc<Fake>,
        updater: Arc<Updater<Arc<Fake>>>,
        signer: Signer,
        _dir: tempfile::TempDir,
        temp: PathBuf,
        apps: PathBuf,
    }

    fn rig(target: Target, install_name: &str) -> Rig {
        let dir = tempfile::tempdir().expect("tempdir");
        let temp = dir.path().join("tmp");
        let apps = dir.path().join("My Apps");
        fs::create_dir_all(&temp).expect("tmp");
        fs::create_dir_all(&apps).expect("apps");
        let fake = Arc::new(Fake::default());
        *fake.facts.lock().expect("facts") = Some(Facts {
            packaged: true,
            install_path: apps.join(install_name).to_string_lossy().into_owned(),
            parent_writable: true,
            package_managed: false,
            target,
        });
        let signer = Signer::new();
        let updater = Updater::new(
            Arc::clone(&fake),
            Settings {
                manifest_url: MANIFEST_URL.to_owned(),
                current_version: "1.2.3".to_owned(),
                target,
                trust: signer.trust(),
                temp_dir: temp.clone(),
            },
        );
        Rig {
            fake,
            updater,
            signer,
            _dir: dir,
            temp,
            apps,
        }
    }

    impl Rig {
        fn publish(&self, payload: &[u8], sha256: Option<&str>, target: Target) {
            self.publish_version("1.3.0", payload, sha256, target);
        }

        fn publish_version(&self, version: &str, payload: &[u8], sha256: Option<&str>, target: Target) {
            let mut digest = Context::new(&SHA256);
            digest.update(payload);
            let hash = sha256.map_or_else(|| sha256_hex(digest), str::to_owned);
            let body = serde_json::to_vec(&json!({
                "schema": 1,
                "version": version,
                "arch": target.arch,
                "platform": target.platform,
                "asset": { "url": ASSET_URL, "sizeBytes": payload.len(), "sha256": hash },
                "notesUrl": "https://example.test/notes",
            }))
            .expect("json");
            let signature = self.signer.sign(&body);
            let mut answers = self.fake.answers.lock().expect("answers");
            answers.insert(MANIFEST_URL.to_owned(), Ok(body));
            answers.insert(format!("{MANIFEST_URL}.sig"), Ok(signature));
            answers.insert(ASSET_URL.to_owned(), Ok(payload.to_vec()));
        }

        fn last(&self) -> UpdateStatus {
            self.fake
                .reports
                .lock()
                .expect("reports")
                .last()
                .cloned()
                .expect("a report")
        }

        fn entries(path: &Path) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(path)
                .expect("read_dir")
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    const LINUX: Target = Target {
        platform: "linux",
        arch: "x64",
    };

    #[test]
    fn given_a_newer_signed_manifest_when_checked_then_it_is_offered_unless_skipped() {
        let rig = rig(MAC, "preman.app");
        rig.publish(b"zip", None, MAC);
        rig.updater.check(Trigger::Manual);
        assert_eq!(
            rig.last(),
            UpdateStatus::Available {
                version: "1.3.0".to_owned(),
                notes_url: "https://example.test/notes".to_owned(),
                size_bytes: 3
            }
        );
        rig.updater.skip("1.3.0");
        assert_eq!(rig.last(), UpdateStatus::Current);
        rig.updater.check(Trigger::Manual);
        assert_eq!(rig.last(), UpdateStatus::Current);
    }

    #[test]
    fn given_a_package_managed_install_when_a_newer_version_is_published_then_it_is_announced() {
        let rig = rig(LINUX, "preman");
        rig.fake
            .facts
            .lock()
            .expect("facts")
            .as_mut()
            .expect("facts")
            .package_managed = true;
        rig.publish(b"appimage", None, LINUX);
        rig.updater.check(Trigger::Automatic);
        assert_eq!(
            rig.last(),
            UpdateStatus::Released {
                version: "1.3.0".to_owned(),
                notes_url: "https://example.test/notes".to_owned()
            }
        );
        rig.updater.download();
        assert!(Rig::entries(&rig.apps).is_empty());
    }

    #[test]
    fn given_an_unreachable_manifest_when_checked_then_the_trigger_and_eligibility_decide_what_shows() {
        let rig = rig(MAC, "preman.app");
        rig.updater.check(Trigger::Manual);
        assert_eq!(
            rig.last(),
            UpdateStatus::Failed {
                message: UNEXPECTED_FAILURE.to_owned(),
                details: vec![format!("{MANIFEST_URL} answered 404")]
            }
        );
        rig.updater.check(Trigger::Automatic);
        assert_eq!(rig.last(), UpdateStatus::Idle);
        rig.fake.facts.lock().expect("facts").as_mut().expect("facts").packaged = false;
        rig.updater.check(Trigger::Manual);
        assert_eq!(
            rig.last(),
            UpdateStatus::Unsupported {
                reason: Ineligibility::Unpackaged
            }
        );
    }

    #[test]
    fn given_a_payload_whose_hash_differs_when_downloaded_then_it_is_refused_and_nothing_is_left() {
        let rig = rig(MAC, "preman.app");
        rig.publish(b"zip", Some(crate::update::manifest::tests::SHA), MAC);
        rig.updater.check(Trigger::Manual);
        rig.updater.download();
        assert_eq!(
            rig.last(),
            UpdateStatus::Failed {
                message: UNVERIFIED_UPDATE.to_owned(),
                details: vec![HASH_MISMATCH.to_owned()]
            }
        );
        assert!(Rig::entries(&rig.temp).is_empty());
        assert!(Rig::entries(&rig.apps).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn given_a_verified_payload_that_is_not_a_zip_when_downloaded_then_it_cannot_be_unpacked() {
        let rig = rig(MAC, "preman.app");
        rig.publish(b"not a zip", None, MAC);
        rig.updater.check(Trigger::Manual);
        rig.updater.download();
        let UpdateStatus::Failed { message, .. } = rig.last() else {
            panic!("expected a failure, got {:?}", rig.last());
        };
        assert_eq!(message, UNPACKABLE_UPDATE);
        assert!(Rig::entries(&rig.temp).is_empty());
        assert!(Rig::entries(&rig.apps).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn given_a_zipped_bundle_when_downloaded_and_installed_then_it_is_staged_and_the_script_started() {
        let rig = rig(MAC, "preman.app");
        let source = rig.temp.join("source");
        fs::create_dir_all(source.join("preman.app/Contents/MacOS")).expect("bundle");
        let zip = rig.temp.join("payload.zip");
        let zipped = Command::new(EXTRACTOR)
            .args(["-c", "-k", "--keepParent"])
            .arg(source.join("preman.app"))
            .arg(&zip)
            .status()
            .expect("ditto");
        assert!(zipped.success());
        let payload = fs::read(&zip).expect("zip");
        fs::remove_dir_all(&source).expect("clean");
        fs::remove_file(&zip).expect("clean");
        rig.publish(&payload, None, MAC);
        rig.updater.check(Trigger::Manual);
        rig.updater.download();
        assert_eq!(
            rig.last(),
            UpdateStatus::Ready {
                version: "1.3.0".to_owned()
            }
        );
        rig.updater.check(Trigger::Automatic);
        assert!(matches!(rig.last(), UpdateStatus::Ready { .. }), "it stays ready");
        assert!(Rig::entries(&rig.temp).is_empty());
        let staging = Rig::entries(&rig.apps);
        assert_eq!(staging.len(), 1);
        assert!(staging[0].starts_with(STAGING_PREFIX));
        assert!(rig.apps.join(&staging[0]).join("preman.app/Contents/MacOS").is_dir());
        assert!(rig.updater.install(true));
        let launched = rig.fake.launched.lock().expect("launched").clone();
        assert_eq!(launched.len(), 1);
        assert_eq!(launched[0].0, "/bin/sh");
        let script = fs::read_to_string(rig.temp.join("preman-swap.sh")).expect("script");
        assert!(script.contains(&format!("kill -0 {} ", std::process::id())));
        rig.updater.stop();
        assert!(
            rig.apps.join(&staging[0]).exists(),
            "the script owns the staging directory"
        );
    }

    #[test]
    fn given_a_raw_payload_when_downloaded_then_it_is_staged_executable_beside_the_install() {
        let rig = rig(LINUX, "preman.AppImage");
        rig.publish(b"#!/bin/sh\n", None, LINUX);
        rig.updater.check(Trigger::Manual);
        rig.updater.download();
        assert_eq!(
            rig.last(),
            UpdateStatus::Ready {
                version: "1.3.0".to_owned()
            }
        );
        let staging = Rig::entries(&rig.apps);
        assert_eq!(staging.len(), 1);
        let staged = rig.apps.join(&staging[0]).join("preman.AppImage");
        assert_eq!(fs::read(&staged).expect("staged"), b"#!/bin/sh\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&staged).expect("mode").permissions().mode();
            assert_eq!(mode & 0o777, EXECUTABLE_MODE);
        }
        rig.updater.stop();
        assert!(Rig::entries(&rig.apps).is_empty(), "stop removes what was staged");
    }

    const WINDOWS: Target = Target {
        platform: "win32",
        arch: "x64",
    };

    /// An installed `preman.exe` with 1.3.0 downloaded beside it.
    fn ready_on_windows() -> Rig {
        let rig = rig(WINDOWS, "preman.exe");
        fs::write(rig.apps.join("preman.exe"), b"old").expect("old");
        rig.publish(b"new", None, WINDOWS);
        rig.updater.check(Trigger::Manual);
        rig.updater.download();
        assert!(matches!(rig.last(), UpdateStatus::Ready { .. }));
        rig
    }

    fn not_installed(rig: &Rig) -> (String, String) {
        let UpdateStatus::NotInstalled {
            message,
            details,
            notes_url,
            version,
        } = rig.last()
        else {
            panic!("expected a failure, got {:?}", rig.last());
        };
        assert_eq!(
            (version.as_str(), notes_url.as_str()),
            ("1.3.0", "https://example.test/notes")
        );
        (message, details.join(" "))
    }

    #[test]
    fn given_a_ready_update_on_windows_when_installed_then_it_is_in_place_and_nothing_is_undone() {
        let rig = ready_on_windows();
        assert!(rig.updater.install(true));
        assert_eq!(fs::read(rig.apps.join("preman.exe")).expect("exe"), b"new");
        assert!(rig.fake.unfinished().is_some(), "the next start settles it");
        assert!(rig.fake.launched.lock().expect("launched").is_empty());
        rig.updater.stop();
        assert_eq!(fs::read(rig.apps.join("preman.exe")).expect("exe"), b"new");
        rig.updater.check(Trigger::Manual);
        assert_eq!(
            rig.last(),
            UpdateStatus::Installing {
                version: "1.3.0".to_owned()
            },
            "nothing starts in an app that quits"
        );
    }

    /// 1.3.0 downloaded beside the installed app, for the platforms whose payload is one raw file.
    fn ready(target: Target) -> Rig {
        if target == WINDOWS {
            return ready_on_windows();
        }
        let rig = rig(target, "preman.AppImage");
        rig.publish(b"new", None, target);
        rig.updater.check(Trigger::Manual);
        rig.updater.download();
        assert!(matches!(rig.last(), UpdateStatus::Ready { .. }));
        rig
    }

    #[test]
    fn given_a_ready_update_when_checked_automatically_then_it_stays_ready() {
        for target in [LINUX, WINDOWS] {
            let rig = ready(target);
            let staged = Rig::entries(&rig.apps);
            let reports = rig.fake.reports.lock().expect("reports").len();
            rig.updater.check(Trigger::Automatic);
            rig.fake.answers.lock().expect("answers").clear();
            rig.updater.check(Trigger::Automatic);
            assert_eq!(
                rig.fake.reports.lock().expect("reports").len(),
                reports,
                "neither the same version nor a failed check says anything"
            );
            assert_eq!(Rig::entries(&rig.apps), staged);
            assert!(rig.updater.install(true), "the download is still there");
        }
    }

    #[test]
    fn given_a_ready_update_when_a_newer_version_is_published_then_that_one_is_offered() {
        for target in [LINUX, WINDOWS] {
            let rig = ready(target);
            let staged = Rig::entries(&rig.apps);
            rig.publish_version("1.4.0", b"newer", None, target);
            *rig.fake.skipped.lock().expect("skipped") = Some("1.4.0".to_owned());
            rig.updater.check(Trigger::Automatic);
            assert!(matches!(rig.last(), UpdateStatus::Ready { .. }), "a skipped one is not");
            assert_eq!(Rig::entries(&rig.apps), staged);
            *rig.fake.skipped.lock().expect("skipped") = None;
            rig.updater.check(Trigger::Automatic);
            assert!(matches!(rig.last(), UpdateStatus::Available { version, .. } if version == "1.4.0"));
            assert!(
                !rig.updater.install(true),
                "1.3.0 is not installed under the name of 1.4.0"
            );
            rig.updater.download();
            assert_eq!(
                rig.last(),
                UpdateStatus::Ready {
                    version: "1.4.0".to_owned()
                }
            );
            assert!(rig.updater.install(true));
        }
    }

    #[test]
    fn given_a_ready_update_when_its_window_is_closed_then_the_next_check_offers_it_again() {
        let rig = ready(LINUX);
        rig.updater.stop();
        assert_eq!(rig.updater.status(), UpdateStatus::Idle);
        assert!(!rig.updater.install(true));
        rig.updater.check(Trigger::Automatic);
        assert!(matches!(rig.last(), UpdateStatus::Available { version, .. } if version == "1.3.0"));
        rig.publish_version("1.4.0", b"newer", None, LINUX);
        rig.updater.check(Trigger::Automatic);
        assert!(matches!(rig.last(), UpdateStatus::Available { version, .. } if version == "1.4.0"));
        rig.updater.download();
        assert!(rig.updater.install(true));
    }

    #[test]
    fn given_a_restart_pressed_during_an_automatic_check_when_a_newer_version_is_found_then_the_restart_wins() {
        for target in [LINUX, WINDOWS] {
            let rig = ready(target);
            rig.publish_version("1.4.0", b"newer", None, target);
            let (updater, pressed) = (Arc::clone(&rig.updater), Arc::new(Mutex::new(false)));
            let seen = Arc::clone(&pressed);
            *rig.fake.meanwhile.lock().expect("meanwhile") = Some(Box::new(move || {
                *seen.lock().expect("pressed") = updater.install(true);
            }));
            rig.updater.check(Trigger::Automatic);
            assert!(
                *pressed.lock().expect("pressed"),
                "the press does not wait for the check"
            );
            assert!(!matches!(rig.last(), UpdateStatus::Available { .. }));
            let left = Rig::entries(&rig.apps);
            assert!(
                left.iter().any(|name| name.starts_with(STAGING_PREFIX)),
                "what the restart needs is left alone: {left:?}"
            );
        }
    }

    #[test]
    fn given_a_version_that_does_not_start_when_installed_then_it_is_said_and_can_be_tried_again() {
        let rig = ready_on_windows();
        *rig.fake.starts.lock().expect("starts") = vec![Err(io::Error::other("blocked"))];
        assert!(!rig.updater.install(true));
        assert_eq!(fs::read(rig.apps.join("preman.exe")).expect("exe"), b"old");
        let (message, details) = not_installed(&rig);
        assert_eq!(
            message,
            "preman 1.3.0 was not installed: the new version did not start."
        );
        assert!(details.contains("You still have preman 1.2.3"), "{details}");
        assert!(details.contains("installer from the release page"), "{details}");
        assert!(details.contains("blocked"), "{details}");
        assert_eq!(rig.fake.unfinished(), None);
        let reports = rig.fake.reports.lock().expect("reports").len();
        rig.updater.check(Trigger::Automatic);
        assert_eq!(rig.fake.reports.lock().expect("reports").len(), reports);
        assert!(rig.updater.install(true), "the download is still there");
        assert_eq!(fs::read(rig.apps.join("preman.exe")).expect("exe"), b"new");
    }

    #[test]
    fn given_a_download_that_was_changed_when_installed_then_it_is_refused_and_a_retry_looks_again() {
        let rig = ready_on_windows();
        let staging = Rig::entries(&rig.apps).remove(0);
        fs::write(rig.apps.join(staging).join("preman.exe"), b"other").expect("changed");
        assert!(!rig.updater.install(true));
        let (message, details) = not_installed(&rig);
        assert_eq!(message, UNVERIFIED_UPDATE);
        assert!(details.contains(HASH_MISMATCH), "{details}");
        assert_eq!(Rig::entries(&rig.apps), ["preman.exe"]);
        assert_eq!(fs::read(rig.apps.join("preman.exe")).expect("exe"), b"old");
        assert_eq!(rig.fake.unfinished(), None);
        assert!(!rig.updater.install(true), "a retry checks first");
        rig.updater.download();
        assert!(rig.updater.install(true));
        assert_eq!(fs::read(rig.apps.join("preman.exe")).expect("exe"), b"new");
    }

    #[test]
    fn given_a_download_that_was_removed_when_installed_then_it_is_said_and_a_retry_looks_again() {
        let rig = ready_on_windows();
        let staging = Rig::entries(&rig.apps).remove(0);
        fs::remove_file(rig.apps.join(staging).join("preman.exe")).expect("removed");
        assert!(!rig.updater.install(true));
        assert!(not_installed(&rig).0.contains("not there any more"));
        assert!(!rig.updater.install(true));
        assert!(matches!(rig.last(), UpdateStatus::Available { .. }));
    }

    #[test]
    fn given_tabs_that_could_not_be_saved_when_installed_then_nothing_is_touched() {
        let rig = ready_on_windows();
        assert!(!rig.updater.install(false));
        assert!(not_installed(&rig).0.contains("could not be saved first"));
        assert_eq!(fs::read(rig.apps.join("preman.exe")).expect("exe"), b"old");
        assert_eq!(rig.fake.unfinished(), None);
        assert!(rig.updater.install(true));
    }

    #[test]
    fn given_a_restart_that_did_not_end_in_the_update_when_started_then_it_is_said_once() {
        let rig = rig(WINDOWS, "preman.exe");
        let unfinished = |version: &str| Unfinished {
            version: version.to_owned(),
            notes_url: "https://example.test/notes".to_owned(),
        };
        rig.fake.set_unfinished(Some(unfinished("1.2.3")));
        rig.updater.settle();
        assert!(
            rig.fake.reports.lock().expect("reports").is_empty(),
            "this is that version"
        );
        rig.fake.set_unfinished(Some(unfinished("1.3.0")));
        rig.updater.settle();
        assert!(not_installed(&rig).0.contains("stopped before it was done"));
        assert_eq!(rig.fake.unfinished(), None);
        rig.updater.settle();
        assert_eq!(rig.fake.reports.lock().expect("reports").len(), 1);
    }

    #[test]
    fn given_a_disk_that_does_not_take_the_file_when_asked_then_windows_says_what_to_do() {
        let full = io::Error::from(io::ErrorKind::StorageFull);
        let failure = Failure::disk(Some(Platform::Windows), &full);
        assert_eq!((failure.message, failure.advice), (DISK_FULL, Some(DISK_FULL_ADVICE)));
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(Failure::disk(Some(Platform::Windows), &denied).message, NOT_WRITTEN);
        let elsewhere = Failure::disk(Some(Platform::Mac), &full);
        assert_eq!((elsewhere.message, elsewhere.advice), (UNEXPECTED_FAILURE, None));
    }

    #[test]
    fn given_a_disabled_schedule_when_stopped_then_no_thread_is_waiting() {
        let rig = rig(MAC, "preman.app");
        rig.updater.schedule(true);
        rig.updater.schedule(false);
        let generation = *rig.updater.generation.lock().expect("generation");
        assert!(!rig.updater.sleep(generation - 1, Duration::from_secs(60)));
    }
}
