//! Every field of the trees is read by preman, or says that nothing reads it. A workspace that
//! uses each field is loaded and run, and a debug build notes which declared fields were asked for.
//! A tree two file types share counts as read when either is.
#![cfg(debug_assertions)]

mod support;

use std::fs;
use std::path::Path;

use preman_kafka_fake::{Appended, FakeBroker, FakeBrokerOptions};
use preman_runner::{RunPorts, RunSelectionArgs, run_selection};
use preman_workspace::collections::list_requests;
use preman_workspace::connections::load_connections;
use preman_workspace::discover::require_workspace;
use preman_workspace::environments::list_environments;
use preman_workspace::examples::examples_of;
use preman_yaml::check::{was_read, watch_reads};

use support::{Described, every_field};

const TIMEOUT_MS: u64 = 5_000;
const TOPIC: &str = "orders";
const CERTIFICATES: [&str; 3] = ["ca.crt", "client.crt", "client.key"];

const FILES: &[(&str, &str)] = &[
    (
        ".postman/resources.yaml",
        "workspace: {id: w}\nlocalResources: {specs: [../shop.proto]}\n",
    ),
    (
        ".postman/preman.yaml",
        "tls: {extraCaCerts: ./ca.crt, clientCert: ./client.crt, clientKey: ./client.key, clientPassphrase: '', insecure: false}\nsafeEval: false\nprotos: {includeDirs: [..]}\nflows: {scriptsModifyEnvVars: true, files: {a.flow: {scriptsModifyEnvVars: false}}}\n",
    ),
    (
        ".postman/connections.yaml",
        "db: {kind: sql, url: 'sqlite::memory:', label: l}\ncluster: {kind: kafka, brokers: ['{{brokers}}'], label: l}\ncache: {kind: redis, url: 'redis://127.0.0.1:1', label: l}\nlater: {kind: later, label: l}\n",
    ),
    (
        "postman/environments/e.environment.yaml",
        "name: e\nvalues: [{key: a, value: b, enabled: true, type: default}]\n",
    ),
    (
        "postman/collections/c/.resources/definition.yaml",
        "$kind: collection\nname: c\ndescription: d\norder: 1\nscripts: [{type: 'http:beforeRequest', language: text/javascript, code: '1'}]\nauth: {type: basic, credentials: {username: u}}\nvariables: [{key: a, value: b, enabled: true, disabled: false}]\n",
    ),
    (
        "postman/collections/c/.resources/http.resources/examples/e.example.yaml",
        "$kind: http-example\nname: e\norder: 1\nrequest: {method: GET, url: x}\nresponse: {statusCode: 200}\n",
    ),
    (
        "postman/collections/c/http.request.yaml",
        "$kind: http-request\nname: http\nurl: http://127.0.0.1:1/\nmethod: POST\nheaders: [{key: a, value: b, disabled: false}]\nqueryParams: [{key: a, value: b, disabled: false}]\nbody: {type: json, content: '{}'}\nauth: {type: basic, credentials: [{key: username, value: u}]}\nscripts: [{type: beforeRequest, code: '1'}, {type: afterResponse, code: '1'}]\norder: 1\n",
    ),
    (
        "postman/collections/c/parts.request.yaml",
        "$kind: http-request\nname: parts\nurl: http://127.0.0.1:1/\nmethod: POST\nbody: {type: formdata, content: [{key: a, type: file, src: shop.proto, contentType: text/plain, disabled: false}]}\n",
    ),
    (
        "postman/collections/c/grpc.request.yaml",
        "$kind: grpc-request\nname: grpc\nurl: 127.0.0.1:1\nmethodPath: shop.v1.Orders/Get\nmethodDescriptor: ''\nmessage: {content: '{}'}\nmetadata: [{key: a, value: b, disabled: false}]\nauth: {type: noauth}\nschema: {source: file, location: ../../../shop.proto}\nscripts: [{type: beforeInvoke, code: '1'}]\norder: 2\n",
    ),
    (
        "postman/collections/c/write.request.yaml",
        "$kind: kafka-request\nname: write\nurl: ['{{brokers}}']\nmode: producer\nacknowledgements: all\nauth: {type: noauth}\nsettings: {secureConnection: false, strictSSL: true, compression: none}\nschema: {source: url, url: 'http://127.0.0.1:1'}\nmessages: [{topic: orders, key: {contentType: text, content: '1'}, value: {contentType: json, content: '{\"id\": \"1\"}'}, headers: [{key: a, value: b, disabled: false}], partition: 0, timestamp: 1700000000000, preman: {value: {format: protobuf, proto: ../../../shop.proto, message: shop.v1.Order}}}]\nscripts: [{type: beforeProduce, code: '1'}]\norder: 3\n",
    ),
    (
        "postman/collections/c/avro.request.yaml",
        "$kind: kafka-request\nname: avro\nurl: ['{{brokers}}']\nmode: producer\nauth: {type: sasl, credentials: {mechanism: plain, username: u, password: p}}\nschema: {source: url, url: 'http://127.0.0.1:1'}\nmessages: [{topic: orders, value: {content: '{}'}, preman: {key: {format: avro, subject: s}, value: {format: avro, schemaId: 1}}, key: {content: '{}'}}]\n",
    ),
    (
        "postman/collections/c/read.request.yaml",
        "$kind: kafka-request\nname: read\nmode: consumer\ntopics: [{name: orders, disabled: false, partitions: [0], startOffset: '0', endOffset: '0'}]\nstartPosition: {type: timestamp, timestamp: 1}\nstopAfter: {maxRecords: 1, maxDurationMs: 1000, idleMs: 200, endPosition: {type: timestamp, timestamp: 9}}\npreman: {connection: cluster, filter: {key: '1', valueContains: '1'}, key: {format: text}, value: {format: protobuf, proto: ../../../shop.proto, message: shop.v1.Order}}\n",
    ),
    (
        "postman/collections/c/now.request.yaml",
        "$kind: kafka-request\nname: now\nmode: consumer\ntopics: [{name: orders}]\nstopAfter: {maxDurationMs: 100}\npreman: {connection: cluster, startPosition: run-start, stopAfter: never}\n",
    ),
    (
        "postman/collections/c/sql.request.yaml",
        "$kind: sql-request\nname: sql\nconnection: db\nquery: select 1\nsettings: {rowLimit: 1, queryTimeoutMs: 1000, mutationsEnabled: false, schema: s}\nscripts: [{type: beforeRequest, code: '1'}]\norder: 4\n",
    ),
    (
        "postman/collections/c/redis.request.yaml",
        "$kind: redis-request\nname: redis\nconnection: cache\ncommand: PING\nsettings: {timeoutMs: 100, mutationsEnabled: false}\nscripts: [{type: beforeRequest, code: '1'}]\norder: 5\n",
    ),
    (
        "postman/collections/c/websocket.request.yaml",
        "$kind: websocket-request\nname: websocket\nurl: ws://127.0.0.1:1/\nheaders: [{key: a, value: b, disabled: false}]\nqueryParams: [{key: a, value: b, disabled: false}]\nsettings: {handshakeTimeout: 0, maxPayload: 1, strictSSL: true, retryCount: 0}\nmessages: ./saved\nauth: {type: basic, credentials: [{key: username, value: u}]}\nscripts: [{type: beforeRequest, code: '1'}, {type: onMessage, code: '1'}]\npreman: {send: [m], stopAfter: {maxMessages: 1, idleMs: 100, maxDurationMs: 100}}\norder: 6\n",
    ),
    (
        "postman/collections/c/saved/m.message.yaml",
        "$kind: websocket-message\nname: m\ncontentType: text\ncontent: a\norder: 1\n",
    ),
    (
        "shop.proto",
        "syntax = \"proto3\";\npackage shop.v1;\nmessage Order { string id = 1; }\nservice Orders { rpc Get(Order) returns (Order); }\n",
    ),
];

