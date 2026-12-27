//! The skill teaches what preman does today (records 147, 148): every example file in it goes into
//! one throwaway workspace that `preman list`, `lint --strict`, `protos --check`, `flow lint` and
//! `mock routes` must accept, and every command it names must exist and, where no server but
//! preman's own mock is needed, work on that workspace.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use preman_skill::Skill;

const HELP: &str = include_str!("../src/help.txt");
/// The commands whose options and sub-commands stand in a help of their own.
const OWN_HELP: [&str; 4] = ["connections", "flow", "mock", "skill"];
/// The languages of a block that is a file of a workspace. A fragment is `text`.
const FILES: [&str; 4] = ["yaml", "proto", "js", "json"];

struct Block<'a> {
    page: &'a str,
    language: &'a str,
    /// What follows the language on the fence: the path of a file that cannot hold a comment.
    path: &'a str,
    text: String,
}

fn blocks(skill: &Skill) -> Vec<Block<'_>> {
    let mut found = Vec::new();
    for (page, text) in skill.files() {
        let mut open: Option<Block> = None;
        for line in text.lines() {
            match (&mut open, line.strip_prefix("```")) {
                (None, Some(info)) => {
                    let (language, path) = info.split_once(' ').unwrap_or((info, ""));
                    open = Some(Block {
                        page,
                        language,
                        path,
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

/// The path on an example's fence, or in its first line: `# postman/…` or `// api/…`.
fn path_of(block: &Block) -> String {
    let first = block.text.lines().next().unwrap_or_default();
    let path = if block.path.is_empty() {
        first
            .strip_prefix("# ")
            .or_else(|| first.strip_prefix("// "))
            .unwrap_or_default()
    } else {
        block.path
    };
    assert!(
        path.contains('/') && !path.contains(".."),
        "{}: an example must start with a comment that is its path, or name it after ```{}, not {first:?}",
        block.page,
        block.language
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

/// The workspace the skill's examples make together, and the paths of its files.
fn example_workspace(skill: &Skill) -> (tempfile::TempDir, Vec<String>) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let mut paths = Vec::new();
    for block in blocks(skill) {
        if !FILES.contains(&block.language) {
            assert!(
                matches!(block.language, "bash" | "text"),
                "{}: no test reads a ```{} block",
                block.page,
                block.language
            );
            continue;
        }
        let path = path_of(&block);
        let file: PathBuf = dir.path().join(&path);
        assert!(!file.exists(), "{path} is in the skill twice");
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, &block.text).expect("an example");
        paths.push(path);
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
    (dir, paths)
}

fn count(paths: &[String], ending: &str) -> usize {
    paths.iter().filter(|path| path.ends_with(ending)).count()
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

/// Every command in the skill's prose and tables, such as `preman flow lint`, with its page.
fn inline_commands(skill: &Skill) -> Vec<(&str, String)> {
    let mut found = Vec::new();
    for (page, text) in skill.files() {
        let mut fenced = false;
        let prose: Vec<&str> = text
            .lines()
            .filter(|line| {
                let fence = line.starts_with("```");
                fenced ^= fence;
                !fence && !fenced
            })
            .collect();
        let prose = prose.join(" ");
        let code = prose.split('`').skip(1).step_by(2);
        found.extend(
            code.filter(|code| code.starts_with("preman "))
                .map(|code| (page.as_str(), code.to_owned())),
        );
    }
    found
}

#[test]
fn given_every_example_file_when_checked_as_one_workspace_then_preman_accepts_them() {
    let skill = Skill::embedded("0.0.0");
    let (dir, paths) = example_workspace(&skill);
    let requests = count(&paths, ".request.yaml");
    let (ok, list) = preman(dir.path(), &["list"]);
    assert!(ok, "{list}");
    for kind in [
        "http-request",
        "grpc",
        "sql-request",
        "redis-request",
        "kafka-request",
        "websocket-request",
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
fn given_every_flow_in_the_skill_when_linted_then_it_wires_and_every_block_kind_exists() {
    let skill = Skill::embedded("0.0.0");
    let (dir, paths) = example_workspace(&skill);
    let flows = count(&paths, ".flow");
    assert!(flows > 0);
    let (ok, lint) = preman(dir.path(), &["flow", "lint"]);
    assert!(ok, "{lint}");
    assert!(
        lint.contains(&format!("clean — {flows} flow")),
        "{flows} flows in\n{lint}"
    );

    // Lint accepts a kind that does not exist, so the kinds are compared here: `ev/output@2`.
    let (ok, kinds) = preman(dir.path(), &["flow", "kinds", "--json"]);
    assert!(ok, "{kinds}");
    let named: BTreeSet<&str> = skill.files()["references/flows.md"]
        .split(['`', '"'])
        .filter(|word| {
            word.rsplit_once('@')
                .is_some_and(|(name, version)| name.contains('/') && version.parse::<u32>().is_ok())
        })
        // What an input is, not a block.
        .filter(|word| !word.starts_with("value/"))
        .collect();
    assert!(named.len() > 5, "{named:?}");
    for kind in named {
        assert!(
            kinds.contains(&format!("\"typeId\": \"{kind}\"")),
            "there is no block {kind}"
        );
    }
}

#[test]
fn given_every_example_response_in_the_skill_when_mocked_then_each_answers_on_its_own_route() {
    let skill = Skill::embedded("0.0.0");
    let (dir, paths) = example_workspace(&skill);
    let (ok, routes) = preman(dir.path(), &["mock", "routes", "-e", "LOCAL", "--json"]);
    assert!(ok, "{routes}");
    let examples: Vec<_> = paths
        .iter()
        .filter(|path| path.ends_with(".example.yaml"))
        .collect();
    assert!(!examples.is_empty());
    for example in examples {
        assert!(
            routes.contains(&format!("\"file\": \"{example}\"")),
            "{example} is no route in\n{routes}"
        );
    }
    assert!(routes.contains("\"conflicts\": []"), "{routes}");

    let (ok, mocks) = preman(dir.path(), &["mock", "list", "--json"]);
    assert!(ok, "{mocks}");
    for script in paths.iter().filter(|path| path.ends_with(".js")) {
        assert!(
            mocks.contains(&format!("\"file\": \"{script}\"")),
            "{mocks}"
        );
    }
}

fn options(help: &str) -> BTreeSet<&str> {
    help.split(|c: char| c.is_whitespace() || matches!(c, ',' | '[' | ']' | '(' | ')'))
        .filter(|word| word.starts_with('-'))
        .collect()
}

#[test]
fn given_every_command_in_the_skill_when_looked_up_then_the_help_has_it() {
    let skill = Skill::embedded("0.0.0");
    let (dir, paths) = example_workspace(&skill);
    let own_help: BTreeMap<&str, String> = OWN_HELP
        .iter()
        .map(|command| (*command, preman(dir.path(), &[command, "--help"]).1))
        .collect();
    let lines = command_lines(&skill);
    assert!(lines.len() > 10);
    for (page, line) in lines.into_iter().chain(inline_commands(&skill)) {
        // What follows ` -- ` is a pasted curl.
        let own = line.split(" -- ").next().unwrap_or_default();
        let mut words = own.split_whitespace().peekable();
        assert_eq!(words.next(), Some("preman"), "{page}: {line}");
        // `preman --help` names no command.
        let command = words.next_if(|word| !word.starts_with('-'));
        let help = command.map_or(HELP, |command| {
            assert!(
                HELP.contains(&format!("\n  preman {command}")),
                "{page}: {line}"
            );
            own_help.get(command).map_or(HELP, String::as_str)
        });
        if let Some(command) = command.filter(|command| own_help.contains_key(command))
            && let Some(word) = words.next_if(|word| !word.starts_with(['-', '"']))
        {
            let code_mock = format!("postman/mocks/{word}/");
            assert!(
                help.contains(&format!("\n  preman {command} {word}"))
                    || command == "mock" && paths.iter().any(|path| path.starts_with(&code_mock)),
                "{page}: {line}"
            );
        }
        let mut options = options(help);
        // `preman mock --help` is where `preman run … --save-example` is described.
        let elsewhere = format!("preman {} ", command.unwrap_or_default());
        for described in own_help.values().flat_map(|help| help.lines()) {
            if described.starts_with(&elsewhere) {
                options.extend(self::options(described));
            }
        }
        for option in words.filter(|word| word.starts_with('-')) {
            assert!(
                option == "--help" || options.contains(option),
                "{page}: {line}: {option}"
            );
        }
    }
}

/// A port nothing listens on: the one address a `preman run` of the skill is run against here.
#[cfg(unix)]
const NOWHERE: &str = "--url localhost:1 ";
#[cfg(unix)]
const TRANSPORT: i32 = 2;

/// The mock the skill starts and sends to.
#[cfg(unix)]
const MOCK_PORT: &str = "--port 4010";
#[cfg(unix)]
const MOCK: &str = "http://127.0.0.1:4010";
/// The pages whose lines follow one another: a mock runs, a flow goes to it, its log is read.
#[cfg(unix)]
const LIVE: [&str; 2] = ["references/flows.md", "references/mock.md"];
#[cfg(unix)]
const LISTENING: &str = "listening on ";

/// Whether the line is a mock that runs until it is stopped.
#[cfg(unix)]
fn listens(line: &str) -> bool {
    const ENDS: [&str; 5] = ["routes", "calls", "list", "endpoints", "state"];
    line.strip_prefix("preman mock ").is_some_and(|rest| {
        let word = rest.split(' ').next().unwrap_or_default();
        !ENDS.contains(&word)
    })
}

/// A line of the skill as a user's shell would start it, with a home of its own.
#[cfg(unix)]
fn shell(workspace: &Path, line: &str) -> Command {
    let binary = Path::new(env!("CARGO_BIN_EXE_preman"))
        .parent()
        .expect("a folder");
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", line])
        .current_dir(workspace)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", binary.display()))
        .env("HOME", workspace)
        .env("PREMAN_PROFILE_DIR", workspace.join("profile"))
        .env("PREMAN_SHARED_PROTO_ROOT", workspace.join("shared"));
    command
}

/// The line's exit code and all it printed.
#[cfg(unix)]
fn finish(workspace: &Path, line: &str) -> (Option<i32>, String) {
    let output = shell(workspace, line).output().expect("a shell");
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.code(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

/// Each line runs as it is written, in a new copy of the example workspace. Those that need a real
/// server do not, and what they run must exist.
#[cfg(unix)]
#[test]
fn given_every_command_line_in_the_skill_when_run_on_its_examples_then_it_does_what_it_says() {
    let skill = Skill::embedded("0.0.0");
    let (listed, _) = example_workspace(&skill);
    let (_, list) = preman(listed.path(), &["list", "--json"]);

    let mut ran = 0;
    for (page, line) in command_lines(&skill) {
        if let Some(rest) = line.strip_prefix("preman run ") {
            let selector = match rest.strip_prefix('"') {
                Some(quoted) => quoted.split('"').next(),
                None => rest.split(' ').next(),
            };
            let selector = selector.unwrap_or_default();
            assert!(
                [format!("{selector}\""), format!("{selector}/")]
                    .iter()
                    .any(|path| list.contains(&format!("\"path\": \"{path}"))),
                "{page}: {line}: there is no such request or folder in\n{list}"
            );
        }
        let nowhere = line.contains(NOWHERE);
        let needs_server = line.starts_with("preman run ") && !nowhere
            || line.starts_with("preman connections test ");
        if needs_server || LIVE.contains(&page) {
            continue;
        }
        let (dir, _) = example_workspace(&skill);
        std::fs::create_dir_all(dir.path().join("repos/billing-api")).expect("a checkout");
        let (code, text) = finish(dir.path(), &line);
        let expected = if nowhere { TRANSPORT } else { 0 };
        assert_eq!(code, Some(expected), "{page}: {line}\n{text}");
        assert!(!nowhere || text.contains("UNAVAILABLE"), "{line}\n{text}");
        ran += 1;
    }
    assert!(ran > 10, "only {ran} ran");
}

/// A mock from a line of the skill, on a free port; stopped when dropped.
#[cfg(unix)]
struct Listener {
    child: std::process::Child,
    origin: String,
}

#[cfg(unix)]
impl Listener {
    fn start(workspace: &Path, line: &str) -> Self {
        use std::io::{BufRead, BufReader};
        // The last `--port` wins. `exec`, so that what is stopped is preman and not the shell.
        let line = format!("exec {line} --port auto");
        // Owned before anything can fail: dropping it is what stops the child.
        let mut started = Self {
            child: shell(workspace, &line)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("a shell"),
            origin: String::new(),
        };
        let mut seen = String::new();
        for text in BufReader::new(started.child.stderr.take().expect("a pipe")).lines() {
            let text = text.expect("text");
            if let Some((_, rest)) = text.split_once(LISTENING) {
                started.origin = rest.split(' ').next().unwrap_or_default().to_owned();
                return started;
            }
            seen.extend([&text, "\n"]);
        }
        panic!("{line} does not listen:\n{seen}");
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The skill's own proof without a service: its mock runs, and its requests and its flow go there.
#[cfg(unix)]
#[test]
fn given_the_skills_mock_when_its_flow_and_requests_are_run_against_it_then_all_of_them_pass() {
    let skill = Skill::embedded("0.0.0");
    let (dir, _) = example_workspace(&skill);
    let lines: Vec<_> = command_lines(&skill)
        .into_iter()
        .filter(|(page, _)| LIVE.contains(page))
        .collect();
    let (_, mock) = lines
        .iter()
        .find(|(_, line)| listens(line) && line.contains(MOCK_PORT))
        .expect("the line that starts the mock");
    let mock = Listener::start(dir.path(), mock);

    let (mut sent, mut started) = (0, 0);
    for (page, line) in &lines {
        if listens(line) {
            Listener::start(dir.path(), line);
            started += 1;
            continue;
        }
        let real = line.starts_with("preman run ") || line.starts_with("preman flow run ");
        assert!(
            !real || line.contains(MOCK),
            "{page}: {line}: not sent to the mock"
        );
        let (code, text) = finish(dir.path(), &line.replace(MOCK, &mock.origin));
        assert_eq!(code, Some(0), "{page}: {line}\n{text}");
        sent += usize::from(real);
    }
    assert!(sent > 2 && started > 1, "{sent} sent, {started} mocks");
}
