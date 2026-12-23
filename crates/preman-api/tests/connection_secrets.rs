//! No answer about a connection holds a password, however it is written (record 137).

mod support;

use preman_api::connections::{self, ConnectionTest};
use preman_connection::ConnectionSpec;

const FIXTURE_SQL_WS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/sql-ws");
const ENVIRONMENT: &str = "Q";
/// Nothing listens there, so each test fails at once.
const NOWHERE: &str = "127.0.0.1:1";
const VALUES: &str = "name: Q
values:
  - key: slashed
    value: SEC/ret
  - key: spilling
    value: SEC&ret
  - key: whole
    value: mysql://app:SEC/ret@127.0.0.1:1/shop
  - key: broker
    value: app:SEC@h:9092
  - key: blank
    value: ''
";

fn workspace(connections: &str) -> support::Clone {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    std::fs::write(
        format!("{}/.postman/connections.yaml", clone.root),
        connections,
    )
    .expect("connections.yaml");
    std::fs::write(
        format!("{}/postman/environments/Q.environment.yaml", clone.root),
        VALUES,
    )
    .expect("the environment");
    clone
}

fn assert_no_secret(shown: &str) {
    for piece in ["SEC", "ret"] {
        assert!(!shown.contains(piece), "{piece} in {shown}");
    }
}

fn test(root: &str, url: &str) -> ConnectionTest {
    connections::test(root, &ConnectionSpec::sql(url), Some(ENVIRONMENT), None).expect("a test")
}

#[test]
fn given_a_password_in_any_shape_when_listed_then_neither_spec_nor_place_holds_it() {
    let clone = workspace(
        "slash:
  url: mysql://app:SEC/ret@db.example:3306/shop
slashed_variable:
  url: mysql://app:{{slashed}}@db.example:3306/shop
whole:
  url: '{{whole}}'
parameters:
  url: postgres://app@db.example/shop?password=SEC&Password=ret&PWD=SEC
registry:
  kind: kafka
  brokers:
    - app:SEC@h:9092
    - '{{broker}}'
  schemaRegistry:
    url: https://key:SEC/ret@reg.example
unsupported:
  url: sqlserver://db.example:1433;user=sa;password=SEC;ret=1
encoded:
  url: postgres://app@db.example/shop?pass%77ord=SEC&auth=ret
fragment:
  url: postgres://app@db.example/shop#SEC
",
    );

    let places = connections::places(&clone.root, Some(ENVIRONMENT)).expect("the places");

    assert_eq!(places.len(), 8);
    for place in places {
        let shown = serde_json::to_string(&place).expect("json");
        assert_no_secret(&shown);
    }
}

#[test]
fn given_a_url_whose_port_is_no_number_when_listed_then_it_has_no_place() {
    let clone = workspace("odd:\n  url: mysql://app:s/3@db.example:3306/shop\n");

    let places = connections::places(&clone.root, None).expect("the places");

    assert_eq!(places[0].place, None);
}

#[test]
fn given_a_password_from_a_variable_when_a_test_fails_then_its_answer_does_not_hold_it() {
    let clone = workspace("");
    for url in [
        format!("postgres://app@{NOWHERE}/shop?password={{{{slashed}}}}"),
        format!("postgres://app@{NOWHERE}/shop?password={{{{spilling}}}}"),
        format!("postgres://app:{{{{slashed}}}}@{NOWHERE}/shop"),
        format!("mysql://app:{{{{slashed}}}}@{NOWHERE}/shop"),
        format!("mysql://app@{NOWHERE}/shop?Password={{{{slashed}}}}&PWD={{{{spilling}}}}"),
        "{{whole}}".to_owned(),
    ] {
        let test = test(&clone.root, &url);

        assert!(!test.ok, "{url}");
        assert_no_secret(&serde_json::to_string(&test).expect("json"));
    }
}

#[test]
fn given_a_url_of_a_database_preman_does_not_run_when_tested_then_the_refusal_hides_its_password() {
    let clone = workspace("");
    let spec = ConnectionSpec::sql("sqlserver://127.0.0.1:1;user=sa;password=SEC;ret=1");

    let said = match connections::test(&clone.root, &spec, Some(ENVIRONMENT), None) {
        Ok(test) => serde_json::to_string(&test).expect("json"),
        Err(error) => format!("{} {}", error.message, error.details.join(" ")),
    };

    assert!(said.contains("sqlserver"), "{said}");
    assert_no_secret(&said);
}

#[test]
fn given_a_password_that_breaks_its_url_when_tested_then_the_answer_says_how_to_write_it() {
    let clone = workspace("");

    let test = test(
        &clone.root,
        &format!("mysql://app:{{{{slashed}}}}@{NOWHERE}/shop"),
    );

    assert!(
        test.detail
            .as_deref()
            .is_some_and(|detail| detail.contains("%2F")),
        "{test:?}"
    );
    assert_eq!(test.field, Some("password"));
}

#[test]
fn given_a_broker_with_a_login_when_the_cluster_is_tested_then_the_refusal_does_not_hold_it() {
    let clone = workspace("");
    let spec = ConnectionSpec::Kafka(preman_connection::KafkaConnection::with_brokers([
        "{{broker}}",
    ]));

    let said = match connections::test(&clone.root, &spec, Some(ENVIRONMENT), None) {
        Ok(test) => serde_json::to_string(&test).expect("json"),
        Err(error) => format!("{} {}", error.message, error.details.join(" ")),
    };

    assert!(said.contains("login"), "{said}");
    assert_no_secret(&said);
}

#[test]
fn given_an_empty_password_when_a_test_fails_then_the_answer_gives_the_real_cause() {
    let clone = workspace("");
    for (with_variable, without) in [
        ("mysql://app:{{blank}}@HOST/shop", "mysql://app@HOST/shop"),
        (
            "postgres://app:{{blank}}@HOST/shop",
            "postgres://app@HOST/shop",
        ),
        (
            "postgres://app@HOST/shop?password={{blank}}",
            "postgres://app@HOST/shop",
        ),
        (
            "postgres://app:{{blank}}@HOST/shop?application_name=a@b",
            "postgres://app@HOST/shop",
        ),
    ] {
        let test = test(&clone.root, &with_variable.replace("HOST", NOWHERE));
        let plain = self::test(&clone.root, &without.replace("HOST", NOWHERE));

        assert!(!test.ok && plain.detail.is_some(), "{plain:?}");
        assert_eq!(test.detail, plain.detail, "{with_variable}");
        assert_eq!(test.field, None, "{with_variable}");
    }
}

#[test]
fn given_a_url_without_its_host_when_read_or_tested_then_only_the_drivers_words_are_shown() {
    for url in ["mysql://app:SEC/ret", "postgres://app:{{slashed}}"] {
        let clone = workspace(&format!("odd:\n  url: '{url}'\n"));

        let places = connections::places(&clone.root, Some(ENVIRONMENT)).expect("the places");
        assert_eq!(places[0].place, None, "{url}");
        assert_no_secret(&serde_json::to_string(&places).expect("json"));

        let spec = ConnectionSpec::sql(url);
        let said = match connections::test(&clone.root, &spec, Some(ENVIRONMENT), None) {
            Ok(test) => serde_json::to_string(&test).expect("json"),
            Err(error) => format!("{} {}", error.message, error.details.join(" ")),
        };
        assert!(said.contains("invalid port number"), "{url}: {said}");
        assert_no_secret(&said);
    }
}
