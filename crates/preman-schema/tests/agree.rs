//! The JSON Schemas and preman's readers say yes and no to the same files: every fixture
//! workspace, the skill's examples and each type's own example, and each of them broken in every
//! place.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use jsonschema::Validator;
use preman_schema::{FILE_TYPES, FileType, REQUEST, json};
use preman_workspace::collections::RequestEntry;
use preman_workspace::connections::load_connections;
use preman_workspace::definitions::{GroupKind, read_group_definition};
use preman_workspace::discover::{load_preman_config, or_empty, require_workspace};
use preman_workspace::environments::load_environment;
use preman_workspace::examples::examples_of;
use preman_workspace::messages::read_messages;
use preman_workspace::mocks::read_mock;
use preman_workspace::request_file::{RUNNABLE_KINDS, parse_request_document};
use preman_workspace::resources::load_resources_file;
use preman_workspace::schemas::OTHER_REQUEST;
use preman_yaml::check::safe_parse;
use preman_yaml::parse::{Mode, parse};
use preman_yaml::{Map, Value};

const FIXTURES: [&str; 4] = [
    "tests/fixtures",
    "tests/cases",
    "crates/preman-workspace/fixtures",
    "crates/preman-api/fixtures",
];
/// What tests of another crate write among its fixtures, never committed.
const WRITTEN_BY_TESTS: [&str; 2] = ["generated", "scratch"];
const SKILL: &str = "skills/preman";
/// Mocks with every optional key left out, which no fixture is: the schema may not ask for one.
const SMALLEST_MOCKS: [&str; 2] = [
    "name: m\n",
    "\
name: m
overrides: {}
scenarios:
  - name: a
  - name: b
    conditions: {latency: {}, rate_limit: {}, chaos: {}, error: {}}
",
];
/// Enough files that a moved folder is noticed.
const FEWEST_FILES: usize = 150;
const FEWEST_MUTANTS: usize = 10_000;

/// A document to check: where it comes from, its type and its text.
struct Sample {
    from: String,
    file: &'static FileType,
    text: String,
}

fn by_name(name: &str) -> &'static FileType {
    FILE_TYPES
        .iter()
        .find(|file| file.name == name)
        .unwrap_or_else(|| panic!("no file type {name}"))
}

