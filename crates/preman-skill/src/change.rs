//! Installing, updating and removing.
//!
//! A folder is never changed in place. The new one is built beside it, the old one is renamed away,
//! the new one is renamed in and only then is the old one deleted, so a failure at any point leaves
//! one whole skill. A process killed between the two renames leaves the old folder under
//! [`Beside::old`], and the next install or removal puts it back first. A folder on its way out is
//! under [`Beside::gone`] instead, because half of a deleted folder must never come back.
//!
//! Every file is written as a new one, in a folder this process just made. So nothing that was there
//! is written over, by whatever spelling the disk takes for the same name, and no link is followed.
//!
//! One process at a time does this to a folder: to a second one, a swap that is under way looks
//! like one that was killed. A look before the lock is taken may meet such a swap, so only its
//! clear answers count; everything else is looked at again under the lock.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use preman_errors::PremanError;

use crate::agent::Place;
use crate::lock::Lock;
use crate::skill::Skill;
use crate::state::{
    Entry, Folder, MANIFEST_FILE, Manifest, State, entry_at, hash_file, inspect, is_absent,
    is_litter, kind_of, read_folder,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// There was no skill there.
    New { kept: Vec<String> },
    /// An older, untouched copy was replaced.
    Updated { from: String, kept: Vec<String> },
    /// `force` replaced what was there.
    Replaced { was: State, kept: Vec<String> },
    /// It was already this build's skill.
    Unchanged,
    /// Nothing was written: a person has to decide first.
    Refused(State),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removed {
    /// `kept`: the files the person added, which are still there.
    Removed {
        kept: Vec<String>,
    },
    NotInstalled,
    Refused(State),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Updated {
    /// An older, untouched copy was replaced.
    Updated { from: String, kept: Vec<String> },
    /// Nothing was written, because this is what is there.
    Left(State),
}

/// What a person agreed to lose.
#[derive(Clone, Copy)]
enum Consent<'a> {
    Nothing,
    Anything,
    /// Only what this describes.
    To(&'a State),
}

impl Consent<'_> {
    fn of(force: bool) -> Self {
        if force { Self::Anything } else { Self::Nothing }
    }

    fn forces(self) -> bool {
        !matches!(self, Self::Nothing)
    }

    /// The answer was about something that is not there any more.
    fn is_stale(self, state: &State) -> bool {
        matches!(self, Self::To(seen) if seen != state)
    }
}

/// Puts `skill` at `place`. `force` replaces a copy the person changed, a folder preman did not
/// write, a later version, and a link (the link itself, never what it points at). It does not
/// override [`State::Blocked`].
pub fn install(skill: &Skill, place: &Place, force: bool) -> Result<Installed, PremanError> {
    install_with(skill, place, Consent::of(force))
}

/// [`install`] with `force`, for a front end that asked first: `seen` is the state its question was
/// about. When another one is there now, it is refused, whatever it is.
pub fn install_over(skill: &Skill, place: &Place, seen: &State) -> Result<Installed, PremanError> {
    install_with(skill, place, Consent::To(seen))
}

fn install_with(
    skill: &Skill,
    place: &Place,
    consent: Consent<'_>,
) -> Result<Installed, PremanError> {
    let beside = Beside::of(place)?;
    if let Ok(state @ State::Blocked { .. }) = inspect(skill, place) {
        return Ok(Installed::Refused(state));
    }
    let _lock = beside.begin(skill)?;
    let state = inspect(skill, place)?;
    if consent.is_stale(&state) {
        return Ok(Installed::Refused(state));
    }
    let force = consent.forces();
    let replace = || beside.replace(skill, Some(skill));
    Ok(match state {
        State::Blocked { .. } => Installed::Refused(state),
        State::NotInstalled => Installed::New { kept: replace()? },
        State::Installed => {
            // The same files, put there by another tool: from here on preman can tell an edit.
            let manifest = read_folder(&place.dir)?.manifest;
            if manifest.is_none_or(|manifest| manifest.files != skill.hashes()) {
                replace()?;
            }
            Installed::Unchanged
        }
        State::Linked { current: true, .. } if !force => Installed::Unchanged,
        State::Older { version } => Installed::Updated {
            from: version,
            kept: replace()?,
        },
        _ if !force => Installed::Refused(state),
        was => Installed::Replaced {
            kept: replace()?,
            was,
        },
    })
}

/// Only updates: replaces [`State::Older`], and finishes what a killed process left. In every other
/// state it writes nothing, so a front end may call it without being asked.
pub fn update(skill: &Skill, place: &Place) -> Result<Updated, PremanError> {
    let beside = Beside::of(place)?;
    match inspect(skill, place) {
        Ok(State::Older { .. }) => {}
        Ok(state @ State::Blocked { .. }) => return Ok(Updated::Left(state)),
        Ok(state) if !beside.unfinished() => return Ok(Updated::Left(state)),
        _ => {}
    }
    let _lock = beside.begin(skill)?;
    Ok(match inspect(skill, place)? {
        State::Older { version } => Updated::Updated {
            from: version,
            kept: beside.replace(skill, Some(skill))?,
        },
        state => Updated::Left(state),
    })
}

/// Takes `skill` away from `place` and leaves the files the person added. `force` also removes
/// changed files, and a link (the link itself).
pub fn remove(skill: &Skill, place: &Place, force: bool) -> Result<Removed, PremanError> {
    remove_with(skill, place, Consent::of(force))
}

/// [`remove`] with `force`, for a front end that asked first, as [`install_over`] is to [`install`].
pub fn remove_over(skill: &Skill, place: &Place, seen: &State) -> Result<Removed, PremanError> {
    remove_with(skill, place, Consent::To(seen))
}

fn remove_with(skill: &Skill, place: &Place, consent: Consent<'_>) -> Result<Removed, PremanError> {
    let beside = Beside::of(place)?;
    match inspect(skill, place) {
        Ok(state @ State::Blocked { .. }) => return Ok(Removed::Refused(state)),
        Ok(State::NotInstalled) if !beside.unfinished() => return Ok(Removed::NotInstalled),
        _ => {}
    }
    let _lock = beside.begin(skill)?;
    let state = inspect(skill, place)?;
    match state {
        State::NotInstalled => Ok(Removed::NotInstalled),
        _ if consent.is_stale(&state) => Ok(Removed::Refused(state)),
        State::Installed | State::Older { .. } | State::Newer { .. } => Ok(Removed::Removed {
            kept: beside.replace(skill, None)?,
        }),
        State::Changed { .. } | State::Foreign { .. } | State::Linked { .. }
            if consent.forces() =>
        {
            Ok(Removed::Removed {
                kept: beside.replace(skill, None)?,
            })
        }
        _ => Ok(Removed::Refused(state)),
    }
}

/// The skill folder and the names used beside it. They start with a dot, so no agent takes one
/// for a skill, and are in the same folder, so a rename never crosses a disk.
struct Beside<'a> {
    dir: &'a Path,
    parent: &'a Path,
    new: PathBuf,
    old: PathBuf,
    gone: PathBuf,
}

