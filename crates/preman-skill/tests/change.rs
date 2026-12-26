//! What an install and a removal do to each thing that can be at the skill folder.

use std::fs;
use std::path::Path;

use preman_skill::{
    Agent, Installed, MANIFEST_FILE, Machine, Place, Platform, Removed, Scope, Skill, State,
    Updated, inspect, install, install_over, places, remove, remove_over, update,
};
use tempfile::TempDir;

struct Home {
    root: TempDir,
    place: Place,
}

fn place_in(home: &Path, scope: &Scope) -> Place {
    let machine = Machine::new(
        Platform::Unix,
        |name| (name == "HOME").then(|| home.into()),
        None,
    )
    .unwrap();
    places(&machine, scope, &[Agent::Claude]).remove(0)
}

fn home() -> Home {
    let root = tempfile::tempdir().unwrap();
    let place = place_in(root.path(), &Scope::Home);
    Home { root, place }
}

impl Home {
    fn dir(&self) -> &Path {
        &self.place.dir
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.dir().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.dir().join(path)).unwrap()
    }

    fn state(&self, skill: &Skill) -> State {
        inspect(skill, &self.place).unwrap()
    }

    fn install(&self, skill: &Skill) -> Installed {
        install(skill, &self.place, false).unwrap()
    }

    /// Nothing but the skill folder is left beside it.
    fn assert_no_leftovers(&self) {
        let names: Vec<_> = fs::read_dir(self.dir().parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with('.'))
            .collect();
        assert!(names.is_empty(), "{names:?}");
    }
}

fn first() -> Skill {
    Skill::new(
        "1.0.0",
        [
            ("SKILL.md", "one\n"),
            ("references/a.md", "a\n"),
            ("references/gone.md", "gone\n"),
        ],
    )
}

fn second() -> Skill {
    Skill::new(
        "1.1.0",
        [
            ("SKILL.md", "two\n"),
            ("references/a.md", "a\n"),
            ("references/new.md", "new\n"),
        ],
    )
}

fn new() -> Installed {
    Installed::New { kept: vec![] }
}

fn changed(files: &[&str], update: bool) -> State {
    State::Changed {
        version: "1.0.0".into(),
        files: files.iter().map(|file| (*file).to_owned()).collect(),
        update,
    }
}

/// The same files as `skill`, from another preman.
fn same_skill(skill: &Skill, version: &str) -> Skill {
    let files = skill.files().iter();
    Skill::new(version, files.map(|(p, t)| (p.as_str(), t.as_str())))
}

#[test]
fn given_nothing_when_installed_then_every_file_is_there_and_a_second_install_changes_nothing() {
    let home = home();
    assert_eq!(home.state(&first()), State::NotInstalled);
    assert_eq!(home.install(&first()), new());
    for (path, text) in first().files() {
        assert_eq!(&home.read(path), text);
    }
    assert_eq!(home.state(&first()), State::Installed);
    let written = fs::metadata(home.dir()).unwrap().modified().unwrap();
    assert_eq!(home.install(&first()), Installed::Unchanged);
    assert_eq!(
        fs::metadata(home.dir()).unwrap().modified().unwrap(),
        written
    );
    home.assert_no_leftovers();
}

#[test]
fn given_an_older_untouched_copy_when_installed_then_it_is_updated_and_its_old_files_go() {
    let home = home();
    home.install(&first());
    home.write("notes/mine.md", "mine\n");
    assert_eq!(
        home.state(&second()),
        State::Older {
            version: "1.0.0".into()
        }
    );
    assert_eq!(
        home.install(&second()),
        Installed::Updated {
            from: "1.0.0".into(),
            kept: vec!["notes/mine.md".into()]
        }
    );
    assert_eq!(home.read("SKILL.md"), "two\n");
    assert_eq!(home.read("references/new.md"), "new\n");
    assert!(!home.dir().join("references/gone.md").exists());
    assert_eq!(home.read("notes/mine.md"), "mine\n");
    assert_eq!(home.state(&second()), State::Installed);
    home.assert_no_leftovers();
}

#[test]
fn given_a_changed_copy_when_installed_then_it_is_refused_until_forced() {
    let home = home();
    home.install(&first());
    home.write("SKILL.md", "my own words\n");
    fs::remove_file(home.dir().join("references/a.md")).unwrap();
    home.write("mine.md", "mine\n");
    let files = ["SKILL.md", "references/a.md"];
    for skill in [first(), second()] {
        let state = changed(&files, skill == second());
        assert_eq!(home.state(&skill), state);
        assert_eq!(home.install(&skill), Installed::Refused(state.clone()));
        assert_eq!(
            remove(&skill, &home.place, false).unwrap(),
            Removed::Refused(state.clone())
        );
    }
    assert_eq!(home.read("SKILL.md"), "my own words\n");
    assert!(!home.dir().join("references/a.md").exists());

    assert_eq!(
        install(&second(), &home.place, true).unwrap(),
        Installed::Replaced {
            was: changed(&files, true),
            kept: vec!["mine.md".into()]
        }
    );
    assert_eq!(home.read("SKILL.md"), "two\n");
    assert_eq!(home.read("mine.md"), "mine\n");
    assert_eq!(home.state(&second()), State::Installed);
}