/// Fields the note cannot see, each under the file that reads them: a reader may turn the checked
/// value into JSON first, or read the file without its check, and what is under a loose value is
/// not declared. The test holds that the file has the name of every field an entry covers.
const READ_ELSEWHERE: &[(&str, &[&str])] = &[
    (
        "preman-workspace/src/collections.rs",
        &[
            "http $kind",
            "http order",
            "grpc $kind",
            "grpc order",
            "kafka $kind",
            "kafka name",
            "kafka order",
            "sql $kind",
            "sql name",
            "sql order",
            "redis $kind",
            "redis name",
            "redis order",
            "websocket $kind",
            "websocket name",
            "websocket order",
        ],
    ),
    (
        "preman-http/src/headers.rs",
        &[
            "http headers.",
            "websocket headers.",
            "websocket queryParams.",
        ],
    ),
    (
        "preman-api/src/lint/websocket.rs",
        &["websocket settings.retryCount"],
    ),
    ("preman-http/src/body.rs", &["http body."]),
    ("preman-flow/src/nodes/request.rs", &["http pathVariables"]),
    (
        "preman-auth/src/credentials.rs",
        &[
            "http auth.credentials.",
            "grpc auth.credentials.",
            "websocket auth.credentials.",
            "kafka auth.credentials.",
            "collection auth.credentials.",
        ],
    ),
    ("preman-workspace/src/examples.rs", &["example $kind"]),
    (
        "preman-workspace/src/messages.rs",
        &["websocket-message $kind"],
    ),
    (
        "preman-mock/src/route.rs",
        &[
            "example request",
            "example request.",
            "example response",
            "example response.",
        ],
    ),
    (
        "preman-mock/src/answer.rs",
        &[
            "example response.headers",
            "example response.body",
            "example response.body.",
        ],
    ),
    (
        "preman-mock/src/matcher.rs",
        &[
            "example request.headers",
            "example request.body",
            "example request.body.",
        ],
    ),
    ("preman-workspace/src/mocks.rs", &["mock "]),
    (
        "preman-mock-js/src/scenario.rs",
        &["mock scenarios.conditions."],
    ),
    (
        "preman-flow/src/engine/view.rs",
        &["resources cloudResources"],
    ),
    (
        "preman-workspace/src/connection_entry.rs",
        &[
            "connections sql: kind",
            "connections kafka: kind",
            "connections redis: kind",
            "connections other: kind",
        ],
    ),
    ("preman-connection/src/sql.rs", &["connections sql: url"]),
    (
        "preman-connection/src/redis.rs",
        &["connections redis: url"],
    ),
    ("preman-connection/src/kafka.rs", &["connections kafka: "]),
];

