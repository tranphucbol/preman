//! `preman connections` (record 137): the built binary against a copy of `tests/fixtures/kafka-ws`,
//! an in-process fake broker and no server at all for databases.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use preman_kafka_fake::{FakeBroker, FakeBrokerOptions, FakeRegistry};
use preman_redis_fake::{FakeRedis, FakeRedisOptions};

const TOPIC: &str = "orders";
const USER: &str = "app";
const PASSWORD: &str = "s3cret";
const MASK: &str = "•••••";
const ON_CONNECTION: &str = "$kind: kafka-request
name: On Connection
mode: producer
preman:
  connection: events
messages:
  - $kind: kafka-message
    name: order
    topic: orders
    value:
      contentType: text
      content: hello
";

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a target dir");
    for entry in std::fs::read_dir(from).expect("the fixture") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a file type").is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("a copy");
        }
    }
}

struct Workspace {
    dir: tempfile::TempDir,
}

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/kafka-ws");
        copy(&fixture, &dir.path().join("ws"));
        Self { dir }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join("ws").join(relative)
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.path(".postman/connections.yaml")).expect("connections.yaml")
    }

    fn output(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_preman"))
            .args(args)
            .current_dir(self.path(""))
            .env("PREMAN_PROFILE_DIR", self.dir.path().join("profile"))
            .env("NO_COLOR", "1")
            .env_remove("FORCE_COLOR")
            .output()
            .expect("run preman")
    }

    /// What it printed, on both streams, when it exits with `code`.
    fn preman(&self, code: i32, args: &[&str]) -> String {
        let output = self.output(args);
        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(code), "{args:?}: {printed}");
        printed
    }
}

fn broker() -> FakeBroker {
    FakeBroker::start(FakeBrokerOptions {
        topics: vec![(TOPIC.to_owned(), 1)],
        plain_login: Some((USER.to_owned(), PASSWORD.to_owned())),
        ..FakeBrokerOptions::default()
    })
    .expect("the fake broker starts")
}

fn add_events(ws: &Workspace, broker: &str, password: &str) -> String {
    ws.preman(
        0,
        &[
            "connections",
            "add",
            "events",
            "--brokers",
            broker,
            "--sasl",
            "plain",
            "--username",
            USER,
            "--password",
            password,
        ],
    )
}

#[test]
fn given_both_kinds_when_listed_and_shown_then_no_password_is_printed() {
    let ws = Workspace::new();
    assert_eq!(ws.preman(0, &["connections"]), "(no connections)\n");
    add_events(&ws, "localhost:9092,localhost:9093", PASSWORD);
    ws.preman(
        0,
        &[
            "connections",
            "add",
            "ledger",
            "--url",
            "mysql://app:s3cret@localhost:3306/ledger",
        ],
    );
    assert_eq!(
        ws.file(),
        "events:\n  kind: kafka\n  brokers:\n    - localhost:9092\n    - localhost:9093\n  sasl:\n    mechanism: plain\n    username: app\n    password: s3cret\nledger:\n  url: mysql://app:s3cret@localhost:3306/ledger\n"
    );

    let listed = ws.preman(0, &["connections", "list"]);
    assert!(
        listed.contains("events  Kafka  localhost:9092 +1"),
        "{listed}"
    );
    assert!(listed.contains("ledger  SQL    localhost:3306"), "{listed}");
    for args in [
        &["connections", "--json"][..],
        &["connections", "show", "events"],
        &["connections", "show", "events", "--json"],
        &["connections", "show", "ledger"],
        &["connections", "duplicate", "ledger", "--json"],
    ] {
        let printed = ws.preman(0, args);
        assert!(!printed.contains(PASSWORD), "{printed}");
        assert!(printed.contains(MASK), "{printed}");
    }
}

