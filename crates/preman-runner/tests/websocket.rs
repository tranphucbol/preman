//! A websocket-request end to end, against the in-process fake server (record 152): no Docker.

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use preman_errors::{Exit, PremanError};
use preman_runner::{
    AbortSignal, BodyStore, RunEvent, RunEventSink, RunOutcome, RunPorts, RunSelectionArgs,
    RunSelectionResult, StreamMessage, StreamPort, WebSocketRunOutcome, run_selection,
};
use preman_scripts::tests::TestStatus;
use preman_websocket_fake::{FakeWebSocket, FakeWebSocketOptions, Left, Received};
use serde_json::{Value, json};
use support::{Clone, Collect, Failure};
use tokio::sync::mpsc::UnboundedSender;

const TIMEOUT_MS: u64 = 10_000;
/// Long enough for a client on this machine to leave.
const LEAVES_WITHIN: Duration = Duration::from_secs(5);
const ORDER_UPDATES: &str = "orders/Order Updates";
const CHECKED_UPDATES: &str = "orders/Checked Updates";
/// Ends a run on a quiet server soon.
const SHORT_IDLE: &str = "preman:\n  stopAfter:\n    idleMs: 50\n";
/// Port 1 on this machine: nothing listens there.
const NO_SERVER: &str = "ws://127.0.0.1:1";

fn args(root: String, url: String, selector: &str) -> RunSelectionArgs {
    let vars = [("wsUrl", url), ("orderId", "1001".to_owned())]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect::<IndexMap<_, _>>();
    RunSelectionArgs {
        dir: root.clone(),
        selector: Some(selector.to_owned()),
        cert_base_dir: root,
        timeout_ms: TIMEOUT_MS,
        script_timeout_ms: TIMEOUT_MS,
        vars,
        ..RunSelectionArgs::default()
    }
}

/// A copy of the fixture workspace and the server its requests reach.
struct Orders {
    ws: Clone,
    server: FakeWebSocket,
}

impl Orders {
    fn start() -> Result<Self, Failure> {
        Self::on(FakeWebSocketOptions::default())
    }

    fn on(options: FakeWebSocketOptions) -> Result<Self, Failure> {
        Ok(Self {
            ws: Clone::of(&support::fixtures().join("websocket-ws"))?,
            server: FakeWebSocket::start(options)?,
        })
    }

    /// Saves a request to `path` of the server, with its messages.
    fn add(
        &self,
        name: &str,
        path: &str,
        yaml: &str,
        messages: &[(&str, &str, &str)],
    ) -> Result<String, Failure> {
        let folder = format!(".resources/{name}.resources/messages");
        let mut text =
            format!("$kind: websocket-request\nname: {name}\nurl: \"{{{{wsUrl}}}}{path}\"\n{yaml}");
        if !messages.is_empty() {
            text.push_str(&format!("messages: ./{folder}\n"));
            let dir = self
                .ws
                .path(&format!("postman/collections/orders/{folder}"));
            std::fs::create_dir_all(&dir)?;
            for (name, kind, content) in messages {
                let content = serde_json::to_string(content)?;
                std::fs::write(
                    dir.join(format!("{name}.message.yaml")),
                    format!(
                        "$kind: websocket-message\nname: {name}\ncontentType: {kind}\ncontent: {content}\n"
                    ),
                )?;
            }
        }
        let file = format!("postman/collections/orders/{name}.request.yaml");
        std::fs::write(self.ws.path(&file), text)?;
        Ok(format!("orders/{name}"))
    }

    fn args(&self, selector: &str) -> RunSelectionArgs {
        args(self.ws.root(), self.server.url(""), selector)
    }

    fn try_run(&self, selector: &str) -> Result<RunSelectionResult, PremanError> {
        run_selection(&self.args(selector), RunPorts::default())
    }

    fn run(&self, selector: &str) -> RunSelectionResult {
        self.try_run(selector).expect("a websocket-request runs")
    }

    /// Runs a request whose file has nothing but a url and these lines.
    fn on_path(&self, path: &str, yaml: &str) -> Result<RunSelectionResult, Failure> {
        let selector = self.add("On Path", path, yaml, &[])?;
        Ok(self.run(&selector))
    }
}

fn socket(result: &RunSelectionResult) -> &WebSocketRunOutcome {
    match &result.outcome {
        Some(RunOutcome::WebSocket(socket)) => socket,
        other => panic!("expected a WebSocket outcome, got {other:?}"),
    }
}