/// The reader of a field the note does not see: the longest entry that covers it.
fn reader_of(path: &str) -> Option<(&'static str, &'static str)> {
    READ_ELSEWHERE
        .iter()
        .flat_map(|(file, entries)| entries.iter().map(move |entry| (*file, *entry)))
        .filter(|(_, entry)| {
            path == *entry || path.starts_with(entry) && entry.ends_with(['.', ' '])
        })
        .max_by_key(|(_, entry)| entry.len())
}

/// Whether the file names the field: as text, or as a field serde fills (`strict_ssl`).
fn names(file: &str, key: &str) -> bool {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(file);
    let source = fs::read_to_string(path).expect("the reader's source");
    let snake: String = key
        .chars()
        .flat_map(|c| {
            c.is_ascii_uppercase()
                .then_some('_')
                .into_iter()
                .chain([c.to_ascii_lowercase()])
        })
        .collect();
    source.contains(&format!("\"{key}\"")) || source.contains(&format!("pub {snake}: "))
}

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temp dir");
    for (path, text) in FILES {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(file, text).expect("a file");
    }
    for name in CERTIFICATES {
        let from = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/ssl")
            .join(name);
        fs::copy(from, dir.path().join(".postman").join(name)).expect("a certificate");
    }
    dir
}

fn load_and_run() {
    let broker = FakeBroker::start(FakeBrokerOptions {
        topics: vec![(TOPIC.to_owned(), 1)],
        ..FakeBrokerOptions::default()
    })
    .expect("a broker");
    broker.append(
        TOPIC,
        0,
        [Appended {
            key: Some(b"1".to_vec()),
            value: Some(b"\x0a\x011".to_vec()),
            headers: Vec::new(),
            timestamp: 1,
        }],
    );
    let dir = workspace();
    let root = dir.path().display().to_string();
    let ws = require_workspace(&root).expect("a workspace");
    list_environments(&ws).expect("the environments");
    load_connections(&root).expect("the connections");
    for request in list_requests(&ws).expect("the requests") {
        examples_of(dir.path(), &request).expect("the examples");
        // Nothing listens for most of them; what a run reads of a file comes before that.
        let _ = run_selection(
            &RunSelectionArgs {
                dir: root.clone(),
                selector: Some(request.path),
                cert_base_dir: root.clone(),
                timeout_ms: TIMEOUT_MS,
                script_timeout_ms: TIMEOUT_MS,
                vars: [("brokers".to_owned(), broker.address())]
                    .into_iter()
                    .collect(),
                ..RunSelectionArgs::default()
            },
            RunPorts::default(),
        );
    }
}

#[test]
fn given_each_declared_field_when_the_full_files_load_and_run_then_it_was_read_or_says_it_is_not() {
    watch_reads();
    load_and_run();
    let mut unused: Vec<&str> = READ_ELSEWHERE
        .iter()
        .flat_map(|(_, entries)| *entries)
        .copied()
        .collect();
    let mut wrong = Vec::new();
    for Described { path, field } in every_field() {
        match (field.unread, was_read(field)) {
            (true, true) => wrong.push(format!("{path}: marked unread, and something reads it")),
            (false, false) => match reader_of(&path) {
                None => wrong.push(format!("{path}: nothing reads it")),
                Some((file, entry)) => {
                    unused.retain(|left| *left != entry);
                    if !names(file, field.key) {
                        wrong.push(format!("{path}: {file} does not name it"));
                    }
                }
            },
            _ => {}
        }
    }
    wrong.extend(
        unused
            .iter()
            .map(|entry| format!("{entry}: covers no field, take it off the list")),
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
}
