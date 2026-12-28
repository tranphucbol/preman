//! `api/git.ts`: what git says about the workspace's files, for the sidebar's status marks.
//!
//! Git obeys the config in the workspace's own `.git` folder, and a config can name programs to
//! run. A workspace can come from a stranger, so nothing it names may run (record 145): the config
//! is read first, which runs nothing, and `git status` is then told to use the user's own values.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const NOT_A_REPOSITORY: &str = "not a git repository";
const STATUS_FAILED: &str = "git status failed";
/// For a whole read. Git compares every touched file again each time, because the index is not
/// written, and tens of thousands take longer than a few seconds.
const READ_LIMIT: Duration = Duration::from_secs(30);
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(5);
const DETACHED: &str = "HEAD (no branch)";

const CONFIG_UNREADABLE: &str =
    "git's configuration could not be read (git 2.26 or newer is needed)";
const SUBMODULES_UNREAD: &str =
    "git took too long, so a submodule with uncommitted changes can have no mark";
const FILTER_NAME_REFUSED: &str =
    "the repository's configuration names a filter git cannot be told to skip";
/// Every call. The index is never written, so no hook on it runs. An object that is missing is
/// never fetched, because the remote can name the program that answers: git before 2.45 does not
/// know the first variable for it, and is stopped by the second, which allows no protocol.
const GIT_ENV: [(&str, &str); 3] = [
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_ALLOW_PROTOCOL", "none"),
];
/// A plain folder that is laid out as a git folder is no repository. This is the one a clone can
/// bring, because git never adds a `.git` folder to a commit but does add this.
const NO_BARE_REPOSITORY: &str = "safe.bareRepository=explicit";
/// For a call that reads the index and is not the status: git asks the file monitor there too. A
/// call that lists the config must not have it, or it would read back as the user's own value.
const NO_FSMONITOR: &str = "core.fsmonitor=false";
const FSMONITOR: &str = "core.fsmonitor";
const OFF: &str = "false";
const GIT_FALSE: [&str; 5] = ["false", "no", "off", "0", ""];
/// What `git lfs install --local` writes. Git LFS is the user's own program, so these may run.
const LFS_COMMANDS: [&str; 4] = [
    "git-lfs clean -- %f",
    "git-lfs clean %f",
    "git-lfs filter-process",
    "git-lfs filter-process --skip",
];
/// Git LFS itself runs the commands these keys name. It reads `git config --list` line by line, so
/// one can hide after a line break in any other value.
const LFS_EXTENSION: &str = "lfs.extension.";
const SUBMODULE_MODE: &str = "160000 ";
const SUBMODULES_AT_ONCE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GitFileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

/// `GitStatus`: paths are relative to the workspace root, with `/` separators.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatus {
    pub repository: bool,
    pub branch: Option<String>,
    pub files: BTreeMap<String, GitFileStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl GitStatus {
    fn failed(repository: bool, warning: &str) -> GitStatus {
        GitStatus {
            repository,
            branch: None,
            files: BTreeMap::new(),
            warning: Some(warning.into()),
        }
    }
}

/// The user's git, found once per read.
#[derive(Clone)]
struct Git {
    program: PathBuf,
    /// `PATH` without its relative entries, which would name files in the workspace: git runs its
    /// own programs from the repository's folder.
    path: OsString,
    deadline: Instant,
    /// Reads a submodule: only its own `.git`, never a repository above it, as git itself does.
    submodule: bool,
}