#[test]
fn given_a_yes_when_the_same_state_is_there_then_it_counts_and_otherwise_nothing_is_written() {
    let home = home();
    home.install(&first());
    home.write("SKILL.md", "mine\n");
    let seen = home.state(&second());

    // The person changed one more file after the question.
    home.write("references/a.md", "mine too\n");
    let now = home.state(&second());
    assert_ne!(seen, now);
    assert_eq!(
        install_over(&second(), &home.place, &seen).unwrap(),
        Installed::Refused(now.clone())
    );
    assert_eq!(
        remove_over(&second(), &home.place, &seen).unwrap(),
        Removed::Refused(now.clone())
    );
    assert_eq!(home.read("SKILL.md"), "mine\n");
    assert_eq!(home.read("references/a.md"), "mine too\n");

    assert_eq!(
        install_over(&second(), &home.place, &now).unwrap(),
        Installed::Replaced {
            was: now,
            kept: vec![]
        }
    );
    assert_eq!(home.state(&second()), State::Installed);
}

#[test]
fn given_a_yes_about_a_changed_copy_when_an_untouched_one_is_there_then_it_is_refused_too() {
    let home = home();
    home.install(&first());
    home.write("SKILL.md", "mine\n");
    let seen = home.state(&first());
    fs::remove_dir_all(home.dir()).unwrap();
    home.install(&second());

    let now = home.state(&first());
    assert_eq!(
        now,
        State::Newer {
            version: "1.1.0".into()
        }
    );
    assert_eq!(
        install_over(&first(), &home.place, &seen).unwrap(),
        Installed::Refused(now.clone())
    );
    assert_eq!(
        remove_over(&first(), &home.place, &seen).unwrap(),
        Removed::Refused(now)
    );
    assert_eq!(home.read("SKILL.md"), "two\n");
}

#[test]
fn given_an_added_file_where_the_next_version_ships_one_when_installed_then_it_is_refused() {
    let home = home();
    home.install(&first());
    home.write("references/new.md", "my notes\n");
    assert_eq!(home.state(&first()), State::Installed);
    assert_eq!(
        home.install(&second()),
        Installed::Refused(changed(&["references/new.md"], true))
    );
    assert_eq!(home.read("references/new.md"), "my notes\n");
}

#[test]
fn given_windows_line_endings_when_inspected_then_the_copy_is_not_changed() {
    let home = home();
    home.install(&first());
    home.write("SKILL.md", "one\r\n");
    assert_eq!(home.state(&first()), State::Installed);
}

#[test]
fn given_a_copy_from_a_later_preman_when_installed_then_it_is_refused_until_forced() {
    let home = home();
    home.install(&second());
    let newer = State::Newer {
        version: "1.1.0".into(),
    };
    assert_eq!(home.install(&first()), Installed::Refused(newer.clone()));
    assert_eq!(home.read("SKILL.md"), "two\n");
    assert_eq!(
        install(&first(), &home.place, true).unwrap(),
        Installed::Replaced {
            was: newer,
            kept: vec![]
        }
    );
    assert_eq!(home.read("SKILL.md"), "one\n");
}

#[test]
fn given_the_same_skill_from_another_version_when_inspected_then_it_is_installed() {
    let home = home();
    home.install(&first());
    assert_eq!(home.state(&same_skill(&first(), "2.0.0")), State::Installed);
}

#[test]
fn given_a_folder_preman_did_not_write_when_changed_then_it_is_refused_until_forced() {
    let home = home();
    home.write("SKILL.md", "somebody else's\n");
    home.write("scripts/run.sh", "echo\n");
    let foreign = State::Foreign {
        files: vec!["SKILL.md".into()],
    };
    assert_eq!(home.install(&first()), Installed::Refused(foreign.clone()));
    assert_eq!(
        remove(&first(), &home.place, false).unwrap(),
        Removed::Refused(foreign.clone())
    );
    assert_eq!(home.read("SKILL.md"), "somebody else's\n");
    assert!(!home.dir().join(MANIFEST_FILE).exists());

    assert_eq!(
        install(&first(), &home.place, true).unwrap(),
        Installed::Replaced {
            was: foreign,
            kept: vec!["scripts/run.sh".into()]
        }
    );
    assert_eq!(home.read("scripts/run.sh"), "echo\n");
}

#[test]
fn given_the_same_files_from_another_tool_when_installed_then_the_next_version_updates_them() {
    let home = home();
    for (path, text) in first().files() {
        home.write(path, text);
    }
    assert_eq!(home.state(&first()), State::Installed);
    assert_eq!(home.install(&first()), Installed::Unchanged);
    assert!(matches!(home.install(&second()), Installed::Updated { .. }));
}

#[test]
fn given_an_installed_copy_when_removed_then_the_folder_goes_and_other_skills_stay() {
    let home = home();
    home.install(&first());
    let other = home.dir().parent().unwrap().join("other/SKILL.md");
    fs::create_dir(other.parent().unwrap()).unwrap();
    fs::write(&other, "other\n").unwrap();
    home.write(".DS_Store", "");
    assert_eq!(
        remove(&second(), &home.place, false).unwrap(),
        Removed::Removed { kept: vec![] }
    );
    assert!(!home.dir().exists());
    assert_eq!(fs::read_to_string(other).unwrap(), "other\n");
    assert_eq!(
        remove(&first(), &home.place, false).unwrap(),
        Removed::NotInstalled
    );
    home.assert_no_leftovers();
}

