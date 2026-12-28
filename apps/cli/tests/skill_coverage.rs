//! A feature the skill does not mention is one no agent uses. What preman can do is listed here from
//! its help, its request kinds and its guide, and each must be in the skill or in a list below that
//! says why not (record 148, `docs/process/updating-the-skill.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use preman_skill::Skill;
use preman_workspace::request_file::RUNNABLE_KINDS;

const HELP: &str = include_str!("../src/help.txt");
/// The commands whose sub-commands stand in a help of their own.
const OWN_HELP: [&str; 3] = ["connections", "flow", "mock"];
/// The commands whose sub-commands stand in the help of preman itself.
const IN_HELP: [&str; 2] = ["env", "protos"];

/// Commands the skill leaves out, and why.
const LEFT_OUT: [(&str, &str); 3] = [
    ("skill", "an agent that reads the skill has it"),
    ("open", "opens a window on the user's screen"),
    (
        "connections duplicate",
        "a copy is one more entry in a file the skill explains",
    ),
];

/// The page of the skill that covers each page of the guide, or why none does.
const GUIDE: [(&str, Result<&str, &str>); 17] = [
    ("cli", Ok("running")),
    ("connections", Ok("connections")),
    ("desktop", Err("for a person at the window")),
    ("diagnostics", Err("for a person who reports a bug")),
    ("flows", Ok("flows")),
    ("history", Ok("running")),
    ("import-and-copy", Ok("running")),
    ("install", Err("an agent that has the skill has preman")),
    ("lint", Ok("workflow")),
    ("mcp", Ok("mcp")),
    ("migrate", Ok("running")),
    ("mock", Ok("mock")),
    ("protos", Ok("grpc")),
    ("redis", Ok("redis")),
    ("skill", Err("how to install the skill itself")),
    ("sql", Ok("sql")),
    ("websocket", Ok("websocket")),
];

/// The words after `  preman ` on a usage line, up to the first that is not a plain word.
fn usage<'a>(help: &'a str, prefix: &'a str) -> impl Iterator<Item = &'a str> {
    help.lines()
        .filter_map(move |line| line.strip_prefix("  preman ")?.strip_prefix(prefix))
        .filter_map(|rest| rest.split([' ', '[']).next())
        .filter(|word| word.starts_with(|first: char| first.is_ascii_lowercase()))
}

fn commands() -> BTreeSet<String> {
    let mut found: BTreeSet<String> = usage(HELP, "").map(str::to_owned).collect();
    for command in IN_HELP {
        let subs: Vec<String> = usage(HELP, &format!("{command} "))
            .map(|sub| format!("{command} {sub}"))
            .collect();
        assert!(subs.len() > 1, "no sub-commands of {command}");
        found.extend(subs);
    }
    for command in OWN_HELP {
        let output = Command::new(env!("CARGO_BIN_EXE_preman"))
            .args([command, "--help"])
            .output()
            .expect("preman runs");
        let help = String::from_utf8(output.stdout).expect("text");
        let subs: Vec<String> = usage(&help, &format!("{command} "))
            .map(|sub| format!("{command} {sub}"))
            .collect();
        assert!(subs.len() > 3, "no sub-commands in\n{help}");
        found.extend(subs);
    }
    found
}

/// Whether `text` holds `words` and then no more of the same word.
fn names(text: &str, words: &str) -> bool {
    text.match_indices(words).any(|(at, _)| {
        !text[at + words.len()..].starts_with(|next: char| next.is_alphanumeric() || next == '-')
    })
}

#[test]
fn given_every_command_of_preman_when_the_skill_is_searched_then_it_is_named_or_left_out_for_a_reason()
 {
    let skill = Skill::embedded("0.0.0");
    let commands = commands();
    assert!(commands.len() > 20, "{commands:?}");
    for command in &commands {
        let named = skill
            .files()
            .values()
            .any(|text| names(text, &format!("preman {command}")));
        let left_out = LEFT_OUT.iter().any(|(name, _)| name == command);
        assert!(
            named || left_out,
            "the skill does not say `preman {command}` exists: see docs/process/updating-the-skill.md"
        );
        assert!(
            !(named && left_out),
            "`{command}` is in the skill now: take it off LEFT_OUT"
        );
    }
    for (name, _) in LEFT_OUT {
        assert!(commands.contains(name), "there is no `preman {name}`");
    }
}

#[test]
fn given_every_request_kind_when_the_skill_is_searched_then_an_example_has_it() {
    let skill = Skill::embedded("0.0.0");
    for kind in RUNNABLE_KINDS {
        let example = format!("\n$kind: {kind}\n");
        assert!(
            skill.files().values().any(|text| text.contains(&example)),
            "no example in the skill is a {kind}"
        );
    }
}

#[test]
fn given_every_page_of_the_guide_when_looked_up_then_a_page_of_the_skill_covers_it_or_a_reason_says_why()
 {
    let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide");
    let pages: BTreeSet<String> = std::fs::read_dir(guide)
        .expect("the guide")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    let known: BTreeMap<&str, Result<&str, &str>> = GUIDE.into_iter().collect();
    let skill = Skill::embedded("0.0.0");
    for page in &pages {
        let covered = known.get(page.as_str()).unwrap_or_else(|| {
            panic!("docs/guide/{page}.md is new: see docs/process/updating-the-skill.md")
        });
        if let Ok(reference) = covered {
            let file = format!("references/{reference}.md");
            assert!(skill.files().contains_key(&file), "the skill has no {file}");
        }
    }
    for page in known.keys() {
        assert!(pages.contains(*page), "docs/guide/{page}.md is gone");
    }
}