#[cfg(unix)]
fn is_program(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(file: &Path) -> bool {
    file.is_file()
}

impl Git {
    fn find(limit: Duration) -> Option<Git> {
        let entries: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH")?)
            .filter(|entry| entry.is_absolute())
            .collect();
        let name = format!("git{}", std::env::consts::EXE_SUFFIX);
        Some(Git {
            program: entries
                .iter()
                .map(|entry| entry.join(&name))
                .find(|file| is_program(file))?,
            path: std::env::join_paths(&entries).ok()?,
            deadline: Instant::now() + limit,
            submodule: false,
        })
    }

    /// `execFileSync("git", args, { timeout, maxBuffer })`: stdout, or `None` on any failure.
    fn run(&self, root: &str, args: &[&str]) -> Option<Vec<u8>> {
        let mut command = Command::new(&self.program);
        command
            .env("PATH", &self.path)
            .envs(GIT_ENV)
            .args(["-C", root, "-c", NO_BARE_REPOSITORY]);
        if self.submodule {
            command.arg("--git-dir=.git");
        }
        output(command.args(args), self.deadline)
    }

    fn is_late(&self) -> bool {
        Instant::now() >= self.deadline
    }
}

/// The one place a process starts.
fn output(command: &mut Command, deadline: Instant) -> Option<Vec<u8>> {
    if Instant::now() >= deadline {
        return None;
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        stdout
            .by_ref()
            .take(MAX_OUTPUT as u64 + 1)
            .read_to_end(&mut out)
            .map(|_| out)
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let out = reader.join().ok()?.ok()?;
    (status.success() && out.len() <= MAX_OUTPUT).then_some(out)
}

/// One entry of git's config. `own` is the user's: from the system, their home or their
/// environment, and not from the repository.
struct Setting {
    own: bool,
    key: String,
    value: String,
}

/// `git config --list --show-scope -z`: `None` for anything that does not read as that.
fn parse_settings(out: &[u8]) -> Option<Vec<Setting>> {
    let mut fields = out.split(|byte| *byte == 0);
    let mut settings = Vec::new();
    while let Some(scope) = fields.next() {
        if scope.is_empty() {
            return fields.next().is_none().then_some(settings);
        }
        let own = match scope {
            b"system" | b"global" | b"command" => true,
            // Apple's git calls the config inside its own folder "unknown". Nothing says that name
            // is only for that, so it gets the repository's trust and not the user's.
            b"local" | b"worktree" | b"submodule" | b"unknown" => false,
            _ => return None,
        };
        let entry = String::from_utf8_lossy(fields.next()?).into_owned();
        // A key alone, with no `=` in the file, is git's short form of `true`.
        let (key, value) = entry.split_once('\n').unwrap_or((&entry, "true"));
        settings.push(Setting {
            own,
            key: key.to_string(),
            value: value.to_string(),
        });
    }
    None
}

/// The last value of a key, the one that counts, and the last of the user's own.
#[derive(Default)]
struct Chosen<'a> {
    own: Option<&'a str>,
    repository: Option<&'a str>,
}

impl<'a> Chosen<'a> {
    fn take(&mut self, setting: &'a Setting) {
        if setting.own {
            self.own = Some(&setting.value);
            self.repository = None;
        } else {
            self.repository = Some(&setting.value);
        }
    }

    fn is_foreign(&self) -> bool {
        self.repository
            .is_some_and(|value| !value.is_empty() && !LFS_COMMANDS.contains(&value))
    }
}

#[derive(Default)]
struct Filter<'a> {
    clean: Chosen<'a>,
    process: Chosen<'a>,
}

/// What `git status` is told in place of the repository's config, as `-c` values.
struct Overrides {
    values: Vec<String>,
    /// Why a mark can be wrong, when a filter does not run at all.
    warning: Option<String>,
}

/// `None` when a filter cannot be named on git's command line, so nothing would stop it.
fn overrides(settings: &[Setting]) -> Option<Overrides> {
    let mut monitor = Chosen::default();
    let mut filters: BTreeMap<&str, Filter> = BTreeMap::new();
    for setting in settings {
        if setting.key == FSMONITOR {
            monitor.take(setting);
        }
        if let Some((name, field)) = setting
            .key
            .strip_prefix("filter.")
            .and_then(|rest| rest.rsplit_once('.'))
        {
            match field {
                "clean" => filters.entry(name).or_default().clean.take(setting),
                "process" => filters.entry(name).or_default().process.take(setting),
                _ => {}
            }
        }
    }
    let off = monitor
        .repository
        .is_some_and(|value| GIT_FALSE.contains(&value.to_ascii_lowercase().as_str()));
    let monitor = monitor.own.filter(|_| !off).unwrap_or(OFF);
    let mut values = vec![format!("{FSMONITOR}={monitor}")];
    let mut skipped = Vec::new();
    let extended = settings.iter().any(|setting| {
        !setting.own
            && (setting.key.contains(LFS_EXTENSION) || setting.value.contains(LFS_EXTENSION))
    });
    for (name, filter) in filters {
        if !extended && !filter.clean.is_foreign() && !filter.process.is_foreign() {
            continue;
        }
        // `-c` ends the key at the first `=`, and a name that is not UTF-8 was changed when read.
        if name.contains(['=', char::REPLACEMENT_CHARACTER]) {
            return None;
        }
        let own = |chosen: &Chosen| chosen.own.filter(|_| !extended).unwrap_or("").to_string();
        let (clean, process) = (own(&filter.clean), own(&filter.process));
        if clean.is_empty() && process.is_empty() {
            skipped.push(name.to_string());
        }
        values.push(format!("filter.{name}.clean={clean}"));
        // An empty `process` still wins over `clean`, so it is set only to replace one.
        if filter.process.own.is_some() || filter.process.repository.is_some() {
            values.push(format!("filter.{name}.process={process}"));
        }
        // A filter that is required and does not run ends the whole status.
        values.push(format!("filter.{name}.required={OFF}"));
    }
    Some(Overrides {
        values,
        warning: skipped_warning(&skipped, extended),
    })
}

