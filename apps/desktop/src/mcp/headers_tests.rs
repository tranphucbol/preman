//! Every way a header, a login in a url or a signature leaves through MCP (record 153): the name is in
//! the answer and the value nowhere, while the server got the real one.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use preman_grpc_fake::{FakeGrpc, FakeOptions};
use protocol::history::{HistoryEntry, MASK};
use serde_json::{Value, json};

use super::end_to_end::{fixture_named, send, serving_in};
use super::secrets_tests::{FLOW, SECRET, asked, hides, refused, request, run, serving, serving_with};

const TRACE: &str = "trace-1";

/// Answers what it was sent, and a cookie; `/hop` redirects to a url with a login.
fn echo() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let (seen, at) = (Arc::clone(&heads), host.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|read| read == 1) {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let headers: serde_json::Map<String, Value> = head
                .lines()
                .skip(1)
                .filter_map(|line| line.split_once(": "))
                .map(|(name, value)| (name.to_ascii_lowercase(), json!(value)))
                .collect();
            let hop = head.starts_with("GET /hop");
            seen.lock().unwrap().push(head);
            let status = if hop { "302 Found" } else { "200 OK" };
            let body = json!({ "headers": headers }).to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nLocation: http://user:{SECRET}@{at}/end\r\nSet-Cookie: sid={SECRET}; Path=/\r\nX-Refresh-Token: {SECRET}\r\nX-Trace: {TRACE}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (host, heads)
}

