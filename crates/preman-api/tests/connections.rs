//! The connections the app edits (record 134), on a clone of `tests/fixtures/sql-ws`.

mod support;

use preman_api::connections::{self, VariableSource};
use preman_connection::{ConnectionFields, ConnectionSpec};
use preman_errors::Exit;
use preman_redis_fake::{FakeRedis, FakeRedisOptions};
use preman_workspace::paths::personal_environments_dir_for;

const FIXTURE_SQL_WS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/sql-ws");

fn connections_file(root: &str) -> String {
    std::fs::read_to_string(format!("{root}/.postman/connections.yaml")).expect("connections")
}

fn write_connections(root: &str, text: &str) {
    std::fs::create_dir_all(format!("{root}/.postman")).expect("dir");
    std::fs::write(format!("{root}/.postman/connections.yaml"), text).expect("connections");
}

fn personal_environment(root: &str, name: &str, values: &str) -> String {
    let dir = personal_environments_dir_for(root);
    std::fs::create_dir_all(&dir).expect("personal dir");
    let file = format!("{dir}/{name}.environment.yaml");
    std::fs::write(&file, format!("name: {name}\nvalues:\n{values}")).expect("personal env");
    file
}

const ORDERS: &str = "orders_db:\n  url: mysql://app:s3cr%40t@orders-qc.db.internal:3306/orders?ssl-mode=VERIFY_IDENTITY\n  label: Orders on QC\n";

#[test]
fn given_a_resolving_url_when_placed_then_the_host_and_port_come_back() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let mut text = connections_file(&clone.root);
    text.push_str(ORDERS);
    write_connections(&clone.root, &text);
    let places = connections::places(&clone.root, Some("local")).expect("places");
    let names: Vec<&str> = places.iter().map(|place| place.name.as_str()).collect();
    assert_eq!(
        names,
        ["shop", "mysql", "tidb", "postgres", "perf_db", "orders_db"]
    );
    assert_eq!(places[0].place.as_deref(), Some("shop.db"));
    assert_eq!(places[0].database, Some("sqlite"));
    assert_eq!(places[1].missing, ["mysqlUrl"]);
    assert_eq!(places[1].place, None);
    assert_eq!(
        places[5].place.as_deref(),
        Some("orders-qc.db.internal:3306")
    );
    assert_eq!(
        places[5].spec.as_sql().expect("sql").url,
        "mysql://app:•••••@orders-qc.db.internal:3306/orders?ssl-mode=VERIFY_IDENTITY"
    );
}

#[test]
fn given_a_variable_password_when_read_then_its_layer_is_named() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    write_connections(
        &clone.root,
        "orders_db:\n  url: \"mysql://app:{{ordersPw}}@{{host}}:3306/orders\"\n",
    );
    personal_environment(&clone.root, "qc", "  - key: ordersPw\n    value: hunter2\n");
    let detail = connections::read(&clone.root, "orders_db", Some("qc")).expect("detail");
    assert_eq!(
        detail.spec,
        ConnectionSpec::sql("mysql://app:{{ordersPw}}@{{host}}:3306/orders")
    );
    assert_eq!(
        detail.variables,
        [
            VariableSource {
                token: "ordersPw".into(),
                scope: Some("environment"),
                environment: Some("qc".into()),
                personal: true,
            },
            VariableSource {
                token: "host".into(),
                scope: None,
                environment: None,
                personal: false,
            },
        ]
    );
}

#[test]
fn given_requests_naming_through_a_variable_when_used_by_then_they_count_only_where_it_resolves() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let uses = connections::used_by(&clone.root, "shop", Some("local")).expect("uses");
    let names: Vec<&str> = uses.iter().map(|used| used.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Orders By Merchant",
            "Mark Shipped",
            "Cancel Pending",
            "Missing Column"
        ]
    );
    assert!(
        uses.iter()
            .all(|used| used.through.as_deref() == Some("db"))
    );
    assert_eq!(uses[0].location, "shop");
    assert!(
        connections::used_by(&clone.root, "mysql", Some("local"))
            .expect("none")
            .is_empty()
    );
    assert!(
        connections::used_by(&clone.root, "shop", None)
            .expect("no env")
            .is_empty()
    );
}

