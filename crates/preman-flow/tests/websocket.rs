//! A request node on a WebSocket request, against the in-process fake server: what it received is
//! the next node's body, and the code the connection closed with is its status (record 152).

mod support;

use indexmap::IndexMap;
use preman_errors::Exit;
use preman_flow::engine::compile_with;
use preman_flow::{FlowOutcome, FlowRunArgs, KINDS, read_flow};
use preman_runner::EnvironmentChoice;
use preman_websocket_fake::{FakeWebSocket, FakeWebSocketOptions};
use preman_workspace::discover::require_workspace;
use serde_json::json;
use support::{
    REQUEST_TIMEOUT_MS, connection, copy_dir, flow_doc, node, output, repo_root, run, start,
};

const ENVIRONMENT: &str = "local";
const FLOW: &str = "updates.flow";
const UPDATES: &str = "postman/collections/orders/Order Updates.request.yaml";
const NO_ACCESS: &str = "postman/collections/orders/No Access.request.yaml";
const NO_ACCESS_REQUEST: &str =
    "$kind: websocket-request\nname: No Access\nurl: \"{{wsUrl}}/close/1008/no-access\"\n";

/// Runs a flow of one request node, `path`, whose packet is the output `read`.
fn run_one(server: &FakeWebSocket, path: &str) -> FlowOutcome {
    run_with(server, path, &[])
}

/// With each of `wired`, a variable of the request, fed from a Start input.
fn run_with(server: &FakeWebSocket, path: &str, wired: &[(&str, &str)]) -> FlowOutcome {
    let dir = tempfile::tempdir().expect("a temp dir");
    copy_dir(
        &repo_root()
            .join("tests")
            .join("fixtures")
            .join("websocket-ws"),
        dir.path(),
    );
    std::fs::write(dir.path().join(NO_ACCESS), NO_ACCESS_REQUEST).expect("write the request");
    std::fs::write(
        dir.path()
            .join("postman/collections/orders/Refused.request.yaml"),
        NO_ACCESS_REQUEST
            .replace("No Access", "Refused")
            .replace("/close/1008/no-access", "/refuse/401"),
    )
    .expect("write the request");
    let mut starts = vec![("in0url01", "url")];
    starts.extend(wired.iter().map(|(variable, _)| (*variable, *variable)));
    let mut doc = flow_doc(
        "updates",
        json!({
            "st4rt001": start(&starts),
            "upd4tes1": node("task/http-request@2", json!({
                "element": { "name": "Updates", "path": path },
                "parseBody": "auto",
                "requestVariables": [
                    { "id": "v0url001", "type": "value/reference@2", "kind": "reference", "value": "", "key": "wsUrl" }
                ],
                "ignoreTestResults": false,
            })),
            "0utput01": output(&[("o0read01", "read")]),
        }),
        json!({
            "c0nn0001": connection("st4rt001", "output|in0url01", "upd4tes1", "requestVariables|v0url001"),
            "c0nn0002": connection("upd4tes1", "success", "0utput01", "outputs|o0read01"),
        }),
    );
    let mut inputs = IndexMap::from([("url".to_owned(), json!(server.url("")))]);
    for (variable, value) in wired {
        doc["flow"]["connections"][*variable] = connection(
            "st4rt001",
            &format!("output|{variable}"),
            "upd4tes1",
            &format!("requestVariables|{{{{{variable}}}}}"),
        );
        inputs.insert((*variable).to_owned(), json!(value));
    }
    let flow_path = dir.path().join("postman").join("flows").join(FLOW);
    std::fs::create_dir_all(flow_path.parent().expect("a flows dir"))
        .expect("create postman/flows");
    std::fs::write(
        &flow_path,
        serde_json::to_string_pretty(&doc).expect("render"),
    )
    .expect("write the flow");
    let workspace = require_workspace(&dir.path().to_string_lossy()).expect("the workspace");
    let flow = read_flow(&flow_path).expect("the flow");
    let compiled = compile_with(&flow, &workspace, KINDS, Vec::new()).expect("compiles");
    run(
        &compiled,
        &FlowRunArgs {
            environment: EnvironmentChoice::Named(ENVIRONMENT.to_owned()),
            inputs,
            request_timeout_ms: REQUEST_TIMEOUT_MS,
            ..FlowRunArgs::default()
        },
    )
}