fn failure(result: &RunSelectionResult) -> &PremanError {
    socket(result).failure.as_ref().expect("a failure")
}

fn close(result: &RunSelectionResult) -> (u16, &str, &str) {
    let close = socket(result).close.as_ref().expect("a close");
    (close.code, &close.reason, close.ended_by)
}

fn data(result: &RunSelectionResult) -> Vec<Value> {
    let kept = &socket(result).kept;
    kept.iter().map(|message| message.data.clone()).collect()
}

fn warned(result: &RunSelectionResult, words: &str) -> bool {
    let warnings = &socket(result).report.warnings;
    warnings.iter().any(|line| line.contains(words))
}

fn send(names: &[&str]) -> String {
    format!(
        "preman:\n  send: [{}]\n  stopAfter:\n    idleMs: 200\n",
        names.join(", ")
    )
}

#[test]
fn given_a_ticked_message_when_run_then_it_is_sent_and_the_echo_received() -> Result<(), Failure> {
    let orders = Orders::start()?;

    let ran = orders.run(ORDER_UPDATES);

    assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
    let outcome = socket(&ran);
    assert_eq!((outcome.sent, outcome.received), (2, 2));
    assert_eq!(outcome.protocol.as_deref(), Some("orders.v1"));
    assert_eq!(close(&ran), (1000, "", "messages"));
    assert_eq!(
        data(&ran),
        [
            json!({ "action": "subscribe", "orderId": "1001" }),
            json!("AQL/")
        ]
    );
    let binary: Vec<bool> = outcome.kept.iter().map(|message| message.binary).collect();
    assert_eq!(binary, [false, true]);
    // The third saved message is not ticked, so it stays here.
    let received = orders.server.received();
    assert_eq!(received.len(), 2);
    assert_eq!(received[1], Received::Binary(vec![1, 2, 255]));
    assert_eq!(
        orders.server.left(1, LEAVES_WITHIN),
        [Left::Closed(Some(1000), String::new())]
    );
    Ok(())
}

#[test]
fn given_json_with_comments_when_sent_then_they_are_removed() -> Result<(), Failure> {
    let orders = Orders::start()?;

    orders.run(ORDER_UPDATES);

    let Received::Text(sent) = &orders.server.received()[0] else {
        panic!("a text message");
    };
    assert!(
        !sent.contains("//") && !sent.contains("nobodySetThis"),
        "{sent}"
    );
    assert_eq!(
        serde_json::from_str::<Value>(sent)?,
        json!({ "action": "subscribe", "orderId": "1001" })
    );
    Ok(())
}

#[test]
fn given_no_ticked_message_when_run_then_nothing_is_sent_and_no_warning_asks_for_an_answer()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let selector = orders.add(
        "Unticked",
        "/echo",
        SHORT_IDLE,
        &[("Hello", "text", "hello")],
    )?;

    let ran = orders.run(&selector);

    assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
    assert_eq!(socket(&ran).sent, 0);
    assert!(orders.server.received().is_empty());
    assert!(!warned(&ran, "nothing came back"));
    Ok(())
}

#[test]
fn given_a_quiet_server_when_idle_passes_then_the_run_ends_with_exit_0_and_a_warning()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let selector = orders.add(
        "Quiet",
        "/silent",
        &send(&["Hello"]),
        &[("Hello", "text", "hello")],
    )?;

    let ran = orders.run(&selector);

    assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
    assert_eq!(close(&ran), (1000, "", "idle"));
    assert!(warned(
        &ran,
        "1 message sent and nothing came back; a slow server may need a longer preman.stopAfter.idleMs"
    ));
    Ok(())
}

#[test]
fn given_a_close_by_the_server_when_run_then_its_code_picks_the_exit_code() -> Result<(), Failure> {
    let orders = Orders::start()?;

    for (path, code) in [
        ("/close/1000/done", 1000),
        ("/close/1001/bye", 1001),
        ("/close", 1005),
    ] {
        let ran = orders.on_path(path, "")?;
        assert_eq!(ran.exit_code, Exit::Ok, "{path}: {:?}", ran.outcome);
        assert_eq!(close(&ran).0, code);
        assert_eq!(close(&ran).2, "server");
    }
    for (path, message) in [
        (
            "/close/1008/no-token",
            "the server closed the connection with 1008: no-token",
        ),
        (
            "/close/4001/bye",
            "the server closed the connection with 4001: bye",
        ),
    ] {
        let ran = orders.on_path(path, "")?;
        assert_eq!(ran.exit_code, Exit::Business, "{path}");
        assert_eq!(failure(&ran).message, message);
    }
    Ok(())
}

