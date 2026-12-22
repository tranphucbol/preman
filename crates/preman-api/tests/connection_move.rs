//! Moving one kafka-request from its own brokers to a saved connection (record 137).

mod support;

use preman_api::connections::{self, MovedRequest, OwnCluster};
use support::Clone;

const FIXTURE_KAFKA_WS: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/kafka-ws");
const FEED: &str = "postman/collections/shop/Order Events.request.yaml";
const CREATED: &str = "postman/collections/shop/Order Created.request.yaml";
const DEFINITION: &str = "postman/collections/shop/.resources/definition.yaml";

const OWN: &str = r#"# Sent by hand while testing.
$kind: kafka-request
name: Order Events
url:
  - broker-1.example.com:9093 # the first one
  - broker-2.example.com:9093
mode: producer
auth:
  type: sasl
  credentials:
    mechanism: scram-sha-512
    username: orders_app
    password: "{{ordersPw}}"
settings:
  secureConnection: true
  strictSSL: false
  compression: gzip # keep it small
schema:
  source: url
  url: https://registry.example.com
messages:
  - $kind: kafka-message
    name: order
    topic: 'orders'   # quoted on purpose
order: 90
"#;

const MOVED: &str = r#"# Sent by hand while testing.
$kind: kafka-request
name: Order Events
mode: producer
settings:
  compression: gzip # keep it small
messages:
  - $kind: kafka-message
    name: order
    topic: 'orders'   # quoted on purpose
order: 90
preman:
  connection: orders_events
"#;

const SAVED: &str = r#"orders_events:
  kind: kafka
  brokers:
    - broker-1.example.com:9093
    - broker-2.example.com:9093
  secureConnection: true
  strictSSL: false
  sasl:
    mechanism: scram-sha-512
    username: orders_app
    password: "{{ordersPw}}"
  schemaRegistry:
    url: https://registry.example.com
"#;

fn workspace(request: &str) -> Clone {
    let clone = support::clone_of(FIXTURE_KAFKA_WS);
    std::fs::create_dir_all(format!("{}/.postman", clone.root)).expect("dir");
    std::fs::write(format!("{}/{FEED}", clone.root), request).expect("request");
    clone
}

fn file(clone: &Clone, name: &str) -> String {
    support::read(&format!("{}/{name}", clone.root))
}

fn save(clone: &Clone, text: &str) {
    std::fs::write(format!("{}/.postman/connections.yaml", clone.root), text).expect("saved");
}

fn saved(clone: &Clone) -> Option<String> {
    std::fs::read_to_string(format!("{}/.postman/connections.yaml", clone.root)).ok()
}

#[test]
fn given_own_brokers_when_moved_then_only_those_lines_leave_the_request() {
    let clone = workspace(OWN);
    let other = file(&clone, CREATED);
    let answer = connections::move_to_connection(&clone.root, FEED, "orders_events");
    assert_eq!(
        answer.expect("moved"),
        MovedRequest {
            connection: "orders_events".into(),
            created: true
        }
    );
    assert_eq!(file(&clone, FEED), MOVED);
    assert_eq!(saved(&clone).as_deref(), Some(SAVED));
    assert_eq!(file(&clone, CREATED), other);
}

#[test]
fn given_a_connection_with_the_same_values_when_moved_then_it_is_used_and_none_is_added() {
    let clone = workspace(OWN);
    save(&clone, SAVED);
    let own = connections::own_cluster(&clone.root, FEED).expect("own");
    assert_eq!(own.same.as_deref(), Some("orders_events"));
    let answer = connections::move_to_connection(&clone.root, FEED, "another").expect("moved");
    assert_eq!(answer.connection, "orders_events");
    assert!(!answer.created);
    assert_eq!(saved(&clone).as_deref(), Some(SAVED));
    assert_eq!(file(&clone, FEED), MOVED);
}

#[test]
fn given_a_taken_name_when_moved_then_neither_file_changes() {
    let clone = workspace(OWN);
    let taken = "orders_events:\n  url: sqlite:shop.db\n";
    save(&clone, taken);
    let error = support::usage(connections::move_to_connection(
        &clone.root,
        FEED,
        "orders_events",
    ));
    assert!(error.message.contains("orders_events"), "{error:?}");
    assert_eq!(saved(&clone).as_deref(), Some(taken));
    assert_eq!(file(&clone, FEED), OWN);
}

