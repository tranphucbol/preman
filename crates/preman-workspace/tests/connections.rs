//! `.postman/connections.yaml` with more than one kind in it (record 137): each kind reads, and
//! an edit changes the value it names and no other byte (record 069).

use preman_connection::{
    ConnectionKind, ConnectionSpec, KafkaConnection, KafkaSasl, SchemaRegistry,
};
use preman_workspace::connections::{
    Connection, delete_connection, duplicate_connection, load_connections, save_connection,
};
use preman_workspace::request_file::{KAFKA_KIND, REDIS_KIND, SQL_KIND};

type Change = fn(&mut KafkaConnection);

const MIXED: &str = r##"# What this workspace reaches.
orders_db:
  # QC
  url: "mysql://app:{{ordersPw}}@localhost:3306/orders"
  label: Orders

events:
  kind: kafka   # the event bus
  owner: platform
  brokers:
    - localhost:9092   # first
    - 'localhost:9093' # second
    - localhost:9094   # third
  secureConnection: true # TLS
  sasl:
    mechanism: scram-sha-512
    username: app
    password: "{{eventsPw}}" # personal
  schemaRegistry:
    url: http://localhost:8081
  label: Events

pigeons:
  kind: carrier-pigeon
  loft: north
"##;

struct Workspace {
    _dir: tempfile::TempDir,
    root: String,
}

impl Workspace {
    fn new(text: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".postman")).unwrap();
        std::fs::write(dir.path().join(".postman/connections.yaml"), text).unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        Self { _dir: dir, root }
    }

    fn text(&self) -> String {
        std::fs::read_to_string(format!("{}/.postman/connections.yaml", self.root)).unwrap()
    }

    fn connection(&self, name: &str) -> Connection {
        let connections = load_connections(&self.root).unwrap();
        connections.named(name).unwrap().clone()
    }

    fn edit_kafka(&self, name: &str, change: impl FnOnce(&mut KafkaConnection)) {
        let mut connection = self.connection(name);
        let ConnectionSpec::Kafka(kafka) = &mut connection.spec else {
            panic!("{name} is not a Kafka connection");
        };
        change(kafka);
        save_connection(&self.root, Some(name), &connection).unwrap();
        assert_eq!(self.connection(name), connection, "{}", self.text());
    }
}

fn load_error(text: &str) -> Vec<String> {
    let error = load_connections(&Workspace::new(text).root).unwrap_err();
    assert!(error.message.starts_with("unexpected shape in"));
    error.details
}

#[test]
fn given_a_file_of_several_kinds_when_loaded_then_each_entry_has_its_own() {
    let ws = Workspace::new(MIXED);
    let connections = load_connections(&ws.root).unwrap();
    assert_eq!(
        connections.sql("orders_db").unwrap().url,
        "mysql://app:{{ordersPw}}@localhost:3306/orders"
    );
    assert_eq!(
        connections.kafka("events").unwrap(),
        &KafkaConnection {
            secure_connection: true,
            sasl: Some(KafkaSasl {
                mechanism: "scram-sha-512".into(),
                username: "app".into(),
                password: "{{eventsPw}}".into(),
            }),
            schema_registry: Some(SchemaRegistry {
                url: "http://localhost:8081".into(),
            }),
            ..KafkaConnection::with_brokers(["localhost:9092", "localhost:9093", "localhost:9094"])
        }
    );
    assert_eq!(
        connections.named("events").unwrap().label.as_deref(),
        Some("Events")
    );
    assert_eq!(connections.named("pigeons").unwrap().spec.kind(), None);
}

#[test]
fn given_a_connection_of_another_kind_when_named_then_the_error_says_which_and_lists_the_right_ones()
 {
    let connections = load_connections(&Workspace::new(MIXED).root).unwrap();
    let error = connections.sql("events").unwrap_err();
    assert_eq!(
        error.message,
        "\"events\" is a Kafka connection, not a SQL one"
    );
    assert_eq!(error.details, ["connections: orders_db"]);
    let error = connections.kafka("pigeons").unwrap_err();
    assert_eq!(
        error.message,
        "\"pigeons\" is a carrier-pigeon connection, not a Kafka one"
    );
    let error = connections.kafka("ledger").unwrap_err();
    assert_eq!(error.message, "no connection named \"ledger\"");
    assert_eq!(
        error.details,
        [
            "connections: events",
            "add it to .postman/connections.yaml with kind: kafka and its brokers"
        ]
    );
}