#[test]
fn given_a_request_naming_it_as_written_when_used_by_then_it_counts_in_any_environment() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let file = support::collection_path(&clone.root, &["shop", "Mark Shipped.request.yaml"]);
    let text = std::fs::read_to_string(&file).expect("request");
    std::fs::write(
        &file,
        text.replace("connection: \"{{db}}\"", "connection: mysql"),
    )
    .expect("rewritten");
    let uses = connections::used_by(&clone.root, "mysql", None).expect("uses");
    assert_eq!(uses.len(), 1);
    assert_eq!(uses[0].name, "Mark Shipped");
    assert_eq!(uses[0].through, None);
    assert_eq!(
        uses[0].id,
        "postman/collections/shop/Mark Shipped.request.yaml"
    );
}

#[test]
fn given_a_literal_password_when_moved_then_the_personal_environment_holds_it_and_the_url_names_it()
{
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let mut text = connections_file(&clone.root);
    text.push_str(ORDERS);
    write_connections(&clone.root, &text);
    let env = personal_environment(&clone.root, "qc", "  - key: other\n    value: x\n");
    let spec = connections::read(&clone.root, "orders_db", None)
        .expect("read")
        .spec;
    let moved =
        connections::move_password(&clone.root, "orders_db", &spec, Some("qc")).expect("moved");
    assert_eq!(moved.variable, "ordersPw");
    assert_eq!(
        moved.spec,
        ConnectionSpec::sql(
            "mysql://app:{{ordersPw}}@orders-qc.db.internal:3306/orders?ssl-mode=VERIFY_IDENTITY"
        )
    );
    assert_eq!(
        connections_file(&clone.root),
        text,
        "the tab writes the url back"
    );
    let sources = connections::sources(&clone.root, &moved.spec, Some("qc")).expect("sources");
    assert_eq!(sources[0].scope, Some("environment"));
    assert!(sources[0].personal);
    let env_text = std::fs::read_to_string(env).expect("env");
    assert!(env_text.contains("key: ordersPw"), "{env_text}");
    assert!(env_text.contains("value: s3cr%40t"), "{env_text}");
}

#[test]
fn given_a_shared_environment_when_moving_a_password_then_it_is_refused() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let mut text = connections_file(&clone.root);
    text.push_str(ORDERS);
    write_connections(&clone.root, &text);
    let error = connections::move_password(
        &clone.root,
        "orders_db",
        &ConnectionSpec::sql("mysql://app:s3cr%40t@orders-qc.db.internal:3306/orders"),
        Some("local"),
    )
    .expect_err("shared");
    assert_eq!(
        error.message,
        "environment \"local\" is shared, so it goes into git too"
    );
    assert_eq!(error.exit_code, Exit::Cli);
    assert_eq!(connections_file(&clone.root), text);
}

#[test]
fn given_a_missing_variable_when_tested_then_it_fails_before_connecting() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let test = connections::test(
        &clone.root,
        &ConnectionSpec::sql("{{mysqlUrl}}"),
        Some("local"),
        None,
    )
    .expect("test");
    assert!(!test.ok);
    assert_eq!(
        test.message.as_deref(),
        Some("mysqlUrl is not set in local")
    );
    assert_eq!(
        test.variable.map(|variable| variable.token),
        Some("mysqlUrl".into())
    );
}

#[test]
fn given_the_sqlite_file_when_tested_then_the_server_answers_without_tls() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let test = connections::test(
        &clone.root,
        &ConnectionSpec::sql("sqlite:shop.db"),
        None,
        None,
    )
    .expect("test");
    assert!(test.ok, "{test:?}");
    assert!(test.facts.server.expect("server").starts_with("SQLite 3."));
    assert_eq!(test.facts.tls, None);
    assert_eq!(test.facts.reached.as_deref(), Some("sqlite:shop.db"));
}