fn serve() -> FakeWebSocket {
    FakeWebSocket::start(FakeWebSocketOptions::default()).expect("the fake server starts")
}

#[test]
fn given_a_websocket_node_when_run_then_the_next_node_sees_what_was_received() {
    let server = serve();
    let outcome = run_one(&server, UPDATES);
    assert_eq!(outcome.exit_code, Exit::Ok, "{}", outcome.sentence);
    let read = &outcome.outputs["read"];
    assert_eq!(read["status"], json!(1000));
    assert_eq!(read["body"][0]["orderId"], json!("1001"), "{read}");
    assert_eq!(read["body"][1], json!("AQL/"), "{read}");
    assert_eq!(
        read["close"],
        json!({ "code": 1000, "reason": "", "endedBy": "messages" })
    );
    assert_eq!(server.received().len(), 2);
}

#[test]
fn given_a_server_that_closes_with_an_error_when_run_then_the_flow_exits_3_and_says_why() {
    let outcome = run_one(&serve(), NO_ACCESS);
    assert_eq!(outcome.exit_code, Exit::Business, "{}", outcome.sentence);
    assert!(outcome.sentence.contains("1008"), "{}", outcome.sentence);
}

#[test]
fn given_a_variable_of_a_saved_message_when_wired_then_the_message_carries_it() {
    let server = serve();
    let outcome = run_with(&server, UPDATES, &[("orderId", "from-the-flow")]);
    assert_eq!(outcome.exit_code, Exit::Ok, "{}", outcome.sentence);
    let read = &outcome.outputs["read"];
    assert_eq!(read["body"][0]["orderId"], json!("from-the-flow"), "{read}");
}

#[test]
fn given_a_refused_handshake_when_run_then_the_flow_exits_3_and_names_the_status() {
    let outcome = run_one(&serve(), "postman/collections/orders/Refused.request.yaml");
    assert_eq!(outcome.exit_code, Exit::Business, "{}", outcome.sentence);
    assert!(outcome.sentence.contains("401"), "{}", outcome.sentence);
}

#[test]
fn given_a_message_to_send_when_the_flow_compiles_then_its_variables_are_inputs_but_not_those_in_comments()
 {
    let dir = tempfile::tempdir().expect("a temp dir");
    copy_dir(&repo_root().join("tests/fixtures/websocket-ws"), dir.path());
    let request = dir.path().join(UPDATES);
    let listed = std::fs::read_to_string(&request).expect("read the request");
    let one = listed.replace(
        "  send:\n    - Subscribe\n    - Raw Frame\n",
        "  send: Subscribe\n",
    );
    assert_ne!(one, listed);
    let doc = flow_doc(
        "updates",
        json!({
            "upd4tes1": node("task/http-request@2", json!({
                "element": { "name": "Updates", "path": UPDATES },
                "parseBody": "auto",
                "requestVariables": [],
                "ignoreTestResults": false,
            })),
        }),
        json!({}),
    );
    let flow_path = dir.path().join("postman/flows").join(FLOW);
    std::fs::create_dir_all(flow_path.parent().expect("a flows dir")).expect("create the dir");
    std::fs::write(&flow_path, doc.to_string()).expect("write the flow");
    for text in [listed, one] {
        std::fs::write(&request, &text).expect("write the request");
        let workspace = require_workspace(&dir.path().to_string_lossy()).expect("the workspace");
        let flow = read_flow(&flow_path).expect("the flow");
        let compiled = compile_with(&flow, &workspace, KINDS, Vec::new()).expect("compiles");
        let labels: Vec<&str> = compiled.nodes[0]
            .ports
            .inputs
            .iter()
            .map(|port| port.label.as_str())
            .collect();
        assert_eq!(labels, ["Run after", "wsUrl", "orderId"], "{text}");
    }
}
