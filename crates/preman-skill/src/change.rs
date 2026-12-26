//! Installing, updating and removing.
//!
//! A folder is never changed in place. The new one is built beside it, the old one is renamed away,
//! the new one is renamed in and only then is the old one deleted, so a failure at any point leaves
//! one whole skill. A process killed between the two renames leaves the old folder under
//! [`Beside::old`], and the next install or removal puts it back first. A folder on its way out is
//! under [`Beside::gone`] instead, because half of a deleted folder must never come back.
//!
//! One process at a time does this to a folder: to a second one, a swap that is under way looks
//! like one that was killed. A look before the lock is taken may meet such a swap, so only its
//! clear answers count; everything else is looked at again under the lock.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use preman_errors::PremanError;

use crate::agent::Place;
use crate::lock::Lock;
use crate::skill::Skill;
use crate::state::{
    Entry, Folder, MANIFEST_FILE, Manifest, State, inspect, is_absent, kind_of, read_folder,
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

/// Puts `skill` at `place`. `force` replaces a copy the person changed, a folder preman did not
/// write, a later version, and a link (the link itself, never what it points at). It does not
/// override [`State::Blocked`].
pub fn install(skill: &Skill, place: &Place, force: bool) -> Result<Installed, PremanError> {
    let beside = Beside::of(place)?;
    if let Ok(state @ State::Blocked { .. }) = inspect(skill, place) {
        return Ok(Installed::Refused(state));
    }
    let _lock = beside.begin()?;
    let state = inspect(skill, place)?;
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
    let _lock = beside.begin()?;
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
    let beside = Beside::of(place)?;
    match inspect(skill, place) {
        Ok(state @ State::Blocked { .. }) => return Ok(Removed::Refused(state)),
        Ok(State::NotInstalled) if !beside.unfinished() => return Ok(Removed::NotInstalled),
        _ => {}
    }
    let _lock = beside.begin()?;
    let state = inspect(skill, place)?;
    match state {
        State::NotInstalled => Ok(Removed::NotInstalled),
        State::Installed | State::Older { .. } | State::Newer { .. } => Ok(Removed::Removed {
            kept: beside.replace(skill, None)?,
        }),
        State::Changed { .. } | State::Foreign { .. } | State::Linked { .. } if force => {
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
    fn begin(&self) -> Result<Lock, PremanError> {
        let begun = || {
            fs::create_dir_all(self.parent)?;
            let lock = Lock::take(self.parent)?;
            self.recover()?;
            Ok(lock)
        };
        begun().map_err(|error| self.failed(&error))
    }

    /// The old folder goes back, unless a new one is in place.
    fn recover(&self) -> io::Result<()> {
        delete(&self.gone)?;
        delete(&self.new)?;
        if fs::symlink_metadata(self.dir).is_ok() {
            return delete(&self.old);
        }
        match fs::rename(&self.old, self.dir) {
            Err(error) if is_absent(&error) => Ok(()),
            done => done,
        }
    }

    /// Swaps the folder for one that holds `next` and the files the person added, or for nothing
    /// when that would be empty. Returns the files that were kept.
    fn replace(&self, skill: &Skill, next: Option<&Skill>) -> Result<Vec<String>, PremanError> {
        let kind = kind_of(self.dir)?;
        let current = match kind {
            Some(kind) if kind.is_dir() => Some(read_folder(self.dir)?),
            _ => None,
        };
        let kept = current
            .as_ref()
            .map(|folder| folder.added(skill))
            .unwrap_or_default();
        let swapped = self
            .build(next, current.as_ref(), &kept)
            .and_then(|()| self.swap(kind.is_some(), next.is_some() || !kept.is_empty()));
        if swapped.is_err() {
            // The failure is already the news; what is left has a dot name no agent reads.
            let _ = delete(&self.new);
        }
        swapped.map_err(|error| self.failed(&error))?;
        Ok(kept)
    }

    fn build(
        &self,
        next: Option<&Skill>,
        current: Option<&Folder>,
        kept: &[String],
    ) -> io::Result<()> {
        fs::create_dir(&self.new)?;
        for path in kept {
            let target = self.target(path)?;
            match current.and_then(|folder| folder.entries.get(path)) {
                Some(Entry::Link) => copy_link(&self.dir.join(path), &target)?,
                Some(Entry::File) => {
                    fs::copy(self.dir.join(path), target)?;
                }
                _ => {
                    return Err(io::Error::other(format!(
                        "{path} is not a file preman can keep"
                    )));
                }
            }
        }
        let Some(next) = next else { return Ok(()) };
        for (path, text) in next.files() {
            fs::write(self.target(path)?, text)?;
        }
        let manifest = Manifest {
            version: next.version.clone(),
            files: next.hashes(),
        };
        let mut text = serde_json::to_string_pretty(&manifest)?;
        text.push('\n');
        fs::write(self.new.join(MANIFEST_FILE), text)
    }

    /// Where `path` goes in the new folder, its own folder made.
    fn target(&self, path: &str) -> io::Result<PathBuf> {
        let target = self.new.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        Ok(target)
    }

    fn swap(&self, present: bool, keep_new: bool) -> io::Result<()> {
        if !keep_new {
            fs::remove_dir(&self.new)?;
            fs::rename(self.dir, &self.gone)?;
            // A leftover is hidden, and the next run deletes it.
            let _ = delete(&self.gone);
            return Ok(());
        }
        if present {
            fs::rename(self.dir, &self.old)?;
        }
        if let Err(error) = fs::rename(&self.new, self.dir) {
            if present && fs::rename(&self.old, self.dir).is_err() {
                return Err(io::Error::other(format!(
                    "{error}; the skill is in {} until the next install",
                    self.old.display()
                )));
            }
            return Err(error);
        }
        let _ = delete(&self.old);
        Ok(())
    }

    fn failed(&self, error: &io::Error) -> PremanError {
        PremanError::new(format!("cannot change {}", self.dir.display()))
            .with_details([error.to_string(), "nothing in it was changed".into()])
    }
}

/// Deletes a folder, a file or a link; a link's target is not touched. An absent path is fine.
fn delete(path: &Path) -> io::Result<()> {
    let kind = match fs::symlink_metadata(path) {
        Ok(found) => found.file_type(),
        Err(error) if is_absent(&error) => return Ok(()),
        Err(error) => return Err(error),
    };
    if kind.is_dir() {
        fs::remove_dir_all(path)
    } else {
        // Windows removes a link to a folder as a folder.
        fs::remove_file(path).or_else(|error| fs::remove_dir(path).map_err(|_| error))
    }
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
