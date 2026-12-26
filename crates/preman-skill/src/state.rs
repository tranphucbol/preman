//! What is at an agent's skill folder now.
//!
//! Whether a file of the skill is there is asked of the disk, path by path, and never of a list of
//! names: to many disks `skill.md` is `SKILL.md`, and the two spellings differ in a list.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, FileType};
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

use preman_errors::PremanError;
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::agent::Place;
use crate::skill::{Skill, hash};

/// What preman wrote, kept beside the skill: without it an edit and an older version look the same.
pub const MANIFEST_FILE: &str = ".preman-skill.json";

/// What a file manager drops into a folder; nobody's work.
const LITTER: [&str; 3] = [".DS_Store", "Thumbs.db", "desktop.ini"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    NotInstalled,
    /// Holds exactly this build's skill.
    Installed,
    /// Untouched, from another build of this version or an earlier one.
    Older {
        version: String,
    },
    /// Untouched, from a later preman.
    Newer {
        version: String,
    },
    /// Written by preman, then `files` were edited, deleted, or added where this build's skill has
    /// a file of its own.
    Changed {
        version: String,
        files: Vec<String>,
        /// This build's skill is another one than the copy started from, and not an earlier one:
        /// without that, there is nothing to offer the person who changed it.
        update: bool,
    },
    /// preman did not write the folder, and `files` in it are not the skill's. The manifest is one
    /// of them when something else is in its place.
    Foreign {
        files: Vec<String>,
    },
    /// The skill folder is a symlink. `current`: what it points at is this build's skill.
    Linked {
        to: PathBuf,
        current: bool,
    },
    /// `path` is in the way, and only a person can say what it is for.
    Blocked {
        path: PathBuf,
        why: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub version: String,
    pub files: BTreeMap<String, String>,
}

/// What a folder holds, read once.
pub(crate) struct Folder {
    pub manifest: Option<Manifest>,
    /// Every file and symlink, by its `/` path as the disk lists it.
    pub entries: BTreeMap<String, Entry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entry {
    File,
    Link,
    Other,
}

impl From<FileType> for Entry {
    fn from(kind: FileType) -> Self {
        if kind.is_symlink() {
            Self::Link
        } else if kind.is_file() {
            Self::File
        } else {
            Self::Other
        }
    }
}

impl Folder {
    /// The files that are preman's to replace or delete.
    pub fn managed(&self, skill: &Skill) -> BTreeSet<String> {
        let mut managed: BTreeSet<String> = skill.files().keys().cloned().collect();
        if let Some(manifest) = &self.manifest {
            managed.extend(manifest.files.keys().cloned());
        }
        managed.insert(MANIFEST_FILE.to_owned());
        managed
    }

    /// The files that are not preman's by name. One may still be a file of preman's under another
    /// spelling, which only the disk can say.
    pub fn added(&self, skill: &Skill) -> Vec<String> {
        let managed = self.managed(skill);
        self.entries
            .keys()
            .filter(|path| !managed.contains(*path) && !is_litter(path))
            .cloned()
            .collect()
    }
}

pub(crate) fn is_litter(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    LITTER.contains(&name)
}

/// Reads `place` and compares it with `skill`. Writes nothing.
pub fn inspect(skill: &Skill, place: &Place) -> Result<State, PremanError> {
    if let Some(blocked) = blocked_above(place)? {
        return Ok(blocked);
    }
    match kind_of(&place.dir)? {
        None => Ok(State::NotInstalled),
        Some(kind) if kind.is_symlink() => Ok(State::Linked {
            to: fs::read_link(&place.dir).map_err(|error| cannot_read(&place.dir, &error))?,
            current: holds(skill, &place.dir),
        }),
        Some(kind) if kind.is_dir() => inspect_folder(skill, &place.dir),
        Some(_) => Ok(State::Blocked {
            path: place.dir.clone(),
            why: "it is a file, and the skill is a folder".into(),
        }),
    }
}

/// Whether every file of the skill is behind a link. Only those are read: the rest may be large, or
/// closed to preman, and is nobody's question.
fn holds(skill: &Skill, dir: &Path) -> bool {
    skill.hashes().iter().all(|(path, expected)| {
        matches!(entry_at(dir, path), Ok(Some(Entry::File)))
            && hash_file(&dir.join(path)).is_ok_and(|found| found == *expected)
    })
}

fn inspect_folder(skill: &Skill, dir: &Path) -> Result<State, PremanError> {
    if let Some(blocked) = blocked_inside(skill, dir)? {
        return Ok(blocked);
    }
    let folder = read_folder(dir)?;
    let shipped = skill.hashes();
    // By path, what is there: a file's hash, or `None` for a link and the like.
    let mut on_disk = BTreeMap::new();
    for path in folder.managed(skill) {
        let found = match entry_at(dir, &path)? {
            None => continue,
            Some(Entry::File) => Some(hash_file(&dir.join(&path))?),
            Some(Entry::Link | Entry::Other) => None,
        };
        on_disk.insert(path, found);
    }
    let holds = |path: &String, expected: Option<&String>| {
        expected.is_some() && on_disk.get(path).and_then(Option::as_ref) == expected
    };
    let differs = |path: &String, expected: &String| !holds(path, Some(expected));
    let present = |path: &String| on_disk.contains_key(path);
    // In the way of a file this build ships, and not what it ships.
    let in_the_way = |path: &String| present(path) && differs(path, &shipped[path]);

    let Some(manifest) = &folder.manifest else {
        let manifest = MANIFEST_FILE.to_owned();
        let files: Vec<String> = shipped
            .keys()
            .filter(|path| in_the_way(path))
            .chain(Some(&manifest).filter(|path| present(path)))
            .cloned()
            .collect();
        return Ok(if !files.is_empty() {
            State::Foreign { files }
        } else if shipped.keys().all(present) {
            State::Installed
        } else {
            State::NotInstalled
        });
    };
    let matches_shipped = |path: &String| holds(path, shipped.get(path));
    let left_over = |path: &String| !shipped.contains_key(path) && present(path);
    if shipped.keys().all(matches_shipped) && !manifest.files.keys().any(left_over) {
        return Ok(State::Installed);
    }
    let mut files: Vec<String> = manifest
        .files
        .iter()
        .filter(|(path, hash)| differs(path, hash) && !matches_shipped(path))
        // One the person deleted and this build no longer ships: both agree it goes.
        .filter(|(path, _)| shipped.contains_key(*path) || present(path))
        .map(|(path, _)| path.clone())
        .chain(
            shipped
                .keys()
                .filter(|path| !manifest.files.contains_key(*path) && in_the_way(path))
                .cloned(),
        )
        .collect();
    files.sort();
    let version = manifest.version.clone();
    Ok(if !files.is_empty() {
        State::Changed {
            update: manifest.files != shipped && !is_later(&version, &skill.version),
            version,
            files,
        }
    } else if is_later(&version, &skill.version) {
        State::Newer { version }
    } else {
        State::Older { version }
    })
}

fn is_later(version: &str, than: &str) -> bool {
    match (Version::parse(version), Version::parse(than)) {
        (Ok(version), Ok(than)) => version > than,
        _ => false,
    }
}

/// What stops a write before the skill folder is reached.
fn blocked_above(place: &Place) -> Result<Option<State>, PremanError> {
    for dir in place.dir.ancestors().skip(1) {
        match fs::metadata(dir) {
            Ok(found) if !found.is_dir() => {
                return Ok(Some(State::Blocked {
                    path: dir.to_path_buf(),
                    why: "it is a file, and the skill needs a folder there".into(),
                }));
            }
            Ok(_) => return Ok(outside(place, dir)),
            // A link that leads nowhere: making the folder would write wherever it points.
            Err(_) if kind_of(dir)?.is_some_and(|kind| kind.is_symlink()) => {
                return Ok(Some(State::Blocked {
                    path: dir.to_path_buf(),
                    why: "it is a link that leads nowhere".into(),
                }));
            }
            Err(error) if is_absent(&error) => {}
            Err(error) => return Err(cannot_read(dir, &error)),
        }
    }
    Ok(None)
}

/// A repository can carry a link that leads out of it; a project's skill is never written there.
/// `dir` exists. In the home folder a linked `skills` is the person's own, and is followed.
fn outside(place: &Place, dir: &Path) -> Option<State> {
    let root = place.within.as_ref()?;
    let (real, root) = (fs::canonicalize(dir).ok()?, fs::canonicalize(root).ok()?);
    (!real.starts_with(&root)).then(|| State::Blocked {
        path: dir.to_path_buf(),
        why: format!("it leads out of the repository, to {}", real.display()),
    })
}

/// A folder where a skill file goes, or a file or a link where its folder goes.
fn blocked_inside(skill: &Skill, dir: &Path) -> Result<Option<State>, PremanError> {
    for path in skill
        .files()
        .keys()
        .map(String::as_str)
        .chain([MANIFEST_FILE])
    {
        let file = dir.join(path);
        if kind_of(&file)?.is_some_and(|kind| kind.is_dir()) {
            return Ok(Some(State::Blocked {
                path: file,
                why: "it is a folder, and the skill has a file there".into(),
            }));
        }
        let mut parent = file.parent();
        while let Some(folder) = parent.filter(|folder| *folder != dir) {
            if kind_of(folder)?.is_some_and(|kind| !kind.is_dir()) {
                return Ok(Some(State::Blocked {
                    path: folder.to_path_buf(),
                    why: "it is not a folder, and the skill has files in it".into(),
                }));
            }
            parent = folder.parent();
        }
    }
    Ok(None)
}

pub(crate) fn read_folder(dir: &Path) -> Result<Folder, PremanError> {
    let mut entries = BTreeMap::new();
    collect(dir, "", &mut entries)?;
    let manifest = match entry_at(dir, MANIFEST_FILE)? {
        Some(Entry::File) => {
            let file = dir.join(MANIFEST_FILE);
            read_manifest(&fs::read(&file).map_err(|error| cannot_read(&file, &error))?)
        }
        _ => None,
    };
    Ok(Folder { manifest, entries })
}

fn collect(
    dir: &Path,
    prefix: &str,
    entries: &mut BTreeMap<String, Entry>,
) -> Result<(), PremanError> {
    let failed = |error: io::Error| cannot_read(dir, &error);
    for entry in fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let path = format!("{prefix}{}", entry.file_name().to_string_lossy());
        let kind = entry.file_type().map_err(failed)?;
        if kind.is_dir() {
            collect(&entry.path(), &format!("{path}/"), entries)?;
        } else {
            entries.insert(path, kind.into());
        }
    }
    Ok(())
}

/// A manifest that does not parse, or names a file outside its folder, is none, but some other file
/// in its place.
fn read_manifest(bytes: &[u8]) -> Option<Manifest> {
    let manifest: Manifest = serde_json::from_slice(bytes).ok()?;
    let inside = |path: &String| {
        !path.is_empty()
            && !path.contains(['\\', ':'])
            && Path::new(path)
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
    };
    manifest.files.keys().all(inside).then_some(manifest)
}

pub(crate) fn hash_file(file: &Path) -> Result<String, PremanError> {
    Ok(hash(
        &fs::read(file).map_err(|error| cannot_read(file, &error))?,
    ))
}

/// What the disk has at `path` in `dir`, under whatever spelling. No link is followed on the way,
/// and a folder is not a file of anybody's.
pub(crate) fn entry_at(dir: &Path, path: &str) -> Result<Option<Entry>, PremanError> {
    let file = dir.join(path);
    for folder in file.ancestors().skip(1).take_while(|folder| *folder != dir) {
        if !kind_of(folder)?.is_some_and(|kind| kind.is_dir()) {
            return Ok(None);
        }
    }
    Ok(kind_of(&file)?
        .filter(|kind| !kind.is_dir())
        .map(Entry::from))
}

/// What is at `path` itself, a link not followed.
pub(crate) fn kind_of(path: &Path) -> Result<Option<FileType>, PremanError> {
    match fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found.file_type())),
        Err(error) if is_absent(&error) => Ok(None),
        Err(error) => Err(cannot_read(path, &error)),
    }
}

pub(crate) fn is_absent(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

fn cannot_read(path: &Path, error: &io::Error) -> PremanError {
    PremanError::new(format!("cannot read {}", path.display())).with_details([error.to_string()])
}