#[test]
fn given_a_drop_without_a_close_frame_when_run_then_it_exits_2() -> Result<(), Failure> {
    let orders = Orders::start()?;

    let ran = orders.on_path("/drop", "")?;

    assert_eq!(ran.exit_code, Exit::Transport);
    assert_eq!(close(&ran).0, 1006);
    assert!(!failure(&ran).message.is_empty());
    Ok(())
}

#[test]
fn given_a_server_that_breaks_the_rules_when_read_then_preman_closes_and_exits_2()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let small = "settings:\n  maxPayload: 1\n";

    for (path, yaml, code) in [
        ("/broken", "", 1002),
        ("/bad-utf8", "", 1007),
        ("/huge/1048577", small, 1009),
    ] {
        let ran = orders.on_path(path, yaml)?;
        assert_eq!(ran.exit_code, Exit::Transport, "{path}: {:?}", ran.outcome);
        let (at, _, by) = close(&ran);
        assert_eq!((at, by), (code, "error"), "{path}");
    }
    let whole = orders.on_path("/huge/1048576", &format!("{small}{SHORT_IDLE}"))?;
    assert_eq!(whole.exit_code, Exit::Ok, "{:?}", socket(&whole).failure);
    Ok(())
}

#[test]
fn given_a_401_at_the_handshake_when_run_then_it_exits_3_with_the_answer_kept()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let script = "scripts:\n  - type: afterResponse\n    language: text/javascript\n    code: |-\n      pm.test(\"refused\", () => {\n        pm.expect(pm.response.code).to.eql(401);\n        pm.expect(pm.response.text()).to.include(\"no token\");\n        pm.expect(pm.response.close).to.eql(undefined);\n      });\n";

    let ran = orders.on_path("/refuse/401", script)?;

    assert_eq!(ran.exit_code, Exit::Business);
    let outcome = socket(&ran);
    assert!(outcome.close.is_none());
    assert_eq!(outcome.handshake.status_code, 401);
    assert_eq!(outcome.handshake.body, "no token");
    assert_eq!(outcome.report.tests.len(), 1);
    assert_eq!(
        outcome.report.tests[0].status,
        TestStatus::Passed,
        "{:?}",
        outcome.report.tests
    );
    Ok(())
}

#[test]
fn given_no_server_when_run_then_exit_2_and_the_scripts_are_named_as_skipped() -> Result<(), Failure>
{
    let orders = Orders::start()?;
    let args = args(orders.ws.root(), NO_SERVER.to_owned(), CHECKED_UPDATES);

    let ran = run_selection(&args, RunPorts::default())?;

    assert_eq!(ran.exit_code, Exit::Transport);
    assert!(warned(&ran, "afterResponse scripts skipped"));
    Ok(())
}

#[test]
fn given_auth_and_scripts_when_run_then_the_token_is_sent_and_the_tests_pass() -> Result<(), Failure>
{
    let orders = Orders::start()?;

    let ran = orders.run(CHECKED_UPDATES);

    assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
    let tests = &socket(&ran).report.tests;
    assert_eq!(tests.len(), 2);
    assert!(
        tests.iter().all(|test| test.status == TestStatus::Passed),
        "{tests:?}"
    );
    let head = orders.server.heads()[0].to_lowercase();
    assert!(
        head.contains("authorization: bearer made-by-a-script"),
        "{head}"
    );
    Ok(())
}

#[test]
fn given_a_collections_auth_and_scripts_when_run_then_the_handshake_inherits_them()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    std::fs::write(
        orders
            .ws
            .path("postman/collections/orders/.resources/definition.yaml"),
        "$kind: collection\nname: orders\nauth:\n  type: bearer\n  credentials:\n    token: \"{{shared}}\"\nscripts:\n  - type: websocket:beforeRequest\n    language: text/javascript\n    code: pm.variables.set(\"shared\", \"inherited\");\n  - type: http:beforeRequest\n    language: text/javascript\n    code: throw new Error(\"for HTTP only\");\n",
    )?;

    let ran = orders.run(ORDER_UPDATES);

    assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
    // Said out loud, as for HTTP: the collection's login goes to the WebSocket's host.
    assert_eq!(
        socket(&ran).report.warnings,
        ["auth inherited from collection orders"]
    );
    let head = orders.server.heads()[0].to_lowercase();
    assert!(head.contains("authorization: bearer inherited"), "{head}");
    Ok(())
}

