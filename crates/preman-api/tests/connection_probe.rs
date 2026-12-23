//! Testing a Kafka connection (record 137) against the in-process fake broker and registry.

mod support;

use preman_api::connections::{self, ConnectionTest};
use preman_connection::{ConnectionSpec, KafkaConnection, KafkaSasl, SchemaRegistry};
use preman_kafka_fake::{FakeBroker, FakeBrokerOptions, FakeRegistry};
use preman_workspace::paths::personal_environments_dir_for;

const FIXTURE_SQL_WS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/sql-ws");
const FIXTURE_SSL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/ssl");
const USER: &str = "orders_app";
const PASSWORD: &str = "s3cr@t";

fn ssl(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURE_SSL}/{name}")).expect("fixture certificate")
}

fn broker(options: FakeBrokerOptions) -> FakeBroker {
    FakeBroker::start(FakeBrokerOptions {
        topics: vec![("orders".to_owned(), 3), ("refunds".to_owned(), 1)],
        ..options
    })
    .expect("the fake broker starts")
}

fn secure_broker() -> FakeBroker {
    broker(FakeBrokerOptions {
        tls: Some((ssl("server.crt"), ssl("server.key"))),
        ..FakeBrokerOptions::default()
    })
}

fn cluster(broker: &FakeBroker) -> KafkaConnection {
    KafkaConnection::with_brokers([broker.address()])
}

fn test(root: &str, cluster: KafkaConnection, environment: Option<&str>) -> ConnectionTest {
    connections::test(root, &ConnectionSpec::Kafka(cluster), environment, None).expect("a test")
}

fn rows(test: &ConnectionTest) -> Vec<String> {
    test.facts
        .rows()
        .into_iter()
        .map(|row| format!("{}: {}", row.label, row.value))
        .collect()
}

#[test]
fn given_a_cluster_with_a_registry_when_tested_then_every_fact_has_its_row() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let broker = broker(FakeBrokerOptions::default());
    let registry = FakeRegistry::start(vec![(
        "orders-value".to_owned(),
        7,
        "\"string\"".to_owned(),
    )])
    .expect("the fake registry starts");

    let test = test(
        &clone.root,
        KafkaConnection {
            schema_registry: Some(SchemaRegistry {
                url: registry.url(),
            }),
            ..cluster(&broker)
        },
        None,
    );

    assert!(test.ok, "{test:?}");
    assert_eq!(
        rows(&test),
        [
            format!("Reached: {}", broker.address()),
            "Brokers: 1 in the cluster".to_owned(),
            "Topics: 2 this login can see".to_owned(),
            "TLS: Off".to_owned(),
            "Schema registry: Reached, 1 subject".to_owned(),
        ]
    );
}

#[test]
fn given_a_registry_that_is_down_when_tested_then_the_cluster_still_passes() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let broker = broker(FakeBrokerOptions::default());

    let test = test(
        &clone.root,
        KafkaConnection {
            schema_registry: Some(SchemaRegistry {
                url: "http://reader:r3g@127.0.0.1:1".to_owned(),
            }),
            ..cluster(&broker)
        },
        None,
    );

    assert!(test.ok, "{test:?}");
    let registry = test.facts.rows().pop().expect("the registry's row");
    assert!(registry.warning);
    assert_eq!(
        registry.value,
        "the schema registry could not be reached at http://127.0.0.1:1"
    );
    assert!(!format!("{test:?}").contains("r3g"));
}

#[test]
fn given_a_refused_login_when_tested_then_the_password_variable_is_named() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let dir = personal_environments_dir_for(&clone.root);
    std::fs::create_dir_all(&dir).expect("personal dir");
    std::fs::write(
        format!("{dir}/qc.environment.yaml"),
        "name: qc\nvalues:\n  - key: eventsPw\n    value: wrong\n",
    )
    .expect("personal environment");
    let broker = broker(FakeBrokerOptions {
        plain_login: Some((USER.to_owned(), PASSWORD.to_owned())),
        ..FakeBrokerOptions::default()
    });

    let test = test(
        &clone.root,
        KafkaConnection {
            sasl: Some(KafkaSasl {
                mechanism: "plain".to_owned(),
                username: USER.to_owned(),
                password: "{{eventsPw}}".to_owned(),
            }),
            ..cluster(&broker)
        },
        Some("qc"),
    );

    assert!(!test.ok);
    assert_eq!(
        test.message,
        Some(format!(
            "the Kafka broker at {} refused the SASL login",
            broker.address()
        ))
    );
    assert!(
        test.detail
            .as_deref()
            .is_some_and(|detail| detail.contains("Invalid username or password"))
    );
    assert_eq!(test.field, Some("password"));
    let variable = test.variable.expect("the variable");
    assert_eq!(
        (variable.token.as_str(), variable.personal),
        ("eventsPw", true)
    );
}

#[test]
fn given_a_private_authority_in_the_workspace_when_tested_then_the_certificate_is_verified() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    std::fs::write(
        format!("{}/.postman/preman.yaml", clone.root),
        format!("tls:\n  extraCaCerts: {FIXTURE_SSL}/ca.crt\n"),
    )
    .expect("preman.yaml");
    let broker = secure_broker();

    let test = test(
        &clone.root,
        KafkaConnection {
            secure_connection: true,
            ..cluster(&broker)
        },
        None,
    );

    assert!(test.ok, "{test:?}");
    assert_eq!(
        test.facts.tls.as_deref(),
        Some("TLSv1.3, certificate verified")
    );
}

#[test]
fn given_an_unknown_authority_when_tested_then_only_a_lenient_connection_passes() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let broker = secure_broker();
    let strict = KafkaConnection {
        secure_connection: true,
        ..cluster(&broker)
    };
    let lenient = KafkaConnection {
        strict_ssl: false,
        ..strict.clone()
    };

    let refused = test(&clone.root, strict, None);
    let accepted = test(&clone.root, lenient, None);

    assert!(!refused.ok, "{refused:?}");
    assert_eq!(refused.field, None);
    assert_eq!(
        accepted.facts.tls.as_deref(),
        Some("TLSv1.3, certificate not checked")
    );
}