#[test]
fn given_only_databases_when_a_cluster_is_named_then_the_error_says_there_are_none() {
    let ws = Workspace::new("shop:\n  url: sqlite:shop.db\n");
    let error = load_connections(&ws.root)
        .unwrap()
        .kafka("events")
        .unwrap_err();
    assert_eq!(
        error.details[0],
        ".postman/connections.yaml defines no Kafka connections"
    );
}

#[test]
fn given_entries_of_a_wrong_shape_when_loaded_then_every_issue_names_its_entry() {
    assert_eq!(
        load_error(
            "orders:\n  label: x\nevents:\n  kind: kafka\n  brokers: localhost:9092\n  sasl:\n    mechanism: plain\n    username: app\n"
        ),
        [
            "orders.url: Required",
            "events.brokers: Expected array, received string",
            "events.sasl.password: Required",
        ]
    );
}

#[test]
fn given_connections_when_saved_unchanged_then_the_file_keeps_every_byte() {
    let ws = Workspace::new(MIXED);
    for name in ["orders_db", "events"] {
        save_connection(&ws.root, Some(name), &ws.connection(name)).unwrap();
        assert_eq!(ws.text(), MIXED);
    }
}

#[test]
fn given_a_database_beside_other_kinds_when_edited_then_only_its_value_changes() {
    let ws = Workspace::new(MIXED);
    let mut connection = ws.connection("orders_db");
    connection.spec = ConnectionSpec::sql("mysql://app:{{ordersPw}}@localhost:3307/orders");
    save_connection(&ws.root, Some("orders_db"), &connection).unwrap();
    assert_eq!(ws.text(), MIXED.replace(":3306/", ":3307/"));
}

#[test]
fn given_a_database_with_its_kind_written_when_edited_then_the_kind_stays() {
    let text = "shop:\n  kind: sql\n  url: sqlite:shop.db\n";
    let ws = Workspace::new(text);
    let mut connection = ws.connection("shop");
    connection.spec = ConnectionSpec::sql("sqlite:other.db");
    save_connection(&ws.root, Some("shop"), &connection).unwrap();
    assert_eq!(ws.text(), text.replace("shop.db", "other.db"));
}

#[test]
fn given_a_label_added_under_a_commented_line_then_the_comment_stays_on_its_line() {
    let text = "shop:\n  url: sqlite:shop.db # beside postman/\nledger:\n  url: sqlite:ledger.db\n";
    let ws = Workspace::new(text);
    let mut connection = ws.connection("shop");
    connection.label = Some("Shop".into());
    save_connection(&ws.root, Some("shop"), &connection).unwrap();
    assert_eq!(
        ws.text(),
        text.replace("postman/\n", "postman/\n  label: Shop\n")
    );
}

#[test]
fn given_a_cluster_when_one_value_changes_then_only_it_is_written() {
    let edits: [(Change, &str, &str); 7] = [
        (
            |k| k.brokers[1] = "localhost:9193".into(),
            "'localhost:9093'",
            "'localhost:9193'",
        ),
        (
            |k| k.brokers.push("{{moreBrokers}}".into()),
            "# third\n",
            "# third\n    - \"{{moreBrokers}}\"\n",
        ),
        (
            |k| {
                k.brokers.remove(0);
            },
            "    - localhost:9092   # first\n",
            "",
        ),
        (
            |k| k.sasl.as_mut().unwrap().username = "reader".into(),
            "username: app",
            "username: reader",
        ),
        (
            |k| k.secure_connection = false,
            "  secureConnection: true # TLS\n",
            "",
        ),
        (
            |k| k.strict_ssl = false,
            "  label: Events\n",
            "  label: Events\n  strictSSL: false\n",
        ),
        (
            |k| k.schema_registry.as_mut().unwrap().url = "http://localhost:8082".into(),
            "http://localhost:8081",
            "http://localhost:8082",
        ),
    ];
    for (change, old, new) in edits {
        let ws = Workspace::new(MIXED);
        ws.edit_kafka("events", change);
        assert_eq!(ws.text(), MIXED.replacen(old, new, 1));
    }
}