#[test]
fn given_a_closed_port_when_tested_then_the_cause_reads_under_the_message() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let test = connections::test(
        &clone.root,
        &ConnectionSpec::sql("mysql://root:pw@127.0.0.1:1/shop"),
        None,
        None,
    )
    .expect("test");
    assert!(!test.ok);
    assert_eq!(
        test.message.as_deref(),
        Some("could not connect to MySQL at mysql://root:•••••@127.0.0.1:1/shop")
    );
    assert!(test.detail.is_some());
    assert_eq!(test.field, None);
}

#[test]
fn given_a_url_with_a_query_when_tested_then_where_it_reached_leaves_the_query_off() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let test = connections::test(
        &clone.root,
        &ConnectionSpec::sql("postgres://app:pw@127.0.0.1:1/ledger?sslmode=disable"),
        None,
        None,
    )
    .expect("test");
    assert_eq!(
        test.facts.reached.as_deref(),
        Some("postgres://app:•••••@127.0.0.1:1/ledger")
    );
}

#[test]
fn given_a_new_connection_when_saved_then_renamed_duplicated_and_deleted_the_file_follows() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let before = connections_file(&clone.root);
    connections::save(
        &clone.root,
        None,
        "orders_db",
        &ConnectionSpec::sql("mysql://app@orders:3306/orders"),
        Some(" "),
    )
    .expect("created");
    assert_eq!(
        connections_file(&clone.root),
        format!("{before}orders_db:\n  url: mysql://app@orders:3306/orders\n")
    );
    connections::save(
        &clone.root,
        Some("orders_db"),
        "orders",
        &ConnectionSpec::sql("mysql://app@orders:3306/orders"),
        None,
    )
    .expect("renamed");
    assert_eq!(
        connections::duplicate(&clone.root, "orders").expect("copy"),
        "orders_copy"
    );
    connections::delete(&clone.root, "orders").expect("deleted");
    connections::delete(&clone.root, "orders_copy").expect("deleted");
    assert_eq!(connections_file(&clone.root), before);
}

const FIXTURE_KAFKA_WS: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/kafka-ws");
const EVENTS: &str = r#"events:
  kind: kafka
  brokers:
    - broker-1.test:9093
    - "{{moreBrokers}}"
  secureConnection: true
  sasl:
    mechanism: scram-sha-512
    username: app
    password: s3cr@t
  schemaRegistry:
    url: https://reader:r3g@registry.test
"#;

#[test]
fn given_a_kafka_connection_when_placed_then_its_first_broker_and_the_count_of_the_rest_show() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let before = connections_file(&clone.root);
    write_connections(&clone.root, &format!("{before}{EVENTS}"));
    let unset = connections::places(&clone.root, Some("local")).expect("places");
    let events = unset.last().expect("events");
    assert_eq!(events.missing, ["moreBrokers"]);
    assert_eq!(events.place, None);
    let shown = events.spec.as_kafka().expect("kafka");
    assert_eq!(shown.sasl.as_ref().expect("sasl").password, "•••••");
    assert_eq!(
        shown.schema_registry.as_ref().expect("registry").url,
        "https://reader:•••••@registry.test"
    );
    personal_environment(
        &clone.root,
        "qc",
        "  - key: moreBrokers\n    value: \"b2.test:9093,b3.test:9093\"\n",
    );
    let places = connections::places(&clone.root, Some("qc")).expect("places");
    let events = places.last().expect("events");
    assert_eq!(events.place.as_deref(), Some("broker-1.test:9093 +2"));
    assert_eq!(events.database, None);
}