#[test]
fn given_added_files_when_removed_then_they_stay_and_a_new_install_keeps_them() {
    let home = home();
    home.install(&first());
    home.write("references/mine.md", "mine\n");
    let kept = vec!["references/mine.md".to_owned()];
    assert_eq!(
        remove(&first(), &home.place, false).unwrap(),
        Removed::Removed { kept: kept.clone() }
    );
    assert_eq!(home.read("references/mine.md"), "mine\n");
    assert!(!home.dir().join("SKILL.md").exists());
    assert!(!home.dir().join(MANIFEST_FILE).exists());
    assert_eq!(home.state(&first()), State::NotInstalled);
    assert_eq!(home.install(&first()), Installed::New { kept });
}

#[test]
fn given_a_manifest_that_names_a_file_outside_when_removed_then_it_is_not_believed() {
    let home = home();
    home.install(&first());
    let outside = home.root.path().join("precious");
    fs::write(&outside, "precious\n").unwrap();
    let manifest = home
        .read(MANIFEST_FILE)
        .replace("references/gone.md", "../../../precious");
    home.write(MANIFEST_FILE, &manifest);
    // It is no manifest of preman's then, but a file in the place of one.
    let foreign = State::Foreign {
        files: vec![MANIFEST_FILE.into()],
    };
    assert_eq!(home.install(&first()), Installed::Refused(foreign));
    assert_eq!(
        remove(&first(), &home.place, true).unwrap(),
        Removed::Removed { kept: vec![] }
    );
    assert_eq!(fs::read_to_string(outside).unwrap(), "precious\n");
}

fn assert_blocked(home: &Home, path: &Path) {
    for force in [false, true] {
        for refused in [
            match install(&first(), &home.place, force).unwrap() {
                Installed::Refused(state) => state,
                other => panic!("{other:?}"),
            },
            match remove(&first(), &home.place, force).unwrap() {
                Removed::Refused(state) => state,
                other => panic!("{other:?}"),
            },
        ] {
            assert!(
                matches!(&refused, State::Blocked { path: at, .. } if at == path),
                "{refused:?}"
            );
        }
    }
}

#[test]
fn given_a_file_where_a_folder_goes_when_forced_then_it_is_still_refused() {
    let home = home();
    fs::write(home.root.path().join(".claude"), "a file\n").unwrap();
    assert_blocked(&home, &home.root.path().join(".claude"));

    fs::remove_file(home.root.path().join(".claude")).unwrap();
    fs::create_dir_all(home.dir().parent().unwrap()).unwrap();
    fs::write(home.dir(), "a file\n").unwrap();
    assert_blocked(&home, home.dir());
    assert_eq!(fs::read_to_string(home.dir()).unwrap(), "a file\n");
}

#[test]
fn given_a_folder_where_a_file_goes_when_forced_then_it_is_still_refused() {
    let home = home();
    home.write("SKILL.md/notes.md", "mine\n");
    assert_blocked(&home, &home.dir().join("SKILL.md"));
    assert_eq!(home.read("SKILL.md/notes.md"), "mine\n");
}

#[test]
fn given_a_killed_install_when_run_again_then_the_old_folder_comes_back_first() {
    let home = home();
    home.install(&first());
    home.write("mine.md", "mine\n");
    let old = home.dir().with_file_name(".preman-collection.preman-old");
    fs::rename(home.dir(), &old).unwrap();
    assert_eq!(
        home.install(&second()),
        Installed::Updated {
            from: "1.0.0".into(),
            kept: vec!["mine.md".into()]
        }
    );
    home.assert_no_leftovers();
}

#[test]
fn given_a_killed_removal_when_run_again_then_half_a_skill_does_not_come_back() {
    let home = home();
    let gone = home.dir().with_file_name(".preman-collection.preman-gone");
    fs::create_dir_all(&gone).unwrap();
    fs::write(gone.join("SKILL.md"), "one\n").unwrap();
    assert_eq!(
        remove(&first(), &home.place, false).unwrap(),
        Removed::NotInstalled
    );
    home.assert_no_leftovers();
}

#[test]
fn given_a_changed_copy_when_inspected_then_only_another_later_skill_is_an_update() {
    let home = home();
    home.install(&first());
    home.write("SKILL.md", "my own words\n");
    // A release that did not touch the skill has nothing to offer.
    let state = home.state(&same_skill(&first(), "2.0.0"));
    assert_eq!(state, changed(&["SKILL.md"], false));
    assert_eq!(home.state(&second()), changed(&["SKILL.md"], true));

    // Neither has an earlier preman, whose skill is another one too.
    install(&second(), &home.place, true).unwrap();
    home.write("SKILL.md", "my own words\n");
    assert!(matches!(
        home.state(&first()),
        State::Changed { version, update: false, .. } if version == "1.1.0"
    ));
}

#[test]
fn given_an_older_copy_when_only_updated_then_it_is_replaced_and_added_files_stay() {
    let home = home();
    home.install(&first());
    home.write("mine.md", "mine\n");
    assert_eq!(
        update(&second(), &home.place).unwrap(),
        Updated::Updated {
            from: "1.0.0".into(),
            kept: vec!["mine.md".into()]
        }
    );
    assert_eq!(home.state(&second()), State::Installed);
    assert_eq!(home.read("mine.md"), "mine\n");
    home.assert_no_leftovers();
}

#[test]
fn given_nothing_installed_when_only_updated_then_not_even_a_folder_is_made() {
    let home = home();
    let left = Updated::Left(State::NotInstalled);
    assert_eq!(update(&second(), &home.place).unwrap(), left);
    assert_eq!(fs::read_dir(home.root.path()).unwrap().count(), 0);

    // The person removed the skill and kept a file: that is no reason to bring it back.
    home.write("mine.md", "mine\n");
    assert_eq!(update(&second(), &home.place).unwrap(), left);
    assert_eq!(fs::read_dir(home.dir()).unwrap().count(), 1);
}