#[test]
fn given_a_password_with_a_slash_when_shown_listed_or_tested_then_no_piece_of_it_is_printed() {
    let ws = Workspace::new();
    let registry = "https://key:sl/ash@reg.example";
    ws.preman(
        0,
        &[
            "connections",
            "add",
            "r",
            "--brokers",
            "127.0.0.1:1",
            "--registry",
            registry,
        ],
    );
    let url = "mysql://app:sl/ash@db.example:3306/shop?Password=sl%2Fash&PWD=slash";
    ws.preman(0, &["connections", "add", "s", "--url", url]);

    let printed = [
        ws.preman(0, &["connections"]),
        ws.preman(0, &["connections", "--json"]),
        ws.preman(0, &["connections", "show", "r"]),
        ws.preman(0, &["connections", "show", "r", "--json"]),
        ws.preman(0, &["connections", "show", "s"]),
        ws.preman(0, &["connections", "show", "s", "--json"]),
        ws.preman(2, &["connections", "test", "s"]),
    ]
    .concat();

    assert!(
        printed.contains(&format!("https://key:{MASK}@reg.example")),
        "{printed}"
    );
    for piece in ["app:sl", "sl/", "ash", "sl%2F"] {
        assert!(!printed.contains(piece), "{piece}: {printed}");
    }
}

/// A password in each place a Redis url can hold one, a mistaken one too.
const URL_SHAPES: [(&str, &str, &str); 8] = [
    ("auth", "redis", "redis://127.0.0.1:1/0?auth=SEC"),
    ("encoded", "redis", "rediss://127.0.0.1:1/0?p%61ssword=zq9"),
    ("fragment", "redis", "redis://127.0.0.1:1/0#SEC"),
    ("slash", "redis", "rediss://app:SEC/zq9@127.0.0.1:1"),
    ("lone", "redis", "redis://SEC@127.0.0.1:1"),
    ("forgotten", "redis", "redis://app:SEC/zq9"),
    ("database", "sql", "mysql://app:SEC/zq9"),
    ("server", "sql", "postgres://app:zq9"),
];

#[test]
fn given_a_url_with_its_password_in_any_place_when_printed_then_no_piece_of_it_shows() {
    let ws = Workspace::new();
    let entries: String = URL_SHAPES
        .iter()
        .map(|(name, kind, url)| format!("{name}:\n  kind: {kind}\n  url: '{url}'\n"))
        .collect();
    std::fs::create_dir_all(ws.path(".postman")).expect(".postman");
    std::fs::write(ws.path(".postman/connections.yaml"), entries).expect("connections.yaml");

    let mut printed = ws.preman(0, &["connections"]);
    printed += &ws.preman(0, &["connections", "--json"]);
    for (name, _, _) in URL_SHAPES {
        let shown = ws.preman(0, &["connections", "show", name]);
        assert!(shown.contains(MASK), "{name}: {shown}");
        printed += &shown;
        printed += &ws.preman(0, &["connections", "show", name, "--json"]);
        for arguments in [
            &["connections", "test", name][..],
            &["connections", "test", name, "--json"],
        ] {
            let tested = ws.output(arguments);
            assert!(!tested.status.success(), "{name}");
            printed += &String::from_utf8_lossy(&tested.stdout);
            printed += &String::from_utf8_lossy(&tested.stderr);
        }
    }

    for piece in ["SEC", "zq9"] {
        assert!(!printed.contains(piece), "{piece}: {printed}");
    }
}

#[test]
fn given_an_edit_when_saved_then_only_the_given_field_changes() {
    let ws = Workspace::new();
    add_events(&ws, "localhost:9092", PASSWORD);
    let commented = ws.file().replace("plain\n", "plain # the cluster's own\n");
    std::fs::write(ws.path(".postman/connections.yaml"), &commented).expect("written");

    ws.preman(
        0,
        &[
            "connections",
            "edit",
            "events",
            "--password",
            "{{eventsPw}}",
        ],
    );
    assert_eq!(ws.file(), commented.replace(PASSWORD, "\"{{eventsPw}}\""));

    let refused = ws.preman(
        1,
        &["connections", "edit", "events", "--url", "mysql://x/y"],
    );
    assert!(
        refused.contains("a Kafka connection has no url"),
        "{refused}"
    );
    ws.preman(1, &["connections", "edit", "events"]);
}

#[test]
fn given_a_request_on_a_connection_when_it_is_renamed_or_deleted_then_the_request_is_listed() {
    let ws = Workspace::new();
    add_events(&ws, "localhost:9092", "{{eventsPw}}");
    let request = ws.path("postman/collections/shop/On Connection.request.yaml");
    std::fs::write(&request, ON_CONNECTION).expect("the request");

    let shown = ws.preman(0, &["connections", "show", "events"]);
    assert!(shown.contains("On Connection"), "{shown}");
    let renamed = ws.preman(0, &["connections", "rename", "events", "clicks"]);
    assert!(renamed.contains("renamed events to clicks"), "{renamed}");
    assert!(renamed.contains("On Connection"), "{renamed}");
    assert_eq!(
        std::fs::read_to_string(&request).expect("the request"),
        ON_CONNECTION
    );

    let deleted = ws.preman(0, &["connections", "delete", "clicks"]);
    assert!(!deleted.contains("On Connection"), "{deleted}");
    assert_eq!(ws.preman(0, &["connections"]), "(no connections)\n");
}

