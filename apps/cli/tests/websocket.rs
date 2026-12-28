//! `preman run` on a websocket-request: the built binary against a copy of
//! `tests/fixtures/websocket-ws` and the in-process fake server (record 152).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use preman_websocket_fake::{FakeWebSocket, FakeWebSocketOptions};
use serde_json::{Value, json};

const ORDER_UPDATES: &str = "orders/Order Updates";
const ESC: char = '\u{1b}';

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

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

struct Orders {
    dir: tempfile::TempDir,
    server: FakeWebSocket,
}

impl Orders {
    fn start() -> Self {
        Self::on(FakeWebSocketOptions::default())
    }

    fn on(options: FakeWebSocketOptions) -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        copy(&fixtures().join("websocket-ws"), &dir.path().join("ws"));
        let server = FakeWebSocket::start(options).expect("the fake server");
        Self { dir, server }
    }

    /// Saves a request without messages to `path` of the server.
    fn add(&self, name: &str, path: &str, yaml: &str) -> String {
        let file = format!("ws/postman/collections/orders/{name}.request.yaml");
        let text =
            format!("$kind: websocket-request\nname: {name}\nurl: \"{{{{wsUrl}}}}{path}\"\n{yaml}");
        std::fs::write(self.dir.path().join(file), text).expect("a request");
        format!("orders/{name}")
    }

    fn preman(&self, args: &[&str]) -> Output {
        self.command(args)
            .env("NO_COLOR", "1")
            .output()
            .expect("run preman")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_preman"));
        command
            .args(args)
            .args(["-e", "local", "--var"])
            .arg(format!("wsUrl={}", self.server.url("")))
            .current_dir(self.dir.path().join("ws"))
            .env("PREMAN_PROFILE_DIR", self.dir.path().join("profile"))
            .env_remove("FORCE_COLOR");
        command
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The exit code, and that each line is printed in this order.
fn prints(output: &Output, code: i32, lines: &[&str]) {
    let printed = stdout(output);
    assert_eq!(output.status.code(), Some(code), "{printed}");
    let mut rest = printed.as_str();
    for line in lines {
        let at = rest
            .find(line)
            .unwrap_or_else(|| panic!("no {line:?}, in this order, in\n{printed}"));
        rest = &rest[at + line.len()..];
    }
}

#[test]
fn given_ticked_messages_when_run_then_the_answers_print_under_the_connection_and_exit_0() {
    let orders = Orders::start();

    let output = orders.preman(&["run", ORDER_UPDATES]);

    prints(
        &output,
        0,
        &[
            "orders/Order Updates  →  WS /echo",
            "[plaintext]",
            "protocol orders.v1",
            "\"1001\"",
            "binary, shown as base64:\nAQL/",
            "✓ 1000 · sent 2, received 2",
            "ended by messages",
        ],
    );
    assert!(!stdout(&output).contains("↑ sent"));
}

#[test]
fn given_verbose_when_run_then_sent_messages_print_too_with_arrows() {
    let orders = Orders::start();

    let output = orders.preman(&["run", ORDER_UPDATES, "--verbose"]);

    prints(
        &output,
        0,
        &[
            "↑ sent",
            "↓ received",
            "request headers:",
            "response headers:",
        ],
    );
}

#[test]
fn given_no_ticked_message_when_run_then_nothing_is_sent_and_the_output_says_so() {
    let orders = Orders::start();
    let listen = orders.add(
        "Listen",
        "/push/1",
        "preman: {stopAfter: {maxMessages: 1}}\n",
    );

    prints(
        &orders.preman(&["run", &listen]),
        0,
        &["✓ 1000 · sent 0, received 1"],
    );
}

#[test]
fn given_a_close_with_1008_when_run_then_it_exits_3_and_shows_the_reason() {
    let orders = Orders::start();
    let closed = orders.add("Closed", "/close/1008/no-access", "");

    prints(
        &orders.preman(&["run", &closed]),
        3,
        &["✗ 1008 · sent 0, received 0", "1008: no-access"],
    );
}

#[test]
fn given_a_401_at_the_handshake_when_run_then_it_exits_3_and_shows_the_body() {
    let orders = Orders::start();
    let refused = orders.add("Refused", "/refuse/401", "");

    prints(
        &orders.preman(&["run", &refused]),
        3,
        &["WS /refuse/401", "✗ 401", "instead of 101", "no token"],
    );
}

#[test]
fn given_control_characters_from_the_server_when_run_then_the_terminal_gets_none() {
    let orders = Orders::start();
    let escape = orders.add("Escape", "/escape", "");

    let output = orders.preman(&["run", &escape]);
    let report = orders.preman(&["run", &escape, "--json"]);

    prints(
        &output,
        3,
        &["before\\u001b[2Jafter", "1008: before\\u001b[2Jafter"],
    );
    assert!(!stdout(&output).contains(ESC));
    let report: Value = serde_json::from_slice(&report.stdout).expect("a JSON report");
    assert_eq!(report["close"]["reason"], "before\u{1b}[2Jafter");
}

/// A script's log and a test's name hold what the server sent, and JSON leaves U+009B as it is.
#[test]
fn given_control_characters_in_json_logs_and_test_names_when_run_then_only_preman_s_colours_are_left()
 {
    let orders = Orders::start();
    let hostile = orders.add(
        "Hostile",
        "/echo",
        r#"messages: ./.resources/Order Updates.resources/messages
preman: {send: [Subscribe], stopAfter: {maxMessages: 1}}
scripts:
  - type: onMessage
    language: text/javascript
    code: |-
      console.log("log \u001b[2J\u009b2J");
      pm.test("name \u001b[2J\u009b2J\n✓ fake", () => { throw new Error("why \u001b[2J\u009b2J"); });
"#,
    );
    let folder = "ws/postman/collections/orders/.resources/Order Updates.resources/messages";
    std::fs::write(
        orders.dir.path().join(folder).join("Subscribe.message.yaml"),
        "$kind: websocket-message\nname: Subscribe\ncontentType: json\ncontent: \"{\\\"note\\\": \\\"\\x9b2J\\\"}\"\n",
    )
    .expect("the message");

    let output = orders
        .command(&["run", &hostile, "--verbose"])
        .env_remove("NO_COLOR")
        .env("FORCE_COLOR", "1")
        .output()
        .expect("run preman");

    let text = stdout(&output);
    for shown in [
        "\\u009b2J\"",
        "log \\u001b[2J\\u009b2J",
        "name \\u001b[2J\\u009b2J\\n✓ fake",
        "why \\u001b[2J\\u009b2J",
        "\u{1b}[31m✗",
    ] {
        assert!(text.contains(shown), "no {shown:?} in\n{text:?}");
    }
    assert!(
        !text.contains("\u{1b}[2J") && !text.contains('\u{9b}'),
        "{text:?}"
    );
}

#[test]
fn given_json_when_run_then_the_report_holds_the_messages_and_the_close() {
    let orders = Orders::start();

    let output = orders.preman(&["run", ORDER_UPDATES, "--json"]);

    let report: Value = serde_json::from_slice(&output.stdout).expect("a JSON report");
    assert_eq!(report["protocol"], "websocket");
    assert_eq!(report["ok"], true);
    assert_eq!(report["sent"], 2);
    assert_eq!(report["received"], 2);
    assert_eq!(report["leftOut"], 0);
    assert_eq!(report["messages"][1]["data"], "AQL/");
    assert_eq!(report["messages"][1]["type"], "binary");
    assert_eq!(
        report["close"],
        json!({ "code": 1000, "reason": "", "endedBy": "messages" })
    );
    assert!(report.get("response").is_none());
}

#[test]
fn given_a_server_that_says_nothing_back_when_run_then_the_output_and_the_report_warn() {
    let orders = Orders::start();
    let folder = "messages: ./.resources/Order Updates.resources/messages\n";
    let quiet = orders.add(
        "Quiet",
        "/silent",
        &format!("{folder}preman: {{send: [Subscribe], stopAfter: {{idleMs: 50}}}}\n"),
    );

    let output = orders.preman(&["run", &quiet]);
    let report = orders.preman(&["run", &quiet, "--json"]);

    prints(
        &output,
        0,
        &["warn: ", "✓ 1000 · sent 1, received 0", "ended by idle"],
    );
    let report: Value = serde_json::from_slice(&report.stdout).expect("a JSON report");
    assert_eq!(
        report["warnings"].as_array().map(Vec::len),
        Some(1),
        "{report}"
    );
}

#[test]
fn given_wss_and_the_ca_when_run_then_it_connects_over_tls() {
    let pem = |name: &str| std::fs::read(fixtures().join("ssl").join(name)).expect("a pem");
    let orders = Orders::on(FakeWebSocketOptions {
        tls: Some((pem("server.crt"), pem("server.key"))),
        ..FakeWebSocketOptions::default()
    });
    let ca = fixtures().join("ssl/ca.crt");
    let ca = ca.to_str().expect("a path");

    prints(
        &orders.preman(&["run", ORDER_UPDATES, "--ssl-extra-ca-certs", ca]),
        0,
        &["[tls]", "✓ 1000 · sent 2, received 2"],
    );
    prints(
        &orders.preman(&["run", ORDER_UPDATES]),
        2,
        &["✗ no response"],
    );
}
