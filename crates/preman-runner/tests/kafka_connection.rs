//! Kafka requests on a saved connection, against the in-process fakes (record 137).

mod support;

use indexmap::IndexMap;
use preman_errors::{Exit, PremanError};
use preman_kafka_fake::{Appended, FakeBroker, FakeBrokerOptions, FakeRegistry};
use preman_runner::outcome::KafkaRunOutcome;
use preman_runner::{
    RunOutcome, RunPorts, RunSelectionArgs, RunSelectionResult, kafka_topics, run_selection,
};
use support::{Clone, Failure};

const TIMEOUT_MS: u64 = 5_000;
const ORDERS: &str = "orders";
const PAYMENTS: &str = "payments.created";
const USER: &str = "orders_app";
const PASSWORD: &str = "k4fka";
const PAYMENT_SCHEMA_ID: u32 = 7;
const CONFLUENT_HEADER_BYTES: usize = 5;
const CONNECTIONS_FILE: &str = ".postman/connections.yaml";
const COLLECTION_FILE: &str = "postman/collections/shop/.resources/definition.yaml";
const REQUEST_FILE: &str = "postman/collections/shop/Saved.request.yaml";
const SELECTOR: &str = "shop/Saved";
const PRODUCE: &str = "mode: producer\nmessages:\n  - $kind: kafka-message\n    name: order\n    topic: orders\n    value:\n      contentType: text\n      content: hello\n";
const PRODUCE_AVRO: &str = "mode: producer\nmessages:\n  - $kind: kafka-message\n    name: order\n    topic: payments.created\n    value:\n      contentType: json\n      content: '{\"id\": \"pay-1\", \"amount\": 1500, \"note\": null}'\n    preman:\n      value:\n        format: avro\n";
const CONSUME: &str = "mode: consumer\ntopics:\n  - name: orders\nstopAfter:\n  maxRecords: 1\n  maxDurationMs: 5000\n";
const FROM_BEGINNING: &str = "startPosition:\n  type: beginning\n";
/// Connections beside the ones a test uses, so an error has candidates to list.
const OTHERS: &str =
    "orders_db:\n  url: sqlite:shop.db\naudit:\n  kind: kafka\n  brokers:\n    - localhost:1\n";

fn workspace(connection: &str, request: &str) -> Result<Clone, Failure> {
    let ws = Clone::of(&support::fixtures().join("kafka-ws"))?;
    std::fs::create_dir_all(ws.path(".postman"))?;
    std::fs::write(ws.path(CONNECTIONS_FILE), format!("{connection}{OTHERS}"))?;
    std::fs::write(
        ws.path(REQUEST_FILE),
        format!("$kind: kafka-request\nname: Saved\n{request}order: 90\n"),
    )?;
    Ok(ws)
}

fn on(connection: &str, request: &str) -> String {
    format!("preman:\n  connection: \"{connection}\"\n{request}")
}

fn broker(plain_login: Option<(&str, &str)>) -> Result<FakeBroker, Failure> {
    Ok(FakeBroker::start(FakeBrokerOptions {
        topics: vec![(ORDERS.to_owned(), 1), (PAYMENTS.to_owned(), 1)],
        plain_login: plain_login.map(|(user, password)| (user.to_owned(), password.to_owned())),
        ..FakeBrokerOptions::default()
    })?)
}

fn args(ws: &Clone, vars: &[(&str, &str)]) -> RunSelectionArgs {
    RunSelectionArgs {
        dir: ws.root(),
        selector: Some(SELECTOR.to_owned()),
        cert_base_dir: ws.root(),
        timeout_ms: TIMEOUT_MS,
        script_timeout_ms: TIMEOUT_MS,
        vars: vars
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect::<IndexMap<_, _>>(),
        ..RunSelectionArgs::default()
    }
}

fn run(ws: &Clone, vars: &[(&str, &str)]) -> Result<RunSelectionResult, PremanError> {
    run_selection(&args(ws, vars), RunPorts::default())
}

fn refused(ws: &Clone, vars: &[(&str, &str)]) -> PremanError {
    match run(ws, vars) {
        Err(error) => error,
        Ok(_) => panic!("the run is not refused"),
    }
}

fn kafka(result: &RunSelectionResult) -> &KafkaRunOutcome {
    match &result.outcome {
        Some(RunOutcome::Kafka(kafka)) => kafka,
        other => panic!("expected a Kafka outcome, got {other:?}"),
    }
}

