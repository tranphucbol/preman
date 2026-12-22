//! The connection tools as an agent meets them (record 137), against the in-process fake servers.

use preman_kafka_fake::{FakeBroker, FakeBrokerOptions};
use preman_redis_fake::{FakeRedis, FakeRedisOptions};
use protocol::mcp::McpSettings;
use serde_json::json;

use super::connections::CONNECTION_EDIT_TOOLS;
use super::end_to_end::{Serving, http_fixture, serving_in};

const FILE: &str = ".postman/connections.yaml";
const TOPIC: &str = "orders";
const PARTITIONS: i32 = 3;
const USER: &str = "orders_app";
const PASSWORD: &str = "s3cret-pw";
const PRODUCE: &str = "postman/collections/shop/Order Created.request.yaml";
/// The request both of the http fixture's flows below run: `nested` in a block of its own,
/// `with-module` through a module that holds `nested`.
const FLOW_REQUEST: &str = "postman/collections/admin/Echo Get Body.request.yaml";
const FLOWS: [&str; 2] = ["nested", "with-module"];
const DATABASE: &str = "shop.db";

fn kafka_serving(allow_edit: bool, write_collection: bool) -> Serving {
    let dir = tempfile::tempdir().unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/kafka-ws");
    crate::live::tests::copy(&source, dir.path());
    let root = dir.path().canonicalize().unwrap().to_string_lossy().into_owned();
    let serving = serving_in(allow_edit, (dir, root));
    serving.mcp.apply(McpSettings {
        write_collection,
        ..serving.mcp.settings()
    });
    serving
}

fn broker() -> FakeBroker {
    FakeBroker::start(FakeBrokerOptions {
        topics: vec![(TOPIC.to_owned(), PARTITIONS)],
        plain_login: Some((USER.to_owned(), PASSWORD.to_owned())),
        ..FakeBrokerOptions::default()
    })
    .expect("a fake broker")
}

fn file(serving: &Serving) -> String {
    std::fs::read_to_string(format!("{}/{FILE}", serving.fixture.root)).unwrap_or_default()
}

#[test]
fn given_edits_not_allowed_when_tools_are_listed_then_connections_can_only_be_read_and_tested() {
    let serving = kafka_serving(false, true);
    let tools = serving.tools();
    for tool in ["list_connections", "read_connection", "test_connection"] {
        assert!(tools.contains(&tool.to_owned()), "{tool}");
    }
    for tool in CONNECTION_EDIT_TOOLS {
        assert!(!tools.contains(&tool.to_owned()), "{tool}");
    }
}

#[test]
fn given_collection_writes_turned_off_when_a_connection_is_changed_then_every_tool_refuses() {
    let serving = kafka_serving(true, false);
    for tool in CONNECTION_EDIT_TOOLS {
        let (answer, error) = serving.tool(
            tool,
            json!({ "connection": "events", "name": "other", "brokers": ["localhost:9092"] }),
        );
        assert!(error, "{tool}: {answer}");
        let text = answer.as_str().unwrap();
        assert!(
            text.contains("does not allow agents to write the collection"),
            "{tool}: {text}"
        );
    }
    assert_eq!(file(&serving), "");
}

#[test]
fn given_a_password_written_out_when_an_agent_works_with_the_connection_then_no_answer_holds_it() {
    let broker = broker();
    let serving = kafka_serving(true, true);
    let one = json!({ "connection": "events" });
    let calls = [
        (
            "create_connection",
            json!({
                "connection": "events", "brokers": [broker.address()], "sasl": "plain",
                "username": USER, "password": PASSWORD, "label": "Orders",
            }),
        ),
        ("list_connections", json!({})),
        ("read_connection", one.clone()),
        ("test_connection", one.clone()),
        (
            "edit_connection",
            json!({ "connection": "events", "label": "Order events" }),
        ),
        ("duplicate_connection", one),
        (
            "rename_connection",
            json!({ "connection": "events_copy", "name": "spare" }),
        ),
        ("delete_connection", json!({ "connection": "spare" })),
    ];
    let mut answers = Vec::new();
    for (tool, arguments) in calls {
        let (answer, error) = serving.tool(tool, arguments);
        assert!(!error, "{tool}: {answer}");
        assert!(!answer.to_string().contains(PASSWORD), "{tool}: {answer}");
        answers.push(answer);
    }
    assert_eq!(answers[1]["connections"][0]["spec"]["kind"], "kafka");
    assert_eq!(answers[2]["spec"]["sasl"]["password"], "•••••");
    let test = &answers[3];
    assert_eq!(test["ok"], true, "{test}");
    assert_eq!(test["reached"], broker.address());
    assert_eq!((&test["brokers"], &test["topics"]), (&json!(1), &json!(1)));
    assert_eq!(answers[4]["label"], "Order events");
    assert_eq!(answers[5]["name"], "events_copy");
    assert_eq!(answers[6]["renamedTo"], "spare");
    assert_eq!(
        file(&serving),
        format!(
            "events:\n  kind: kafka\n  brokers:\n    - {}\n  sasl:\n    mechanism: plain\n    username: {USER}\n    password: {PASSWORD}\n  label: Order events\n",
            broker.address()
        )
    );
}