#[test]
fn given_a_cluster_and_its_registry_when_tested_then_both_are_reported_and_a_run_names_it() {
    let ws = Workspace::new();
    let broker = broker();
    let registry = FakeRegistry::start(Vec::new()).expect("the fake registry");
    add_events(&ws, &broker.address(), PASSWORD);
    ws.preman(
        0,
        &[
            "connections",
            "edit",
            "events",
            "--registry",
            &registry.url(),
        ],
    );

    let tested = ws.preman(0, &["connections", "test", "events"]);
    assert!(tested.starts_with("connected events"), "{tested}");
    for row in [
        "1 in the cluster",
        "1 this login can see",
        "Reached, 0 subjects",
    ] {
        assert!(tested.contains(row), "{tested}");
    }

    let request = ws.path("postman/collections/shop/On Connection.request.yaml");
    std::fs::write(request, ON_CONNECTION).expect("the request");
    let ran = ws.preman(0, &["run", "shop/On Connection"]);
    assert!(
        ran.contains(&format!("events · brokers {}", broker.address())),
        "{ran}"
    );
}

#[test]
fn given_a_wrong_password_when_tested_then_it_exits_2_without_printing_it() {
    let ws = Workspace::new();
    let broker = broker();
    add_events(&ws, &broker.address(), "wr0ng");

    for args in [
        &["connections", "test", "events"][..],
        &["connections", "test", "events", "--json"],
    ] {
        let tested = ws.preman(2, args);
        assert!(tested.contains("refused the SASL login"), "{tested}");
        assert!(!tested.contains("wr0ng"), "{tested}");
    }
}

#[test]
fn given_a_wrong_call_when_run_then_it_says_what_was_expected() {
    let ws = Workspace::new();
    let unknown = ws.preman(1, &["connections", "what"]);
    assert!(
        unknown.contains("unknown connections subcommand \"what\""),
        "{unknown}"
    );
    let help = ws.preman(0, &["connections", "--help"]);
    assert!(
        help.contains("preman connections rename <name> <new name>"),
        "{help}"
    );
    add_events(&ws, "localhost:9092", PASSWORD);
    let absent = ws.preman(1, &["connections", "delete", "nope"]);
    assert!(absent.contains("connections: events"), "{absent}");
}

#[test]
fn given_an_unknown_environment_when_a_connection_would_change_then_nothing_is_written() {
    let ws = Workspace::new();
    add_events(&ws, "localhost:9092", PASSWORD);
    let before = ws.file();
    for args in [
        &["add", "other", "--url", "sqlite:shop.db"][..],
        &["edit", "events", "--label", "Orders"],
        &["duplicate", "events"],
        &["rename", "events", "other"],
        &["delete", "events"],
    ] {
        let mut line = vec!["connections"];
        line.extend(args);
        line.extend(["-e", "nowhere"]);
        let printed = ws.preman(1, &line);
        assert!(
            printed.contains("environment \"nowhere\" not found"),
            "{printed}"
        );
        assert_eq!(ws.file(), before, "{args:?}");
    }
}

#[test]
fn given_a_name_no_connection_has_when_managed_then_the_error_lists_the_names_only() {
    let ws = Workspace::new();
    add_events(&ws, "localhost:9092", PASSWORD);
    for args in [
        &["show", "nope"][..],
        &["test", "nope"],
        &["edit", "nope", "--label", "x"],
        &["rename", "nope", "other"],
        &["duplicate", "nope"],
        &["delete", "nope"],
    ] {
        let mut line = vec!["connections"];
        line.extend(args);
        let printed = ws.preman(1, &line);
        assert!(
            printed.contains("no connection named \"nope\""),
            "{printed}"
        );
        assert!(printed.contains("connections: events"), "{printed}");
        assert!(!printed.contains("add it to"), "{printed}");
    }
}