#[test]
fn given_a_copy_that_is_not_an_older_one_when_only_updated_then_nothing_in_it_is_written() {
    let files = |home: &Home| {
        let mut files: Vec<_> = fs::read_dir(home.dir())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .map(|path| (fs::read(&path).unwrap(), path))
            .collect();
        files.sort();
        files
    };
    let mut seen = Vec::new();
    let prepare: [fn(&Home); 5] = [
        |home| drop(home.install(&second())),
        |home| {
            home.install(&first());
            home.write("SKILL.md", "my own words\n");
        },
        |home| home.write("SKILL.md", "somebody else's\n"),
        |home| drop(home.install(&same_skill(&first(), "2.0.0"))),
        |home| home.write("SKILL.md/notes.md", "mine\n"),
    ];
    for prepare in prepare {
        let home = home();
        prepare(&home);
        let (before, state) = (files(&home), home.state(&second()));
        assert_eq!(
            update(&second(), &home.place).unwrap(),
            Updated::Left(state.clone())
        );
        assert_eq!(files(&home), before);
        home.assert_no_leftovers();
        seen.push(state);
    }
    assert!(
        matches!(
            seen[..],
            [
                State::Installed,
                State::Changed { .. },
                State::Foreign { .. },
                State::Newer { .. },
                State::Blocked { .. }
            ]
        ),
        "{seen:?}"
    );
}

#[test]
fn given_a_killed_update_when_only_updated_then_it_is_finished_whatever_the_copy_was() {
    for (edited, expected) in [
        (
            false,
            Updated::Updated {
                from: "1.0.0".into(),
                kept: vec!["mine.md".into()],
            },
        ),
        (true, Updated::Left(changed(&["SKILL.md"], true))),
    ] {
        let home = home();
        home.install(&first());
        home.write("mine.md", "mine\n");
        if edited {
            home.write("SKILL.md", "my own words\n");
        }
        // Killed between the two renames: the old folder is aside, the new one not yet in.
        let aside = |name| home.dir().with_file_name(name);
        fs::rename(home.dir(), aside(".preman-collection.preman-old")).unwrap();
        fs::create_dir(aside(".preman-collection.preman-new")).unwrap();
        fs::write(aside(".preman-collection.preman-new/SKILL.md"), "tw").unwrap();

        assert_eq!(update(&second(), &home.place).unwrap(), expected);
        assert_eq!(home.read("mine.md"), "mine\n");
        let text = if edited { "my own words\n" } else { "two\n" };
        assert_eq!(home.read("SKILL.md"), text);
        home.assert_no_leftovers();
    }
}

#[test]
fn given_many_at_once_when_they_change_one_folder_then_each_leaves_one_whole_skill() {
    const ROUNDS: usize = 40;
    let home = home();
    home.install(&first());
    home.write("mine.md", "mine\n");
    let place = &home.place;
    std::thread::scope(|scope| {
        scope.spawn(|| (0..ROUNDS).for_each(|_| drop(update(&second(), place).unwrap())));
        scope.spawn(|| (0..ROUNDS).for_each(|_| drop(install(&second(), place, false).unwrap())));
        scope.spawn(|| (0..ROUNDS).for_each(|_| drop(install(&first(), place, true).unwrap())));
        scope.spawn(|| (0..ROUNDS).for_each(|_| drop(remove(&first(), place, false).unwrap())));
    });
    assert_eq!(home.read("mine.md"), "mine\n");
    home.assert_no_leftovers();
    assert!(
        [first(), second()]
            .iter()
            .any(|skill| matches!(home.state(skill), State::Installed | State::NotInstalled)),
        "{:?}",
        home.state(&second())
    );
}

/// Whether this disk takes the two names for one: another case does on most Macs and on Windows,
/// another Unicode form on a Mac.
fn is_one_name(home: &Home, name: &str, other: &str) -> bool {
    let probe = home.root.path().join("probe");
    let file = probe.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "").unwrap();
    let one = probe.join(other).exists();
    fs::remove_dir_all(probe).unwrap();
    one
}

/// A later skill than `first`, with a file `name` unless that is one every skill has.
fn shipping(name: &str) -> Skill {
    let mut files = vec![("SKILL.md", "two\n")];
    if !["SKILL.md", MANIFEST_FILE].contains(&name) {
        files.push((name, "new\n"));
    }
    Skill::new("1.1.0", files)
}

/// A name preman writes, and another spelling of it that a person used.
const SPELLINGS: [(&str, &str); 5] = [
    ("SKILL.md", "skill.md"),
    ("references/http.md", "references/HTTP.md"),
    ("references/http.md", "References/http.md"),
    ("caf\u{e9}.md", "cafe\u{301}.md"),
    (MANIFEST_FILE, ".PREMAN-SKILL.json"),
];

fn files_of(state: &State) -> &[String] {
    match state {
        State::Changed { files, .. } | State::Foreign { files } => files,
        other => panic!("{other:?}"),
    }
}