/// A request with a credential in each header that carries one, in the url's login and its signature.
fn with_headers(host: &str) -> String {
    format!(
        "$kind: http-request
name: Token
url: \"http://{host}/hop?sig={SECRET}&Signature={SECRET}&api-key={SECRET}&page=1\"
method: GET
headers:
  - key: Authorization
    value: Bearer {SECRET}
  - key: x-api-key
    value: {SECRET}
  - key: Api-Key
    value: {SECRET}
  - key: X-Access-Token
    value: Bearer {{{{mine}}}}
  - key: X-Trace
    value: {TRACE}
auth:
  type: noauth
scripts:
  - type: afterResponse
    language: text/javascript
    code: |-
      console.log(pm.request.headers);
      console.log(\"got\", pm.response.headers);
      console.log({{ \"Api-Key\": pm.request.headers.get(\"Api-Key\") }});
      pm.sendRequest({{ url: \"http://user:{SECRET}@{host}/side?sig={SECRET}\" }}, () => {{}});
"
    )
}

#[test]
fn given_credentials_in_headers_when_a_request_runs_then_an_agent_reads_their_names_only() {
    let (host, heads) = echo();
    let serving = serving_with(&with_headers(&host));

    let answer = asked(&serving, "run", run());

    hides("run", &answer);
    let request = &answer["requests"][0];
    for part in ["sent", "headers", "body", "console", "sideRequests"] {
        hides(part, &request[part]);
    }
    let sent = request["sent"]["headers"].to_string();
    for name in ["Authorization", "x-api-key", "Api-Key"] {
        assert!(sent.contains(&json!([name, MASK]).to_string()), "{name}: {sent}");
    }
    assert!(sent.contains(&json!(["X-Trace", TRACE]).to_string()), "{sent}");
    let got = request["headers"].to_string().to_lowercase();
    assert!(got.contains(&json!(["set-cookie", MASK]).to_string()), "{got}");
    assert!(got.contains(TRACE), "{got}");
    let run_id = &answer["runId"];
    hides("wait_run", &asked(&serving, "wait_run", json!({ "run_id": run_id })));
    let handle = &request["body"]["handle"];
    hides("read_body", &asked(&serving, "read_body", json!({ "handle": handle })));
    let heads = heads.lock().unwrap().concat();
    assert!(heads.contains(&format!("Bearer {SECRET}")) && heads.contains(&format!("sig={SECRET}")));
}

#[test]
fn given_credentials_in_headers_when_a_tab_is_read_and_sent_then_neither_answer_shows_them() {
    let text = with_headers(&echo().0);
    let serving = serving_with(&text);
    *serving.fixture.tab_text.lock().unwrap() = Some(text);

    hides(
        "read_tab",
        &asked(&serving, "read_tab", json!({ "tab": "admin/Token" })),
    );
    let sent = asked(
        &serving,
        "send_tab",
        json!({ "tab": "admin/Token", "environment": "QC", "wait_seconds": 30 }),
    );
    hides("send_tab", &sent);
    hides("send_tab sent", &sent["requests"][0]["sent"]["headers"]);
}

#[test]
fn given_a_flow_that_hands_headers_on_when_run_and_read_back_then_no_answer_shows_them() {
    let (host, _) = echo();
    let serving = serving_with(&with_headers(&host));
    let file = format!("{}/{FLOW}", serving.fixture.root);
    let flow = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        flow.replace("admin/Login.request.yaml", "admin/Token.request.yaml"),
    )
    .unwrap();

    let answer = asked(
        &serving,
        "run_flow",
        json!({ "flow": "login-profile", "environment": "QC", "inputs": { "http_url": format!("http://{host}") }, "wait_seconds": 30 }),
    );

    hides("run_flow", &answer);
    let run_id = &answer["runId"];
    hides("wait_run", &asked(&serving, "wait_run", json!({ "run_id": run_id })));
    hides(
        "read_flow_run",
        &asked(&serving, "read_flow_run", json!({ "run": run_id })),
    );
}

#[test]
fn given_credentials_in_grpc_metadata_when_run_then_an_agent_reads_their_names_only() {
    let grpc = FakeGrpc::start(FakeOptions::default()).unwrap();
    let (dir, root) = fixture_named("ws");
    let ping = format!("{root}/postman/collections/payment/Ping.request.yaml");
    let text = std::fs::read_to_string(&ping)
        .unwrap()
        .replace("{{grpc_url}}", &grpc.authority)
        .replace(
            "metadata:\n",
            &format!(
                "metadata:\n  - key: authorization\n    value: Bearer {SECRET}\n  - key: x-trace\n    value: {TRACE}\n"
            ),
        );
    std::fs::write(&ping, text).unwrap();
    let serving = serving_in(false, (dir, root));

    let answer = asked(
        &serving,
        "run",
        json!({ "request": "payment/Ping", "environment": "LOCAL", "wait_seconds": 30 }),
    );

    hides("run", &answer);
    let sent = &answer["requests"][0]["sent"]["metadata"];
    assert!(
        sent.to_string().contains(&json!(["authorization", MASK]).to_string()),
        "{sent}"
    );
    assert!(sent.to_string().contains(TRACE), "{sent}");
    let got = &grpc.calls()[0].headers;
    assert!(got.iter().any(|(_, value)| value.contains(SECRET)), "{got:?}");
    hides(
        "read_request",
        &asked(&serving, "read_request", json!({ "request": "payment/Ping" })),
    );
}

#[test]
fn given_a_kept_run_with_credentials_when_the_history_is_read_then_only_their_names_show() {
    let serving = serving();
    let url = format!("https://user:{SECRET}@api.test/v1?signature={SECRET}");
    let entry: HistoryEntry = serde_json::from_value(json!({
        "id": 7, "at": 1, "kind": "request", "name": "Token", "root": serving.fixture.root,
        "runId": "r1", "iteration": 0, "ok": false, "method": "GRPC", "target": url,
        "sent": { "protocol": "grpc", "target": url, "methodPath": "a.B/C", "message": {}, "metadata": [["api-key", SECRET]] },
        "head": { "status": "OK", "headers": [["set-cookie", format!("sid={SECRET}")]], "timings": {}, "streaming": false },
        "failure": format!("no answer from {url}"),
        "responseFailure": { "stage": "transport", "message": "x", "details": [], "trailers": [["x-session-token", SECRET]] },
    }))
    .unwrap();
    serving.fixture.history.lock().unwrap().push((entry, String::new()));

    let listed = asked(&serving, "list_history", json!({}));
    hides("list_history", &listed);
    assert!(listed.to_string().contains("https://user:"), "{listed}");
    let read = asked(&serving, "read_history", json!({ "id": 7 }));
    for part in ["target", "sent", "head", "failure", "responseFailure"] {
        hides(part, &read[part]);
    }
    for name in ["api-key", "set-cookie", "x-session-token"] {
        assert!(read.to_string().contains(name), "{name}: {read}");
    }
    assert_eq!(asked(&serving, "list_history", json!({ "text": "s3cr" })), json!([]));
}

#[test]
fn given_credentials_in_a_request_file_when_read_searched_or_copied_then_only_their_names_show() {
    let serving =
        serving_with(&with_headers("api.test").replace("http://api.test", &format!("http://user:{SECRET}@api.test")));

    let read = asked(&serving, "read_request", json!({ "request": "admin/Token" }));
    hides("read_request", &read);
    let text = read["text"].as_str().unwrap();
    for shown in ["key: Authorization", "Bearer {{mine}}", TRACE, "http://user:"] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
    let guess = asked(&serving, "search", json!({ "query": "Bearer s3cr" }));
    assert_eq!(guess["matches"], json!([]), "{guess}");
    let command = asked(
        &serving,
        "as_command",
        json!({ "request": "admin/Token", "environment": "QC" }),
    );
    hides("as_command", &command);
    for part in ["command", "words"] {
        let part = command[part].to_string();
        assert!(
            part.contains(&format!("Authorization: {MASK}")) && part.contains(TRACE),
            "{part}"
        );
    }
}

#[test]
fn given_masked_headers_when_written_back_then_they_keep_their_values_or_the_text_is_refused() {
    let text = with_headers("api.test").replace("http://api.test", &format!("http://user:{SECRET}@api.test"));
    let serving = serving_with(&text);
    *serving.fixture.tab_text.lock().unwrap() = Some(text.clone());
    let read = asked(&serving, "read_request", json!({ "request": "admin/Token" }));
    let shown = read["text"].as_str().unwrap();
    let write = |text: String| json!({ "request": "admin/Token", "text": text });

    for (was, now) in [
        ("key: Authorization", "key: X-Shown"),
        ("http://user:", "http://user-"),
        ("sig=", "page="),
        ("&page=1", "&page=2"),
    ] {
        let answer = refused(&serving, "write_request", write(shown.replacen(was, now, 1)));
        assert!(answer.contains("keeps from agents"), "{was}: {answer}");
    }
    let edit = |old: &str, new: &str| json!({ "tab": "admin/Token", "edits": [{ "old_text": old, "new_text": new }] });
    let right = refused(&serving, "edit_tab", edit("Bearer s3cr", "x"));
    assert_eq!(right, refused(&serving, "edit_tab", edit("Bearer zzzz", "x")));
    assert!(serving.fixture.drafts().is_empty());

    let trace = |text: &str| text.replace(TRACE, "trace-2");
    hides("write_request", &asked(&serving, "write_request", write(trace(shown))));
    assert_eq!(serving.fixture.drafts(), [trace(&text)]);
}

#[test]
fn given_a_mock_called_with_credentials_when_its_calls_are_read_then_only_their_names_show() {
    let serving = serving();
    let started = asked(&serving, "start_mock", json!({}));
    let raw = format!(
        "GET /profile?sig={SECRET} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {SECRET}\r\nApi-Key: {SECRET}\r\nConnection: close\r\n\r\n"
    );
    send(started["address"].as_str().unwrap(), &raw);

    let listed = asked(&serving, "list_mock_calls", json!({}));
    hides("list_mock_calls", &listed);
    let read = asked(&serving, "read_mock_call", json!({ "id": listed["calls"][0]["id"] }));
    hides("read_mock_call", &read);
    assert!(read.to_string().to_lowercase().contains("api-key"), "{read}");
}

#[test]
fn given_a_token_in_what_an_agent_creates_when_answered_then_it_is_not_repeated() {
    let url = format!("https://user:{SECRET}@a.test/?access_token={SECRET}&page=2");
    let serving = serving();
    *serving.fixture.tab_text.lock().unwrap() = Some(format!("url: {url}"));

    let created = asked(
        &serving,
        "create_request",
        json!({ "collection": "admin", "name": "New", "protocol": "http", "text": format!("$kind: http-request\nname: New\nurl: {url}\nmethod: GET\n") }),
    );
    assert!(!created.to_string().contains(SECRET), "{created}");
    assert!(serving.fixture.drafts()[0].contains(SECRET));

    let command = format!("curl '{url}' -H 'Api-Key: {SECRET}'");
    let unnamed = refused(
        &serving,
        "import_request",
        json!({ "command": command, "into": "admin" }),
    );
    assert!(
        unnamed.contains("a url with a login needs a `name`") && !unnamed.contains(SECRET),
        "{unnamed}"
    );
    let imported = asked(
        &serving,
        "import_request",
        json!({ "command": command, "into": "admin", "name": "Imported" }),
    );
    assert!(!imported.to_string().contains(SECRET), "{imported}");
    hides(
        "read_request",
        &asked(&serving, "read_request", json!({ "request": "admin/Imported" })),
    );
    assert!(!asked(&serving, "list_requests", json!({})).to_string().contains(SECRET));

    let edited = asked(
        &serving,
        "edit_flow",
        json!({ "flow": "login-profile", "ops": [{ "op": "add-node", "id": "note0001", "typeId": "ev/endpoint@3", "pos": { "x": 0.0, "y": 0.0 } }, { "op": "set-configuration", "id": "note0001", "definition": "url", "value": url }] }),
    );
    hides("edit_flow", &edited);
}

#[test]
fn given_a_flow_run_that_stopped_on_a_url_when_runs_are_listed_then_the_token_does_not_show() {
    let serving = serving();
    let row = serde_json::from_value(json!({
        "id": 12, "runId": "flow-run-12", "file": FLOW, "name": "Login", "started": 12, "graphHash": "x",
        "stop": format!("Login failed: no answer from \"http://user:{SECRET}@a.test/?access_token={SECRET}\""),
    }))
    .unwrap();
    serving.fixture.flow_run_rows.lock().unwrap().push(row);

    hides("list_flow_runs", &asked(&serving, "list_flow_runs", json!({})));
}

#[test]
fn given_a_text_with_a_connections_mask_when_an_agent_writes_it_then_it_is_refused() {
    let serving = serving_with(&request("http://a.test"));
    let text = "$kind: http-request\nname: Token\nurl: http://user:•••••@a.test\nmethod: GET\n";

    for (tool, args) in [
        ("write_request", json!({ "request": "admin/Token", "text": text })),
        (
            "create_request",
            json!({ "collection": "admin", "name": "New", "protocol": "http", "text": text }),
        ),
    ] {
        let answer = refused(&serving, tool, args);
        assert!(answer.contains("keeps from agents"), "{tool}: {answer}");
    }
}

/// A server can answer one long line made to be slow to read; an answer may not hang on it.
#[test]
fn given_long_lines_made_to_be_slow_when_masked_then_it_takes_no_time_to_speak_of() {
    const BYTES: usize = 256 * 1024;
    const ENOUGH: std::time::Duration = std::time::Duration::from_secs(10);
    for part in [
        "\"headers\":[",
        "\"headers\":{\"a\":",
        "http://",
        "http://a:",
        "http://a:b/c",
        "http://a:b@",
        "?token=a ",
        "'?token={{",
        "\"http://a/?token=b",
        "%253Ftoken%253D",
        "{\"key\":\"token\",",
    ] {
        let started = std::time::Instant::now();
        let mut answer = json!({ "body": { "text": part.repeat(BYTES / part.len()) }, "console": [part.repeat(BYTES / part.len())] });
        super::secrets::mask_answer(&super::known::Known::default(), &mut answer);
        assert!(started.elapsed() < ENOUGH, "{part}: {:?}", started.elapsed());
    }
}
