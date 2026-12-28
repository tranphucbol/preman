//! `preman skill` (record 147): the built binary with a home folder of its own, so no run reads or
//! writes the folders of the agents on this machine.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use preman_skill::{Agent, Machine, Place, Platform, Scope, Skill, install, places, update};
use serde_json::{Value, json};
use tempfile::TempDir;

const CLAUDE: &str = ".claude/skills/preman";
const SHARED: &str = ".agents/skills/preman";

struct Home {
    dir: TempDir,
}

impl Home {
    fn with(settings: &[&str]) -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        for name in settings {
            std::fs::create_dir_all(dir.path().join(name)).expect("a settings folder");
        }
        Self { dir }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_preman"))
            .arg("skill")
            .args(args)
            .current_dir(cwd)
            .env("HOME", self.dir.path())
            .env("USERPROFILE", self.dir.path())
            .env("PATH", "")
            .env("NO_COLOR", "1")
            .env_remove("FORCE_COLOR")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .expect("preman runs")
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in(self.dir.path(), args)
    }

    fn place(&self, agent: Agent) -> Place {
        let machine = Machine::new(
            Platform::here(),
            |_| None,
            Some(self.dir.path().to_path_buf()),
        )
        .expect("a machine");
        places(&machine, &Scope::Home, &[agent]).remove(0)
    }

    /// What an earlier preman would have left.
    fn install_older(&self, agent: Agent) {
        let older = Skill::new("0.0.1", [("SKILL.md", "older\n"), ("old.md", "old\n")]);
        install(&older, &self.place(agent), true).expect("an install");
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("an exit code")
}

fn parsed(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).expect("json")
}

#[test]
fn given_the_agents_found_when_installed_listed_and_removed_then_each_step_says_so() {
    let home = Home::with(&[".claude", ".codex"]);
    let installed = home.run(&["install"]);
    assert_eq!(code(&installed), 0, "{}", stderr(&installed));
    let text = stdout(&installed);
    assert!(text.contains("for Claude Code in "), "{text}");
    assert!(
        text.contains("for Codex, Cursor and OpenCode in "),
        "{text}"
    );
    for dir in [CLAUDE, SHARED] {
        assert!(home.path(dir).join("SKILL.md").is_file());
        assert!(home.path(dir).join("references/grpc.md").is_file());
    }

    let again = stdout(&home.run(&["install"]));
    assert_eq!(again.matches("is already installed").count(), 2, "{again}");

    for args in [&[][..], &["list"]] {
        let list = home.run(args);
        assert_eq!(code(&list), 0);
        let text = stdout(&list);
        assert!(text.contains("Claude Code  installed"), "{text}");
        assert_eq!(text.matches("(agent not found here)").count(), 2, "{text}");
    }

    let removed = home.run(&["remove"]);
    assert_eq!(code(&removed), 0);
    assert_eq!(stdout(&removed).matches("removed ").count(), 2);
    for dir in [CLAUDE, SHARED] {
        assert!(!home.path(dir).exists());
    }
    let nothing = home.run(&["remove"]);
    assert_eq!(code(&nothing), 0);
    assert_eq!(stdout(&nothing), "(the skill is not installed)\n");
}

#[test]
fn given_no_agent_when_installed_then_it_is_an_error_that_lists_the_choices() {
    let home = Home::with(&[]);
    let output = home.run(&["install"]);
    assert_eq!(code(&output), 1);
    assert_eq!(
        stderr(&output),
        "error: no coding agent was found on this machine\n\
         looked for Claude Code, Codex, Cursor, OpenCode\n\
         name one with --agent claude, codex, cursor or opencode\n"
    );
    assert_eq!(std::fs::read_dir(home.dir.path()).unwrap().count(), 0);

    let unknown = home.run(&["install", "--agent", "vim"]);
    assert_eq!(code(&unknown), 1);
    assert_eq!(
        stderr(&unknown),
        "error: unknown agent \"vim\"\nexpected claude, codex, cursor or opencode\n"
    );
}