#[test]
fn given_a_persons_file_under_another_spelling_when_not_forced_then_it_is_never_lost() {
    for (ours, theirs) in SPELLINGS {
        for (older, only_update) in [(false, false), (false, true), (true, false), (true, true)] {
            let home = home();
            let skill = shipping(ours);
            let one = is_one_name(&home, ours, theirs);
            if older {
                home.install(&first());
            }
            home.write(theirs, "mine\n");
            let context = format!("{theirs}, older: {older}, only update: {only_update}");
            let left = if only_update {
                match update(&skill, &home.place).unwrap() {
                    Updated::Left(state) => Some(state),
                    Updated::Updated { kept, .. } => {
                        assert_eq!(kept, [theirs], "{context}");
                        None
                    }
                }
            } else {
                match home.install(&skill) {
                    Installed::Refused(state) => Some(state),
                    Installed::New { kept } | Installed::Updated { kept, .. } => {
                        assert_eq!(kept, [theirs], "{context}");
                        None
                    }
                    other => panic!("{context}: {other:?}"),
                }
            };
            assert_eq!(home.read(theirs), "mine\n", "{context}");
            match left {
                Some(State::NotInstalled) => assert!(!one && !older && only_update, "{context}"),
                Some(state) => {
                    assert!(one, "{context}: {state:?}");
                    assert!(files_of(&state).contains(&ours.to_owned()), "{context}");
                }
                None => {
                    assert!(!one, "{context}");
                    assert_eq!(home.state(&skill), State::Installed, "{context}");
                }
            }
            home.assert_no_leftovers();
        }
    }
}

#[test]
fn given_a_persons_file_under_another_spelling_when_forced_then_it_gives_way_only_to_its_own_name()
{
    for (ours, theirs) in SPELLINGS {
        let home = home();
        let skill = shipping(ours);
        let one = is_one_name(&home, ours, theirs);
        let kept = if one { vec![] } else { vec![theirs.to_owned()] };
        home.write(theirs, "mine\n");
        match install(&skill, &home.place, true).unwrap() {
            Installed::New { kept: found } | Installed::Replaced { kept: found, .. } => {
                assert_eq!(found, kept, "{theirs}");
            }
            other => panic!("{theirs}: {other:?}"),
        }
        assert_eq!(home.state(&skill), State::Installed, "{theirs}");
        assert_eq!(home.read("SKILL.md"), "two\n", "{theirs}");
        assert_eq!(home.read(theirs) == "mine\n", !one, "{theirs}");

        home.write(theirs, "mine\n");
        assert_eq!(
            remove(&skill, &home.place, true).unwrap(),
            Removed::Removed { kept },
            "{theirs}"
        );
        assert_eq!(home.dir().exists(), !one, "{theirs}");
        home.assert_no_leftovers();
    }
}

#[test]
fn given_a_copy_whose_file_got_another_case_when_removed_then_nothing_of_it_is_left_behind() {
    let home = home();
    if !is_one_name(&home, "SKILL.md", "skill.md") {
        return;
    }
    for name in ["skill.md", "References"] {
        home.install(&first());
        let from = first().files().keys().find_map(|path| {
            let part = path.split('/').next()?;
            part.eq_ignore_ascii_case(name).then(|| part.to_owned())
        });
        fs::rename(home.dir().join(from.unwrap()), home.dir().join(name)).unwrap();
        assert_eq!(home.state(&first()), State::Installed);
        assert_eq!(
            remove(&first(), &home.place, false).unwrap(),
            Removed::Removed { kept: vec![] }
        );
        assert!(!home.dir().exists());
    }
}

/// A saved old folder, and another tool put a skill folder in its place meanwhile.
fn saved_beside_another(home: &Home, path: &str, text: &str) -> std::path::PathBuf {
    home.install(&first());
    home.write(path, text);
    let old = home.dir().with_file_name(".preman-collection.preman-old");
    fs::rename(home.dir(), &old).unwrap();
    for (path, text) in first().files() {
        home.write(path, text);
    }
    old
}

#[test]
fn given_a_saved_old_folder_with_the_persons_files_when_anything_runs_then_it_stays_and_is_named() {
    for (path, text) in [("mine.md", "mine\n"), ("SKILL.md", "my own words\n")] {
        let home = home();
        let old = saved_beside_another(&home, path, text);
        let errors = [
            install(&second(), &home.place, true).unwrap_err(),
            update(&second(), &home.place).unwrap_err(),
            remove(&first(), &home.place, true).unwrap_err(),
        ];
        for error in errors {
            let details = error.details.join("\n");
            assert!(details.contains(&old.display().to_string()), "{details}");
            assert!(details.contains(path), "{details}");
            assert!(details.ends_with("nothing in it was changed"), "{details}");
        }
        assert_eq!(fs::read_to_string(old.join(path)).unwrap(), text);
        assert_eq!(home.read("SKILL.md"), "one\n");
    }
}

#[test]
fn given_a_saved_old_folder_whose_files_are_all_in_place_when_anything_runs_then_it_goes() {
    let home = home();
    saved_beside_another(&home, "mine.md", "mine\n");
    home.write("mine.md", "mine\n");
    assert_eq!(home.install(&first()), Installed::Unchanged);
    assert_eq!(home.read("mine.md"), "mine\n");
    home.assert_no_leftovers();
}

#[cfg(windows)]
mod windows_lock {
    use std::os::windows::fs::{OpenOptionsExt, symlink_dir, symlink_file};
    use std::path::PathBuf;

    use super::*;

    fn lock_of(home: &Home) -> PathBuf {
        home.dir().with_file_name(".preman-skill.lock")
    }

