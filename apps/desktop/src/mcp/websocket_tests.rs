//! A WebSocket request as an agent meets it (records 092 and 152), against the in-process fake.

use std::time::Duration;

use preman_websocket_fake::{FakeWebSocket, FakeWebSocketOptions, Left};
use protocol::history::HistoryEntry;
use protocol::{EngineCall, RunArgs};
use serde_json::{Value, json};

use super::end_to_end::{Serving, fixture_named, serving_in};
use super::tools::engine;

const UPDATES: &str = "postman/collections/orders/Order Updates.request.yaml";
const ENVIRONMENT: &str = "postman/environments/local.environment.yaml";
const PATIENCE: Duration = Duration::from_secs(10);
/// Long enough for a cancel to have closed the connection.
const STILL_OPEN: Duration = Duration::from_millis(500);

fn server() -> FakeWebSocket {
    FakeWebSocket::start(FakeWebSocketOptions::default()).expect("a fake server")
}

/// The WebSocket fixture on `server`, its request at `path`.
fn serving(server: &FakeWebSocket, path: &str) -> Serving {
    let (dir, root) = fixture_named("websocket-ws");
    let edit = |file: &str, from: &str, to: &str| {
        let file = format!("{root}/{file}");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains(from), "{text}");
        std::fs::write(&file, text.replace(from, to)).unwrap();
    };
    edit(ENVIRONMENT, "ws://localhost:8765", &server.url(""));
    edit(UPDATES, "/echo", path);
    // Only a test that never gets its two messages meets this.
    edit(UPDATES, "maxMessages: 2", "maxMessages: 2\n    idleMs: 20000");
    serving_in(true, (dir, root))
}

/// Starts the request as the window does, which no agent claims.
fn started_by_the_person(serving: &Serving) -> String {
    let mut run = RunArgs::new(UPDATES.to_owned());
    run.environment = Some(Some("local".to_owned()));
    let shared = &serving.mcp.shared;
    let started = engine(shared, &serving.fixture.root, EngineCall::Run { args: run })
        .unwrap_or_else(|refused| panic!("{}", refused.message));
    started["runId"].as_str().expect("a run id").to_owned()
}

fn frames(entry: &Value) -> Vec<(&str, &str)> {
    entry["frames"]
        .as_array()
        .expect("the frames")
        .iter()
        .map(|frame| (frame["event"].as_str().unwrap(), frame["data"].as_str().unwrap()))
        .collect()
}

#[test]
fn given_a_websocket_request_when_an_agent_runs_it_then_it_reads_what_went_out_what_came_and_the_close() {
    let server = server();
    let serving = serving(&server, "/echo");

    let (run, error) = serving.tool("run", json!({ "request": "Order Updates", "environment": "local" }));

    assert!(!error, "{run}");
    assert_eq!(run["exitCode"], 0, "{run}");
    let request = &run["requests"][0];
    assert_eq!(request["sent"]["protocol"], "websocket");
    assert_eq!(request["status"], 101);
    assert_eq!(
        request["close"],
        json!({ "code": 1000, "reason": "", "endedBy": "messages" })
    );
    let frames = frames(request);
    for way in ["sent", "received"] {
        let data: Vec<&str> = frames
            .iter()
            .filter(|(event, _)| *event == way)
            .map(|(_, data)| *data)
            .collect();
        assert_eq!(data.len(), 2, "{run}");
        assert!(data[0].contains("1001"), "{run}");
        assert_eq!(data[1], "AQL/", "{run}");
    }
}

#[test]
fn given_a_server_that_closes_when_an_agent_runs_it_then_it_reads_the_code_and_the_reason() {
    let server = server();
    let serving = serving(&server, "/close/1008/no-access");

    let (run, _) = serving.tool("run", json!({ "request": "Order Updates", "environment": "local" }));

    assert_eq!(run["exitCode"], 3, "{run}");
    assert_eq!(
        run["requests"][0]["close"],
        json!({ "code": 1008, "reason": "no-access", "endedBy": "server" })
    );
}