fn type_of(path: &str) -> Option<&'static FileType> {
    let path = path.replace('\\', "/");
    let base = path.rsplit('/').next().unwrap_or_default();
    if base.ends_with(".request.yaml") {
        Some(&REQUEST)
    } else if base.ends_with(".example.yaml") {
        Some(by_name("example"))
    } else if base.ends_with(".message.yaml") {
        Some(by_name("websocket-message"))
    } else if base.ends_with(".environment.yaml") || base.ends_with(".globals.yaml") {
        Some(by_name("environment"))
    } else if path.contains("mocks/") && base == "config.yaml" {
        Some(by_name("mock"))
    } else {
        match base {
            "definition.yaml" => Some(by_name("collection")),
            "resources.yaml" => Some(by_name("resources")),
            "connections.yaml" => Some(by_name("connections")),
            "preman.yaml" => Some(by_name("preman")),
            _ => None,
        }
    }
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for path in entries {
        let written = WRITTEN_BY_TESTS.iter().any(|name| path.ends_with(name));
        if path.is_symlink() || written {
            continue;
        }
        if path.is_dir() {
            files_under(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn samples() -> Vec<Sample> {
    let mut out: Vec<Sample> = FILE_TYPES
        .iter()
        .map(|file| Sample {
            from: format!("the example of {}", file.name),
            file: if file.path == REQUEST.path {
                &REQUEST
            } else {
                file
            },
            text: file.example.to_owned(),
        })
        .collect();
    out.extend(SMALLEST_MOCKS.map(|text| Sample {
        from: format!("a smallest mock: {text}"),
        file: by_name("mock"),
        text: text.to_owned(),
    }));
    let root = preman_golden::root();
    let mut paths = Vec::new();
    for dir in FIXTURES {
        files_under(&root.join(dir), &mut paths);
    }
    let mut seen = HashSet::new();
    for path in paths {
        let shown = path.display().to_string();
        if let Some(file) = type_of(&shown)
            && let Ok(text) = fs::read_to_string(&path)
            && seen.insert((file.name, text.clone()))
        {
            out.push(Sample {
                from: shown,
                file,
                text,
            });
        }
    }
    let mut pages = Vec::new();
    files_under(&root.join(SKILL), &mut pages);
    for page in pages {
        let Ok(text) = fs::read_to_string(&page) else {
            continue;
        };
        // Each example starts with a comment that names its file.
        for block in text.split("```yaml\n").skip(1) {
            let block = block.split("```").next().unwrap_or_default();
            let named = block.lines().next().unwrap_or_default();
            if let Some(file) = type_of(named.trim_start_matches("# ")) {
                out.push(Sample {
                    from: format!("{}: {named}", page.display()),
                    file,
                    text: block.to_owned(),
                });
            }
        }
    }
    out
}

/// A workspace with one file of each type, which the readers of preman load.
struct Reader {
    dir: tempfile::TempDir,
}

impl Reader {
    fn new() -> Reader {
        let dir = tempfile::tempdir().expect("a temp dir");
        let reader = Reader { dir };
        for folder in [
            ".postman",
            "postman/collections/c/.resources/r.resources/examples",
            "postman/collections/c/.resources/r.resources/messages",
            "postman/environments",
            "postman/mocks/m",
        ] {
            fs::create_dir_all(reader.path(folder)).expect("a folder");
        }
        fs::write(reader.path(".postman/resources.yaml"), "").expect("resources.yaml");
        reader
    }

    fn path(&self, relative: &str) -> String {
        self.dir.path().join(relative).display().to_string()
    }

    fn request(&self) -> RequestEntry {
        RequestEntry {
            file_path: self.path("postman/collections/c/r.request.yaml"),
            file: "postman/collections/c/r.request.yaml".to_owned(),
            name: "r".to_owned(),
            kind: String::new(),
            order: None,
            collection: "c".to_owned(),
            folders: Vec::new(),
            path: "c/r".to_owned(),
            ancestors: Vec::new(),
            label: None,
        }
    }

    /// Whether preman loads `text` as a file of this type.
    fn takes(&self, file: &FileType, text: &str) -> bool {
        let put = |relative: &str| {
            let path = self.path(relative);
            fs::write(&path, text).expect("the file");
            path
        };
        match file.name {
            "request" => {
                let Ok(raw) = parse(text, Mode::Strict) else {
                    return false;
                };
                let raw = or_empty(raw);
                let kind = raw.as_map().and_then(|map| map.get("$kind"));
                if kind
                    .and_then(Value::as_str)
                    .is_some_and(|kind| !RUNNABLE_KINDS.contains(&kind))
                {
                    // preman lists the file whatever else it holds and cannot run it, so no reader
                    // decides this case: the schema is held to the tree itself.
                    return safe_parse(&OTHER_REQUEST, &raw).is_ok();
                }
                parse_request_document(&raw, &self.request()).is_ok()
            }
            "collection" => {
                put("postman/collections/c/.resources/definition.yaml");
                let dir = self.path("postman/collections/c");
                read_group_definition(&dir, None, GroupKind::Collection).is_ok()
            }
            "example" => {
                put("postman/collections/c/.resources/r.resources/examples/e.example.yaml");
                examples_of(self.dir.path(), &self.request()).is_ok()
            }
            "websocket-message" => {
                put("postman/collections/c/.resources/r.resources/messages/m.message.yaml");
                let named = Some("./.resources/r.resources/messages");
                read_messages(self.dir.path(), &self.request(), named)
                    .is_ok_and(|read| read.unreadable.is_empty())
            }
            "environment" => {
                load_environment(&put("postman/environments/e.environment.yaml")).is_ok()
            }
            "mock" => {
                let manifest = put("postman/mocks/m/config.yaml");
                read_mock(&self.path(""), &manifest, false).is_ok()
            }
            "resources" => {
                put(".postman/resources.yaml");
                let ws = require_workspace(&self.path("")).expect("a workspace");
                load_resources_file(&ws).is_ok()
            }
            "connections" => {
                put(".postman/connections.yaml");
                load_connections(self.path("").trim_end_matches('/')).is_ok()
            }
            "preman" => {
                put(".postman/preman.yaml");
                let ws = require_workspace(&self.path("")).expect("a workspace");
                load_preman_config(&ws).is_ok()
            }
            name => panic!("no reader for {name}"),
        }
    }
}

/// `value` as JSON; none when it holds something JSON has no word for.
fn to_json(value: &Value) -> Option<serde_json::Value> {
    Some(match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(on) => (*on).into(),
        Value::Num(number) if number.is_finite() => (*number).into(),
        Value::Num(_) | Value::Other(_) => return None,
        Value::Str(text) => text.as_str().into(),
        Value::Seq(items) => items
            .iter()
            .map(to_json)
            .collect::<Option<Vec<_>>>()?
            .into(),
        Value::Map(map) => map
            .iter()
            .map(|(key, value)| Some((key.clone(), to_json(value)?)))
            .collect::<Option<serde_json::Map<_, _>>>()?
            .into(),
    })
}

/// `value` with one node replaced by each of the other types, or one key taken out.
fn mutants(value: &Value) -> Vec<Value> {
    let mut out = vec![
        Value::Null,
        Value::Bool(true),
        Value::Num(3.0),
        Value::Str("zz".into()),
        Value::Seq(Vec::new()),
        Value::Map(Map::new()),
    ];
    match value {
        Value::Seq(items) => {
            for (at, item) in items.iter().enumerate() {
                for mutant in mutants(item) {
                    let mut items = items.clone();
                    items[at] = mutant;
                    out.push(Value::Seq(items));
                }
            }
        }
        Value::Map(map) => {
            for (key, item) in map.iter() {
                for mutant in mutants(item) {
                    let mut map = map.clone();
                    map.insert(key.clone(), mutant);
                    out.push(Value::Map(map));
                }
                out.push(Value::Map(
                    map.iter()
                        .filter(|(other, _)| *other != key)
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                ));
            }
        }
        _ => {}
    }
    out
}

fn validator(file: &FileType) -> Validator {
    jsonschema::validator_for(&json::document(file)).expect("a valid schema")
}

fn validators() -> BTreeMap<&'static str, Validator> {
    FILE_TYPES
        .iter()
        .chain([&REQUEST])
        .map(|file| (file.name, validator(file)))
        .collect()
}

/// Whether the file is as somebody wrote it, or changed by this test.
#[derive(Clone, Copy, PartialEq)]
enum Origin {
    AsWritten,
    Changed,
}

/// The disagreement about `value`, if there is one.
fn difference(
    reader: &Reader,
    schema: &Validator,
    file: &FileType,
    text: &str,
    value: &serde_json::Value,
    origin: Origin,
) -> Option<String> {
    let (taken, valid) = (reader.takes(file, text), schema.is_valid(value));
    // preman lists a mock with a wrong value, mostly without a word; the schema marks the value.
    let agree = taken == valid || (file.name == "mock" && taken && origin == Origin::Changed);
    (!agree).then(|| format!("{} reader={taken} schema={valid} {value}", file.name))
}

#[test]
fn given_each_file_and_its_mutants_when_checked_then_the_schema_and_the_reader_agree() {
    let reader = Reader::new();
    let schemas = validators();
    let mut differences = Vec::new();
    let mut seen = HashSet::new();
    let (mut files, mut broken) = (0, 0);
    for sample in samples() {
        let Ok(raw) = parse(&sample.text, Mode::Strict) else {
            continue;
        };
        // An empty file is an empty map to every reader, and nothing to an editor. JSON has no
        // infinity, which preman takes as a number: the one file the two disagree about.
        let Some(value) = to_json(&or_empty(raw.clone())) else {
            continue;
        };
        files += 1;
        let schema = &schemas[sample.file.name];
        if let Some(found) = difference(
            &reader,
            schema,
            sample.file,
            &sample.text,
            &value,
            Origin::AsWritten,
        ) {
            differences.push(format!("{}: {found}", sample.from));
        }
        for mutant in mutants(&raw)
            .iter()
            .filter(|mutant| **mutant != Value::Null)
        {
            let Some(value) = to_json(mutant) else {
                continue;
            };
            let text = value.to_string();
            if !seen.insert((sample.file.name, text.clone())) {
                continue;
            }
            broken += 1;
            if let Some(found) =
                difference(&reader, schema, sample.file, &text, &value, Origin::Changed)
            {
                differences.push(format!("{}, changed: {found}", sample.from));
            }
        }
    }
    println!("{files} files, {broken} changed ones");
    assert!(
        differences.is_empty(),
        "{} differences, the first: {:#?}",
        differences.len(),
        &differences[..differences.len().min(10)]
    );
    assert!(files >= FEWEST_FILES, "only {files} files");
    assert!(broken >= FEWEST_MUTANTS, "only {broken} changed files");
}

#[test]
fn given_the_example_of_each_type_when_read_then_preman_and_the_schema_take_it() {
    let reader = Reader::new();
    for file in FILE_TYPES.iter().chain([&REQUEST]) {
        let raw = parse(file.example, Mode::Strict).expect("the example is YAML");
        let value = to_json(&raw).expect("the example is plain");
        assert!(validator(file).is_valid(&value), "{}", file.name);
        let read_as = if file.path == REQUEST.path {
            &REQUEST
        } else {
            file
        };
        assert!(reader.takes(read_as, file.example), "{}", file.name);
    }
}

#[test]
fn given_the_schemas_when_searched_then_none_refuses_a_key_it_does_not_know() {
    fn closed(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Object(map) => {
                map.get("additionalProperties") == Some(&false.into()) || map.values().any(closed)
            }
            serde_json::Value::Array(items) => items.iter().any(closed),
            _ => false,
        }
    }
    for file in FILE_TYPES.iter().chain([&REQUEST]) {
        assert!(!closed(&json::document(file)), "{}", file.name);
    }
}