    fn assert_updates(home: &Home) {
        assert!(matches!(
            update(&second(), &home.place).unwrap(),
            Updated::Updated { .. }
        ));
    }

    #[test]
    fn given_a_lock_left_by_a_power_cut_when_installing_then_it_works_and_the_lock_goes() {
        let home = home();
        fs::create_dir_all(home.dir().parent().unwrap()).unwrap();
        fs::write(lock_of(&home), "").unwrap();
        home.install(&first());
        assert_eq!(home.read("SKILL.md"), "one\n");
        home.assert_no_leftovers();
    }

    #[test]
    fn given_a_link_named_like_the_lock_when_updating_then_it_and_its_target_stay() {
        for text in ["", "mine\n"] {
            let home = home();
            home.install(&first());
            let target = home.root.path().join("mine");
            fs::write(&target, text).unwrap();
            symlink_file(&target, lock_of(&home)).unwrap();
            assert_updates(&home);
            assert_eq!(fs::read_to_string(&target).unwrap(), text);
            assert_eq!(fs::read_link(lock_of(&home)).unwrap(), target);
        }
    }

    #[test]
    fn given_a_dangling_link_named_like_the_lock_when_updating_then_no_target_is_made() {
        let home = home();
        home.install(&first());
        let target = home.root.path().join("absent");
        symlink_file(&target, lock_of(&home)).unwrap();
        assert_updates(&home);
        assert!(!target.exists());
        assert_eq!(fs::read_link(lock_of(&home)).unwrap(), target);
    }

    #[test]
    fn given_a_persons_file_named_like_the_lock_when_updating_then_it_stays() {
        let home = home();
        home.install(&first());
        fs::write(lock_of(&home), "mine\n").unwrap();
        assert_updates(&home);
        assert_eq!(fs::read_to_string(lock_of(&home)).unwrap(), "mine\n");
    }

    #[test]
    fn given_a_folder_named_like_the_lock_when_updating_then_it_is_named_and_stays() {
        let home = home();
        home.install(&first());
        let target = home.root.path().join("folder");
        for linked in [false, true] {
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("mine.md"), "mine\n").unwrap();
            if linked {
                symlink_dir(&target, lock_of(&home)).unwrap();
            } else {
                fs::rename(&target, lock_of(&home)).unwrap();
            }
            let error = update(&second(), &home.place).unwrap_err();
            let details = error.details.join("\n");
            assert!(details.contains(".preman-skill.lock"), "{details}");
            assert!(details.ends_with("nothing in it was changed"), "{details}");
            let mine = lock_of(&home).join("mine.md");
            assert_eq!(fs::read_to_string(mine).unwrap(), "mine\n");
            assert_eq!(home.read("SKILL.md"), "one\n");
            if !linked {
                fs::remove_dir_all(lock_of(&home)).unwrap();
            }
        }
    }

    #[test]
    fn given_a_held_lock_when_updating_then_the_error_says_who_and_nothing_changes() {
        for text in ["", "mine\n"] {
            let home = home();
            home.install(&first());
            fs::write(lock_of(&home), text).unwrap();
            let held = fs::File::options()
                .write(true)
                .share_mode(0)
                .open(lock_of(&home))
                .unwrap();
            let error = update(&second(), &home.place).unwrap_err();
            let details = error.details.join("\n");
            assert!(
                details.contains("another preman is changing it"),
                "{details}"
            );
            assert!(details.ends_with("nothing in it was changed"), "{details}");
            assert_eq!(home.read("SKILL.md"), "one\n");
            drop(held);
            assert_updates(&home);
        }
    }
}