#[test]
fn given_a_login_from_the_collection_when_moved_then_the_connection_takes_it() {
    let own = "$kind: kafka-request\nname: Order Events\nurl: [\"localhost:9092\"]\nmode: producer\nmessages: []\n";
    let clone = workspace(own);
    let definition = format!("{}/{DEFINITION}", clone.root);
    let auth = "auth:\n  type: sasl\n  credentials:\n    - key: username\n      value: app\n    - key: password\n      value: s3cret\n";
    std::fs::write(&definition, support::read(&definition) + auth).expect("definition");
    let OwnCluster {
        spec, inherited, ..
    } = connections::own_cluster(&clone.root, FEED).expect("own");
    assert!(inherited.is_some());
    let login = spec.as_kafka().and_then(|kafka| kafka.sasl.clone());
    assert_eq!(login.expect("a login").password, "•••••");
    connections::move_to_connection(&clone.root, FEED, "local").expect("moved");
    assert_eq!(
        saved(&clone).as_deref(),
        Some(
            "local:\n  kind: kafka\n  brokers:\n    - localhost:9092\n  sasl:\n    mechanism: plain\n    username: app\n    password: s3cret\n"
        )
    );
}

#[test]
fn given_a_request_on_a_connection_when_moved_again_then_it_says_so() {
    let clone = workspace(MOVED);
    let error = support::usage(connections::own_cluster(&clone.root, FEED));
    assert_eq!(
        error.message,
        "\"Order Events\" already runs on the connection \"orders_events\""
    );
}

#[test]
fn given_a_saved_connection_when_picked_then_the_request_drops_its_own_brokers() {
    let clone = workspace(OWN);
    save(&clone, SAVED);
    connections::use_connection(&clone.root, FEED, "orders_events").expect("picked");
    assert_eq!(file(&clone, FEED), MOVED);
    let unknown = support::usage(connections::use_connection(&clone.root, FEED, "nope"));
    assert_eq!(unknown.message, "no connection named \"nope\"");
    assert_eq!(file(&clone, FEED), MOVED);
}

#[test]
fn given_a_connection_that_checks_the_registry_less_when_moved_then_it_is_not_the_same() {
    let request = OWN
        .replace("secureConnection: true", "secureConnection: false")
        .replace("strictSSL: false", "strictSSL: true");
    let lenient = SAVED.replace("  secureConnection: true\n", "");
    let clone = workspace(&request);
    save(&clone, &lenient);
    let own = connections::own_cluster(&clone.root, FEED).expect("own");
    assert_eq!(own.same, None);
    let answer = connections::move_to_connection(&clone.root, FEED, "strict").expect("moved");
    assert!(answer.created);

    let without = |text: &str, from: &str, to: &str| {
        let start = text.find(from).expect("the registry");
        let end = text[start..].find(to).map_or(text.len(), |end| start + end);
        format!("{}{}", &text[..start], &text[end..])
    };
    let clone = workspace(&without(&request, "schema:", "messages:"));
    save(&clone, &without(&lenient, "  schemaRegistry:", "\0"));
    let own = connections::own_cluster(&clone.root, FEED).expect("own");
    assert_eq!(own.same.as_deref(), Some("orders_events"));
}

#[cfg(unix)]
#[test]
fn given_a_request_that_cannot_be_written_when_moved_then_no_connection_is_left() {
    use std::os::unix::fs::PermissionsExt;

    let clone = workspace(OWN);
    let before = "shop:\n  url: sqlite:shop.db\n";
    save(&clone, before);
    let dir = format!("{}/postman/collections/shop", clone.root);
    let allow = |mode| {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).expect("mode");
    };
    allow(0o555);
    let moved = connections::move_to_connection(&clone.root, FEED, "orders_events");
    allow(0o755);
    let error = moved.expect_err("the request cannot be written");
    assert!(error.message.contains("failed to write"), "{error:?}");
    assert_eq!(saved(&clone).as_deref(), Some(before));
    assert_eq!(file(&clone, FEED), OWN);
}