#[test]
fn given_two_premans_at_once_when_each_edits_another_field_then_both_changes_last() {
    const ROUNDS: usize = 12;
    let ws = Workspace::new();
    ws.preman(
        0,
        &[
            "connections",
            "add",
            "events",
            "--brokers",
            "h:1",
            "--sasl",
            "plain",
            "--username",
            "app",
            "--password",
            "{{pw}}",
        ],
    );
    for round in 0..ROUNDS {
        let (user, label) = (format!("user_{round}"), format!("label_{round}"));
        std::thread::scope(|scope| {
            scope.spawn(|| ws.preman(0, &["connections", "edit", "events", "--username", &user]));
            scope.spawn(|| ws.preman(0, &["connections", "edit", "events", "--label", &label]));
        });
        let file = ws.file();
        assert!(
            file.contains(&user) && file.contains(&label),
            "round {round}:\n{file}"
        );
    }
}

#[test]
fn given_several_premans_at_once_when_each_adds_then_every_connection_is_kept() {
    const WRITERS: usize = 12;
    let ws = Workspace::new();
    let names: Vec<String> = (0..WRITERS).map(|n| format!("db_{n}")).collect();
    std::thread::scope(|scope| {
        for name in &names {
            scope.spawn(|| {
                ws.preman(0, &["connections", "add", name, "--url", "sqlite:shop.db"]);
            });
        }
    });
    let file = ws.file();
    for name in &names {
        assert!(
            file.contains(&format!("{name}:\n")),
            "{name} is gone:\n{file}"
        );
    }
    let left: Vec<_> = std::fs::read_dir(ws.path(".postman"))
        .expect("the directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(left, ["connections.yaml"]);
}

#[test]
fn given_a_redis_connection_when_added_tested_and_edited_then_its_kind_is_read_from_its_url() {
    let ws = Workspace::new();
    let server = FakeRedis::start(FakeRedisOptions {
        login: Some((USER.to_owned(), PASSWORD.to_owned())),
        ..FakeRedisOptions::default()
    })
    .expect("the fake server starts");
    let url = format!("redis://{USER}:{PASSWORD}@{}/2", server.address());
    let added = ws.preman(0, &["connections", "add", "cache", "--url", &url]);
    assert!(!added.contains(PASSWORD), "{added}");
    assert_eq!(ws.file(), format!("cache:\n  kind: redis\n  url: {url}\n"));

    let listed = ws.preman(0, &["connections"]);
    assert!(
        listed.contains(&format!("cache  Redis  {}", server.address())),
        "{listed}"
    );
    let tested = ws.preman(0, &["connections", "test", "cache"]);
    assert!(tested.starts_with("connected cache"), "{tested}");
    assert!(tested.contains("Redis 7.4.1"), "{tested}");

    let wrong = format!("redis://{USER}:wr0ng@{}/2", server.address());
    ws.preman(0, &["connections", "edit", "cache", "--url", &wrong]);
    let refused = ws.preman(2, &["connections", "test", "cache"]);
    assert!(refused.contains("refused the login"), "{refused}");
    assert!(!refused.contains("wr0ng"), "{refused}");
    let brokers = ws.preman(
        1,
        &[
            "connections",
            "edit",
            "cache",
            "--brokers",
            "localhost:9092",
        ],
    );
    assert!(
        brokers.contains("a Redis connection has no brokers"),
        "{brokers}"
    );
}

#[test]
fn given_a_redis_url_no_run_can_read_when_a_connection_is_edited_then_it_is_refused_like_an_add() {
    let ws = Workspace::new();
    let url = "redis://127.0.0.1:1/0";
    ws.preman(0, &["connections", "add", "good", "--url", url]);
    let before = ws.file();
    let added = ws.preman(
        1,
        &["connections", "add", "bad", "--url", "redis://h/notadb"],
    );
    let edited = ws.preman(
        1,
        &["connections", "edit", "good", "--url", "redis://h/notadb"],
    );
    assert_eq!(added.replace("bad", "good"), edited.replace("bad", "good"));
    assert_eq!(ws.file(), before);

    let stored = "redis://127.0.0.1:1/notadb";
    std::fs::write(
        ws.path(".postman/connections.yaml"),
        format!("old:\n  kind: redis\n  url: {stored}\n"),
    )
    .expect("a stored mistake");
    ws.preman(0, &["connections", "edit", "old", "--label", "Queue"]);
    assert!(ws.file().contains(stored), "{}", ws.file());
}