#[test]
fn given_a_failed_test_in_on_message_when_run_then_it_exits_4() -> Result<(), Failure> {
    let orders = Orders::start()?;
    let yaml = "scripts:\n  - type: onMessage\n    language: text/javascript\n    code: |-\n      pm.test(\"is the second\", () => pm.expect(pm.message.data).to.eql(\"message 2\"));\npreman:\n  stopAfter:\n    maxMessages: 2\n";

    let ran = orders.on_path("/push/2", yaml)?;

    assert_eq!(ran.exit_code, Exit::Test);
    assert!(socket(&ran).failure.is_none());
    let statuses: Vec<TestStatus> = socket(&ran)
        .report
        .tests
        .iter()
        .map(|test| test.status)
        .collect();
    assert_eq!(statuses, [TestStatus::Failed, TestStatus::Passed]);
    Ok(())
}

#[test]
fn given_a_slow_script_when_messages_wait_then_the_time_it_takes_is_not_silence()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    // Each run of the script takes longer than the silence that ends the session.
    let yaml = "scripts:\n  - type: onMessage\n    language: text/javascript\n    code: |-\n      const until = Date.now() + 80;\n      while (Date.now() < until);\npreman:\n  stopAfter:\n    maxMessages: 3\n    idleMs: 50\n";

    let ran = orders.on_path("/push/3", yaml)?;

    assert_eq!(close(&ran).2, "messages", "{:?}", ran.outcome);
    assert_eq!(socket(&ran).received, 3);
    Ok(())
}

#[test]
fn given_a_message_that_cannot_be_sent_when_run_then_exit_1_and_no_connection_opens()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let cases = [
        (
            "Odd Hex",
            ("Frame", "hex", "0ab"),
            &["Frame"][..],
            "message \"Frame\" is not valid hex",
        ),
        (
            "Unknown Name",
            ("Frame", "text", "a"),
            &["Farme"],
            "\"Farme\"",
        ),
        (
            "Unset Variable",
            ("Frame", "text", "{{nobodySetThis}}"),
            &["Frame"],
            "nobodySetThis",
        ),
    ];

    for (name, message, ticked, words) in cases {
        let selector = orders.add(name, "/echo", &send(ticked), &[message])?;
        let error = orders.try_run(&selector).expect_err(name);
        assert_eq!(error.exit_code, Exit::Cli, "{name}");
        let told = format!("{} {}", error.message, error.details.join(" "));
        assert!(told.contains(words), "{name}: {told}");
    }
    assert!(orders.server.heads().is_empty());
    Ok(())
}

#[test]
fn given_a_limit_that_is_no_number_when_run_then_exit_1_names_the_field() -> Result<(), Failure> {
    let orders = Orders::start()?;
    for (field, yaml) in [
        (
            "preman.stopAfter.maxMessages",
            "preman:\n  stopAfter:\n    maxMessages: 0\n",
        ),
        (
            "preman.stopAfter.idleMs",
            "preman:\n  stopAfter:\n    idleMs: -1\n",
        ),
        (
            "preman.stopAfter.maxDurationMs",
            "preman:\n  stopAfter:\n    maxDurationMs: 1.5\n",
        ),
        ("settings.maxPayload", "settings:\n  maxPayload: -1\n"),
        (
            "settings.handshakeTimeout",
            "settings:\n  handshakeTimeout: -1\n",
        ),
    ] {
        let selector = orders.add("Limited", "/echo", yaml, &[])?;
        let error = orders.try_run(&selector).expect_err(field);
        assert_eq!(error.exit_code, Exit::Cli, "{field}");
        assert!(error.message.contains(field), "{field}: {}", error.message);
    }
    Ok(())
}