#[test]
fn given_kafka_requests_when_used_by_then_the_name_under_the_preman_key_counts() {
    let clone = support::clone_of(FIXTURE_KAFKA_WS);
    write_connections(&clone.root, EVENTS);
    let folder = support::collection_path(&clone.root, &["shop"]);
    for (file, named) in [
        ("By Name", "events"),
        ("By Variable", "\"{{cluster}}\""),
        ("Elsewhere", "other"),
    ] {
        std::fs::write(
            format!("{folder}/{file}.request.yaml"),
            format!(
                "$kind: kafka-request\nname: {file}\nmode: consumer\npreman:\n  connection: {named}\n"
            ),
        )
        .expect("request");
    }
    personal_environment(&clone.root, "qc", "  - key: cluster\n    value: events\n");
    let mut uses: Vec<(String, Option<String>)> =
        connections::used_by(&clone.root, "events", Some("qc"))
            .expect("uses")
            .into_iter()
            .map(|used| (used.name, used.through))
            .collect();
    uses.sort();
    assert_eq!(
        uses,
        [
            ("By Name".to_owned(), None),
            ("By Variable".to_owned(), Some("cluster".to_owned())),
        ]
    );
}

#[test]
fn given_a_kafka_password_when_moved_then_its_variable_holds_it_as_written() {
    let clone = support::clone_of(FIXTURE_KAFKA_WS);
    write_connections(&clone.root, EVENTS);
    let env = personal_environment(&clone.root, "qc", "  - key: other\n    value: x\n");
    let spec = connections::read(&clone.root, "events", None)
        .expect("read")
        .spec;
    let moved =
        connections::move_password(&clone.root, "events", &spec, Some("qc")).expect("moved");
    assert_eq!(moved.variable, "eventsPw");
    connections::save(&clone.root, Some("events"), "events", &moved.spec, None).expect("saved");
    assert_eq!(
        connections_file(&clone.root),
        EVENTS.replace("s3cr@t", "\"{{eventsPw}}\"")
    );
    let env_text = std::fs::read_to_string(env).expect("env");
    assert!(env_text.contains("value: s3cr@t"), "{env_text}");
    let error = connections::move_password(&clone.root, "events", &moved.spec, Some("qc"))
        .expect_err("already a variable");
    assert_eq!(error.message, "\"events\" has no password written out");
}

#[test]
fn given_edits_of_different_fields_at_once_when_written_then_every_one_lasts() {
    const ROUNDS: usize = 30;
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let root = clone.root.as_str();
    let fields = |url: Option<String>| ConnectionFields {
        url,
        ..ConnectionFields::default()
    };
    connections::add(root, "busy", &fields(Some("sqlite:0.db".into())), None).expect("added");
    for round in 1..=ROUNDS {
        let (url, label) = (format!("sqlite:{round}.db"), format!("label {round}"));
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                connections::edit(root, "busy", &fields(Some(url.clone())), None).expect("the url");
            });
            scope.spawn(|| {
                start.wait();
                connections::edit(root, "busy", &fields(None), Some(&label)).expect("the label");
            });
        });
        let saved = connections::read(root, "busy", None).expect("the connection");
        assert_eq!(saved.spec, ConnectionSpec::sql(url), "round {round}");
        assert_eq!(saved.label, Some(label), "round {round}");
    }
}

const FIXTURE_CERTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/ssl");

fn redis_entry(url: &str) -> String {
    format!("cache:\n  kind: redis\n  url: \"{url}\"\n")
}

fn test_cache(root: &str) -> connections::ConnectionTest {
    let spec = connections::read(root, "cache", Some("qc"))
        .expect("read")
        .spec;
    connections::test(root, &spec, Some("qc"), None).expect("tested")
}

