//! What the trees say of their fields: every field has its words, and the values a tree offers are
//! the ones the code that reads them knows.

mod support;

use std::collections::BTreeSet;
use std::fs;

use preman_api::lint::lint_workspace_in;
use preman_auth::credentials::{KAFKA_AUTH_TYPES, SUPPORTED_AUTH_TYPES};
use preman_connection::{ConnectionKind, SASL_MECHANISMS};
use preman_http::body::RAW_MODE;
use preman_http::body::body_content_type;
use preman_http::request::{HTTP_METHODS, STRUCTURED_BODY_MODES};
use preman_schema::{CONNECTION_KINDS, FILE_TYPES, REQUEST_KINDS, Shape};
use preman_scripts::chain::{MESSAGE_SCRIPT_TYPES, Protocol, known_script_types_for};
use preman_workspace::request_file::RUNNABLE_KINDS;
use preman_yaml::check::{Field, Presence, Schema};

use support::{Described, every_field};

/// One line in a terminal, beside the name and the type.
const LONGEST_SENTENCE: usize = 130;
/// How the sentence of a field nothing reads says so.
const UNREAD_WORDS: [&str; 3] = ["not read", "No run reads", "does not"];
/// The findings that name a key the file should not have.
const UNKNOWN_KEY_RULE: &str = "redis-unknown-key";
const LINTED: [&str; 6] = [
    "ws",
    "http-ws",
    "kafka-ws",
    "sql-ws",
    "redis-ws",
    "websocket-ws",
];