#[test]
fn given_the_request_timeout_when_shorter_than_the_limit_then_it_ends_the_session_as_time()
-> Result<(), Failure> {
    // Also when the file leaves the limit out, or asks for more than any run gets.
    for (limit, own) in [
        ("", 30_000),
        ("    maxDurationMs: 60000\n", 60_000),
        ("    maxDurationMs: 99999999\n", 1_800_000),
    ] {
        let orders = Orders::start()?;
        let selector = orders.add(
            "Long",
            "/silent",
            &format!("preman:\n  stopAfter:\n    idleMs: 60000\n{limit}"),
            &[],
        )?;
        let started = Instant::now();

        let ran = run_selection(
            &RunSelectionArgs {
                timeout_ms: 300,
                ..orders.args(&selector)
            },
            RunPorts::default(),
        )?;

        assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
        assert_eq!(close(&ran), (1000, "", "time"));
        assert_eq!(
            socket(&ran).report.warnings,
            [format!(
                "the request timeout of 300 ms closed the connection before preman.stopAfter.maxDurationMs ({own} ms)"
            )]
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }
    Ok(())
}

#[test]
fn given_a_session_that_ends_by_itself_when_the_timeout_was_shorter_then_nothing_is_said_of_it()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let own_time = orders.add(
        "Own Time",
        "/silent",
        "preman:\n  stopAfter:\n    idleMs: 60000\n    maxDurationMs: 100\n",
        &[],
    )?;
    let quiet = orders.add(
        "Quiet",
        "/silent",
        "preman:\n  stopAfter:\n    idleMs: 50\n    maxDurationMs: 60000\n",
        &[],
    )?;

    for (selector, by) in [(own_time, "time"), (quiet, "idle")] {
        let ran = orders.run(&selector);
        assert_eq!(close(&ran).2, by);
        assert!(socket(&ran).report.warnings.is_empty(), "{by}");
    }
    Ok(())
}

#[test]
fn given_a_cancel_before_everything_is_sent_when_run_then_the_warning_counts_the_rest()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let selector = orders.add(
        "Three",
        "/echo",
        "preman:\n  send: [One, One, One]\n",
        &[("One", "text", "1")],
    )?;
    let signal = AbortSignal::new();

    let ran = run_selection(
        &orders.args(&selector),
        RunPorts {
            signal: Some(signal.clone()),
            sink: Some(Arc::new(CancelWhen {
                signal,
                now: |event| matches!(event, RunEvent::ResponseHead { .. }),
            })),
            ..RunPorts::default()
        },
    )?;

    assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
    assert_eq!(close(&ran).2, "cancelled");
    assert_eq!(socket(&ran).sent, 0);
    assert!(warned(
        &ran,
        "the connection was closed by a cancel after 0 messages, with 3 messages not sent"
    ));
    Ok(())
}

#[test]
fn given_a_server_that_never_answers_the_handshake_when_the_timeout_passes_then_exit_2()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    // It accepts the connection, in the kernel, and says nothing.
    let mute = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("ws://{}", mute.local_addr()?);
    let selector = orders.add("Mute", "/echo", "settings:\n  handshakeTimeout: 200\n", &[])?;

    let ran = run_selection(&args(orders.ws.root(), url, &selector), RunPorts::default())?;

    assert_eq!(ran.exit_code, Exit::Transport);
    assert!(
        failure(&ran).message.contains("200"),
        "{}",
        failure(&ran).message
    );
    Ok(())
}

#[test]
fn given_messages_left_when_the_time_is_up_then_exit_2_counts_them() -> Result<(), Failure> {
    let orders = Orders::start()?;
    // More than the socket buffers hold, to a server that does not read.
    let big = "x".repeat(8 * 1024 * 1024);
    let selector = orders.add(
        "Stalled",
        "/stall",
        "preman:\n  send: [Big, Big, Big]\n  stopAfter:\n    maxDurationMs: 500\n",
        &[("Big", "text", &big)],
    )?;

    let ran = orders.run(&selector);

    assert_eq!(ran.exit_code, Exit::Transport);
    assert_eq!(close(&ran).2, "time");
    let left = 3 - socket(&ran).sent;
    assert!(left > 0);
    let noun = if left == 1 { "message" } else { "messages" };
    assert_eq!(
        failure(&ran).message,
        format!("{left} {noun} not sent before the time was up")
    );
    Ok(())
}

/// Cancels the run at the first event that `now` picks.
struct CancelWhen {
    signal: AbortSignal,
    now: fn(&RunEvent) -> bool,
}

impl RunEventSink for CancelWhen {
    fn run_id(&self) -> &str {
        "run-1"
    }