#[test]
fn given_a_redis_connection_when_tested_then_the_server_names_itself_and_the_password_stays_hidden()
{
    let server = FakeRedis::start(FakeRedisOptions {
        login: Some(("app".to_owned(), "s3cret".to_owned())),
        ..FakeRedisOptions::default()
    })
    .expect("fake");
    let clone = support::clone_of(FIXTURE_SQL_WS);
    write_connections(
        &clone.root,
        &redis_entry(&format!(
            "redis://app:{{{{cachePw}}}}@{}/1",
            server.address()
        )),
    );
    personal_environment(&clone.root, "qc", "  - key: cachePw\n    value: s3cret\n");
    let test = test_cache(&clone.root);
    assert!(test.ok, "{:?} {:?}", test.message, test.detail);
    assert_eq!(test.facts.server.as_deref(), Some("Redis 7.4.1"));
    assert_eq!(test.facts.tls.as_deref(), Some("Off"));
    assert_eq!(test.facts.reached, Some(server.address()));
    let places = connections::places(&clone.root, Some("qc")).expect("places");
    assert_eq!(places[0].place.as_deref(), Some(&*server.address()));
    assert_eq!(places[0].database, None);

    personal_environment(&clone.root, "qc", "  - key: cachePw\n    value: wrong\n");
    let test = test_cache(&clone.root);
    assert!(!test.ok);
    assert_eq!(
        test.message,
        Some(format!(
            "the Redis server at {} refused the login",
            server.address()
        ))
    );
    assert!(test.detail.expect("detail").starts_with("WRONGPASS"));
    assert_eq!(test.field, Some("password"));
    assert_eq!(test.variable.expect("variable").token, "cachePw");
}

#[test]
fn given_a_redis_server_without_users_when_tested_then_a_refusal_says_which_part_is_wrong() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    personal_environment(&clone.root, "qc", "  - key: cachePw\n    value: s3cret\n");
    let tested = |login: Option<&str>, user: &str| {
        let server = FakeRedis::start(FakeRedisOptions {
            resp2_only: true,
            login: login.map(|password| ("default".to_owned(), password.to_owned())),
            ..FakeRedisOptions::default()
        })
        .expect("fake");
        let url = format!("redis://{user}:{{{{cachePw}}}}@{}/1", server.address());
        write_connections(&clone.root, &redis_entry(&url));
        test_cache(&clone.root)
    };
    for user in ["", "default"] {
        let test = tested(Some("s3cret"), user);
        assert!(test.ok, "{user}: {:?} {:?}", test.message, test.detail);
        assert_eq!(test.facts.server.as_deref(), Some("Redis 5.0.14"));
    }
    for (login, detail) in [
        (Some("other"), "ERR invalid password"),
        (None, "ERR Client sent AUTH, but no password is set"),
    ] {
        let test = tested(login, "");
        assert_eq!(test.detail.as_deref(), Some(detail));
        assert_eq!(test.field, Some("password"), "{detail}");
    }
    let named = tested(Some("s3cret"), "app");
    assert!(
        named
            .detail
            .expect("detail")
            .starts_with("the server has no users")
    );
    assert_eq!(named.field, None);
}

#[test]
fn given_a_refused_password_that_is_a_word_of_the_refusal_when_tested_then_it_is_still_blamed() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    personal_environment(&clone.root, "qc", "  - key: cachePw\n    value: password\n");
    let server = FakeRedis::start(FakeRedisOptions {
        resp2_only: true,
        login: Some(("default".to_owned(), "other".to_owned())),
        ..FakeRedisOptions::default()
    })
    .expect("fake");
    let url = format!("redis://:{{{{cachePw}}}}@{}/1", server.address());
    write_connections(&clone.root, &redis_entry(&url));
    let test = test_cache(&clone.root);
    assert_eq!(test.detail.as_deref(), Some("ERR invalid •••••"));
    assert_eq!(test.field, Some("password"));
}

#[test]
fn given_a_redis_server_that_is_not_trusted_or_not_there_when_tested_then_the_reason_shows() {
    let pem = |name: &str| std::fs::read(format!("{FIXTURE_CERTS}/{name}")).expect("pem");
    let server = FakeRedis::start(FakeRedisOptions {
        tls: Some((pem("server.crt"), pem("server.key"))),
        ..FakeRedisOptions::default()
    })
    .expect("fake");
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let secure = format!("rediss://{}", server.address());
    write_connections(&clone.root, &redis_entry(&secure));
    personal_environment(&clone.root, "qc", "  - key: cachePw\n    value: s3cret\n");
    let place = server.address();
    let test = test_cache(&clone.root);
    assert!(!test.ok);
    let unreachable = Some(format!("could not connect to Redis at {place}"));
    assert_eq!(test.message, unreachable);
    drop(server);
    let test = test_cache(&clone.root);
    assert_eq!(test.message, unreachable);
    assert_eq!(test.field, None);
}