#[test]
fn given_a_url_with_its_password_in_an_odd_shape_when_an_agent_reads_it_then_no_piece_shows() {
    let broker = broker();
    let serving = kafka_serving(true, true);
    let shapes = [
        json!({ "connection": "registry", "brokers": [broker.address()], "sasl": "plain", "username": USER, "password": PASSWORD, "registry": "https://key:SEC/zq9@127.0.0.1:1" }),
        json!({ "connection": "slash", "url": "mysql://app:SEC/zq9@127.0.0.1:1/shop" }),
        json!({ "connection": "params", "url": "postgres://app@127.0.0.1:1/shop?password=SEC&Password=zq9&PWD=SEC" }),
    ];
    for shape in shapes {
        let one = json!({ "connection": shape["connection"] });
        for (tool, arguments) in [
            ("create_connection", shape),
            ("list_connections", json!({})),
            ("read_connection", one.clone()),
            ("test_connection", one),
        ] {
            let (answer, error) = serving.tool(tool, arguments);
            assert!(!error, "{tool}: {answer}");
            let text = answer.to_string();
            assert!(!text.contains("SEC") && !text.contains("zq9"), "{tool}: {text}");
        }
    }
}

#[test]
fn given_a_mask_sent_back_when_a_connection_is_edited_then_it_is_refused_and_the_file_stays() {
    let serving = kafka_serving(true, true);
    let (created, error) = serving.tool(
        "create_connection",
        json!({ "connection": "orders_db", "url": "mysql://app:s3cret-pw@localhost:3306/orders" }),
    );
    assert!(!error, "{created}");
    assert_eq!(created["spec"]["url"], "mysql://app:•••••@localhost:3306/orders");
    let before = file(&serving);
    let (answer, error) = serving.tool(
        "edit_connection",
        json!({ "connection": "orders_db", "url": "mysql://app:•••••@localhost:3307/orders" }),
    );
    assert!(error, "{answer}");
    assert!(answer.as_str().unwrap().contains("holds a masked password"), "{answer}");
    let (answer, error) = serving.tool(
        "edit_connection",
        json!({ "connection": "orders_db", "brokers": ["localhost:9092"] }),
    );
    assert!(error, "{answer}");
    assert!(
        answer.as_str().unwrap().contains("a SQL connection has no brokers"),
        "{answer}"
    );
    assert_eq!(file(&serving), before);
}

#[test]
fn given_a_request_written_onto_a_connection_when_run_then_it_produces_to_that_cluster() {
    let broker = broker();
    let serving = kafka_serving(true, true);
    let (created, error) = serving.tool(
        "create_connection",
        json!({
            "connection": "events", "brokers": [broker.address()], "sasl": "plain",
            "username": USER, "password": PASSWORD,
        }),
    );
    assert!(!error, "{created}");
    let text = std::fs::read_to_string(format!("{}/{PRODUCE}", serving.fixture.root)).unwrap();
    let own = "url:\n  - \"{{kafkaBrokers}}\"\n";
    assert!(text.contains(own), "{text}");
    let (written, error) = serving.tool(
        "write_request",
        json!({ "request": "Order Created", "text": text.replace(own, "preman:\n  connection: events\n") }),
    );
    assert!(!error, "{written}");
    let (topics, error) = serving.tool("describe_topic", json!({ "request": "Order Created" }));
    assert!(!error, "{topics}");
    assert!(topics.to_string().contains(TOPIC), "{topics}");
    let (run, error) = serving.tool("run", json!({ "request": "Order Created" }));
    assert!(!error, "{run}");
    assert!(!broker.records(TOPIC).is_empty(), "{run}");
    assert!(!run.to_string().contains(PASSWORD), "{run}");
}