    fn emit(&self, event: RunEvent) {
        if (self.now)(&event) {
            self.signal.abort();
        }
    }
}

#[test]
fn given_a_cancel_while_open_when_run_then_it_passes_with_a_warning() -> Result<(), Failure> {
    let orders = Orders::start()?;
    let selector = orders.add(
        "Endless",
        "/push/1",
        "preman:\n  stopAfter:\n    idleMs: 60000\n",
        &[],
    )?;
    let signal = AbortSignal::new();

    let ran = run_selection(
        &orders.args(&selector),
        RunPorts {
            signal: Some(signal.clone()),
            sink: Some(Arc::new(CancelWhen {
                signal,
                now: |event| matches!(event, RunEvent::ResponseFrames { .. }),
            })),
            ..RunPorts::default()
        },
    )?;

    assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
    assert_eq!(close(&ran).2, "cancelled");
    assert!(warned(
        &ran,
        "the connection was closed by a cancel after 1 message"
    ));
    Ok(())
}

#[test]
fn given_a_run_when_watched_then_the_messages_are_frames_and_the_body_is_their_list()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let sink = Collect::new("run-1");

    run_selection(
        &orders.args(ORDER_UPDATES),
        RunPorts {
            sink: Some(sink.clone()),
            bodies: Some(Arc::new(Mutex::new(BodyStore::new()))),
            ..RunPorts::default()
        },
    )?;

    let events = sink.json();
    let events = events.as_array().expect("a list");
    let of = |kind: &str| -> Vec<&Value> {
        events
            .iter()
            .filter(|event| event["type"] == kind)
            .collect()
    };
    assert_eq!(of("request-sent")[0]["sent"]["protocol"], "websocket");
    assert_eq!(of("response-head")[0]["status"], 101);
    let frames: Vec<(&str, bool)> = of("response-frames")
        .into_iter()
        .filter_map(|event| event["frames"].as_array())
        .flatten()
        .map(|frame| {
            (
                frame["event"].as_str().unwrap_or_default(),
                frame["base64"].as_bool().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(frames.len(), 4);
    assert_eq!(
        frames
            .iter()
            .filter(|frame| **frame == ("sent", true))
            .count(),
        1
    );
    assert_eq!(
        frames
            .iter()
            .filter(|frame| **frame == ("received", true))
            .count(),
        1
    );
    assert_eq!(of("stream-end").len(), 1);
    assert_eq!(
        of("stream-end")[0]["close"],
        serde_json::json!({ "code": 1000, "reason": "", "endedBy": "messages" })
    );
    assert_eq!(of("response-body").len(), 1);
    assert!(of("response-failure").is_empty());
    Ok(())
}

fn pem(name: &str) -> Vec<u8> {
    std::fs::read(support::fixtures().join("ssl").join(name)).expect("the fixture certificate")
}

fn over_tls(orders: &Orders, selector: &str, ca: Option<&Path>) -> Result<Exit, Failure> {
    let mut args = orders.args(selector);
    args.tls_certs.extra_ca_certs = ca.map(support::text);
    Ok(run_selection(&args, RunPorts::default())?.exit_code)
}

#[test]
fn given_wss_when_run_then_the_ca_is_checked_unless_the_file_turns_that_off() -> Result<(), Failure>
{
    let orders = Orders::on(FakeWebSocketOptions {
        tls: Some((pem("server.crt"), pem("server.key"))),
        ..FakeWebSocketOptions::default()
    })?;
    let ca = support::fixtures().join("ssl/ca.crt");
    let loose = orders.add(
        "Loose",
        "/push/1",
        &format!("settings:\n  strictSSL: false\n{SHORT_IDLE}"),
        &[],
    )?;

    assert_eq!(over_tls(&orders, ORDER_UPDATES, Some(&ca))?, Exit::Ok);
    assert_eq!(over_tls(&orders, ORDER_UPDATES, None)?, Exit::Transport);
    assert_eq!(over_tls(&orders, &loose, None)?, Exit::Ok);
    Ok(())
}

/// The window's side of an open connection.
struct Hand(std::sync::mpsc::Sender<UnboundedSender<StreamMessage>>);

impl StreamPort for Hand {
    fn opened(&self, inbox: UnboundedSender<StreamMessage>) {
        let _ = self.0.send(inbox);
    }
}

fn type_into(
    inbox: &UnboundedSender<StreamMessage>,
    format: &str,
    text: &str,
) -> Result<(), String> {
    let (done, answer) = std::sync::mpsc::channel();
    inbox
        .send(StreamMessage {
            text: text.to_owned(),
            format: Some(format.to_owned()),
            done,
        })
        .map_err(|_| "the connection closed".to_owned())?;
    answer
        .recv_timeout(LEAVES_WITHIN)
        .map_err(|error| error.to_string())?
        .map_err(|error| error.message)
}

/// Connects as the window does, and gives the open connection to `person`.
fn by_hand(
    orders: &Orders,
    selector: &str,
    person: impl FnOnce(UnboundedSender<StreamMessage>),
) -> RunSelectionResult {
    let (opened, inbox) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            let ports = RunPorts {
                streams: Some(Arc::new(Hand(opened))),
                ..RunPorts::default()
            };
            run_selection(&orders.args(selector), ports).expect("a websocket-request runs")
        });
        person(inbox.recv_timeout(LEAVES_WITHIN).expect("it opened"));
        running.join().expect("the run")
    })
}