/// `orders_events` on the brokers of `{{clusterBrokers}}`, with a PLAIN login.
fn with_login() -> String {
    format!(
        "orders_events:\n  kind: kafka\n  brokers:\n    - \"{{{{clusterBrokers}}}}\"\n  sasl:\n    \
         mechanism: plain\n    username: {USER}\n    password: \"{{{{ordersEventsPw}}}}\"\n"
    )
}

#[test]
fn given_a_producer_on_a_connection_when_run_then_its_brokers_and_login_are_the_connections()
-> Result<(), Failure> {
    let broker = broker(Some((USER, PASSWORD)))?;
    let ws = workspace(&with_login(), &on("orders_events", PRODUCE))?;

    let result = run(
        &ws,
        &[
            ("clusterBrokers", &format!("{0}, {0}", broker.address())),
            ("ordersEventsPw", PASSWORD),
        ],
    )?;

    assert_eq!(result.exit_code, Exit::Ok, "{:?}", result.outcome);
    let outcome = kafka(&result);
    assert_eq!(outcome.connection.as_deref(), Some("orders_events"));
    assert_eq!(outcome.brokers, vec![broker.address(), broker.address()]);
    assert_eq!(broker.records(ORDERS).len(), 1);
    Ok(())
}

#[test]
fn given_a_consumer_on_a_connection_named_by_a_variable_when_run_then_it_reads_from_it()
-> Result<(), Failure> {
    let broker = broker(Some((USER, PASSWORD)))?;
    broker.append(
        ORDERS,
        0,
        [Appended {
            key: Some(b"order-1".to_vec()),
            value: Some(b"hello".to_vec()),
            headers: Vec::new(),
            timestamp: 1_700_000_000_000,
        }],
    );
    let ws = workspace(
        &with_login(),
        &on("{{cluster}}", &format!("{CONSUME}{FROM_BEGINNING}")),
    )?;

    let result = run(
        &ws,
        &[
            ("cluster", "orders_events"),
            ("clusterBrokers", &broker.address()),
            ("ordersEventsPw", PASSWORD),
        ],
    )?;

    assert_eq!(result.exit_code, Exit::Ok, "{:?}", result.outcome);
    let outcome = kafka(&result);
    assert_eq!(outcome.connection.as_deref(), Some("orders_events"));
    assert_eq!(
        outcome.read.as_ref().map(|read| read.messages().len()),
        Some(1)
    );
    Ok(())
}

#[test]
fn given_a_script_that_picks_the_connection_when_run_then_the_picked_one_is_used()
-> Result<(), Failure> {
    let broker = broker(None)?;
    let connection = format!(
        "open:\n  kind: kafka\n  brokers:\n    - {}\n",
        broker.address()
    );
    let script = "scripts:\n  - type: beforeProduce\n    language: text/javascript\n    code: |-\n      pm.variables.set('cluster', 'open');\n";
    let ws = workspace(
        &connection,
        &on("{{cluster}}", &format!("{PRODUCE}{script}")),
    )?;

    let result = run(&ws, &[])?;

    assert_eq!(result.exit_code, Exit::Ok, "{:?}", result.outcome);
    assert_eq!(kafka(&result).connection.as_deref(), Some("open"));
    Ok(())
}

#[test]
fn given_a_folder_with_its_own_login_when_a_request_names_a_connection_then_the_folders_is_not_used()
-> Result<(), Failure> {
    let broker = broker(None)?;
    let connection = format!(
        "open:\n  kind: kafka\n  brokers:\n    - {}\n",
        broker.address()
    );
    let ws = workspace(
        &connection,
        &on("open", &format!("auth:\n  type: inherit\n{PRODUCE}")),
    )?;
    std::fs::write(
        ws.path(COLLECTION_FILE),
        "$kind: collection\nname: shop\nauth:\n  type: bearer\n  credentials:\n    token: t0k\n",
    )?;

    let result = run(&ws, &[])?;

    assert_eq!(result.exit_code, Exit::Ok, "{:?}", result.outcome);
    let warnings = &kafka(&result).report.warnings;
    assert!(warnings.is_empty(), "{warnings:?}");
    Ok(())
}

