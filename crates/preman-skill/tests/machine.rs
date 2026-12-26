//! Where each agent reads skills, on Unix and Windows, and which agents a machine has.

use std::fs;
use std::path::{Path, PathBuf};

use preman_skill::{Agent, Machine, Platform, Scope, places, project_root};

fn machine(platform: Platform, variables: &[(&str, &str)]) -> Machine {
    Machine::new(
        platform,
        |name| {
            variables
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.into())
        },
        None,
    )
    .unwrap()
}

/// Components joined the way this system joins them, so one expectation holds on all of them.
fn joined(root: &str, parts: &[&str]) -> PathBuf {
    parts
        .iter()
        .fold(PathBuf::from(root), |path, part| path.join(part))
}

fn dirs(machine: &Machine, scope: &Scope) -> Vec<PathBuf> {
    places(machine, scope, &Agent::ALL)
        .into_iter()
        .map(|place| place.dir)
        .collect()
}

#[test]
fn given_a_unix_home_when_placed_then_claude_has_its_own_folder_and_the_others_share_one() {
    let machine = machine(
        Platform::Unix,
        &[("HOME", "/home/kim"), ("USERPROFILE", "/no")],
    );
    let found = places(&machine, &Scope::Home, &Agent::ALL);
    assert_eq!(found.len(), 2);
    assert_eq!(
        found[0].dir,
        joined("/home/kim", &[".claude", "skills", "preman-collection"])
    );
    assert_eq!(found[0].agents, [Agent::Claude]);
    assert_eq!(
        found[1].dir,
        joined("/home/kim", &[".agents", "skills", "preman-collection"])
    );
    assert_eq!(
        found[1].agents,
        [Agent::Codex, Agent::Cursor, Agent::OpenCode]
    );
}

#[test]
fn given_windows_when_placed_then_the_home_is_userprofile_and_a_shells_home_is_ignored() {
    let home = r"C:\Users\kim";
    let machine = machine(
        Platform::Windows,
        &[("HOME", "/c/Users/kim"), ("USERPROFILE", home)],
    );
    assert_eq!(
        dirs(&machine, &Scope::Home),
        [
            joined(home, &[".claude", "skills", "preman-collection"]),
            joined(home, &[".agents", "skills", "preman-collection"]),
        ]
    );
}

#[test]
fn given_claudes_folder_is_moved_when_placed_then_only_its_home_folder_follows() {
    let machine = machine(
        Platform::Unix,
        &[("HOME", "/home/kim"), ("CLAUDE_CONFIG_DIR", "/work/claude")],
    );
    assert_eq!(
        dirs(&machine, &Scope::Home)[0],
        joined("/work/claude", &["skills", "preman-collection"])
    );
    assert_eq!(
        dirs(&machine, &Scope::Project("/repo".into())),
        [
            joined("/repo", &[".claude", "skills", "preman-collection"]),
            joined("/repo", &[".agents", "skills", "preman-collection"]),
        ]
    );
}

#[test]
fn given_one_of_the_sharing_agents_when_placed_then_the_place_names_all_who_read_it() {
    let machine = machine(Platform::Unix, &[("HOME", "/home/kim")]);
    let found = places(&machine, &Scope::Home, &[Agent::Cursor]);
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].agents,
        [Agent::Codex, Agent::Cursor, Agent::OpenCode]
    );
}

#[test]
fn given_no_home_variable_when_built_then_the_accounts_home_is_used_and_none_is_an_error() {
    let home = Machine::new(Platform::Unix, |_| None, Some("/home/kim".into())).unwrap();
    assert_eq!(home.home(), Path::new("/home/kim"));
    let error = Machine::new(Platform::Windows, |_| None, None).unwrap_err();
    assert_eq!(error.message, "this machine names no home folder");
    assert_eq!(error.details, ["USERPROFILE is not set"]);
}