fn skipped_warning(skipped: &[String], extended: bool) -> Option<String> {
    if skipped.is_empty() {
        return None;
    }
    let names: Vec<String> = skipped.iter().map(|name| format!("\"{name}\"")).collect();
    let names = names.join(", ");
    let why = if extended {
        format!(
            "the repository's own configuration gives Git LFS commands to run, so preman runs no filters here ({names})"
        )
    } else {
        format!(
            "preman does not run the filters the repository's own configuration names ({names})"
        )
    };
    Some(format!(
        "{why}, and a file they apply to can be marked as modified when it is not"
    ))
}

/// Which changes inside a submodule git was told not to show.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ignore {
    None,
    Untracked,
    Dirty,
    All,
}

impl Ignore {
    fn from(value: &str) -> Ignore {
        match value {
            "untracked" => Ignore::Untracked,
            "dirty" => Ignore::Dirty,
            "all" => Ignore::All,
            _ => Ignore::None,
        }
    }
}

struct Submodule {
    /// Relative to the workspace root.
    path: String,
    ignore: Ignore,
}

fn last<'a>(settings: &'a [Setting], key: &str) -> Option<&'a str> {
    settings
        .iter()
        .rev()
        .find(|setting| setting.key == key)
        .map(|setting| setting.value.as_str())
}

/// Where a folder is in its work tree.
#[derive(Default)]
struct Place {
    /// From the top to the folder, with a `/` at the end; empty at the top.
    prefix: String,
    /// From the folder to the top, as `../`.
    up: String,
}

impl Place {
    fn of(git: &Git, root: &str) -> Option<Place> {
        let out = git.run(root, &["rev-parse", "--show-prefix", "--show-cdup"])?;
        let out = String::from_utf8_lossy(&out);
        let lines = out.trim_end_matches(['\r', '\n']);
        let (prefix, up) = lines.rsplit_once('\n').unwrap_or((lines, ""));
        Some(Place {
            prefix: prefix.trim_end_matches('\r').to_string(),
            up: up.to_string(),
        })
    }
}

/// The submodules under the workspace root, from the index.
fn submodules(git: &Git, root: &str, place: &Place, settings: &[Setting]) -> Vec<Submodule> {
    let listed = git
        .run(root, &["-c", NO_FSMONITOR, "ls-files", "--stage", "-z"])
        .unwrap_or_default();
    let listed = String::from_utf8_lossy(&listed);
    let paths: Vec<&str> = listed
        .split('\0')
        .filter(|entry| entry.starts_with(SUBMODULE_MODE))
        .filter_map(|entry| Some(entry.split_once('\t')?.1))
        .collect();
    if paths.is_empty() {
        return Vec::new();
    }
    let file = format!("{}.gitmodules", place.up);
    let modules = git
        .run(
            root,
            &["config", "--list", "--show-scope", "-z", "-f", &file],
        )
        .and_then(|out| parse_settings(&out))
        .unwrap_or_default();
    paths
        .into_iter()
        .map(|path| {
            let whole = format!("{}{path}", place.prefix);
            let ignore = modules
                .iter()
                .filter(|setting| setting.value == whole)
                .find_map(|setting| setting.key.strip_suffix(".path"))
                .and_then(|name| {
                    let key = format!("{name}.ignore");
                    last(settings, &key).or_else(|| last(&modules, &key))
                })
                .or_else(|| last(settings, "diff.ignoresubmodules"));
            Submodule {
                path: path.to_string(),
                ignore: ignore.map_or(Ignore::None, Ignore::from),
            }
        })
        .collect()
}