#[test]
fn given_a_connection_with_a_registry_when_an_avro_value_is_written_then_its_schema_comes_from_there()
-> Result<(), Failure> {
    let broker = broker(None)?;
    let ws = workspace("", &on("events", PRODUCE_AVRO))?;
    let schema = std::fs::read_to_string(ws.path("avro/payment.avsc"))?;
    let registry = FakeRegistry::start(vec![(
        format!("{PAYMENTS}-value"),
        PAYMENT_SCHEMA_ID,
        schema,
    )])?;
    std::fs::write(
        ws.path(CONNECTIONS_FILE),
        format!(
            "events:\n  kind: kafka\n  brokers:\n    - {}\n  schemaRegistry:\n    url: {}\n",
            broker.address(),
            registry.url()
        ),
    )?;

    let result = run(&ws, &[])?;

    assert_eq!(result.exit_code, Exit::Ok, "{:?}", result.outcome);
    let stored = broker.records(PAYMENTS);
    let value = stored[0].value.as_deref().unwrap_or_default();
    assert_eq!(value[0], 0);
    assert_eq!(
        value[1..CONFLUENT_HEADER_BYTES],
        PAYMENT_SCHEMA_ID.to_be_bytes()
    );
    Ok(())
}

#[test]
fn given_a_connection_without_a_registry_when_an_avro_value_is_written_then_the_error_says_where_it_belongs()
-> Result<(), Failure> {
    let ws = workspace("", &on("audit", PRODUCE_AVRO))?;

    let error = refused(&ws, &[]);

    assert_eq!(error.exit_code, Exit::Cli);
    assert_eq!(
        error.message,
        "messages[0].value: an avro codec needs a schema registry"
    );
    assert_eq!(
        error.details,
        [
            "add schemaRegistry: {url: <registry>} to the connection \"audit\" in .postman/connections.yaml"
        ]
    );
    Ok(())
}

#[test]
fn given_a_connection_and_the_requests_own_cluster_when_run_then_the_error_names_the_fields()
-> Result<(), Failure> {
    let own = "url:\n  - localhost:9092\nauth:\n  type: noauth\nsettings:\n  secureConnection: true\n  strictSSL: false\n  compression: gzip\nschema:\n  source: url\n  url: http://localhost:8081\n";
    let ws = workspace("", &on("audit", &format!("{own}{PRODUCE}")))?;

    let error = refused(&ws, &[]);

    assert_eq!(error.exit_code, Exit::Cli);
    assert_eq!(
        error.message,
        "\"Saved\" names a connection and also sets url, auth, settings.secureConnection, settings.strictSSL, schema.url"
    );
    Ok(())
}

#[test]
fn given_a_connection_that_is_unknown_or_of_another_kind_when_run_then_the_kafka_ones_are_listed()
-> Result<(), Failure> {
    for (name, message) in [
        ("nope", "no connection named \"nope\""),
        (
            "orders_db",
            "\"orders_db\" is a SQL connection, not a Kafka one",
        ),
    ] {
        let ws = workspace(&with_login(), &on(name, PRODUCE))?;

        let error = refused(&ws, &[]);

        assert_eq!(error.exit_code, Exit::Cli);
        assert_eq!(error.message, message);
        assert_eq!(error.details[0], "connections: orders_events, audit");
    }
    Ok(())
}

#[test]
fn given_a_password_variable_nothing_sets_when_run_then_the_error_names_the_connection()
-> Result<(), Failure> {
    let ws = workspace(&with_login(), &on("orders_events", PRODUCE))?;

    let error = refused(&ws, &[("clusterBrokers", "localhost:1")]);

    assert_eq!(
        error.message,
        "could not resolve all variables in the login of the connection \"orders_events\""
    );
    assert!(error.details[0].contains("ordersEventsPw"), "{error:?}");
    Ok(())
}

#[test]
fn given_a_request_on_a_connection_when_its_topics_are_listed_then_they_are_the_connections()
-> Result<(), Failure> {
    let broker = broker(Some((USER, PASSWORD)))?;
    let ws = workspace(&with_login(), &on("orders_events", CONSUME))?;

    let topics = kafka_topics(
        &args(
            &ws,
            &[
                ("clusterBrokers", &broker.address()),
                ("ordersEventsPw", PASSWORD),
            ],
        ),
        None,
    )?;

    assert!(topics.iter().any(|topic| topic.name == ORDERS));
    Ok(())
}

#[test]
fn given_a_new_request_with_no_connection_picked_when_run_then_the_error_says_what_to_set()
-> Result<(), Failure> {
    let ws = workspace(&with_login(), &on("", PRODUCE))?;

    let error = refused(&ws, &[]);

    assert_eq!(error.exit_code, Exit::Cli);
    assert!(
        error.message.ends_with("names no connection"),
        "{}",
        error.message
    );
    assert_eq!(
        error.details,
        ["set preman.connection to a connection of .postman/connections.yaml"]
    );
    Ok(())
}