#[test]
fn given_named_agents_when_installed_then_only_their_folders_are_written() {
    let home = Home::with(&[".claude"]);
    let output = home.run(&["install", "--agent", "cursor", "--agent", "opencode"]);
    assert_eq!(code(&output), 0);
    assert_eq!(stdout(&output).lines().count(), 1);
    assert!(home.path(SHARED).exists());
    assert!(!home.path(CLAUDE).exists());
}

#[test]
fn given_an_older_and_a_changed_copy_when_installed_then_one_is_updated_and_one_refused() {
    let home = Home::with(&[".claude", ".codex"]);
    home.run(&["install", "--agent", "claude"]);
    home.install_older(Agent::Codex);
    let edited = home.path(CLAUDE).join("SKILL.md");
    std::fs::write(&edited, "my own words\n").unwrap();
    std::fs::write(home.path(CLAUDE).join("mine.md"), "mine\n").unwrap();

    let list = parsed(&home.run(&["list", "--json"]));
    assert_eq!(list["agents"][0]["state"], "changed");
    assert_eq!(list["agents"][0]["files"], json!(["SKILL.md"]));
    assert_eq!(list["agents"][0]["update"], json!(false));
    assert!(!stdout(&home.run(&[])).contains("newer skill"));
    assert_eq!(list["agents"][1]["state"], "older");
    assert_eq!(list["agents"][1]["version"], "0.0.1");

    let output = home.run(&["install"]);
    assert_eq!(code(&output), 1);
    assert!(stdout(&output).starts_with("updated preman "));
    assert!(!home.path(SHARED).join("old.md").exists());
    let error = stderr(&output);
    assert!(
        error.starts_with("error: the skill was not installed\n"),
        "{error}"
    );
    assert!(
        error.contains("changed since preman wrote it: SKILL.md\n"),
        "{error}"
    );
    assert!(error.contains("--force"), "{error}");
    assert_eq!(std::fs::read_to_string(&edited).unwrap(), "my own words\n");

    let refused = home.run(&["remove", "--agent", "claude"]);
    assert_eq!(code(&refused), 1);
    assert!(edited.exists());

    let forced = home.run(&["install", "--force"]);
    assert_eq!(code(&forced), 0);
    assert!(stdout(&forced).contains("kept your files: mine.md"));
    assert!(
        std::fs::read_to_string(&edited)
            .unwrap()
            .starts_with("---\n")
    );

    let removed = parsed(&home.run(&["remove", "--agent", "claude", "--json"]));
    assert_eq!(removed["results"][0]["outcome"], "removed");
    assert_eq!(removed["results"][0]["kept"], json!(["mine.md"]));
    assert!(home.path(CLAUDE).join("mine.md").exists());
}