impl<'a> Beside<'a> {
    fn of(place: &'a Place) -> Result<Self, PremanError> {
        let dir = place.dir.as_path();
        let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
            return Err(PremanError::new(format!(
                "{} cannot hold a skill",
                dir.display()
            )));
        };
        let name = name.to_string_lossy();
        Ok(Self {
            dir,
            parent,
            new: parent.join(format!(".{name}.preman-new")),
            old: parent.join(format!(".{name}.preman-old")),
            gone: parent.join(format!(".{name}.preman-gone")),
        })
    }

    /// A process was killed in the middle, or is in the middle now.
    fn unfinished(&self) -> bool {
        [&self.new, &self.old, &self.gone]
            .iter()
            .any(|path| fs::symlink_metadata(path).is_ok())
    }

    /// Waits for its turn, and finishes what a killed process left. The folder is this process's
    /// until the lock is dropped.
    fn begin(&self, skill: &Skill) -> Result<Lock, PremanError> {
        let locked = || {
            fs::create_dir_all(self.parent)?;
            Lock::take(self.parent)
        };
        let lock = locked().map_err(|error| self.failed([error.to_string()]))?;
        self.recover(skill)?;
        Ok(lock)
    }

    /// The old folder goes back, unless another one is in place. Then it goes for good, but not with
    /// a file that is nowhere else: the folder in place may be another tool's.
    fn recover(&self, skill: &Skill) -> Result<(), PremanError> {
        self.clear(&self.gone)?;
        self.clear(&self.new)?;
        if kind_of(&self.old)?.is_none() {
            return Ok(());
        }
        let done = if kind_of(self.dir)?.is_none() {
            fs::rename(&self.old, self.dir)
        } else {
            let only_there = self.only_in_old(skill)?;
            if !only_there.is_empty() {
                return Err(self.failed([
                    format!(
                        "{} is from a change that was cut short, and only it has: {}",
                        self.old.display(),
                        only_there.join(", ")
                    ),
                    "move what you need out of it and delete it, then try again".into(),
                ]));
            }
            fs::rename(&self.old, &self.gone)
        };
        done.map_err(|error| self.failed([error.to_string()]))?;
        self.clear(&self.gone)
    }

    /// The files in the saved old folder that preman did not write and the folder in place does not
    /// have as well.
    fn only_in_old(&self, skill: &Skill) -> Result<Vec<String>, PremanError> {
        if !kind_of(&self.old)?.is_some_and(|kind| kind.is_dir()) {
            return Ok(vec!["what it is itself".into()]);
        }
        let folder = read_folder(&self.old)?;
        let shipped = skill.hashes();
        let written = |path: &String, hash: &String| {
            let listed = folder.manifest.as_ref().and_then(|m| m.files.get(path));
            listed == Some(hash) || shipped.get(path) == Some(hash)
        };
        let mut only = Vec::new();
        for (path, entry) in &folder.entries {
            if is_litter(path) || (path == MANIFEST_FILE && folder.manifest.is_some()) {
                continue;
            }
            let (old, new) = (self.old.join(path), self.dir.join(path));
            let same_kind = entry_at(self.dir, path)? == Some(*entry);
            let safe = match entry {
                Entry::File => {
                    let hash = hash_file(&old)?;
                    written(path, &hash) || same_kind && hash_file(&new)? == hash
                }
                Entry::Link => same_kind && fs::read_link(old).ok() == fs::read_link(new).ok(),
                Entry::Other => false,
            };
            if !safe {
                only.push(path.clone());
            }
        }
        Ok(only)
    }

    fn clear(&self, path: &Path) -> Result<(), PremanError> {
        delete(path)
            .map_err(|error| self.failed([format!("cannot delete {}: {error}", path.display())]))
    }

    /// Swaps the folder for one that holds `next` and the files the person added, or for nothing
    /// when that would be empty. Returns the files that were kept.
    fn replace(&self, skill: &Skill, next: Option<&Skill>) -> Result<Vec<String>, PremanError> {
        let kind = kind_of(self.dir)?;
        let current = match kind {
            Some(kind) if kind.is_dir() => Some(read_folder(self.dir)?),
            _ => None,
        };
        let swapped = self
            .build(skill, next, current.as_ref())
            .map_err(|error| self.failed([error.to_string()]))
            .and_then(|kept| {
                self.swap(kind.is_some(), next.is_some() || !kept.is_empty())?;
                Ok(kept)
            });
        if swapped.is_err() {
            // The failure is already the news; what is left has a dot name no agent reads.
            let _ = delete(&self.new);
        }
        swapped
    }

    /// Fills the new folder. What preman writes comes first, so that a file of the current folder
    /// whose name is then taken is known for what it is: that same file, spelled another way. The
    /// person's own file is only there when `force` was given, because [`inspect`] names it.
    fn build(
        &self,
        skill: &Skill,
        next: Option<&Skill>,
        current: Option<&Folder>,
    ) -> io::Result<Vec<String>> {
        fs::create_dir(&self.new)?;
        if let Some(next) = next {
            for (path, text) in next.files() {
                write_new(&self.target(path)?, text)?;
            }
            let manifest = Manifest {
                version: next.version.clone(),
                files: next.hashes(),
            };
            let text = serde_json::to_string_pretty(&manifest)?;
            write_new(&self.new.join(MANIFEST_FILE), &format!("{text}\n"))?;
        }
        let Some(current) = current else {
            return Ok(Vec::new());
        };

        // A name that goes is held by an empty file meanwhile, for the same reason.
        let mut held = Vec::new();
        for path in current.managed(skill) {
            let respelled = !current.entries.contains_key(&path)
                && entry_at(self.dir, &path).is_ok_and(|entry| entry.is_some());
            if respelled {
                let target = self.target(&path)?;
                if fs::symlink_metadata(&target).is_err() {
                    write_new(&target, "")?;
                    held.push(target);
                }
            }
        }
        let mut kept = Vec::new();
        for path in current.added(skill) {
            let target = self.target(&path)?;
            if fs::symlink_metadata(&target).is_ok() {
                continue;
            }
            match current.entries.get(&path) {
                Some(Entry::Link) => copy_link(&self.dir.join(&path), &target)?,
                Some(Entry::File) => drop(fs::copy(self.dir.join(&path), target)?),
                _ => {
                    return Err(io::Error::other(format!(
                        "{path} is not a file preman can keep"
                    )));
                }
            }
            kept.push(path);
        }
        for file in held {
            fs::remove_file(&file)?;
            // A folder made for it goes too; one that holds anything else does not.
            for folder in file.ancestors().skip(1).take_while(|dir| *dir != self.new) {
                if fs::remove_dir(folder).is_err() {
                    break;
                }
            }
        }
        Ok(kept)
    }

    /// Where `path` goes in the new folder, its own folder made and none of it a link.
    fn target(&self, path: &str) -> io::Result<PathBuf> {
        let target = self.new.join(path);
        let mut folders: Vec<&Path> = target
            .ancestors()
            .skip(1)
            .take_while(|dir| *dir != self.new)
            .collect();
        while let Some(folder) = folders.pop() {
            match fs::create_dir(folder) {
                Err(_) if fs::symlink_metadata(folder).is_ok_and(|found| found.is_dir()) => {}
                made => made?,
            }
        }
        Ok(target)
    }

    fn swap(&self, present: bool, keep_new: bool) -> Result<(), PremanError> {
        let failed = |error: io::Error| self.failed([error.to_string()]);
        if !keep_new {
            fs::remove_dir(&self.new).map_err(failed)?;
            fs::rename(self.dir, &self.gone).map_err(failed)?;
        } else {
            if present {
                fs::rename(self.dir, &self.old).map_err(failed)?;
            }
            if let Err(error) = fs::rename(&self.new, self.dir) {
                if present && fs::rename(&self.old, self.dir).is_err() {
                    return Err(self.cannot_change().with_details([
                        error.to_string(),
                        format!("what was in it is in {} now", self.old.display()),
                        "the next install puts it back".into(),
                    ]));
                }
                return Err(failed(error));
            }
            let _ = fs::rename(&self.old, &self.gone);
        }
        // A leftover is hidden, and the next run deletes it.
        let _ = delete(&self.gone);
        Ok(())
    }

    fn cannot_change(&self) -> PremanError {
        PremanError::new(format!("cannot change {}", self.dir.display()))
    }

    /// An error that came before anything in the folder was touched, or after it was put back.
    fn failed<const N: usize>(&self, why: [String; N]) -> PremanError {
        let unchanged = "nothing in it was changed".to_owned();
        self.cannot_change()
            .with_details(why.into_iter().chain([unchanged]))
    }
}

