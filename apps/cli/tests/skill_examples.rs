//! The skill teaches what preman does today (record 147): every example file in it goes into one
//! throwaway workspace that `preman list`, `lint --strict` and `protos --check` must accept, and
//! every command it names must exist and, where no server is needed, work on that workspace.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use preman_skill::Skill;

const HELP: &str = include_str!("../src/help.txt");

struct Block<'a> {
    page: &'a str,
    language: &'a str,
    text: String,
}

fn blocks(skill: &Skill) -> Vec<Block<'_>> {
    let mut found = Vec::new();
    for (page, text) in skill.files() {
        let mut open: Option<Block> = None;
        for line in text.lines() {
            match (&mut open, line.strip_prefix("```")) {
                (None, Some(language)) => {
                    open = Some(Block {
                        page,
                        language,
                        text: String::new(),
                    });
                }
                (Some(_), Some("")) => found.extend(open.take()),
                (Some(block), _) => block.text.extend([line, "\n"]),
                (None, None) => {}
            }
        }
        assert!(open.is_none(), "{page} has a block that does not end");
    }
    found
}

/// The path in an example's first line: `# postman/…` or `// api/…`.
fn path_of(block: &Block) -> String {
    let first = block.text.lines().next().unwrap_or_default();
    let path = first
        .strip_prefix("# ")
        .or_else(|| first.strip_prefix("// "))
        .unwrap_or_default();
    assert!(
        path.contains('/') && !path.contains(".."),
        "{}: an example must start with a comment that is its path, not {first:?}",
        block.page
    );
    path.to_owned()
}

fn preman(workspace: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_preman"))
        .args(args)
        .current_dir(workspace)
        .env("HOME", workspace)
        .env("XDG_CONFIG_HOME", workspace.join("config"))
        .env("PREMAN_PROFILE_DIR", workspace.join("profile"))
        .env("NO_COLOR", "1")
        .env_remove("FORCE_COLOR")
        .output()
        .expect("preman runs");
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

/// The workspace the skill's examples make together, and how many requests it has.
fn example_workspace(skill: &Skill) -> (tempfile::TempDir, usize) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let mut requests = 0;
    for block in blocks(skill) {
        if !matches!(block.language, "yaml" | "proto") {
            continue;
        }
        let path = path_of(&block);
        let file: PathBuf = dir.path().join(&path);
        assert!(!file.exists(), "{path} is in the skill twice");
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, &block.text).expect("an example");
        requests += usize::from(path.ends_with(".request.yaml"));
    }
    // What the examples point at and do not show.
    for (path, text) in [
        ("fixtures/receipt.txt", "paid\n"),
        ("third_party/proto/README", ""),
    ] {
        let file = dir.path().join(path);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, text).expect("a fixture");
    }
    (dir, requests)
}

/// Every line of the skill's `bash` blocks, with its page and without its comment.
fn command_lines(skill: &Skill) -> Vec<(&str, String)> {
    blocks(skill)
        .iter()
        .filter(|block| block.language == "bash")
        .flat_map(|block| {
            let command = |line: &str| {
                line.split(" #")
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            };
            block
                .text
                .lines()
                .map(move |line| (block.page, command(line)))
        })
        .collect()
}

#[test]
fn given_every_example_file_when_checked_as_one_workspace_then_preman_accepts_them() {
    let skill = Skill::embedded("0.0.0");
    let (dir, requests) = example_workspace(&skill);
    let (ok, list) = preman(dir.path(), &["list"]);
    assert!(ok, "{list}");
    for kind in [
        "http-request",
        "grpc",
        "sql-request",
        "redis-request",
        "kafka-request",
    ] {
        assert!(list.contains(kind), "no {kind} in\n{list}");
    }
    let (ok, lint) = preman(dir.path(), &["lint", "--strict", "-v"]);
    assert!(ok, "{lint}");
    assert!(
        lint.contains(&format!("{requests} requests checked")),
        "{lint}"
    );
    for args in [&["protos", "--check"][..], &["connections"]] {
        let (ok, text) = preman(dir.path(), args);
        assert!(ok, "{text}");
    }
}

#[test]
fn given_every_command_line_in_the_skill_when_looked_up_then_the_help_has_it() {
    let skill = Skill::embedded("0.0.0");
    let options: BTreeSet<&str> = HELP
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '[' | ']' | '(' | ')'))
        .filter(|word| word.starts_with('-'))
        .collect();
    let lines = command_lines(&skill);
    assert!(lines.len() > 10);
    for (page, line) in lines {
        // What follows ` -- ` is a pasted curl.
        let own = line.split(" -- ").next().unwrap_or_default();
        let mut words = own.split_whitespace();
        assert_eq!(words.next(), Some("preman"), "{page}: {line}");
        let command = words.next().unwrap_or_default();
        assert!(
            HELP.contains(&format!("\n  preman {command}")),
            "{page}: {line}"
        );
        for option in words.filter(|word| word.starts_with('-')) {
            assert!(options.contains(option), "{page}: {line}");
        }
    }
}

/// A port nothing listens on: the one address a `preman run` of the skill is run against here.
#[cfg(unix)]
const NOWHERE: &str = "--url localhost:1 ";
#[cfg(unix)]
const TRANSPORT: i32 = 2;

/// Each line runs as it is written, in a new copy of the example workspace. Those that need a real
/// server do not, and their request must exist.
#[cfg(unix)]
#[test]
fn given_every_command_line_in_the_skill_when_run_on_its_examples_then_it_does_what_it_says() {
    let skill = Skill::embedded("0.0.0");
    let binary = Path::new(env!("CARGO_BIN_EXE_preman"))
        .parent()
        .expect("a folder");
    let path = format!("{}:/usr/bin:/bin", binary.display());
    let (listed, _) = example_workspace(&skill);
    let (_, list) = preman(listed.path(), &["list", "--json"]);

    let mut ran = 0;
    for (page, line) in command_lines(&skill) {
        if line.starts_with("preman run ") {
            let request = line.split('"').nth(1).unwrap_or_default();
            assert!(
                list.contains(&format!("\"path\": \"{request}\"")),
                "{page}: {line}: there is no such request in\n{list}"
            );
        }
        let nowhere = line.contains(NOWHERE);
        let needs_server = line.starts_with("preman run ") && !nowhere
            || line.starts_with("preman connections test ");
        if needs_server {
            continue;
        }
        let (dir, _) = example_workspace(&skill);
        std::fs::create_dir_all(dir.path().join("repos/billing-api")).expect("a checkout");
        let output = Command::new("/bin/sh")
            .args(["-c", &line])
            .current_dir(dir.path())
            .env_clear()
            .env("PATH", &path)
            .env("HOME", dir.path())
            .env("PREMAN_PROFILE_DIR", dir.path().join("profile"))
            .env("PREMAN_SHARED_PROTO_ROOT", dir.path().join("shared"))
            .output()
            .expect("a shell");
        let text = [output.stdout, output.stderr].concat();
        let text = String::from_utf8_lossy(&text);
        let expected = if nowhere { TRANSPORT } else { 0 };
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{page}: {line}\n{text}"
        );
        assert!(!nowhere || text.contains("UNAVAILABLE"), "{line}\n{text}");
        ran += 1;
    }
    assert!(ran > 10, "only {ran} ran");
}