#[test]
fn given_a_cluster_when_its_login_is_cleared_then_the_block_goes_and_the_rest_stays() {
    let ws = Workspace::new(MIXED);
    ws.edit_kafka("events", |k| k.sasl = None);
    let sasl = MIXED.find("  sasl:").unwrap()..MIXED.find("  schemaRegistry:").unwrap();
    let mut expected = MIXED.to_owned();
    expected.replace_range(sasl, "");
    assert_eq!(ws.text(), expected);
}

#[test]
fn given_a_default_written_out_when_it_changes_then_it_is_changed_in_place() {
    let text = "events:\n  kind: kafka\n  secureConnection: false # for now\n  brokers: [ localhost:9092 ]\n";
    let ws = Workspace::new(text);
    ws.edit_kafka("events", |k| k.secure_connection = true);
    assert_eq!(ws.text(), text.replace("false", "true"));
}

#[test]
fn given_a_cluster_on_one_line_when_edited_then_the_comments_around_it_stay() {
    let text = "# clusters\nevents: { kind: kafka, brokers: [ localhost:9092, localhost:9093 ] } # bus\n\n# local\nshop:\n  url: sqlite:shop.db\n";
    let ws = Workspace::new(text);
    ws.edit_kafka("events", |k| k.brokers[0] = "localhost:9192".into());
    assert_eq!(ws.text(), text.replace(":9092", ":9192"));

    let ws = Workspace::new(text);
    ws.edit_kafka("events", |k| {
        k.brokers.pop();
        k.secure_connection = true;
    });
    assert_eq!(
        ws.text(),
        text.replace(
            "[ localhost:9092, localhost:9093 ]",
            "[ localhost:9092 ], secureConnection: true"
        )
    );
}

#[test]
fn given_brokers_in_brackets_over_several_lines_when_one_is_added_then_the_rest_stays() {
    let text = "events:\n  kind: kafka\n  brokers: [ # two\n    localhost:9092, localhost:9093, # a ] here\n  ] # and ] here\n  label: Events\n";
    let ws = Workspace::new(text);
    ws.edit_kafka("events", |k| k.brokers.push("localhost:9094".into()));
    assert_eq!(
        ws.text(),
        "events:\n  kind: kafka\n  brokers: [ localhost:9092, localhost:9093, localhost:9094 ] # and ] here\n  label: Events\n"
    );
}

#[test]
fn given_a_new_cluster_when_saved_then_it_is_appended_with_its_kind_first_and_its_label_last() {
    let ws = Workspace::new(MIXED);
    let connection = Connection {
        name: "audit".into(),
        label: Some("Audit".into()),
        spec: ConnectionSpec::Kafka(KafkaConnection::with_brokers(["{{auditBrokers}}"])),
    };
    save_connection(&ws.root, None, &connection).unwrap();
    assert_eq!(
        ws.text(),
        format!(
            "{MIXED}audit:\n  kind: kafka\n  brokers:\n    - \"{{{{auditBrokers}}}}\"\n  label: Audit\n"
        )
    );
}

#[test]
fn given_a_cluster_when_duplicated_then_the_copy_reads_the_same() {
    let ws = Workspace::new(MIXED);
    assert_eq!(
        duplicate_connection(&ws.root, "events").unwrap(),
        "events_copy"
    );
    assert!(ws.text().starts_with(MIXED));
    assert_eq!(
        ws.connection("events_copy").spec,
        ws.connection("events").spec
    );
}

#[test]
fn given_a_connection_when_saved_as_another_kind_then_it_is_refused_and_the_file_kept() {
    let ws = Workspace::new(MIXED);
    let mut connection = ws.connection("events");
    connection.spec = ConnectionSpec::sql("sqlite:shop.db");
    let error = save_connection(&ws.root, Some("events"), &connection).unwrap_err();
    assert_eq!(
        error.message,
        "\"events\" is a Kafka connection and cannot become a SQL one"
    );
    assert_eq!(ws.text(), MIXED);
}

