//! What a request's connection reaches in an environment, as the window's hover card shows it.

mod support;

use preman_api::connections::{self, ConnectionTarget};
use preman_connection::ConnectionKind;
use support::Clone;

const FIXTURE_SQL_WS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/sql-ws");
const EVENTS: &str = r#"orders_events:
  kind: kafka
  brokers:
    - "{{eventBrokers}}"
  secureConnection: true
  sasl:
    mechanism: scram-sha-512
    username: orders_app
    password: "{{ordersEventsPw}}"
  label: Order events
orders_db:
  url: mysql://localhost:3306/orders
sessions:
  kind: redis
  url: redis://app:{{ordersEventsPw}}@localhost:6379/0
"#;
const ENVIRONMENT: &str = "name: QC
values:
  - key: eventBrokers
    value: broker-1.example.com:9093,broker-2.example.com:9093
  - key: ordersEventsPw
    value: s3cr@t
  - key: events
    value: orders_events
";

fn workspace() -> Clone {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    std::fs::create_dir_all(format!("{}/.postman", clone.root)).expect("dir");
    std::fs::write(format!("{}/.postman/connections.yaml", clone.root), EVENTS)
        .expect("connections");
    let environments = format!("{}/postman/environments", clone.root);
    std::fs::create_dir_all(&environments).expect("environments");
    std::fs::write(format!("{environments}/QC.environment.yaml"), ENVIRONMENT)
        .expect("environment");
    clone
}

fn target(connection: &str, environment: Option<&str>) -> ConnectionTarget {
    let clone = workspace();
    connections::target(
        &clone.root,
        ConnectionKind::Kafka,
        connection,
        environment,
        None,
    )
    .expect("target")
}

#[test]
fn given_a_cluster_with_variables_when_read_in_an_environment_then_it_is_resolved_and_masked() {
    let target = target("{{events}}", Some("QC"));

    assert_eq!(target.connection.as_deref(), Some("orders_events"));
    assert_eq!(target.label.as_deref(), Some("Order events"));
    let cluster = target
        .spec
        .as_ref()
        .and_then(|spec| spec.as_kafka())
        .expect("cluster");
    assert_eq!(
        cluster.broker_list(),
        ["broker-1.example.com:9093", "broker-2.example.com:9093"]
    );
    let hops: Vec<(&str, &str)> = target
        .hops
        .iter()
        .map(|hop| (hop.token.as_str(), hop.value.as_str()))
        .collect();
    assert_eq!(hops[0], ("events", "orders_events"));
    assert!(hops.contains(&("ordersEventsPw", preman_sql::MASKED_PASSWORD)));
    assert!(target.missing.is_empty());
    assert!(!format!("{target:?}").contains("s3cr@t"));
}

#[test]
fn given_no_environment_when_read_then_the_unset_variables_are_named() {
    let target = target("orders_events", None);

    assert_eq!(target.missing, ["eventBrokers", "ordersEventsPw"]);
    assert_eq!(target.problem, None);
}

#[test]
fn given_a_name_of_no_cluster_when_read_then_the_problem_is_the_one_a_run_reports() {
    assert_eq!(
        target("orders_db", None).problem.as_deref(),
        Some("\"orders_db\" is a SQL connection, not a Kafka one")
    );
    assert_eq!(
        target("nope", None).problem.as_deref(),
        Some("no connection named \"nope\"")
    );
    assert_eq!(target("", None), ConnectionTarget::default());
}

const ODD: &str = r#"r1:
  kind: kafka
  brokers: [h:1]
  schemaRegistry:
    url: "https://key:{{slashPw}}@reg.example"
r2:
  kind: kafka
  brokers: [h:1]
  schemaRegistry:
    url: "https://{{login}}@reg.example"
r3:
  kind: kafka
  brokers: [h:1]
  sasl:
    mechanism: plain
    username: "{{same}}"
    password: "{{same}}"
r4:
  kind: kafka
  brokers: [h:1]
  schemaRegistry:
    url: "https://reg.example?password={{same}}"
r5:
  kind: kafka
  brokers: [h:1]
  schemaRegistry:
    url: "{{whole}}"
s1:
  url: "mysql://{{login}}@h/db"
s2:
  url: "postgres://app@h/db?password={{same}}"
s3:
  url: "mysql://app:{{slashPw}}@h/db"
"#;
const ODD_ENVIRONMENT: &str = "name: QC
values:
  - key: slashPw
    value: SEC/ret
  - key: login
    value: key:SECRET
  - key: same
    value: SECsame
  - key: whole
    value: https://k:SEC/x@reg.example
";

#[test]
fn given_a_variable_that_holds_a_password_in_any_way_when_shown_then_its_value_does_not() {
    let clone = workspace();
    std::fs::write(format!("{}/.postman/connections.yaml", clone.root), ODD).expect("connections");
    std::fs::write(
        format!("{}/postman/environments/QC.environment.yaml", clone.root),
        ODD_ENVIRONMENT,
    )
    .expect("environment");
    for name in ["r1", "r2", "r3", "r4", "r5"] {
        let shown = connections::target(&clone.root, ConnectionKind::Kafka, name, Some("QC"), None)
            .expect("target");
        assert!(shown.spec.is_some() && !shown.hops.is_empty(), "{shown:?}");
        assert!(!format!("{shown:?}").contains("SEC"), "{name}: {shown:?}");
    }
    for name in ["s1", "s2", "s3"] {
        let of_kind = connections::target(&clone.root, ConnectionKind::Sql, name, Some("QC"), None)
            .expect("target");
        assert!(
            !format!("{of_kind:?}").contains("SEC"),
            "{name}: {of_kind:?}"
        );
        let shown = preman_api::sql::target(&clone.root, name, Some("QC"), None).expect("target");
        assert!(shown.url.is_some() && !shown.hops.is_empty(), "{shown:?}");
        assert!(!format!("{shown:?}").contains("SEC"), "{name}: {shown:?}");
    }
}

#[test]
fn given_a_password_built_from_an_unset_variable_when_shown_then_that_variable_is_named() {
    let clone = workspace();
    std::fs::write(
        format!("{}/postman/environments/QC.environment.yaml", clone.root),
        ENVIRONMENT.replace("s3cr@t", "\"{{vaultPw}}\""),
    )
    .expect("environment");

    let shown = connections::target(
        &clone.root,
        ConnectionKind::Kafka,
        "orders_events",
        Some("QC"),
        None,
    )
    .expect("target");

    assert_eq!(shown.missing, ["vaultPw"]);
}

#[test]
fn given_a_redis_connection_when_read_then_its_url_is_resolved_and_masked() {
    let clone = workspace();
    let target = connections::target(
        &clone.root,
        ConnectionKind::Redis,
        "sessions",
        Some("QC"),
        None,
    )
    .expect("target");

    let spec = target.spec.as_ref().expect("spec");
    let url = &spec.as_redis().expect("redis").url;
    assert_eq!(
        *url,
        format!(
            "redis://app:{}@localhost:6379/0",
            preman_sql::MASKED_PASSWORD
        )
    );
    assert_eq!(target.problem, None);
    assert!(!format!("{target:?}").contains("s3cr@t"));
}