#[test]
fn given_a_redis_request_allowed_to_write_when_an_agent_runs_it_then_only_a_read_is_sent() {
    let server = FakeRedis::start(FakeRedisOptions {
        login: Some((USER.to_owned(), PASSWORD.to_owned())),
        ..FakeRedisOptions::default()
    })
    .expect("a fake server");
    let serving = kafka_serving(true, true);
    let (created, error) = serving.tool(
        "create_connection",
        json!({
            "connection": "cache",
            "url": format!("redis://{USER}:{PASSWORD}@{}", server.address()),
        }),
    );
    assert!(!error, "{created}");
    assert_eq!(created["spec"]["kind"], "redis");
    let (test, error) = serving.tool("test_connection", json!({ "connection": "cache" }));
    assert!(!error, "{test}");
    assert_eq!((&test["ok"], &test["server"]), (&json!(true), &json!("Redis 7.4.1")));

    let on_cache = |command: &str| {
        let text = format!(
            "$kind: redis-request\nname: Order Created\nconnection: cache\ncommand: {command}\nsettings:\n  mutationsEnabled: true\n"
        );
        let (written, error) = serving.tool("write_request", json!({ "request": "Order Created", "text": text }));
        assert!(!error, "{written}");
        serving.tool("run", json!({ "request": "Order Created" })).0.to_string()
    };
    let write = on_cache("SET order:1 paid");
    assert!(
        write.contains("SET changes data, and this request is read-only"),
        "{write}"
    );
    let read = on_cache("ECHO still-here");
    assert!(read.contains("still-here"), "{read}");
    assert!(!format!("{write}{read}").contains(PASSWORD), "{write}{read}");
    let received = server.received();
    assert!(!received.iter().any(|sent| sent.starts_with("SET")), "{received:?}");
}

/// The http fixture with the request its flows run replaced by `request`, on `connections`.
fn flow_serving(connections: &str, request: &str) -> Serving {
    let (dir, root) = http_fixture();
    std::fs::create_dir_all(format!("{root}/.postman")).unwrap();
    std::fs::write(format!("{root}/{FILE}"), connections).unwrap();
    std::fs::write(format!("{root}/{FLOW_REQUEST}"), request).unwrap();
    serving_in(false, (dir, root))
}

fn run_flow(serving: &Serving, flow: &str) -> serde_json::Value {
    let (run, error) = serving.tool(
        "run_flow",
        json!({ "flow": flow, "inputs": { "http_url": "unused" }, "wait_seconds": 30 }),
    );
    assert!(!error, "{flow}: {run}");
    assert_eq!(run["done"], true, "{flow}: {run}");
    run
}

#[test]
fn given_a_flow_whose_redis_request_may_write_when_an_agent_runs_it_then_the_write_is_refused() {
    let server = FakeRedis::start(FakeRedisOptions::default()).expect("a fake server");
    let serving = flow_serving(
        &format!("cache:\n  kind: redis\n  url: redis://{}/0\n", server.address()),
        "$kind: redis-request\nname: Echo Get Body\nconnection: cache\ncommand: SET order:1 paid\nsettings:\n  mutationsEnabled: true\n",
    );
    for flow in FLOWS {
        let run = run_flow(&serving, flow);
        let received = server.received();
        assert!(
            !received.iter().any(|sent| sent.starts_with("SET")),
            "{flow}: {received:?}"
        );
        assert_eq!(run["exitCode"], 3, "{flow}: {run}");
        assert!(
            run.to_string()
                .contains("SET changes data, and this request is read-only"),
            "{flow}: {run}"
        );
    }
}

/// What an agent is told must not send it to a setting its runs ignore.
#[test]
fn given_a_write_an_agent_is_refused_when_it_reads_the_answer_then_it_is_told_agents_only_read() {
    let server = FakeRedis::start(FakeRedisOptions::default()).expect("a fake server");
    let connections = format!(
        "cache:\n  kind: redis\n  url: redis://{}/0\nshop:\n  url: sqlite:{DATABASE}\n",
        server.address()
    );
    for request in [
        "$kind: redis-request\nname: Echo Get Body\nconnection: cache\ncommand: SET order:1 paid\nsettings:\n  mutationsEnabled: true\n",
        "$kind: sql-request\nname: Echo Get Body\nconnection: shop\nquery: CREATE TABLE made (id INTEGER)\nsettings:\n  mutationsEnabled: true\n",
    ] {
        let serving = flow_serving(&connections, request);
        std::fs::write(format!("{}/{DATABASE}", serving.fixture.root), "").unwrap();
        let answer = serving.tool("run", json!({ "request": "Echo Get Body" })).0.to_string();
        assert!(answer.contains("an agent can only read"), "{answer}");
        assert!(!answer.contains("mutationsEnabled to true"), "{answer}");
    }
}