#[test]
fn given_settings_folders_when_searched_then_those_agents_are_found() {
    let home = tempfile::tempdir().unwrap();
    let text = home.path().to_str().unwrap();
    let here = |variables: &[(&str, &str)]| {
        let mut all = vec![("HOME", text)];
        all.extend_from_slice(variables);
        machine(Platform::Unix, &all).found()
    };
    assert!(here(&[]).is_empty());

    // Every agent reads `.agents`, so the folder alone says nothing about which one is here.
    fs::create_dir(home.path().join(".agents")).unwrap();
    assert!(here(&[]).is_empty());

    for dir in [".claude", ".codex", ".cursor", ".config/opencode"] {
        fs::create_dir_all(home.path().join(dir)).unwrap();
    }
    assert_eq!(here(&[]), Agent::ALL);
    // Moved folders are the ones that count.
    assert_eq!(
        here(&[
            ("CLAUDE_CONFIG_DIR", "/nowhere"),
            ("CODEX_HOME", "/nowhere"),
            ("XDG_CONFIG_HOME", "/nowhere"),
        ]),
        [Agent::Cursor]
    );
}

#[test]
fn given_programs_on_the_path_when_searched_then_each_system_has_its_own_names() {
    let root = tempfile::tempdir().unwrap();
    let (one, two) = (root.path().join("one"), root.path().join("two"));
    for dir in [&one, &two] {
        fs::create_dir(dir).unwrap();
    }
    fs::write(one.join("codex"), "").unwrap();
    fs::write(two.join("claude.cmd"), "").unwrap();
    fs::write(two.join("opencode.exe"), "").unwrap();
    let home = root.path().to_str().unwrap();

    if cfg!(unix) {
        let unix = format!("{}:{}", one.display(), two.display());
        assert_eq!(
            machine(Platform::Unix, &[("HOME", home), ("PATH", &unix)]).found(),
            [Agent::Codex]
        );
    }
    let windows = format!("\"{}\";;{}", one.display(), two.display());
    assert_eq!(
        machine(
            Platform::Windows,
            &[("USERPROFILE", home), ("PATH", &windows)]
        )
        .found(),
        [Agent::Claude, Agent::OpenCode]
    );
}

#[test]
fn given_a_folder_in_a_clone_or_a_worktree_when_asked_then_the_root_is_the_nearest_repository() {
    let root = tempfile::tempdir().unwrap();
    let inner = root.path().join("modules/inner/src");
    fs::create_dir_all(&inner).unwrap();
    let error = project_root(Path::new("/")).unwrap_err();
    assert_eq!(error.message, "/ is not in a git repository");

    fs::create_dir(root.path().join(".git")).unwrap();
    assert_eq!(project_root(&inner).unwrap(), root.path());
    fs::write(root.path().join("modules/inner/.git"), "gitdir: elsewhere").unwrap();
    assert_eq!(
        project_root(&inner).unwrap(),
        root.path().join("modules/inner")
    );
}

#[test]
fn given_a_path_that_goes_up_when_its_repository_is_asked_for_then_the_one_left_is_not_it() {
    let root = tempfile::tempdir().unwrap();
    let inner = root.path().join("outer/inner");
    fs::create_dir_all(inner.join(".git")).unwrap();
    let up = inner.join("..");
    let error = project_root(&up).unwrap_err();
    assert!(error.message.ends_with("is not in a git repository"));

    fs::create_dir(root.path().join("outer/.git")).unwrap();
    assert_eq!(
        fs::canonicalize(project_root(&up).unwrap()).unwrap(),
        fs::canonicalize(root.path().join("outer")).unwrap()
    );
    assert!(project_root(&root.path().join("nowhere/..")).is_err());
}

#[test]
fn given_an_agent_id_when_parsed_then_it_reads_back_and_another_word_does_not() {
    for agent in Agent::ALL {
        assert_eq!(Agent::from_id(agent.id()), Some(agent));
    }
    assert_eq!(Agent::from_id("Claude"), None);
}