fn is_changed_inside(git: &Git, root: &str, submodule: &Submodule) -> bool {
    if matches!(submodule.ignore, Ignore::Dirty | Ignore::All) {
        return false;
    }
    let folder = Path::new(root).join(&submodule.path);
    // A link could lead back to a folder above and never end.
    let inside = match (Path::new(root).canonicalize(), folder.canonicalize()) {
        (Ok(root), Ok(folder)) => folder != root && folder.starts_with(root),
        _ => false,
    };
    if !inside || !folder.join(".git").exists() {
        return false;
    }
    read(git, &folder.to_string_lossy())
        .files
        .values()
        .any(|status| submodule.ignore == Ignore::None || *status != GitFileStatus::Untracked)
}

/// `git status` would start another one in every submodule, which obeys that submodule's config.
/// So it is told not to, and each submodule is read here the way the workspace is, a few at a
/// time. The submodules of a submodule are read one by one, so the number does not multiply.
fn changed_inside(git: &Git, root: &str, submodules: &[&Submodule]) -> Vec<String> {
    let at_once = if git.submodule { 1 } else { SUBMODULES_AT_ONCE };
    let git = Git {
        submodule: true,
        ..git.clone()
    };
    let next = AtomicUsize::new(0);
    let work = || {
        let mut changed = Vec::new();
        while let Some(submodule) = submodules.get(next.fetch_add(1, Ordering::Relaxed)) {
            if is_changed_inside(&git, root, submodule) {
                changed.push(submodule.path.clone());
            }
        }
        changed
    };
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..at_once.min(submodules.len()))
            .map(|_| scope.spawn(work))
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    })
}

fn status_of(index: char, worktree: char) -> GitFileStatus {
    if index == 'U' || worktree == 'U' || (index == 'A' && worktree == 'A') {
        GitFileStatus::Conflicted
    } else if index == '?' {
        GitFileStatus::Untracked
    } else if index == 'D' || worktree == 'D' {
        GitFileStatus::Deleted
    } else if index == 'R' || index == 'C' {
        GitFileStatus::Renamed
    } else if index == 'A' {
        GitFileStatus::Added
    } else {
        GitFileStatus::Modified
    }
}

fn branch_of(line: &str) -> String {
    if line.starts_with(DETACHED) {
        return DETACHED.into();
    }
    let cut = [line.find("..."), line.find(" [")]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(line.len());
    line[..cut].to_string()
}

/// `parseStatus`: `git status --porcelain=v1 -z -b` output, keeping the paths under `prefix`, and
/// without the changes in the work tree for the paths that are `hidden`.
fn parse_status(
    out: &str,
    prefix: &str,
    hidden: impl Fn(&str) -> bool,
) -> (Option<String>, BTreeMap<String, GitFileStatus>) {
    let mut branch = None;
    let mut files = BTreeMap::new();
    let mut records = out.split('\0');
    while let Some(record) = records.next() {
        if let Some(rest) = record.strip_prefix("## ") {
            branch = Some(branch_of(rest));
            continue;
        }
        let mut chars = record.chars();
        let (Some(index), Some(worktree)) = (chars.next(), chars.next()) else {
            continue;
        };
        if record.chars().count() < 3 || index == '!' {
            continue;
        }
        let path: String = record.chars().skip(3).collect();
        if matches!(index, 'R' | 'C') || matches!(worktree, 'R' | 'C') {
            records.next();
        }
        if let Some(own) = path.strip_prefix(prefix) {
            let worktree = if hidden(own) { ' ' } else { worktree };
            if (index, worktree) != (' ', ' ') {
                files.insert(own.to_string(), status_of(index, worktree));
            }
        }
    }
    (branch, files)
}

/// `readGitStatus`: never throws; a missing git or a non-repository is a warning.
pub fn read_git_status(root: &str) -> GitStatus {
    read_git_status_within(root, READ_LIMIT)
}

/// [`read_git_status`] with its time limit, for a test that waits for it.
pub fn read_git_status_within(root: &str, limit: Duration) -> GitStatus {
    match Git::find(limit) {
        Some(git) => read(&git, root),
        None => GitStatus::failed(false, NOT_A_REPOSITORY),
    }
}