#[test]
fn given_a_person_who_connects_when_they_type_messages_then_only_those_are_sent()
-> Result<(), Failure> {
    let orders = Orders::start()?;

    // The saved messages this request ticks stay here, and its limit of two messages is a run's.
    let ran = by_hand(&orders, ORDER_UPDATES, |inbox| {
        let json = "{\"id\": \"{{orderId}}\"} // {{nobodySetThis}}";
        assert_eq!(type_into(&inbox, "json", json), Ok(()));
        assert_eq!(type_into(&inbox, "hex", "0a 06"), Ok(()));
        assert_eq!(type_into(&inbox, "text", "one more"), Ok(()));
        let refused = type_into(&inbox, "hex", "0a 0").unwrap_err();
        assert!(
            refused.contains("the message is not valid hex"),
            "{refused}"
        );
        let unset = type_into(&inbox, "text", "{{nobodySetThis}}").unwrap_err();
        assert!(unset.contains("could not resolve all variables"), "{unset}");
        assert_eq!(type_into(&inbox, "text", "still open"), Ok(()));
    });

    assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
    assert_eq!(close(&ran), (1000, "", "user"));
    assert_eq!(socket(&ran).sent, 4);
    let Received::Text(first) = &orders.server.received()[0] else {
        panic!("a text message");
    };
    assert_eq!(first.trim_end(), "{\"id\": \"1001\"}");
    assert_eq!(
        orders.server.received()[1..],
        [
            Received::Binary(vec![0x0a, 0x06]),
            Received::Text("one more".to_owned()),
            Received::Text("still open".to_owned()),
        ]
    );
    assert_eq!(
        orders.server.left(1, LEAVES_WITHIN),
        [Left::Closed(Some(1000), String::new())]
    );
    Ok(())
}

#[test]
fn given_a_person_who_connects_when_the_limits_of_a_run_pass_then_the_connection_stays_open()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let limits =
        "preman:\n  stopAfter:\n    maxMessages: 1\n    idleMs: 20\n    maxDurationMs: 40\n";
    let selector = orders.add("Quiet", "/echo", limits, &[])?;

    let ran = by_hand(&orders, &selector, |inbox| {
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(type_into(&inbox, "text", "one"), Ok(()));
        assert_eq!(type_into(&inbox, "text", "two"), Ok(()));
    });

    assert_eq!((ran.exit_code, close(&ran)), (Exit::Ok, (1000, "", "user")));
    assert_eq!(socket(&ran).sent, 2);
    assert!(socket(&ran).report.warnings.is_empty());
    Ok(())
}

#[test]
fn given_an_open_connection_when_the_server_closes_then_the_next_message_is_refused()
-> Result<(), Failure> {
    let orders = Orders::start()?;
    let selector = orders.add("Policy", "/close/1008/no-access", "", &[])?;

    let ran = by_hand(&orders, &selector, |inbox| {
        assert!(!inbox.is_closed() || type_into(&inbox, "text", "late").is_err());
        let ended = Instant::now() + LEAVES_WITHIN;
        while !inbox.is_closed() && Instant::now() < ended {
            std::thread::yield_now();
        }
        assert!(type_into(&inbox, "text", "late").is_err());
    });

    assert_eq!(ran.exit_code, Exit::Business);
    assert_eq!(close(&ran), (1008, "no-access", "server"));
    Ok(())
}