#[test]
fn given_a_masked_connection_when_saved_then_it_is_refused_and_the_file_kept() {
    let text = "events:\n  kind: kafka\n  brokers:\n    - localhost:9092\n  sasl:\n    mechanism: plain\n    username: app\n    password: s3cret\n";
    let ws = Workspace::new(text);
    let mut connection = ws.connection("events");
    connection.spec = connection.spec.masked();
    let error = save_connection(&ws.root, Some("events"), &connection).unwrap_err();
    assert_eq!(
        error.message,
        "sasl.password holds a masked password, not a password"
    );
    assert_eq!(ws.text(), text);
}

#[test]
fn given_a_kind_preman_does_not_know_when_used_then_it_can_be_deleted_and_nothing_else() {
    let ws = Workspace::new(MIXED);
    let error = duplicate_connection(&ws.root, "pigeons").unwrap_err();
    assert_eq!(
        error.message,
        "preman does not know \"carrier-pigeon\" connections"
    );
    assert_eq!(ws.text(), MIXED);
    delete_connection(&ws.root, "pigeons").unwrap();
    let kept = MIXED.find("pigeons:").unwrap();
    assert_eq!(ws.text(), MIXED[..kept]);
}

#[test]
fn given_each_kind_when_its_requests_are_looked_for_then_the_request_kind_is_the_files() {
    assert_eq!(ConnectionKind::Sql.request_kind(), SQL_KIND);
    assert_eq!(ConnectionKind::Kafka.request_kind(), KAFKA_KIND);
    assert_eq!(ConnectionKind::Redis.request_kind(), REDIS_KIND);
}

#[test]
fn given_a_redis_connection_when_edited_then_only_its_url_changes() {
    let text = "cache: # sessions\n  kind: redis # one server\n  url: \"rediss://app:{{cachePw}}@localhost:6380/1\" # TLS\n  label: Sessions\n";
    let ws = Workspace::new(text);
    let mut connection = ws.connection("cache");
    assert_eq!(connection.label.as_deref(), Some("Sessions"));
    assert_eq!(
        load_connections(&ws.root)
            .unwrap()
            .redis("cache")
            .unwrap()
            .url,
        "rediss://app:{{cachePw}}@localhost:6380/1"
    );
    connection.spec = ConnectionSpec::redis("rediss://app:{{cachePw}}@localhost:6380/2");
    save_connection(&ws.root, Some("cache"), &connection).unwrap();
    assert_eq!(ws.text(), text.replace("6380/1", "6380/2"));
}

#[test]
fn given_a_redis_url_written_as_a_block_when_edited_then_the_next_connection_stays() {
    for style in ["|", "|-", "|+", ">", ">-"] {
        let text = format!(
            "cache:\n  kind: redis\n  url: {style}\n    redis://app@localhost:6379/1\nsessions:\n  kind: redis\n  url: redis://localhost:6379/2 # kept\n"
        )
        .replace("app@", "app:{{cachePw}}@");
        let ws = Workspace::new(&text);
        let mut cache = ws.connection("cache");
        let ConnectionSpec::Redis(redis) = &mut cache.spec else {
            panic!("a Redis connection");
        };
        redis.url = redis.url.replace("6379/1", "6380/3");
        save_connection(&ws.root, Some("cache"), &cache).expect(style);
        assert_eq!(ws.connection("cache").spec, cache.spec, "{style}");
        let sessions = text.find("sessions:").expect("the next connection");
        assert!(ws.text().ends_with(&text[sessions..]), "{}", ws.text());
    }
}

const BLOCK_SCALARS: &str = "orders_db:
  url: >-
    mysql://app@localhost:3306/orders
events:
  kind: kafka
  brokers:
    - localhost:9092
  sasl:
    mechanism: plain
    username: |-
      app
    password: >-
      {{eventsPw}}
last:
  url: sqlite:x.db # kept
";