#[test]
fn given_a_redis_url_no_run_can_read_when_saved_then_the_runs_own_error_is_given() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let file = format!("{}/.postman/connections.yaml", clone.root);
    let before = std::fs::read_to_string(&file).unwrap();
    for url in [
        "redis://localhost/99999999999",
        "redis://localhost:99999/0",
        "redis://localhost/0?protocol=3",
    ] {
        let error = connections::save(&clone.root, None, "q", &ConnectionSpec::redis(url), None)
            .unwrap_err();
        let run =
            preman_redis::Address::parse(&preman_redis::ResolvedUrl::literal(url)).unwrap_err();
        assert_eq!(error.message, run.message);
        assert_eq!(error.details, run.details);
        assert_eq!(error.exit_code, run.exit_code);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "{url}");
    }

    // What a variable holds is only known when a run resolves it.
    let templated = ConnectionSpec::redis("redis://localhost/{{number}}");
    connections::save(&clone.root, None, "q", &templated, None).unwrap();
}

#[test]
fn given_a_stored_redis_url_no_run_can_read_when_only_its_name_or_label_changes_then_it_is_saved() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let wrong = "redis://localhost/99999999999";
    write_connections(&clone.root, &format!("q:\n  kind: redis\n  url: {wrong}\n"));
    let stored = ConnectionSpec::redis(wrong);
    connections::save(&clone.root, Some("q"), "q", &stored, Some("Queue")).unwrap();
    connections::rename(&clone.root, "q", "queue", None).unwrap();
    let copy = connections::duplicate(&clone.root, "queue").unwrap();
    for name in ["queue", &copy] {
        let saved = connections::read(&clone.root, name, None).unwrap();
        assert_eq!(saved.spec, stored, "{name}");
    }

    let also_wrong = ConnectionSpec::redis("redis://localhost:99999/0");
    connections::save(&clone.root, Some("queue"), "queue", &also_wrong, None).unwrap_err();
    connections::save(&clone.root, None, "new", &stored, None).unwrap_err();
}

#[test]
fn given_a_redis_url_no_run_can_read_when_a_connection_is_edited_then_it_is_refused_and_the_file_stays()
 {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    write_connections(
        &clone.root,
        "good:\n  kind: redis\n  url: redis://localhost/0\n",
    );
    let file = format!("{}/.postman/connections.yaml", clone.root);
    let before = std::fs::read_to_string(&file).unwrap();
    for url in ["redis://localhost/notadb", "redis://localhost:99999/0"] {
        let fields = ConnectionFields {
            url: Some(url.to_owned()),
            ..ConnectionFields::default()
        };
        let error = connections::edit(&clone.root, "good", &fields, None).unwrap_err();
        let run =
            preman_redis::Address::parse(&preman_redis::ResolvedUrl::literal(url)).unwrap_err();
        assert_eq!(error.message, run.message);
        assert_eq!(error.exit_code, run.exit_code);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "{url}");
    }

    let templated = ConnectionFields {
        url: Some("redis://localhost/{{number}}".to_owned()),
        ..ConnectionFields::default()
    };
    connections::edit(&clone.root, "good", &templated, None).unwrap();
}

#[test]
fn given_a_stored_redis_url_no_run_can_read_when_only_its_label_is_edited_then_it_is_saved() {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    let wrong = "redis://localhost/99999999999";
    write_connections(&clone.root, &format!("q:\n  kind: redis\n  url: {wrong}\n"));
    connections::edit(
        &clone.root,
        "q",
        &ConnectionFields::default(),
        Some("Queue"),
    )
    .unwrap();
    let same = ConnectionFields {
        url: Some(wrong.to_owned()),
        ..ConnectionFields::default()
    };
    connections::edit(&clone.root, "q", &same, Some("Jobs")).unwrap();
    let saved = connections::read(&clone.root, "q", None).unwrap();
    assert_eq!(saved.spec, ConnectionSpec::redis(wrong));
    assert_eq!(saved.label.as_deref(), Some("Jobs"));
}
