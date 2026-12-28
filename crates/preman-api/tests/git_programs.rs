//! Reading git's status never runs a program the workspace's own files or `.git` folder name, and
//! the marks of an ordinary repository stay what git says (record 145).
//!
//! Every program here only creates a file in the test's temp folder. The status is read in a
//! child process, so a test decides the home folder, the `PATH` and the current folder it is read
//! with and never sees the developer's own git config.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use preman_api::git::{GitFileStatus, GitStatus, read_git_status, read_git_status_within};
use preman_api::host::{EngineHost, HostPush};

const ROOT_ENV: &str = "PREMAN_TEST_GIT_ROOT";
const ENGINE_ENV: &str = "PREMAN_TEST_GIT_ENGINE";
/// Milliseconds a read may take, when the app's own limit is too long to wait for.
const LIMIT_ENV: &str = "PREMAN_TEST_GIT_LIMIT";
const ANSWER: &str = "git-status-answer:";
const PUSH_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST: &str = "a.request.yaml";
const PING: &str = "postman/collections/payment/Ping.request.yaml";
const LFS_CLEAN: &str = "git-lfs clean -- %f";

fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// A temp folder with a home folder, a program folder and a repository in `ws`.
struct Bench {
    dir: tempfile::TempDir,
}

impl Bench {
    fn new() -> Bench {
        let bench = Bench {
            dir: tempfile::tempdir().unwrap(),
        };
        for folder in ["home", "bin", "ws"] {
            std::fs::create_dir(bench.at(folder)).unwrap();
        }
        bench.git("ws", &["init", "-q", "-b", "main"]);
        bench.commit("ws", REQUEST, "name: a\n");
        bench
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.at(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    /// The same length and another time: only the content can say whether the file changed.
    fn touch(&self, path: &str) {
        let file = std::fs::File::options()
            .append(true)
            .open(self.at(path))
            .unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
    }

    fn program_file(&self, path: &str, script: &str) {
        self.write(path, &format!("#!/bin/sh\n{script}\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(self.at(path), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
    }

    fn marker(&self) -> PathBuf {
        self.at("ran")
    }

    /// A shell command that leaves the marker; `then` is what else it does.
    fn program(&self, then: &str) -> String {
        format!("touch '{}'; {then}", slashed(&self.marker()))
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        let mut path = vec![self.at("bin")];
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        // A developer's shell, or a git hook the tests run from, can name another config or
        // another repository in them.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command
            .env("HOME", self.at("home"))
            .env("USERPROFILE", self.at("home"))
            .env("XDG_CONFIG_HOME", self.at("home/.config"))
            .env("PATH", std::env::join_paths(path).unwrap())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null());
        command
    }

    fn try_git(&self, folder: &str, args: &[&str]) -> Output {
        self.command("git")
            .arg("-C")
            .arg(self.at(folder))
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args)
            .output()
            .unwrap()
    }

    fn git(&self, folder: &str, args: &[&str]) -> String {
        let out = self.try_git(folder, args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(&self, folder: &str, file: &str, text: &str) {
        self.write(&format!("{folder}/{file}"), text);
        self.git(folder, &["add", "-A"]);
        self.git(folder, &["commit", "-q", "-m", file]);
    }

    fn config(&self, key: &str, value: &str) {
        self.git("ws", &["config", key, value]);
    }

    fn global(&self, key: &str, value: &str) {
        self.git("ws", &["config", "--global", key, value]);
    }

    fn forget(&self) {
        let _ = std::fs::remove_file(self.marker());
    }

    /// This test binary again, running only [`given_a_root_in_the_environment_when_read_then_the_status_is_printed`].
    fn reader(&self, folder: &str) -> Command {
        let mut command = self.command(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "--nocapture",
                "given_a_root_in_the_environment_when_read_then_the_status_is_printed",
            ])
            .env(ROOT_ENV, self.at(folder));
        command
    }

    fn status(&self, folder: &str) -> GitStatus {
        answer(&mut self.reader(folder))
    }

    fn marks(&self, folder: &str) -> Vec<(String, GitFileStatus)> {
        let status = self.status(folder);
        assert!(status.repository, "{status:?}");
        assert!(status.branch.is_some(), "{status:?}");
        status.files.into_iter().collect()
    }

    #[track_caller]
    fn assert_nothing_ran(&self) {
        assert!(!self.marker().exists(), "the workspace's program ran");
    }
}

fn answer(command: &mut Command) -> GitStatus {
    let out = command.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let json = text
        .lines()
        .find_map(|line| line.split_once(ANSWER))
        .unwrap_or_else(|| panic!("{text}{}", String::from_utf8_lossy(&out.stderr)))
        .1;
    serde_json::from_str(json).unwrap()
}

fn mark(path: &str, status: GitFileStatus) -> (String, GitFileStatus) {
    (path.to_string(), status)
}

/// Not a test of its own: the child half of [`Bench::status`].
#[test]
fn given_a_root_in_the_environment_when_read_then_the_status_is_printed() {
    let Ok(root) = std::env::var(ROOT_ENV) else {
        return;
    };
    let status = if std::env::var_os(ENGINE_ENV).is_some() {
        opened_by_the_engine(&root)
    } else if let Ok(limit) = std::env::var(LIMIT_ENV) {
        read_git_status_within(&root, Duration::from_millis(limit.parse().unwrap()))
    } else {
        read_git_status(&root)
    };
    println!("\n{ANSWER}{}", serde_json::to_string(&status).unwrap());
}

/// What the app does with a workspace: list it, ask for git's marks, watch it, and read the marks
/// again after a file changed outside. A read that began before the change does not count.
fn opened_by_the_engine(root: &str) -> GitStatus {
    let pushes: Arc<Mutex<Vec<HostPush>>> = Arc::default();
    let sink = pushes.clone();
    let host = EngineHost::new(root, move |push| sink.lock().unwrap().push(push));
    host.catalog().unwrap();
    host.git_status().unwrap();
    let request = Path::new(root).join(PING);
    let text = std::fs::read_to_string(&request).unwrap();
    std::fs::write(&request, format!("{text}\n# changed\n")).unwrap();
    let deadline = Instant::now() + PUSH_TIMEOUT;
    let pushed = loop {
        let found = pushes.lock().unwrap().iter().find_map(|push| match push {
            HostPush::GitStatus(status) if status.files.contains_key(PING) => Some(status.clone()),
            _ => None,
        });
        if let Some(status) = found {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "no git status with the change was pushed"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    host.dispose();
    pushed
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

// The ways in.

#[test]
fn given_a_workspace_with_programs_in_its_git_folder_when_the_engine_opens_it_then_none_runs() {
    let bench = Bench::new();
    copy_tree(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ws"
        )),
        &bench.at("ws"),
    );
    bench.commit("ws", ".gitattributes", "*.yaml filter=evil\n");
    bench.config("core.fsmonitor", &bench.program(":"));
    bench.config("filter.evil.clean", &bench.program("cat"));
    bench.touch("ws/postman/collections/payment/Echo.request.yaml");
    bench.forget();

    let status = answer(bench.reader("ws").env(ENGINE_ENV, "1"));

    bench.assert_nothing_ran();
    assert_eq!(status.files[PING], GitFileStatus::Modified);
}

#[test]
fn given_a_file_monitor_in_the_repository_when_read_then_it_does_not_run() {
    let bench = Bench::new();
    bench.config("core.fsmonitor", &bench.program(":"));
    bench.write("ws/new.yaml", "");

    let marks = bench.marks("ws");

    bench.assert_nothing_ran();
    assert_eq!(marks, [mark("new.yaml", GitFileStatus::Untracked)]);
}

#[test]
fn given_a_file_monitor_in_an_included_file_when_read_then_it_does_not_run() {
    let bench = Bench::new();
    bench.write(
        "ws/settings",
        &format!("[core]\n\tfsmonitor = \"{}\"\n", bench.program(":")),
    );
    bench.config("include.path", "../settings");
    bench.marks("ws");
    bench.assert_nothing_ran();
}

#[test]
fn given_a_file_monitor_in_the_worktrees_config_when_read_then_it_does_not_run() {
    let bench = Bench::new();
    bench.config("extensions.worktreeConfig", "true");
    bench.git(
        "ws",
        &[
            "config",
            "--worktree",
            "core.fsmonitor",
            &bench.program(":"),
        ],
    );
    bench.marks("ws");
    bench.assert_nothing_ran();
}

/// `config` is the part of the filter that is a program; the file is unchanged but touched.
fn assert_filter_does_not_run(name: &str, config: &str) {
    for required in ["true", "false"] {
        let bench = Bench::new();
        bench.write(
            "ws/.git/info/attributes",
            &format!("*.yaml filter={name}\n"),
        );
        bench.config(&format!("filter.{name}.{config}"), &bench.program("cat"));
        bench.config(&format!("filter.{name}.required"), required);
        bench.touch(&format!("ws/{REQUEST}"));

        let marks = bench.marks("ws");

        bench.assert_nothing_ran();
        assert_eq!(marks, []);
    }
}

#[test]
fn given_a_clean_filter_in_the_repository_when_a_file_must_be_compared_then_it_does_not_run() {
    assert_filter_does_not_run("evil", "clean");
}

#[test]
fn given_a_filter_process_in_the_repository_when_a_file_must_be_compared_then_it_does_not_run() {
    assert_filter_does_not_run("evil", "process");
}

#[test]
fn given_a_filter_with_a_dotted_name_when_a_file_must_be_compared_then_it_does_not_run() {
    assert_filter_does_not_run("Dotted.Name", "clean");
}

#[test]
fn given_a_filter_with_an_empty_name_when_a_file_must_be_compared_then_it_does_not_run() {
    assert_filter_does_not_run("", "clean");
}

/// No attribute can say this name, so its filter never runs; it only must not end the status.
#[test]
fn given_a_filter_name_with_quotes_when_read_then_the_marks_are_still_read() {
    let bench = Bench::new();
    bench.config("filter.it's \"a\" b.clean", "cat");
    bench.write("ws/new.yaml", "");
    assert_eq!(
        bench.marks("ws"),
        [mark("new.yaml", GitFileStatus::Untracked)]
    );
}

#[test]
fn given_a_filter_whose_name_cannot_be_overridden_when_read_then_there_is_no_status() {
    let bench = Bench::new();
    bench.write("ws/.gitattributes", "*.yaml filter=a=b\n");
    bench.config("filter.a=b.clean", &bench.program("cat"));
    bench.touch(&format!("ws/{REQUEST}"));

    let status = bench.status("ws");

    bench.assert_nothing_ran();
    assert!(status.repository && status.files.is_empty(), "{status:?}");
    assert!(status.warning.is_some());
}

#[test]
fn given_a_repository_that_redefines_the_users_filter_when_read_then_the_users_runs() {
    let bench = Bench::new();
    bench.write("ws/.gitattributes", "*.yaml filter=upper\n");
    bench.global("filter.upper.clean", "tr a-z A-Z");
    bench.commit("ws", "b.yaml", "name: b\n");
    bench.config("filter.upper.clean", &bench.program("cat"));
    bench.touch("ws/b.yaml");

    let marks = bench.marks("ws");

    bench.assert_nothing_ran();
    assert_eq!(marks, []);
}

/// A stand-in for Git LFS, which runs the commands of `lfs.extension.<name>.clean` and reads them
/// line by line from `git config --list`.
fn assert_lfs_extension_does_not_run(key: &str, value: impl Fn(String) -> String) {
    let bench = Bench::new();
    bench.program_file(
        "bin/git-lfs",
        "eval \"$(git config --list | sed -n 's/^lfs.extension.evil.clean=//p')\"\ncat",
    );
    bench.global("filter.lfs.clean", LFS_CLEAN);
    bench.global("filter.lfs.required", "true");
    bench.write("ws/.git/info/attributes", "*.yaml filter=lfs\n");
    bench.config(key, &value(bench.program(":")));
    bench.touch(&format!("ws/{REQUEST}"));

    assert_eq!(bench.marks("ws"), []);

    // Its files are marked once they were touched, and the reason is not a filter of the
    // repository's.
    bench.write("ws/.gitattributes", "*.bin filter=lfs\n");
    bench.commit("ws", "large.bin", "large");
    bench.forget();
    bench.program_file("bin/git-lfs", "tr a-z A-Z");
    bench.touch("ws/large.bin");
    let status = bench.status("ws");
    bench.assert_nothing_ran();
    assert!(status.warning.unwrap().contains("Git LFS commands to run"));
}

#[test]
fn given_an_lfs_extension_in_the_repository_when_read_then_the_users_lfs_does_not_run_it() {
    assert_lfs_extension_does_not_run("lfs.extension.evil.clean", |command| command);
}

#[test]
fn given_an_lfs_extension_after_a_line_break_when_read_then_the_users_lfs_does_not_run_it() {
    assert_lfs_extension_does_not_run("color.evil", |command| {
        format!("x\nlfs.extension.evil.clean={command}")
    });
}

/// Git writes the index after a status that found a file touched but unchanged, and has a hook
/// for it.
fn assert_index_hook_does_not_run(hook: impl Fn(&Bench)) {
    let bench = Bench::new();
    hook(&bench);
    bench.touch(&format!("ws/{REQUEST}"));
    bench.forget();

    assert_eq!(bench.marks("ws"), []);

    bench.assert_nothing_ran();
}

#[test]
fn given_a_hook_in_the_git_folder_when_a_file_was_touched_then_it_does_not_run() {
    assert_index_hook_does_not_run(|bench| {
        bench.program_file("ws/.git/hooks/post-index-change", &bench.program(":"));
    });
}

#[test]
fn given_a_hooks_path_in_the_config_when_a_file_was_touched_then_its_hook_does_not_run() {
    assert_index_hook_does_not_run(|bench| {
        bench.program_file("ws/.git/other/post-index-change", &bench.program(":"));
        bench.config("core.hooksPath", ".git/other");
    });
}

/// Git reads a hook from the config since 2.54; an older one has nothing to run here.
#[test]
fn given_a_hook_in_the_config_when_a_file_was_touched_then_it_does_not_run() {
    assert_index_hook_does_not_run(|bench| {
        bench.config("hook.evil.event", "post-index-change");
        bench.config("hook.evil.command", &bench.program(":"));
    });
}

#[test]
fn given_a_missing_object_and_a_remote_that_names_a_program_when_read_then_nothing_is_fetched() {
    let bench = Bench::new();
    let tree = bench.git("ws", &["rev-parse", "HEAD^{tree}"]);
    let object = format!("ws/.git/objects/{}/{}", &tree[..2], &tree[2..]);
    std::fs::remove_file(bench.at(&object)).unwrap();
    bench.write(&format!("ws/{REQUEST}"), "name: b\n");
    bench.git("ws", &["add", "-A"]);
    bench.config("core.repositoryFormatVersion", "1");
    bench.config("extensions.partialClone", "origin");
    bench.config("remote.origin.promisor", "true");
    bench.config("remote.origin.url", &slashed(&bench.at("ws")));
    bench.config("remote.origin.uploadpack", &bench.program(":"));
    bench.forget();

    bench.status("ws");

    bench.assert_nothing_ran();
}

fn with_submodule() -> Bench {
    let bench = Bench::new();
    std::fs::create_dir(bench.at("shared")).unwrap();
    bench.git("shared", &["init", "-q", "-b", "main"]);
    bench.commit("shared", "s.yaml", "name: s\n");
    let source = slashed(&bench.at("shared"));
    bench.git(
        "ws",
        &["submodule", "--quiet", "add", &source, "apis/shared"],
    );
    bench.git("ws", &["commit", "-q", "-m", "shared"]);
    bench
}

#[test]
fn given_a_submodule_with_a_file_monitor_when_the_workspace_is_read_then_it_does_not_run() {
    let bench = with_submodule();
    bench.git(
        "ws/apis/shared",
        &["config", "core.fsmonitor", &bench.program(":")],
    );
    bench.forget();

    assert_eq!(bench.marks("ws"), []);

    bench.assert_nothing_ran();
}

#[test]
fn given_a_submodule_with_a_filter_when_the_workspace_is_read_then_it_does_not_run() {
    let bench = with_submodule();
    let sub = "ws/apis/shared";
    bench.git(sub, &["config", "filter.evil.clean", &bench.program("cat")]);
    bench.write(
        "ws/.git/modules/apis/shared/info/attributes",
        "*.yaml filter=evil\n",
    );
    // The repository's own word against the flag that keeps git out of its submodules.
    bench.config("submodule.apis/shared.ignore", "none");
    bench.touch(&format!("{sub}/s.yaml"));

    assert_eq!(bench.marks("ws"), []);

    bench.assert_nothing_ran();
}

/// Git does not look at an entry marked as unchanged, so a link in its place gets no mark from git
/// and preman would read what it leads to.
#[cfg(unix)]
#[test]
fn given_a_submodule_replaced_by_a_link_out_of_the_workspace_when_read_then_it_is_not_followed() {
    let bench = with_submodule();
    let sub = "ws/apis/shared";
    bench.git("ws", &["update-index", "--assume-unchanged", "apis/shared"]);
    bench.write("shared/new.yaml", "");
    std::fs::remove_dir_all(bench.at(sub)).unwrap();
    std::os::unix::fs::symlink(bench.at("shared"), bench.at(sub)).unwrap();
    assert_eq!(bench.marks("ws"), []);
}

#[test]
fn given_a_git_file_that_points_elsewhere_when_read_then_that_folders_programs_do_not_run() {
    let bench = Bench::new();
    bench.config("core.fsmonitor", &bench.program(":"));
    std::fs::rename(bench.at("ws/.git"), bench.at("ws/data")).unwrap();
    bench.write("ws/.git", "gitdir: data\n");

    assert!(bench.status("ws").repository);

    bench.assert_nothing_ran();
}

/// The one a plain clone can bring: a folder that is itself laid out as a git folder.
#[test]
fn given_a_workspace_laid_out_as_a_git_folder_when_read_then_it_is_no_repository() {
    let bench = Bench::new();
    std::fs::rename(bench.at("ws/.git"), bench.at("bare")).unwrap();
    for entry in ["HEAD", "config", "index", "objects", "refs"] {
        std::fs::rename(bench.at("bare").join(entry), bench.at("ws").join(entry)).unwrap();
    }
    bench.write(
        "ws/config",
        &format!(
            "[core]\n\trepositoryformatversion = 0\n\tworktree = .\n\tfsmonitor = \"{}\"\n",
            bench.program(":")
        ),
    );

    let status = bench.status("ws");

    bench.assert_nothing_ran();
    assert!(!status.repository, "{status:?}");
}

#[test]
fn given_a_work_tree_set_elsewhere_when_read_then_its_programs_do_not_run() {
    let bench = Bench::new();
    bench.write("ws/.git/info/attributes", "*.yaml filter=evil\n");
    bench.config("filter.evil.clean", &bench.program("cat"));
    bench.config("core.worktree", &slashed(&bench.at("")));
    bench.write(REQUEST, "name: a\n");

    bench.status("ws");

    bench.assert_nothing_ran();
}

/// `PATH` may hold `.` or an empty entry; the app may be started from the workspace's folder.
#[cfg(unix)]
fn assert_not_found_in_the_workspace(program: &str) {
    let path = std::env::var("PATH").unwrap();
    for entry in [".", "", "./"] {
        let bench = Bench::new();
        bench.program_file(&format!("ws/{program}"), &bench.program("exec cat"));
        bench.global("filter.lfs.clean", LFS_CLEAN);
        bench.write("ws/.git/info/attributes", "*.yaml filter=lfs\n");
        bench.touch(&format!("ws/{REQUEST}"));

        let mut reader = bench.reader("ws");
        reader
            .env("PATH", format!("{entry}:{path}"))
            .current_dir(bench.at("ws"));
        let status = answer(&mut reader);

        bench.assert_nothing_ran();
        assert!(status.repository, "{status:?}");
    }
}

#[cfg(unix)]
#[test]
fn given_a_relative_path_entry_when_read_then_a_git_in_the_workspace_is_not_found() {
    assert_not_found_in_the_workspace("git");
}

#[cfg(unix)]
#[test]
fn given_a_relative_path_entry_when_read_then_the_users_filter_is_not_found_in_the_workspace() {
    assert_not_found_in_the_workspace("git-lfs");
}

/// The bench itself: a developer's shell or a git hook can set `GIT_CONFIG_GLOBAL` and `GIT_DIR`.
#[test]
fn given_git_variables_in_the_environment_when_the_tests_run_then_what_they_name_is_not_touched() {
    let bench = Bench::new();
    let (config, repository) = (bench.at("global"), bench.at("ws/.git"));
    std::fs::write(&config, "").unwrap();
    let before = std::fs::read(repository.join("config")).unwrap();

    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "given_the_users_own_file_monitor_when_read_then_it_still_runs",
            "given_a_filter_only_the_repository_names_when_read_then_a_touched_file_is_marked_and_it_says_why",
        ])
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_DIR", &repository)
        .output()
        .unwrap();

    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("2 passed"), "{text}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "");
    assert_eq!(std::fs::read(repository.join("config")).unwrap(), before);
}

// What must stay as it was.

#[test]
fn given_an_ordinary_repository_when_read_then_each_file_has_its_mark() {
    let bench = Bench::new();
    for file in ["modified", "deleted", "same", "renamed"] {
        bench.commit("ws", &format!("in/{file}.yaml"), &format!("name: {file}\n"));
    }
    bench.write("ws/in/modified.yaml", "name: MODIFIED\n");
    std::fs::remove_file(bench.at("ws/in/deleted.yaml")).unwrap();
    bench.touch("ws/in/same.yaml");
    bench.git("ws", &["mv", "in/renamed.yaml", "in/new.yaml"]);
    bench.write("ws/in/added.yaml", "");
    bench.git("ws", &["add", "in/added.yaml"]);
    bench.write("ws/in/untracked/a.yaml", "");

    let expected = [
        ("added.yaml", GitFileStatus::Added),
        ("deleted.yaml", GitFileStatus::Deleted),
        ("modified.yaml", GitFileStatus::Modified),
        ("new.yaml", GitFileStatus::Renamed),
        ("untracked/a.yaml", GitFileStatus::Untracked),
    ];
    assert_eq!(bench.marks("ws/in"), expected.map(|(p, s)| mark(p, s)));
    let status = bench.status("ws");
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.warning, None);
}

/// Every other test turns the system's config off. Apple's git has one of its own on top.
#[test]
fn given_the_systems_own_git_config_when_read_then_there_are_marks() {
    let bench = Bench::new();
    bench.write("ws/new.yaml", "");
    let status = answer(bench.reader("ws").env_remove("GIT_CONFIG_NOSYSTEM"));
    assert_eq!(status.warning, None);
    assert_eq!(status.files["new.yaml"], GitFileStatus::Untracked);
}

#[test]
fn given_line_endings_git_converts_when_read_then_an_unchanged_file_has_no_mark() {
    let bench = Bench::new();
    bench.config("core.autocrlf", "true");
    std::fs::remove_file(bench.at(&format!("ws/{REQUEST}"))).unwrap();
    bench.git("ws", &["checkout", "--", REQUEST]);
    let text = std::fs::read_to_string(bench.at(&format!("ws/{REQUEST}"))).unwrap();
    assert_eq!(text, "name: a\r\n");
    bench.touch(&format!("ws/{REQUEST}"));
    assert_eq!(bench.marks("ws"), []);
}

/// A clean filter that turns every file into one short text, as LFS does with its pointers.
fn with_lfs(bench: &Bench) {
    bench.program_file(
        "bin/git-lfs",
        &format!(
            "touch '{}'\nprintf 'pointer '; cksum",
            slashed(&bench.at("lfs-ran"))
        ),
    );
    bench.write("ws/.gitattributes", "*.bin filter=lfs diff=lfs -text\n");
}

#[test]
fn given_git_lfs_set_up_for_the_user_or_the_repository_when_read_then_its_marks_are_right() {
    for scope in ["--global", "--local"] {
        let bench = Bench::new();
        with_lfs(&bench);
        for (key, value) in [("clean", LFS_CLEAN), ("required", "true")] {
            bench.git(
                "ws",
                &["config", scope, &format!("filter.lfs.{key}"), value],
            );
        }
        bench.commit("ws", "same.bin", "large");
        bench.commit("ws", "changed.bin", "large");
        bench.touch("ws/same.bin");
        bench.write("ws/changed.bin", "other");
        std::fs::remove_file(bench.at("lfs-ran")).unwrap();

        let marks = bench.marks("ws");

        assert_eq!(
            marks,
            [mark("changed.bin", GitFileStatus::Modified)],
            "{scope}"
        );
        assert!(bench.at("lfs-ran").exists());
    }
}

/// The one mark that changes: a filter only the repository's config names is not run, so git
/// cannot tell a file that was only touched from a changed one.
#[test]
fn given_a_filter_only_the_repository_names_when_read_then_a_touched_file_is_marked_and_it_says_why()
 {
    let bench = Bench::new();
    bench.write("ws/.gitattributes", "*.secret filter=crypt\n");
    bench.config("filter.crypt.clean", "tr a-z A-Z");
    bench.config("filter.crypt.required", "true");
    bench.commit("ws", "touched.secret", "secret");
    bench.touch("ws/touched.secret");

    let status = bench.status("ws");

    assert_eq!(
        status.files.into_iter().collect::<Vec<_>>(),
        [mark("touched.secret", GitFileStatus::Modified)]
    );
    assert!(status.warning.unwrap().contains("\"crypt\""));

    bench.global("filter.crypt.clean", "tr a-z A-Z");
    assert_eq!(bench.marks("ws"), []);
}

#[test]
fn given_the_users_own_file_monitor_when_read_then_it_still_runs() {
    let bench = Bench::new();
    bench.global("core.fsmonitor", &bench.program(":"));
    bench.config("core.fsmonitor", "other");
    bench.marks("ws");
    assert!(bench.marker().exists());

    bench.forget();
    bench.config("core.fsmonitor", "false");
    bench.marks("ws");
    bench.assert_nothing_ran();
}

#[test]
fn given_a_submodule_when_read_then_changes_in_it_mark_it_as_git_does() {
    let bench = with_submodule();
    let path = "apis/shared";
    let changed = [mark(path, GitFileStatus::Modified)];
    assert_eq!(bench.marks("ws"), []);

    bench.write("ws/apis/shared/new.yaml", "");
    assert_eq!(bench.marks("ws"), changed);
    assert_eq!(
        bench.marks("ws/apis"),
        [mark("shared", GitFileStatus::Modified)]
    );
    assert_eq!(
        bench.marks("ws/apis/shared"),
        [mark("new.yaml", GitFileStatus::Untracked)]
    );
    bench.git(
        "ws",
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.apis/shared.ignore",
            "untracked",
        ],
    );
    bench.git("ws", &["commit", "-qam", "ignore"]);
    assert_eq!(bench.marks("ws"), []);