/// Writes a file that must not be there yet, not even as a link that leads nowhere.
fn write_new(file: &Path, text: &str) -> io::Result<()> {
    File::create_new(file)?.write_all(text.as_bytes())
}

/// Deletes a folder, a file or a link; a link's target is not touched. An absent path is fine.
fn delete(path: &Path) -> io::Result<()> {
    let kind = match fs::symlink_metadata(path) {
        Ok(found) => found.file_type(),
        Err(error) if is_absent(&error) => return Ok(()),
        Err(error) => return Err(error),
    };
    if kind.is_dir() {
        fs::remove_dir_all(path).or_else(|_| {
            open_folders(path)?;
            fs::remove_dir_all(path)
        })
    } else {
        // Windows removes a link to a folder as a folder.
        fs::remove_file(path).or_else(|error| fs::remove_dir(path).map_err(|_| error))
    }
}

/// A read-only folder keeps its files from being deleted. It is a copy preman is done with.
#[cfg(unix)]
fn open_folders(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    const OWNER_ALL: u32 = 0o700;
    let mode = fs::symlink_metadata(dir)?.permissions().mode();
    fs::set_permissions(dir, fs::Permissions::from_mode(mode | OWNER_ALL))?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            open_folders(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn open_folders(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(from)?, to)
}

#[cfg(windows)]
fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    if from.is_dir() {
        std::os::windows::fs::symlink_dir(target, to)
    } else {
        std::os::windows::fs::symlink_file(target, to)
    }
}