fn read(git: &Git, root: &str) -> GitStatus {
    let place = if git.submodule {
        Some(Place::default())
    } else {
        Place::of(git, root)
    };
    let Some(place) = place else {
        return GitStatus::failed(false, NOT_A_REPOSITORY);
    };
    let Some(settings) = git
        .run(root, &["config", "--list", "--show-scope", "-z"])
        .and_then(|out| parse_settings(&out))
    else {
        return GitStatus::failed(true, CONFIG_UNREADABLE);
    };
    let Some(overrides) = overrides(&settings) else {
        return GitStatus::failed(true, FILTER_NAME_REFUSED);
    };
    let mut args: Vec<&str> = Vec::new();
    for value in &overrides.values {
        args.extend(["-c", value]);
    }
    args.extend([
        "status",
        "--porcelain=v1",
        "-z",
        "-b",
        "--ignore-submodules=dirty",
    ]);
    if !git.submodule {
        args.push("-uall");
    }
    let (out, submodules) = std::thread::scope(|scope| {
        let submodules = scope.spawn(|| submodules(git, root, &place, &settings));
        let out = git.run(root, &args).or_else(|| {
            // A partial clone can lack the old text of a renamed file, and it is not fetched.
            args.push("--no-renames");
            git.run(root, &args)
        });
        (out, submodules.join().unwrap_or_default())
    });
    let Some(out) = out else {
        return GitStatus::failed(true, STATUS_FAILED);
    };
    let (branch, mut files) = parse_status(&String::from_utf8_lossy(&out), &place.prefix, |path| {
        submodules
            .iter()
            .any(|submodule| submodule.ignore == Ignore::All && submodule.path == path)
    });
    let unmarked: Vec<&Submodule> = submodules
        .iter()
        .filter(|submodule| !files.contains_key(&submodule.path))
        .collect();
    for path in changed_inside(git, root, &unmarked) {
        files.insert(path, GitFileStatus::Modified);
    }
    let late = git.is_late().then(|| SUBMODULES_UNREAD.to_string());
    let warnings: Vec<String> = overrides.warning.into_iter().chain(late).collect();
    GitStatus {
        repository: true,
        branch,
        files,
        warning: (!warnings.is_empty()).then(|| warnings.join("; ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_porcelain_output_when_parsed_then_each_file_gets_its_mark() {
        let out = "## main...origin/main [ahead 1]\0 M ws/a.yaml\0A  ws/b.yaml\0R  ws/new.yaml\0ws/old.yaml\0?? ws/c.yaml\0UU ws/d.yaml\0 D ws/e.yaml\0?? other/x\0";
        let (branch, files) = parse_status(out, "ws/", |_| false);
        assert_eq!(branch.as_deref(), Some("main"));
        let marks: Vec<(&str, GitFileStatus)> =
            files.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        assert_eq!(
            marks,
            [
                ("a.yaml", GitFileStatus::Modified),
                ("b.yaml", GitFileStatus::Added),
                ("c.yaml", GitFileStatus::Untracked),
                ("d.yaml", GitFileStatus::Conflicted),
                ("e.yaml", GitFileStatus::Deleted),
                ("new.yaml", GitFileStatus::Renamed),
            ]
        );
        assert_eq!(
            parse_status("## HEAD (no branch)\0", "", |_| false)
                .0
                .as_deref(),
            Some(DETACHED)
        );
    }

    #[test]
    fn given_a_config_list_when_parsed_then_only_the_users_places_are_the_users() {
        let out = b"unknown\0init.defaultbranch\nmain\0system\0a.b\n1\0global\0a.b\n2\n3\0local\0core.bare\0worktree\0a.b\n4\0command\0a.b\n\0";
        let settings = parse_settings(out).unwrap();
        let read: Vec<(bool, &str, &str)> = settings
            .iter()
            .map(|s| (s.own, s.key.as_str(), s.value.as_str()))
            .collect();
        assert_eq!(
            read,
            [
                (false, "init.defaultbranch", "main"),
                (true, "a.b", "1"),
                (true, "a.b", "2\n3"),
                (false, "core.bare", "true"),
                (false, "a.b", "4"),
                (true, "a.b", ""),
            ]
        );
        assert!(parse_settings(b"elsewhere\0a.b\n1\0").is_none());
        assert!(parse_settings(b"local\0a.b\n1").is_none());
    }

    #[test]
    fn given_a_directory_outside_git_when_read_then_it_is_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let status = read_git_status(&dir.path().to_string_lossy());
        assert_eq!(status, GitStatus::failed(false, NOT_A_REPOSITORY));
    }
}