#[test]
fn given_every_field_when_described_then_it_has_a_sentence() {
    let wrong: Vec<String> = every_field()
        .iter()
        .filter_map(|Described { path, field }| {
            let about = field.about;
            let why = if about.is_empty() {
                "no sentence"
            } else if !about.ends_with('.') {
                "no full stop"
            } else if about.chars().count() > LONGEST_SENTENCE {
                "too long"
            } else if field.unread && !UNREAD_WORDS.iter().any(|words| about.contains(words)) {
                "nothing reads it, and it does not say so"
            } else {
                return None;
            };
            Some(format!("{path}: {why}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn given_every_runnable_kind_when_listed_then_it_has_a_file_type() {
    let picked: Vec<&str> = REQUEST_KINDS.cases.iter().map(|(kind, _)| *kind).collect();
    let sorted = |kinds: &[&str]| {
        kinds
            .iter()
            .map(|kind| (*kind).to_owned())
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(sorted(&picked), sorted(&RUNNABLE_KINDS));
    for (kind, schema) in REQUEST_KINDS.cases {
        let written = schema.field("$kind").map(|field| &field.schema);
        assert!(
            matches!(written, Some(Schema::Literal(text)) if text == kind),
            "{kind}"
        );
        let listed = FILE_TYPES
            .iter()
            .any(|file| matches!(file.shape, Shape::One(own) if std::ptr::eq(own, *schema)));
        assert!(listed, "{kind} has no file type");
    }
    let connections: Vec<&str> = CONNECTION_KINDS
        .cases
        .iter()
        .map(|(kind, _)| *kind)
        .collect();
    let known: Vec<&str> = ConnectionKind::ALL.iter().map(|kind| kind.name()).collect();
    assert_eq!(sorted(&connections), sorted(&known));
}

fn values_of(path: &str) -> &'static [&'static str] {
    let fields = every_field();
    fields
        .iter()
        .find(|described| described.path == path)
        .unwrap_or_else(|| panic!("no field {path}"))
        .field
        .values
}

fn same(path: &str, known: impl IntoIterator<Item = &'static str>) {
    let offered: BTreeSet<String> = values_of(path)
        .iter()
        .map(|value| value.to_lowercase())
        .collect();
    let known: BTreeSet<String> = known.into_iter().map(str::to_lowercase).collect();
    assert_eq!(offered, known, "{path}");
}

/// The script events a request of `protocol` runs, or for Kafka also the one it knows and skips.
fn events(protocol: Protocol) -> Vec<&'static str> {
    known_script_types_for(protocol)
        .into_iter()
        .filter(|event| {
            matches!(protocol, Protocol::Grpc | Protocol::WebSocket)
                || !MESSAGE_SCRIPT_TYPES.contains(event)
        })
        .collect()
}

#[test]
fn given_the_formats_of_a_message_when_compared_then_they_are_the_ones_a_run_encodes() {
    let fields = every_field();
    let format = fields
        .iter()
        .find(|described| described.path == "websocket-message contentType")
        .expect("the field");
    assert!(matches!(
        format.field.schema,
        Schema::Enum(formats) if formats == preman_websocket::content::CONTENT_TYPES
    ));
}

#[test]
fn given_open_values_when_compared_then_they_are_the_readers_own() {
    for kind in ["http", "grpc", "websocket"] {
        same(&format!("{kind} auth.type"), SUPPORTED_AUTH_TYPES);
    }
    same(
        "kafka auth.type",
        KAFKA_AUTH_TYPES.into_iter().chain(["inherit"]),
    );
    same(
        "collection auth.type",
        SUPPORTED_AUTH_TYPES.into_iter().chain(KAFKA_AUTH_TYPES),
    );
    for path in [
        "kafka auth.credentials.mechanism",
        "collection auth.credentials.mechanism",
        "connections kafka: sasl.mechanism",
    ] {
        same(path, SASL_MECHANISMS);
    }
    same("http method", HTTP_METHODS);

    let texts: Vec<&str> = values_of("http body.type")
        .iter()
        .copied()
        .filter(|kind| !STRUCTURED_BODY_MODES.contains(kind) && *kind != RAW_MODE)
        .collect();
    for kind in &texts {
        assert!(
            body_content_type(kind).is_some(),
            "no Content-Type for {kind}"
        );
    }
    same(
        "http body.type",
        texts
            .into_iter()
            .chain(STRUCTURED_BODY_MODES)
            .chain([RAW_MODE]),
    );
    same(
        "example request.body.type",
        preman_mock::matcher::REQUEST_BODY_TYPES.map(|(kind, _)| kind),
    );
    same(
        "example response.body.type",
        preman_mock::answer::BODY_TYPES.map(|(kind, _)| kind),
    );

    same("http scripts.type", events(Protocol::Http));
    same("grpc scripts.type", events(Protocol::Grpc));
    same("kafka scripts.type", events(Protocol::Kafka));
    same("sql scripts.type", events(Protocol::Sql));
    same("redis scripts.type", events(Protocol::Redis));
    same("websocket scripts.type", events(Protocol::WebSocket));
    for value in values_of("collection scripts.type") {
        let (protocol, event) = value.split_once(':').expect("a protocol and an event");
        let protocol = [
            ("http", Protocol::Http),
            ("grpc", Protocol::Grpc),
            ("kafka", Protocol::Kafka),
            ("sql", Protocol::Sql),
            ("redis", Protocol::Redis),
            ("websocket", Protocol::WebSocket),
        ]
        .into_iter()
        .find_map(|(name, known)| (name == protocol).then_some(known))
        .unwrap_or_else(|| panic!("no protocol {protocol}"));
        assert!(
            events(protocol).contains(&event.to_lowercase().as_str()),
            "{value}"
        );
    }
}

/// Requests with a fault for each place lint can name.
const FAULTY: [&str; 15] = [
    "$kind: http-request\nurl: x\nauth: {type: digest}\nheaders: {Authorization: a}\n",
    "$kind: http-request\nurl: x\nauth: {type: bearer, credentials: {token: t}}\nheaders: {Authorization: a}\n",
    "$kind: http-request\nurl: x\nbody: {type: json, content: '{bad'}\n",
    "$kind: http-request\nurl: x\nbody: {type: json, formdata: [{key: a}]}\n",
    "$kind: http-request\nurl: x\nbody: {type: odd, content: [{key: a}]}\n",
    "$kind: http-request\nurl: x\nbody: {type: file}\n",
    "$kind: http-request\nurl: x\nbody: {type: graphql}\n",
    "$kind: http-request\nurl: x\nbody: {type: formdata, formdata: [{key: a, type: file}], content: [{key: b}]}\n",
    "$kind: grpc-request\nname: g\nmethodPath: a.B/C\nmessage: {content: '{bad'}\nschema: {source: file, location: ./none.proto}\n",
    "$kind: sql-request\nname: s\nconnection: none\nquery: select {{a}}; select 2\nsettings: {rowLimit: 1.5, queryTimeoutMs: -1}\n",
    "$kind: redis-request\nname: r\nconnection: none\ncommand: GET 'a\nsettings: {timeoutMs: 0.5}\n",
    "$kind: websocket-request\nname: w\nurl: ftp://x\nauth: {type: digest}\nscripts: [{type: onMessage, code: 'const ='}]\nheaders: [{key: Upgrade, value: a}]\nmessages: ./none\npreman: {send: [a], stopAfter: {maxMessages: 0, idleMs: -1, maxDurationMs: 0.5}}\nsettings: {handshakeTimeout: -1, maxPayload: -1, retryCount: 1}\n",
    "$kind: websocket-request\nname: o\nurl: x\nmessages: ../../../..\n",
    "$kind: kafka-request\nname: p\nmode: producer\nauth: {type: basic}\nmessages: [{topic: t, value: {contentType: json, content: '{bad'}, headers: [{key: a}, {key: a}], preman: {value: {format: avro}}}]\n",
    "$kind: kafka-request\nname: c\nmode: consumer\ntopics: [{name: ^t}]\npreman: {stopAfter: never}\n",
];
/// The places in [`FAULTY`] and the fixtures a finding is about, so that a lint that stopped
/// looking is noticed.
const FEWEST_PLACES: usize = 29;

fn faulty_workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temp dir");
    let requests = dir.path().join("postman/collections/c");
    fs::create_dir_all(&requests).expect("a folder");
    fs::create_dir_all(dir.path().join(".postman")).expect("a folder");
    for (at, text) in FAULTY.iter().enumerate() {
        fs::write(requests.join(format!("r{at}.request.yaml")), text).expect("a request");
    }
    dir
}

/// Whether a file with this tree can have something at `path`.
fn holds(schema: &Schema, path: &[&str]) -> bool {
    let Some((key, below)) = path.split_first() else {
        return true;
    };
    let under = |field: &Field| {
        holds(&field.schema, below)
            || below
                .first()
                .is_some_and(|key| field.known.iter().any(|known| known.key == *key))
    };
    match schema {
        Schema::Object(fields) => fields.iter().any(|field| field.key == *key && under(field)),
        Schema::Record(item) => holds(item, below),
        // Lint names a row of a list by its key: `body.formdata.receipt.src`.
        Schema::Array(item) => holds(item, path) || holds(item, below),
        Schema::Union(options) => options.iter().any(|option| holds(option, path)),
        _ => false,
    }
}

#[test]
fn given_every_lint_finding_when_its_field_is_looked_up_then_the_schema_has_it() {
    let fixtures = preman_golden::root().join("tests/fixtures");
    let shared = tempfile::tempdir().expect("a temp dir");
    let mut seen = BTreeSet::new();
    let extra = faulty_workspace();
    let dirs = LINTED
        .iter()
        .map(|name| fixtures.join(name))
        .chain([extra.path().to_owned()]);
    for dir in dirs {
        let report = lint_workspace_in(&dir.to_string_lossy(), &shared.path().to_string_lossy())
            .expect("the workspace is linted");
        for request in report.requests {
            let text = fs::read_to_string(dir.join(&request.file)).unwrap_or_default();
            let Some((_, schema)) = REQUEST_KINDS
                .cases
                .iter()
                .find(|(kind, _)| text.contains(&format!("$kind: {kind}")))
            else {
                continue;
            };
            for finding in request.findings {
                let Some(field) = finding.field.filter(|_| finding.rule != UNKNOWN_KEY_RULE) else {
                    continue;
                };
                // `topics[0].name` is `topics.name` in a tree.
                let plain: String = field
                    .split('[')
                    .map(|part| part.split_once(']').map_or(part, |(_, rest)| rest))
                    .collect();
                let path: Vec<&str> = plain.split('.').collect();
                assert!(
                    holds(schema, &path),
                    "{}: no {field} ({})",
                    request.file,
                    finding.rule
                );
                seen.insert(plain);
            }
        }
    }
    assert!(seen.len() >= FEWEST_PLACES, "only {seen:?}");
}

#[test]
fn given_a_field_with_a_default_when_described_then_its_sentence_leaves_the_default_out() {
    for Described { path, field } in every_field() {
        if matches!(field.presence, Presence::Default(_)) {
            assert!(!field.about.contains("Default:"), "{path} says it twice");
        }
    }
}