#[test]
fn given_a_url_written_as_a_block_when_edited_then_the_next_connection_stays() {
    let ws = Workspace::new(BLOCK_SCALARS);
    let mut orders = ws.connection("orders_db");
    orders.spec = ConnectionSpec::sql("mysql://app@localhost:3307/orders");
    save_connection(&ws.root, Some("orders_db"), &orders).unwrap();
    assert_eq!(ws.text(), BLOCK_SCALARS.replace("3306", "3307"));
}

#[test]
fn given_a_login_written_as_blocks_when_edited_then_the_keys_after_it_stay() {
    let ws = Workspace::new(BLOCK_SCALARS);
    ws.edit_kafka("events", |kafka| {
        let sasl = kafka.sasl.as_mut().unwrap();
        sasl.username = "reader".into();
        sasl.password = "{{readerPw}}".into();
    });
    assert_eq!(
        ws.text(),
        BLOCK_SCALARS
            .replace("      app\n", "      reader\n")
            .replace("eventsPw", "readerPw")
    );
}

const ANCHORED: &str = "events:
  kind: kafka
  brokers:
    - localhost:9092
  sasl: &login
    mechanism: plain
    username: app
    password: \"{{eventsPw}}\"
audit:
  kind: kafka
  brokers:
    - localhost:9093
  sasl: *login
";

#[test]
fn given_a_login_another_connection_points_at_when_removed_or_changed_then_nothing_is_written() {
    let changes: [Change; 2] = [
        |kafka| kafka.sasl = None,
        |kafka| kafka.sasl.as_mut().unwrap().username = "reader".into(),
    ];
    for change in changes {
        let ws = Workspace::new(ANCHORED);
        let mut events = ws.connection("events");
        let ConnectionSpec::Kafka(kafka) = &mut events.spec else {
            panic!("events is not a Kafka connection");
        };
        change(kafka);
        let error = save_connection(&ws.root, Some("events"), &events).unwrap_err();
        assert!(
            error.message.contains("nothing was written"),
            "{}",
            error.message
        );
        assert_eq!(ws.text(), ANCHORED);
    }
    let ws = Workspace::new(ANCHORED);
    let error = delete_connection(&ws.root, "events").unwrap_err();
    assert!(
        error.message.contains("nothing was written"),
        "{}",
        error.message
    );
    assert_eq!(ws.text(), ANCHORED);
}

#[test]
fn given_a_file_in_crlf_when_changed_in_any_way_then_every_line_still_ends_so() {
    let ws = Workspace::new(&MIXED.replace('\n', "\r\n"));
    let ends_in_crlf = |ws: &Workspace| {
        let text = ws.text();
        assert_eq!(
            text.matches('\n').count(),
            text.matches("\r\n").count(),
            "{text:?}"
        );
    };
    ws.edit_kafka("events", |kafka| {
        kafka.brokers.push("localhost:9095".into());
        kafka.sasl = None;
    });
    ends_in_crlf(&ws);
    let mut added = ws.connection("events");
    added.name = "audit".into();
    save_connection(&ws.root, None, &added).unwrap();
    ends_in_crlf(&ws);
    added.name = "audits".into();
    save_connection(&ws.root, Some("audit"), &added).unwrap();
    ends_in_crlf(&ws);
    duplicate_connection(&ws.root, "audits").unwrap();
    ends_in_crlf(&ws);
    for name in ["audits", "audits_copy", "events", "orders_db", "pigeons"] {
        delete_connection(&ws.root, name).unwrap();
        ends_in_crlf(&ws);
    }
}

#[test]
fn given_several_writers_when_each_saves_then_no_change_is_lost() {
    const WRITERS: usize = 4;
    const EACH: usize = 10;
    let workspace = Workspace::new("first:\n  url: sqlite:first.db\n");
    let root = &workspace.root;
    std::thread::scope(|scope| {
        for writer in 0..WRITERS {
            scope.spawn(move || {
                for n in 0..EACH {
                    let saved = Connection {
                        name: format!("db_{writer}_{n}"),
                        label: None,
                        spec: ConnectionSpec::sql("sqlite:shop.db"),
                    };
                    save_connection(root, None, &saved).expect("saved");
                }
            });
        }
    });
    let all = load_connections(root).expect("loaded").list;
    assert_eq!(all.len(), 1 + WRITERS * EACH);
}