#[test]
fn given_a_repository_when_installed_with_project_then_its_root_is_written_and_home_is_not() {
    let home = Home::with(&[".claude", ".codex"]);
    let inner = home.path("repo/src/deep");
    std::fs::create_dir_all(&inner).unwrap();
    let outside = home.run_in(&inner, &["install", "--project"]);
    assert_eq!(code(&outside), 1);
    assert!(stderr(&outside).contains("is not in a git repository"));

    std::fs::create_dir(home.path("repo/.git")).unwrap();
    let output = home.run_in(&inner, &["install", "--project"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(home.path("repo").join(CLAUDE).exists());
    assert!(home.path("repo").join(SHARED).exists());
    assert!(!home.path(CLAUDE).exists());
    assert!(stdout(&home.run(&["list"])).contains("not installed"));

    // `..` is the folder above, which is in no repository, and not the one it is written after.
    let repo = home.path("repo");
    let above = home.run_in(&repo, &["install", "--project", "--force", "--dir", ".."]);
    assert_eq!(code(&above), 1);
    assert!(stderr(&above).contains("is not in a git repository"));

    let removed = home.run(&["remove", "--project", "--dir", repo.to_str().unwrap()]);
    assert_eq!(code(&removed), 0);
    assert!(!home.path("repo").join(CLAUDE).exists());
}

#[test]
fn given_wrong_words_when_run_then_the_usage_is_an_error() {
    let home = Home::with(&[]);
    let unknown = home.run(&["update"]);
    assert_eq!(code(&unknown), 1);
    assert_eq!(
        stderr(&unknown),
        "error: unknown skill subcommand \"update\"\nexpected list, install or remove\n"
    );
    let extra = home.run(&["install", "claude"]);
    assert!(stderr(&extra).starts_with("error: usage: preman skill install"));
    let help = home.run(&["--help"]);
    assert_eq!(code(&help), 0);
    assert!(stdout(&help).starts_with("preman skill — "));
}

#[cfg(unix)]
#[test]
fn given_a_link_to_the_shared_copy_when_both_are_changed_then_the_link_follows_or_is_left() {
    let home = Home::with(&[".claude/skills", ".codex"]);
    home.install_older(Agent::Codex);
    let link = home.path(CLAUDE);
    std::os::unix::fs::symlink(home.path(SHARED), &link).unwrap();

    // The folder is updated before the link to it is judged.
    let output = home.run(&["install"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(link.is_symlink());

    let removed = home.run(&["remove"]);
    assert_eq!(code(&removed), 1);
    assert!(!home.path(SHARED).exists());
    assert!(link.is_symlink());
    assert!(stderr(&removed).contains("replaces or removes the link, not what it points at"));
    assert_eq!(code(&home.run(&["remove", "--force"])), 0);
    assert!(!link.is_symlink());
}

#[test]
fn given_a_changed_older_copy_when_listed_then_the_newer_skill_is_named() {
    let home = Home::with(&[".claude"]);
    home.install_older(Agent::Claude);
    std::fs::write(home.path(CLAUDE).join("SKILL.md"), "my own words\n").unwrap();
    let list = stdout(&home.run(&["--agent", "claude"]));
    assert!(
        list.contains("SKILL.md (this preman has a newer skill)"),
        "{list}"
    );
    let json = parsed(&home.run(&["--agent", "claude", "--json"]));
    assert_eq!(json["agents"][0]["update"], json!(true));
}

#[test]
fn given_an_app_that_updates_while_the_cli_installs_when_both_end_then_one_whole_skill_is_there() {
    // The CLI asks for the folder every 20 ms and gives up after 3 s. The app asks again at once, so
    // without a rest it may keep the CLI out for all of them on a slow machine.
    const SWAPPING: std::time::Duration = std::time::Duration::from_millis(100);
    const REST: std::time::Duration = std::time::Duration::from_millis(60);
    let home = Home::with(&[".claude"]);
    let (place, dir) = (home.place(Agent::Claude), home.path(CLAUDE));
    let app = Skill::new("0.0.2", [("SKILL.md", "the app's\n"), ("app.md", "app\n")]);
    for _ in 0..15 {
        home.install_older(Agent::Claude);
        std::fs::write(dir.join("mine.md"), "mine\n").unwrap();
        std::thread::scope(|scope| {
            let cli = scope.spawn(|| home.run(&["install"]));
            // It swaps again and again, so that the other process meets it in the middle.
            let mut rested = std::time::Instant::now();
            while !cli.is_finished() {
                update(&app, &place).expect("an update");
                if dir.join("app.md").exists() {
                    home.install_older(Agent::Claude);
                }
                if rested.elapsed() > SWAPPING {
                    std::thread::sleep(REST);
                    rested = std::time::Instant::now();
                }
            }
            let output = cli.join().expect("a run");
            assert!(code(&output) == 0, "{}", stderr(&output));
        });
        assert_eq!(
            std::fs::read_to_string(dir.join("mine.md")).unwrap(),
            "mine\n"
        );
        let shown = parsed(&home.run(&["--agent", "claude", "--json"]));
        let state = shown["agents"][0]["state"].as_str().unwrap().to_owned();
        assert!(["installed", "older"].contains(&state.as_str()), "{shown}");
        let names: Vec<_> = std::fs::read_dir(dir.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["preman"]);
    }
}