#[test]
fn given_a_connection_the_person_opened_when_an_agent_names_its_run_then_it_is_refused_and_stays_open() {
    let server = server();
    let serving = serving(&server, "/silent");
    let run_id = started_by_the_person(&serving);

    for tool in ["cancel_run", "wait_run"] {
        let (answer, error) = serving.tool(tool, json!({ "run_id": run_id }));
        assert!(error, "{tool}: {answer}");
        assert!(answer.to_string().contains("started by an agent"), "{tool}: {answer}");
    }

    assert_eq!(server.left(1, STILL_OPEN), []);
    let cancel = EngineCall::Cancel { run_id };
    assert!(engine(&serving.mcp.shared, &serving.fixture.root, cancel).is_ok());
    assert_eq!(server.left(1, PATIENCE), [Left::Closed(Some(1000), String::new())]);
}

/// Browsers cannot set a header on a handshake, so this is where a WebSocket's token usually is (record 153).
#[test]
fn given_a_token_in_a_websockets_url_when_it_answers_is_refused_or_drops_then_an_agent_never_reads_it() {
    let server = server();
    for (path, exit) in [("/echo", 0), ("/refuse/401", 3), ("/drop", 2), ("/bad-accept", 3)] {
        let serving = serving(&server, &format!("{path}?access_token=s3cr3t-value&page=1"));

        let (run, _) = serving.tool("run", json!({ "request": "Order Updates", "environment": "local" }));

        assert_eq!(run["exitCode"], exit, "{run}");
        assert!(!run.to_string().contains("s3cr3t"), "{path}: {run}");
        let url = run["requests"][0]["sent"]["url"].as_str().unwrap();
        assert!(url.ends_with("?access_token=••••••&page=1"), "{url}");
    }
    // The server got the real one each time.
    let sent = server
        .heads()
        .into_iter()
        .filter(|head| format!("{head:?}").contains("access_token=s3cr3t-value"));
    assert_eq!(sent.count(), 4);
}

/// The engine sends into an open stream and closes it by a call of its own. No tool may make one.
#[test]
fn given_the_tools_when_read_then_none_reaches_into_an_open_stream() {
    let sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/mcp");
    let mut read = 0;
    for entry in std::fs::read_dir(sources).unwrap() {
        let path = entry.unwrap().path();
        if path.ends_with("websocket_tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for call in ["EngineCall::StreamSend", "EngineCall::StreamClose"] {
            assert!(!text.contains(call), "{} has {call}", path.display());
        }
        read += 1;
    }
    assert!(read > 5);
}

#[test]
fn given_a_kept_websocket_run_when_an_agent_reads_the_history_then_it_has_the_messages_and_the_close() {
    let server = server();
    let serving = serving(&server, "/echo");
    let entry: HistoryEntry = serde_json::from_value(json!({
        "id": 7, "at": 1, "kind": "request", "name": "Order Updates", "root": serving.fixture.root,
        "runId": "r1", "iteration": 0, "ok": false,
        "sent": { "protocol": "websocket", "url": "ws://api.test/updates", "headers": [] },
        "frames": [
            { "seq": 1, "at": 1, "event": "sent", "data": "hello", "id": "" },
            { "seq": 2, "at": 2, "event": "received", "data": "AQL/", "id": "", "base64": true },
        ],
        "close": { "code": 1008, "reason": "no access", "endedBy": "server" },
    }))
    .unwrap();
    serving.fixture.history.lock().unwrap().push((entry, String::new()));

    let (read, error) = serving.tool("read_history", json!({ "id": 7 }));

    assert!(!error, "{read}");
    assert_eq!(frames(&read), [("sent", "hello"), ("received", "AQL/")]);
    assert_eq!(read["frames"][1]["base64"], true);
    assert_eq!(
        read["close"],
        json!({ "code": 1008, "reason": "no access", "endedBy": "server" })
    );
}