    bench.write("ws/apis/shared/s.yaml", "name: t\n");
    assert_eq!(bench.marks("ws"), changed);
    bench.config("submodule.apis/shared.ignore", "dirty");
    assert_eq!(bench.marks("ws"), []);

    bench.git("ws/apis/shared", &["add", "-A"]);
    bench.git("ws/apis/shared", &["commit", "-q", "-m", "next"]);
    assert_eq!(bench.marks("ws"), changed);
    bench.config("submodule.apis/shared.ignore", "all");
    assert_eq!(bench.marks("ws"), []);
}

#[test]
fn given_changes_in_submodules_are_ignored_by_default_when_read_then_they_are_not_marked() {
    let bench = with_submodule();
    bench.write("ws/apis/shared/s.yaml", "name: t\n");
    assert_eq!(
        bench.marks("ws"),
        [mark("apis/shared", GitFileStatus::Modified)]
    );
    bench.config("diff.ignoreSubmodules", "dirty");
    assert_eq!(bench.git("ws", &["status", "--porcelain"]), "");
    assert_eq!(bench.marks("ws"), []);
}

/// More than are read at once. Every second one has a change.
fn with_many_submodules() -> (Bench, Vec<(String, GitFileStatus)>) {
    let bench = with_submodule();
    let mut changed = Vec::new();
    for number in 10..30 {
        let path = format!("apis/s{number}");
        copy_tree(&bench.at("shared"), &bench.at(&format!("ws/{path}")));
    }
    bench.git("ws", &["add", "-A"]);
    bench.git("ws", &["commit", "-q", "-m", "many"]);
    for number in (10..30).step_by(2) {
        bench.write(&format!("ws/apis/s{number}/new.yaml"), "");
        changed.push(mark(&format!("apis/s{number}"), GitFileStatus::Modified));
    }
    (bench, changed)
}

