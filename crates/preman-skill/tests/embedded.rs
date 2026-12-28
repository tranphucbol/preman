//! The embedded skill is the folder in this repository.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use preman_skill::{SKILL_NAME, Skill};

/// Codex and OpenCode refuse a longer description, by the shared skill format.
const MAX_DESCRIPTION: usize = 1024;
/// `SKILL.md` is read for every task, and a page whole when its task comes up: about 2,000 tokens.
const MAX_FILE_BYTES: usize = 8 * 1024;
/// A longer page starts with a list of its sections, so that an agent that reads its head knows
/// what else there is.
const MAX_LINES_WITHOUT_CONTENTS: usize = 100;

fn read(dir: &Path, prefix: &str, files: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if entry.path().is_dir() {
            read(&entry.path(), &format!("{prefix}{name}/"), files);
        } else if name != ".DS_Store" {
            let text = fs::read_to_string(entry.path()).unwrap();
            files.insert(format!("{prefix}{name}"), text.replace("\r\n", "\n"));
        }
    }
}

#[test]
fn given_the_skill_folder_when_compared_then_every_file_is_embedded() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../skills")
        .join(SKILL_NAME);
    let mut files = BTreeMap::new();
    read(&dir, "", &mut files);
    assert_eq!(Skill::embedded("1.0.0").files(), &files);
}

#[test]
fn given_the_skills_head_when_read_then_it_has_what_every_agent_asks_for() {
    let skill = Skill::embedded("1.0.0");
    let text = &skill.files()["SKILL.md"];
    let head = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .unwrap()
        .0;
    let field = |name: &str| {
        head.lines()
            .find_map(|line| line.strip_prefix(&format!("{name}: ")))
            .unwrap()
    };
    // Cursor and OpenCode want the folder's own name.
    assert_eq!(field("name"), SKILL_NAME);
    let description = field("description");
    assert!(description.chars().count() <= MAX_DESCRIPTION);
    // `: ` would end the plain YAML scalar, and Claude Code escapes angle brackets.
    assert!(!description.contains([':', '<', '>', '#']));
}

/// What a link to a heading is called on GitHub: in lower case, a space as `-`, and no other sign but
/// `-` and `_`.
fn anchor(heading: &str) -> String {
    heading
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .replace(' ', "-")
        .replace(
            |c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_')),
            "",
        )
}

#[test]
fn given_a_heading_with_signs_when_linked_then_the_link_is_the_one_github_makes() {
    assert_eq!(
        anchor("## Curl, grpcurl and `wscat`"),
        "curl-grpcurl-and-wscat"
    );
    assert_eq!(anchor("# A pm.test, step-by-step"), "a-pmtest-step-by-step");
}

#[test]
fn given_a_link_in_the_skill_when_followed_then_the_file_and_the_heading_are_there() {
    let skill = Skill::embedded("1.0.0");
    for (path, text) in skill.files() {
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        for target in text.split("](").skip(1) {
            let target = target.split(')').next().unwrap();
            if target.starts_with("http") {
                continue;
            }
            let (file, heading) = target.split_once('#').unwrap_or((target, ""));
            let linked = match file {
                "" => path.clone(),
                file if folder.is_empty() => file.to_owned(),
                file => format!("{folder}/{file}"),
            };
            let linked = skill
                .files()
                .get(&linked)
                .unwrap_or_else(|| panic!("{path} links to {target}"));
            let headings: Vec<String> = linked
                .lines()
                .filter(|line| line.starts_with('#'))
                .map(anchor)
                .collect();
            assert!(
                heading.is_empty() || headings.iter().any(|found| found == heading),
                "{path} links to {target}"
            );
        }
    }
}

#[test]
fn given_every_page_of_the_skill_when_looked_for_then_skill_md_links_to_it() {
    let skill = Skill::embedded("1.0.0");
    let entry = &skill.files()["SKILL.md"];
    for path in skill.files().keys().filter(|path| *path != "SKILL.md") {
        assert!(
            entry.contains(&format!("]({path})")),
            "no agent would find {path}: link it from SKILL.md"
        );
    }
}

#[test]
fn given_every_file_of_the_skill_when_measured_then_it_is_small_enough_to_read_whole() {
    let skill = Skill::embedded("1.0.0");
    for (path, text) in skill.files() {
        assert!(
            text.len() <= MAX_FILE_BYTES,
            "{path} has {} bytes, and {MAX_FILE_BYTES} is the most: cut it or split it",
            text.len()
        );
        let has_contents = text.contains("\n1. [");
        assert!(
            path == "SKILL.md"
                || text.lines().count() <= MAX_LINES_WITHOUT_CONTENTS
                || has_contents,
            "{path} is long and has no list of its sections"
        );
    }
}
