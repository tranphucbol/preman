//! Every way a url leaves through MCP (record 153): each test runs a tool whose answer holds a url
//! with a credential in its query, and finds the name there and the value nowhere.

use std::io::{Read, Write};
use std::net::TcpListener;

use protocol::history::{HistoryEntry, MASK};
use serde_json::{Value, json};

use super::end_to_end::{Serving, http_fixture, send, serving_in};
use super::runs::BODY_TEXT_BYTES;

pub(super) const SECRET: &str = "s3cr3t-value";
pub(super) const TOKEN_FILE: &str = "postman/collections/admin/Token.request.yaml";
pub(super) const FLOW: &str = "postman/flows/login-profile.flow";
/// Where the credential of `/big` starts, a little before the first window ends.
const CUT_VALUE: usize = BODY_TEXT_BYTES - 4;

/// An HTTP server: `/hop` redirects, `/big` answers more than one window, the rest a short body. The
/// `Location`, the `Link` and the bodies hold a url with the credential.
pub(super) fn server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = format!("{base}/end?access_token={SECRET}&page=2");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|read| read == 1) {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let (status, more, body) = if head.starts_with("GET /hop") {
                ("302 Found", format!("Location: {url}\r\n"), String::new())
            } else if head.starts_with("GET /big") {
                let lead = url.find(SECRET).unwrap();
                let pad = "x".repeat(CUT_VALUE - lead - 1);
                ("200 OK", String::new(), format!("{pad} {url} and the end"))
            } else {
                ("200 OK", String::new(), json!({ "next": url, "page": 2 }).to_string())
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\n{more}Link: <{url}>; rel=\"next\"\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base
}

/// A request that has the credential in its url, by a variable, in its params and in its scripts.
pub(super) fn request(base: &str) -> String {
    format!(
        "$kind: http-request
name: Token
url: \"{base}/hop?access_token={SECRET}&page=1\"
method: GET
queryParams:
  - key: api_token
    value: {SECRET}
  - key: other_token
    value: \"{{{{mine}}}}\"
  - key: tab
    value: main
auth:
  type: noauth
scripts:
  - type: beforeRequest
    language: text/javascript
    code: |-
      console.log(pm.request.url.toString());
      console.log(pm.request.url);
      console.log(\"asked\", {{ url: pm.request.url.toString() }});
      pm.sendRequest(\"{base}/side?access_token={SECRET}\", () => {{}});
"
    )
}

pub(super) fn serving_with(text: &str) -> Serving {
    let (dir, root) = http_fixture();
    std::fs::write(format!("{root}/{TOKEN_FILE}"), text).unwrap();
    let environment = format!("{root}/postman/environments/QC.environment.yaml");
    let before = std::fs::read_to_string(&environment).unwrap();
    std::fs::write(&environment, format!("{before}  - key: mine\n    value: {SECRET}\n")).unwrap();
    serving_in(true, (dir, root))
}

pub(super) fn serving() -> Serving {
    serving_with(&request(&server()))
}

/// `answer` names a credential and does not show it.
pub(super) fn hides(what: &str, answer: &Value) {
    let text = answer.to_string();
    assert!(!text.contains(SECRET), "{what} shows it: {text}");
    assert!(!text.contains("s3cr3t"), "{what} shows a part: {text}");
    // A connection's own mask is a dot shorter.
    assert!(text.contains("•••••"), "{what} has no credential: {text}");
}

pub(super) fn asked(serving: &Serving, tool: &str, args: Value) -> Value {
    let (answer, error) = serving.tool(tool, args);
    assert!(!error, "{tool}: {answer}");
    answer
}

pub(super) fn refused(serving: &Serving, tool: &str, args: Value) -> String {
    let (answer, error) = serving.tool(tool, args);
    assert!(error, "{tool}: {answer}");
    answer.as_str().unwrap_or_default().to_owned()
}

pub(super) fn run() -> Value {
    json!({ "request": "admin/Token", "environment": "QC", "wait_seconds": 30 })
}

#[test]
fn given_a_token_in_a_url_when_a_request_runs_then_no_part_of_the_answer_shows_it() {
    let serving = serving();

    let answer = asked(&serving, "run", run());

    hides("run", &answer);
    let request = &answer["requests"][0];
    let url = request["sent"]["url"].as_str().unwrap();
    for param in ["access_token", "api_token", "other_token"] {
        assert!(url.contains(&format!("{param}={MASK}")), "{url}");
    }
    assert!(url.contains("page=1") && url.contains("tab=main"), "{url}");
    for part in ["sent", "headers", "body", "console", "sideRequests"] {
        hides(part, &request[part]);
    }
    let run_id = answer["runId"].as_str().unwrap();
    hides("wait_run", &asked(&serving, "wait_run", json!({ "run_id": run_id })));
}

#[test]
fn given_a_tab_with_a_token_in_its_url_when_read_and_sent_then_neither_answer_shows_it() {
    let text = request(&server());
    let serving = serving_with(&text);
    *serving.fixture.tab_text.lock().unwrap() = Some(text);

    let read = asked(&serving, "read_tab", json!({ "tab": "admin/Token" }));
    hides("read_tab", &read);
    assert!(read["text"].as_str().unwrap().contains("value: main"));
    let mut args = run();
    let fields = args.as_object_mut().unwrap();
    let tab = fields.remove("request").unwrap();
    fields.insert("tab".to_owned(), tab);
    hides("send_tab", &asked(&serving, "send_tab", args));
}

#[test]
fn given_a_token_in_a_url_that_fails_when_run_then_the_failure_does_not_show_it() {
    for url in [
        format!("http://127.0.0.1:1/?access_token={SECRET}"),
        format!("http://a b/?access_token=one {SECRET}"),
        format!("http://127.0.0.1:1/{{{{nowhere}}}}?access_token={SECRET}"),
    ] {
        let file = format!("$kind: http-request\nname: Token\nurl: \"{url}\"\nmethod: GET\nauth:\n  type: noauth\n");
        let serving = serving_with(&file);

        let (answer, _) = serving.tool("run", run());

        let text = answer.to_string();
        assert!(!text.contains("s3cr3t"), "{text}");
        assert_ne!(answer["exitCode"], 0, "{text}");
    }
}

#[test]
fn given_a_token_in_a_flow_when_it_is_read_run_and_read_back_then_no_answer_shows_it() {
    let base = server();
    let serving = serving_with(&request(&base));
    let file = format!("{}/{FLOW}", serving.fixture.root);
    let flow = std::fs::read_to_string(&file)
        .unwrap()
        .replace("admin/Login.request.yaml", "admin/Token.request.yaml")
        .replacen(
            "\"description\": \"\"",
            &format!("\"description\": \"{base}/doc?access_token={SECRET}\""),
            1,
        );
    std::fs::write(&file, flow).unwrap();

    hides(
        "read_flow",
        &asked(&serving, "read_flow", json!({ "flow": "login-profile" })),
    );
    let answer = asked(
        &serving,
        "run_flow",
        json!({ "flow": "login-profile", "environment": "QC", "inputs": { "http_url": base }, "wait_seconds": 30 }),
    );
    hides("run_flow", &answer);
    let id = answer["runId"].as_str().unwrap();
    hides("wait_run", &asked(&serving, "wait_run", json!({ "run_id": id })));
    hides("read_flow_run", &asked(&serving, "read_flow_run", json!({ "run": id })));
}

fn kept(serving: &Serving) {
    let url = format!("https://api.test/v1?access_token={SECRET}&page=2");
    let entry: HistoryEntry = serde_json::from_value(json!({
        "id": 7, "at": 1, "kind": "request", "name": "Token", "root": serving.fixture.root,
        "runId": "r1", "iteration": 0, "ok": false, "method": "GET", "target": url,
        "sent": { "protocol": "http", "method": "GET", "url": url, "headers": [["Referer", url]] },
        "failure": format!("no answer from {url}"),
        "responseFailure": { "stage": "transport", "message": format!("no answer from {url}"), "details": [url], "trailers": [] },
        "body": { "byteLength": 90, "stored": 90 },
        "console": [{ "level": "log", "text": url, "origin": { "level": "request", "label": "request" } }],
    }))
    .unwrap();
    let body = json!({ "next": url }).to_string();
    serving.fixture.history.lock().unwrap().push((entry, body));
}

#[test]
fn given_a_kept_run_with_a_token_in_its_url_when_the_history_is_read_then_it_does_not_show_it() {
    let serving = serving();
    kept(&serving);

    let listed = asked(&serving, "list_history", json!({}));
    hides("list_history", &listed);
    assert!(listed[0]["target"].as_str().unwrap().ends_with("&page=2"), "{listed}");
    let read = asked(&serving, "read_history", json!({ "id": 7 }));
    hides("read_history", &read);
    for part in ["target", "sent", "failure", "responseFailure", "console", "body"] {
        hides(part, &read[part]);
    }
}

#[test]
fn given_a_token_in_a_kept_url_when_an_agent_filters_by_a_guess_of_it_then_it_learns_nothing() {
    let serving = serving();
    kept(&serving);

    let found = |text: &str| asked(&serving, "list_history", json!({ "text": text }));

    assert_eq!(found("s3cr"), json!([]));
    assert_eq!(found("API.test").as_array().unwrap().len(), 1);
}

#[test]
fn given_a_token_in_a_request_file_when_read_searched_or_copied_then_no_answer_shows_it() {
    let serving = serving();

    let read = asked(&serving, "read_request", json!({ "request": "admin/Token" }));
    hides("read_request", &read);
    assert!(read["text"].as_str().unwrap().contains("\"{{mine}}\""), "{read}");
    let found = asked(&serving, "search", json!({ "query": "access_token" }));
    hides("search", &found);
    let guess = asked(&serving, "search", json!({ "query": "s3cr" }));
    assert_eq!(guess["matches"], json!([]), "{guess}");
    let command = asked(
        &serving,
        "as_command",
        json!({ "request": "admin/Token", "environment": "QC" }),
    );
    hides("as_command", &command);
}

#[test]
fn given_a_draft_with_masked_values_when_written_back_then_it_has_the_real_ones() {
    let text = request(&server());
    let serving = serving_with(&text);
    let read = asked(&serving, "read_request", json!({ "request": "admin/Token" }));
    let edited = read["text"].as_str().unwrap().replace("value: main", "value: other");

    let written = asked(
        &serving,
        "write_request",
        json!({ "request": "admin/Token", "text": edited }),
    );

    hides("write_request", &written);
    let drafts = serving.fixture.drafts();
    assert_eq!(drafts, [text.replace("value: main", "value: other")]);
    hides("run", &asked(&serving, "run", run()));
}

#[test]
fn given_a_text_with_the_mask_when_an_agent_writes_it_then_it_is_refused_and_nothing_changes() {
    let text = request(&server());
    let serving = serving_with(&text);
    *serving.fixture.tab_text.lock().unwrap() = Some(text.clone());
    let masked = format!("https://a.test/?access_token={MASK}");
    let shown = asked(&serving, "read_request", json!({ "request": "admin/Token" }));
    let elsewhere = shown["text"]
        .as_str()
        .unwrap()
        .replace("http://127.0.0.1", "http://a.test");
    let node = json!([{ "op": "set-configuration", "id": "l0gin001", "definition": "url", "value": masked }]);

    for (tool, args) in [
        ("write_request", json!({ "request": "admin/Token", "text": elsewhere })),
        (
            "create_request",
            json!({ "collection": "admin", "name": "New", "protocol": "http", "text": format!("url: {masked}") }),
        ),
        (
            "edit_tab",
            json!({ "tab": "admin/Token", "edits": [{ "old_text": "value: main", "new_text": masked }] }),
        ),
        (
            "edit_tab",
            json!({ "tab": "admin/Token", "edits": [{ "old_text": masked, "new_text": "x" }] }),
        ),
        (
            "import_request",
            json!({ "command": format!("curl '{masked}'"), "into": "admin" }),
        ),
        (
            "set_variable",
            json!({ "scope": "environment", "environment": "QC", "key": "mine", "value": masked }),
        ),
        (
            "run_flow",
            json!({ "flow": "login-profile", "inputs": { "http_url": masked } }),
        ),
        ("edit_flow", json!({ "flow": "login-profile", "ops": node })),
    ] {
        let answer = refused(&serving, tool, args);
        assert!(answer.contains("keeps from agents"), "{tool}: {answer}");
    }
    assert!(serving.fixture.drafts().is_empty());
    let kept = std::fs::read_to_string(format!("{}/{TOKEN_FILE}", serving.fixture.root)).unwrap();
    assert_eq!(kept, text);
}

#[test]
fn given_a_long_body_when_read_in_windows_then_a_value_cut_in_two_shows_in_neither() {
    let base = server();
    let serving = serving_with(&request(&base).replace("/hop?", "/big?"));
    let answer = asked(&serving, "run", run());
    hides("run", &answer);
    let handle = answer["requests"][0]["body"]["handle"].as_str().unwrap();
    let size = BODY_TEXT_BYTES;

    for offset in [0, CUT_VALUE - 20, CUT_VALUE, CUT_VALUE + 3, size] {
        let window = asked(&serving, "read_body", json!({ "handle": handle, "offset": offset }));
        let text = window["text"].as_str().unwrap();
        for piece in ["s3cr3t", "3t-value", "t-value"] {
            assert!(!text.contains(piece), "{offset}: {text}");
        }
        assert!(offset == 0 || text.contains("page=2 and the end"), "{offset}: {text}");
    }
}

#[test]
fn given_a_mock_that_was_called_with_a_token_in_the_url_when_its_calls_are_read_then_none_shows_it() {
    let serving = serving();
    let started = asked(&serving, "start_mock", json!({}));
    let address = started["address"].as_str().unwrap();
    send(
        address,
        &format!(
            "GET /profile?access_token={SECRET}&page=2 HTTP/1.1\r\nHost: localhost\r\nReferer: http://a.test/?token={SECRET}\r\nConnection: close\r\n\r\n"
        ),
    );

    let listed = asked(&serving, "list_mock_calls", json!({}));
    hides("list_mock_calls", &listed);
    let id = &listed["calls"][0]["id"];
    hides(
        "read_mock_call",
        &asked(&serving, "read_mock_call", json!({ "id": id })),
    );
}

#[test]
fn given_a_refusal_that_repeats_a_url_when_answered_then_it_does_not_show_the_token() {
    let serving = serving();

    let answer = refused(
        &serving,
        "run",
        json!({ "request": format!("https://a.test/?access_token={SECRET}") }),
    );

    hides("a refusal", &json!(answer));
}

/// The one place an answer is made is the one that masks it.
#[test]
fn given_the_tools_when_read_then_only_serve_makes_an_answer() {
    let sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/mcp");
    let mut made = Vec::new();
    for entry in std::fs::read_dir(sources).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name == "secrets_tests.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for way in ["CallToolResult::", "CallToolResult {"] {
            made.extend(text.match_indices(way).map(|_| name.clone()));
        }
    }
    assert_eq!(made, ["tools.rs", "tools.rs"]);
}

#[test]
fn given_a_token_in_a_tab_when_an_agent_edits_around_it_then_it_stays_and_a_guess_learns_nothing() {
    let text = request(&server());
    let serving = serving_with(&text);
    *serving.fixture.tab_text.lock().unwrap() = Some(text.clone());
    let edit = |old: &str, new: &str| json!({ "tab": "admin/Token", "edits": [{ "old_text": old, "new_text": new }] });

    let right = refused(&serving, "edit_tab", edit("hop?access_token=s3cr", "x"));
    let wrong = refused(&serving, "edit_tab", edit("hop?access_token=zzzz", "x"));
    assert_eq!(right, wrong);
    let renamed = refused(&serving, "edit_tab", edit("hop?access_token=", "hop?page="));
    assert!(renamed.contains("would show it"), "{renamed}");
    assert!(serving.fixture.drafts().is_empty());

    let answer = asked(&serving, "edit_tab", edit("value: main", "value: other"));
    assert!(!answer.to_string().contains("s3cr3t"), "{answer}");
    assert_eq!(serving.fixture.drafts(), [text.replace("value: main", "value: other")]);
}

#[test]
fn given_a_masked_value_when_its_name_is_changed_in_a_written_text_then_it_is_refused() {
    let text = "$kind: http-request\nurl: https://a.test\nqueryParams:\n  - key: access_token\n    value: s3cr3t-value\nmethod: GET\n";
    let serving = serving_with(text);
    let shown = asked(&serving, "read_request", json!({ "request": "admin/Token" }));
    let renamed = shown["text"]
        .as_str()
        .unwrap()
        .replace("key: access_token", "key: page");

    let answer = refused(
        &serving,
        "write_request",
        json!({ "request": "admin/Token", "text": renamed }),
    );

    assert!(answer.contains("keeps from agents"), "{answer}");
    assert!(serving.fixture.drafts().is_empty());
}

#[test]
fn given_a_password_in_a_connections_url_query_when_read_or_written_back_masked_then_it_stays_hidden_and_kept() {
    let serving = serving();
    let url = format!("postgres://app@db.test:5432/shop?password={SECRET}&connect_timeout=5");
    hides(
        "create_connection",
        &asked(
            &serving,
            "create_connection",
            json!({ "connection": "shop", "kind": "sql", "url": url }),
        ),
    );
    let read = asked(&serving, "read_connection", json!({ "connection": "shop" }));
    hides("read_connection", &read);
    hides("list_connections", &asked(&serving, "list_connections", json!({})));

    let masked = url.replace(SECRET, MASK);
    let answer = refused(
        &serving,
        "edit_connection",
        json!({ "connection": "shop", "url": masked }),
    );
    assert!(answer.contains("masked password"), "{answer}");
    let file = format!("{}/.postman/connections.yaml", serving.fixture.root);
    assert!(std::fs::read_to_string(file).unwrap().contains(SECRET));
}