#[test]
fn given_many_submodules_when_read_then_exactly_the_changed_ones_are_marked() {
    let (bench, changed) = with_many_submodules();
    let status = bench.status("ws");
    assert_eq!(status.files.into_iter().collect::<Vec<_>>(), changed);
    assert_eq!(status.warning, None);
}

/// Git that never answers for a submodule.
#[cfg(unix)]
#[test]
fn given_a_submodule_git_cannot_finish_when_the_time_is_up_then_the_status_says_so() {
    let bench = with_submodule();
    bench.write("ws/new.yaml", "");
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|entry| entry.join("git"))
        .find(|file| file.is_file())
        .unwrap();
    bench.program_file(
        "bin/git",
        &format!(
            "case \"$*\" in *--git-dir=.git*) exec sleep 60;; esac\nexec '{}' \"$@\"",
            git.display()
        ),
    );

    let status = answer(bench.reader("ws").env(LIMIT_ENV, "5000"));

    assert_eq!(status.files["new.yaml"], GitFileStatus::Untracked);
    assert!(status.warning.unwrap().contains("submodule"));
}

/// The clone has only the newest text of each file. Git needs the older one to see the rename.
#[test]
fn given_a_partial_clone_without_a_renamed_files_old_text_when_read_then_there_are_marks() {
    let bench = Bench::new();
    let text = |last: &str| format!("{}{last}\n", "a line\n".repeat(20));
    bench.config("uploadpack.allowFilter", "true");
    bench.commit("ws", "old.yaml", &text("before"));
    std::fs::remove_file(bench.at("ws/old.yaml")).unwrap();
    bench.commit("ws", "new.yaml", &text("after"));
    let source = slashed(&bench.at("ws"));
    bench.git(
        "",
        &[
            "clone",
            "-q",
            "--no-local",
            "--filter=blob:none",
            &source,
            "partial",
        ],
    );
    bench.git("partial", &["reset", "-q", "--soft", "HEAD~1"]);

    assert_eq!(
        bench.marks("partial"),
        [
            mark("new.yaml", GitFileStatus::Added),
            mark("old.yaml", GitFileStatus::Deleted)
        ]
    );
}

#[test]
fn given_a_linked_worktree_when_read_then_it_has_its_own_branch_and_marks() {
    let bench = Bench::new();
    let folder = slashed(&bench.at("linked"));
    bench.git("ws", &["worktree", "add", "-q", "-b", "side", &folder]);
    bench.write(&format!("linked/{REQUEST}"), "name: b\n");

    let status = bench.status("linked");

    assert_eq!(status.branch.as_deref(), Some("side"));
    assert_eq!(status.files[REQUEST], GitFileStatus::Modified);
    assert_eq!(bench.marks("ws"), []);
}

#[test]
fn given_a_folder_in_no_repository_when_read_then_it_says_so() {
    let bench = Bench::new();
    let status = bench.status("home");
    assert!(!status.repository);
    assert_eq!(status.warning.as_deref(), Some("not a git repository"));
}