#[cfg(unix)]
mod links_and_failures {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    use super::*;

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A folder of the person's, with a link to it at the skill's place.
    fn linked(home: &Home, text: &str) -> PathBuf {
        let target = home.root.path().join("dotfiles/preman-collection");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("SKILL.md"), text).unwrap();
        fs::create_dir_all(home.dir().parent().unwrap()).unwrap();
        symlink(&target, home.dir()).unwrap();
        target
    }

    #[test]
    fn given_a_linked_skill_when_forced_then_only_the_link_is_replaced() {
        let home = home();
        let target = linked(&home, "in my dotfiles\n");
        let state = State::Linked {
            to: target.clone(),
            current: false,
        };
        assert_eq!(home.install(&first()), Installed::Refused(state.clone()));
        assert_eq!(
            remove(&first(), &home.place, false).unwrap(),
            Removed::Refused(state.clone())
        );
        assert_eq!(
            install(&first(), &home.place, true).unwrap(),
            Installed::Replaced {
                was: state,
                kept: vec![]
            }
        );
        assert!(!home.dir().is_symlink());
        assert_eq!(home.state(&first()), State::Installed);
        assert_eq!(
            fs::read_to_string(target.join("SKILL.md")).unwrap(),
            "in my dotfiles\n"
        );
        home.assert_no_leftovers();
    }

    #[test]
    fn given_a_yes_about_a_link_when_a_folder_is_there_then_the_folder_stays() {
        let home = home();
        linked(&home, "in my dotfiles\n");
        let seen = home.state(&first());
        fs::remove_file(home.dir()).unwrap();
        home.write("SKILL.md", "mine\n");

        assert!(matches!(
            remove_over(&first(), &home.place, &seen).unwrap(),
            Removed::Refused(State::Foreign { .. })
        ));
        assert!(matches!(
            install_over(&first(), &home.place, &seen).unwrap(),
            Installed::Refused(State::Foreign { .. })
        ));
        assert_eq!(home.read("SKILL.md"), "mine\n");
    }

    #[test]
    fn given_an_older_copy_behind_a_link_when_only_updated_then_nothing_goes_through_it() {
        let home = home();
        let target = linked(&home, "one\n");
        assert!(matches!(
            update(&second(), &home.place).unwrap(),
            Updated::Left(State::Linked { current: false, .. })
        ));
        assert!(home.dir().is_symlink());
        assert_eq!(fs::read_dir(target).unwrap().count(), 1);
    }

    #[test]
    fn given_another_preman_never_lets_go_when_updated_then_it_is_an_error_that_says_so() {
        let home = home();
        home.install(&first());
        let held = fs::File::open(home.dir().parent().unwrap()).unwrap();
        held.lock().unwrap();
        let error = update(&second(), &home.place).unwrap_err();
        assert!(error.message.starts_with("cannot change "), "{error:?}");
        assert_eq!(
            error.details,
            [
                "another preman is changing it; try again in a moment",
                "nothing in it was changed"
            ]
        );
        drop(held);
        assert_eq!(home.state(&first()), State::Installed);
        assert!(matches!(
            update(&second(), &home.place).unwrap(),
            Updated::Updated { .. }
        ));
    }

    #[test]
    fn given_a_linked_skill_when_removal_is_forced_then_what_it_points_at_stays() {
        let home = home();
        let target = linked(&home, "in my dotfiles\n");
        assert_eq!(
            remove(&first(), &home.place, true).unwrap(),
            Removed::Removed { kept: vec![] }
        );
        assert!(!home.dir().is_symlink());
        assert!(target.join("SKILL.md").exists());
    }

    #[test]
    fn given_a_link_to_this_very_skill_when_installed_then_there_is_nothing_to_do() {
        let home = home();
        let real = home.root.path().join(".agents/skills/preman-collection");
        for (path, text) in first().files() {
            let file = real.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        fs::create_dir_all(home.dir().parent().unwrap()).unwrap();
        symlink("../../.agents/skills/preman-collection", home.dir()).unwrap();
        assert_eq!(home.install(&first()), Installed::Unchanged);
        assert!(home.dir().is_symlink());
        assert!(!real.join(MANIFEST_FILE).exists());
    }

    #[test]
    fn given_a_link_that_leads_nowhere_when_installed_then_it_is_refused() {
        let home = home();
        fs::create_dir_all(home.dir().parent().unwrap()).unwrap();
        symlink("/nowhere/at/all", home.dir()).unwrap();
        assert!(matches!(
            home.install(&first()),
            Installed::Refused(State::Linked { current: false, .. })
        ));
    }

    #[test]
    fn given_a_managed_file_is_a_link_when_forced_then_its_target_is_not_written() {
        let home = home();
        home.install(&first());
        let target = home.root.path().join("elsewhere.md");
        fs::write(&target, "one\n").unwrap();
        fs::remove_file(home.dir().join("SKILL.md")).unwrap();
        symlink(&target, home.dir().join("SKILL.md")).unwrap();
        assert_eq!(
            home.install(&second()),
            Installed::Refused(changed(&["SKILL.md"], true))
        );
        install(&second(), &home.place, true).unwrap();
        assert_eq!(home.read("SKILL.md"), "two\n");
        assert_eq!(fs::read_to_string(target).unwrap(), "one\n");
    }

    #[test]
    fn given_a_folder_of_the_skill_is_a_link_when_forced_then_it_is_still_refused() {
        let home = home();
        let elsewhere = home.root.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::create_dir_all(home.dir()).unwrap();
        symlink(&elsewhere, home.dir().join("references")).unwrap();
        assert_blocked(&home, &home.dir().join("references"));
        assert_eq!(fs::read_dir(elsewhere).unwrap().count(), 0);
    }

    #[test]
    fn given_an_added_link_when_updated_and_removed_then_it_stays_a_link() {
        let home = home();
        home.install(&first());
        let target = home.root.path().join("notes");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("a.md"), "a\n").unwrap();
        symlink(&target, home.dir().join("notes")).unwrap();
        home.install(&second());
        remove(&second(), &home.place, false).unwrap();
        assert_eq!(fs::read_link(home.dir().join("notes")).unwrap(), target);
        assert!(target.join("a.md").exists());
    }

    #[test]
    fn given_a_linked_skills_folder_when_installed_then_home_follows_it_and_a_project_does_not() {
        let home = home();
        let real = home.root.path().join("dotfiles/skills");
        fs::create_dir_all(&real).unwrap();
        fs::create_dir(home.root.path().join(".claude")).unwrap();
        symlink(&real, home.root.path().join(".claude/skills")).unwrap();
        assert_eq!(home.install(&first()), new());
        assert!(real.join("preman-collection/SKILL.md").exists());

        let repo = home.root.path().join("repo");
        fs::create_dir_all(repo.join(".claude")).unwrap();
        symlink(&real, repo.join(".claude/skills")).unwrap();
        let home = Home {
            place: place_in(home.root.path(), &Scope::Project(repo.clone())),
            root: home.root,
        };
        assert_blocked(&home, &repo.join(".claude/skills"));

        // A link that stays inside the repository is the project's own business.
        fs::remove_file(repo.join(".claude/skills")).unwrap();
        fs::create_dir(repo.join("skills")).unwrap();
        symlink("../skills", repo.join(".claude/skills")).unwrap();
        assert_eq!(home.install(&first()), new());
        assert!(repo.join("skills/preman-collection/SKILL.md").exists());
    }

    #[test]
    fn given_a_disk_that_says_no_when_updated_then_the_old_skill_is_whole() {
        let home = home();
        home.install(&first());
        // A file that cannot be copied fails the build of the new folder.
        home.write("mine.md", "mine\n");
        set_mode(&home.dir().join("mine.md"), 0o000);
        let error = install(&second(), &home.place, false).unwrap_err();
        set_mode(&home.dir().join("mine.md"), 0o644);
        assert!(error.message.starts_with("cannot change "), "{error:?}");
        home.assert_no_leftovers();
        assert_eq!(home.state(&first()), State::Installed);

        // A skills folder that cannot be written fails the first step.
        let skills = home.dir().parent().unwrap().to_path_buf();
        set_mode(&skills, 0o555);
        let failed = install(&second(), &home.place, false);
        let not_removed = remove(&first(), &home.place, false);
        set_mode(&skills, 0o755);
        assert!(failed.is_err() && not_removed.is_err());
        assert_eq!(home.state(&first()), State::Installed);
        assert_eq!(home.read("mine.md"), "mine\n");
    }

    #[test]
    fn given_a_first_install_that_fails_when_looked_at_then_there_is_no_half_skill() {
        let home = home();
        let skills = home.dir().parent().unwrap().to_path_buf();
        fs::create_dir_all(&skills).unwrap();
        set_mode(&skills, 0o555);
        assert!(install(&first(), &home.place, false).is_err());
        set_mode(&skills, 0o755);
        assert_eq!(fs::read_dir(&skills).unwrap().count(), 0);
    }

    #[test]
    fn given_a_link_named_like_a_file_of_ours_when_anything_runs_then_nothing_goes_through_it() {
        const TEXT: &str = "precious\n";
        let names = SPELLINGS.into_iter().flat_map(|(o, t)| [(o, o), (o, t)]);
        for (ours, theirs) in names {
            for (older, dangling) in [(false, false), (false, true), (true, false), (true, true)] {
                let home = home();
                let skill = shipping(ours);
                let one = ours == theirs || is_one_name(&home, ours, theirs);
                let context = format!("{theirs}, older: {older}, dangling: {dangling}");
                let outside = home.root.path().join("precious");
                if !dangling {
                    fs::write(&outside, TEXT).unwrap();
                }
                if older {
                    home.install(&first());
                }
                let link = home.dir().join(theirs);
                fs::create_dir_all(link.parent().unwrap()).unwrap();
                let _ = fs::remove_file(&link);
                symlink(&outside, &link).unwrap();
                let assert_outside = |step: &str| {
                    let found = fs::read_to_string(&outside).ok();
                    let expected = (!dangling).then(|| TEXT.to_owned());
                    assert_eq!(found, expected, "{context}: {step}");
                };

                let updated = update(&skill, &home.place).unwrap();
                assert_outside("update");
                assert_eq!(fs::read_link(&link).unwrap(), outside, "{context}");
                assert!(!one || matches!(updated, Updated::Left(_)), "{context}");
                let installed = home.install(&skill);
                assert_outside("install");
                assert_eq!(fs::read_link(&link).unwrap(), outside, "{context}");
                if one {
                    let Installed::Refused(state) = &installed else {
                        panic!("{context}: {installed:?}");
                    };
                    assert!(files_of(state).contains(&ours.to_owned()), "{context}");
                }

                install(&skill, &home.place, true).unwrap();
                assert_outside("install --force");
                assert_eq!(home.state(&skill), State::Installed, "{context}");
                assert_eq!(link.is_symlink(), !one, "{context}");
                remove(&skill, &home.place, true).unwrap();
                assert_outside("remove --force");
                // Without its manifest, what the older copy had is not known to be preman's.
                let unknown = older && ours == MANIFEST_FILE && one;
                assert_eq!(home.dir().exists(), !one || unknown, "{context}");
                home.assert_no_leftovers();
            }
        }
    }

    #[test]
    fn given_a_link_where_the_old_folder_is_saved_when_anything_runs_then_it_stays() {
        let home = home();
        home.install(&first());
        let old = home.dir().with_file_name(".preman-collection.preman-old");
        symlink(home.root.path(), &old).unwrap();
        assert!(update(&second(), &home.place).is_err());
        assert!(old.is_symlink());
        assert_eq!(home.state(&first()), State::Installed);
    }

    #[test]
    fn given_an_added_folder_that_is_read_only_when_updated_then_no_old_copy_stays_behind() {
        let home = home();
        home.install(&first());
        home.write("notes/mine.md", "mine\n");
        set_mode(&home.dir().join("notes"), 0o555);
        assert!(matches!(home.install(&second()), Installed::Updated { .. }));
        assert_eq!(home.read("notes/mine.md"), "mine\n");
        home.assert_no_leftovers();
    }

    #[test]
    fn given_a_link_to_a_folder_with_an_unreadable_part_when_inspected_then_it_is_a_link() {
        let home = home();
        let target = linked(&home, "in my dotfiles\n");
        fs::create_dir(target.join("locked")).unwrap();
        set_mode(&target.join("locked"), 0o000);
        let state = inspect(&first(), &home.place);
        set_mode(&target.join("locked"), 0o755);
        assert_eq!(
            state.unwrap(),
            State::Linked {
                to: target,
                current: false
            }
        );
    }
}
