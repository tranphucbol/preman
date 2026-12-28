//! What a review tried to get a credential out of MCP with (record 153): texts cut inside one, echoes
//! under other names, a search that confirms a guess, and masked texts written back changed.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;

use protocol::history::MASK;
use protocol::mcp::McpTextEdit;
use serde_json::{Value, json};

use super::end_to_end::send;
use super::known::Known;
use super::runs::BODY_TEXT_BYTES;
use super::secrets::{edited, mask_answer, mask_matches, masked_file, masked_text, restored};
use super::secrets_tests::{SECRET, asked, hides, refused, run, serving_with};
use super::tools::{Called, Server};

const LEAD: &str = "https://user:";

fn text_of(text: &str) -> String {
    masked_text(&Known::default(), text)
}

fn file_of(text: &str) -> String {
    masked_file(&Known::default(), text)
}

fn written(text: &str, original: &str) -> Option<String> {
    restored(&Known::default(), text, original).ok()
}

/// Answers `body` to every call.
fn body_server(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|read| read == 1) {
                head.push(byte[0]);
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Credentials: true\r\nx-ratelimit-remaining-tokens: 149984\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base
}

fn simple(url: &str, more: &str) -> String {
    format!("$kind: http-request\nname: Token\nurl: \"{url}\"\nmethod: GET\n{more}auth:\n  type: noauth\n")
}

#[test]
fn given_a_credential_in_a_text_of_any_shape_when_masked_then_it_does_not_show() {
    for text in [
        "Authorization: Bearer s3cr3t-value",
        "TRACE / HTTP/1.1\r\nHost: a\r\nAuthorization: Bearer s3cr3t\r\nCookie: sid=s3cr3t\r\n\r\n",
        r#"{"rawHeaders":["Host","a","X-Token","s3cr3t"]}"#,
        r#"{"headers":[{"name":"X-Token","values":["s3cr3t"]}]}"#,
        r#"{"HEADERS":{"token":"s3cr3t"}}"#,
        r#"{"header":[{"key":"token","value":"s3cr3t"}]}"#,
        r#"{"metadata":{"token":"s3cr3t"}}"#,
        r#"{"data":"{\"headers\":{\"Authorization\":\"Bearer s3cr3t\"}}"}"#,
        "expected { authorization: 'Bearer s3cr3t' } to deeply equal {}",
        "https://a/?x=1;token=s3cr3t",
        "https://a/?token=\"s3cr3t\"&x=1",
        "https://a/?token='s3cr3t'",
        "https://a/?token=`s3cr3t`",
        "https://a/?token=<s3cr3t>",
        "https://s3cr3t@a/x",
        "https://s3cr3t:@a/x",
        "https://s3cr3t@a:8080/x",
        "//user:s3cr3t@host/x",
        "see https://user:s3cr3t",
        "https://a/?X-Amz-Signature=s3cr3t&X-Amz-Credential=s3cr3t",
        "https://a/?X-Goog-Signature=s3cr3t",
    ] {
        let shown = text_of(text);
        assert!(!shown.contains("s3cr3t") && shown.contains(MASK), "{text}: {shown}");
        assert_eq!(text_of(&shown), shown, "twice");
    }
    for (field, text) in [
        ("url", "user:s3cr3t@host/x?next=https://b.test/"),
        ("target", "user:s3cr3t@host/x?next=https://b.test/"),
        ("url", "https://s3cr3t@host/x"),
        ("query", "a=1;token=s3cr3t"),
    ] {
        let mut answer = json!({ field: text });
        mask_answer(&Known::default(), &mut answer);
        hides(text, &answer);
    }
}

#[test]
fn given_a_text_with_no_credential_when_masked_then_it_stays() {
    for text in [
        "https://a/?max_tokens=5&next_page_token=abc&pageToken=d&is_private=true",
        "Access-Control-Allow-Credentials: true\nx-ratelimit-remaining-tokens: 149984",
        "listening on http://localhost:8080",
        "mysql://root@db.test/shop",
        "git clone ssh://git@host.test/a.git",
        "open https://host.test/@someone",
        "const url = \"https://a/?token=\" + token + \"&page=2\";",
        "// see user@host.test",
    ] {
        assert_eq!(text_of(text), text);
    }
}

#[test]
fn given_a_login_that_a_window_cuts_when_a_body_is_read_then_no_part_of_it_shows() {
    let body = format!("{} {LEAD}{SECRET}@a.test/x?page=1 and the end", "x".repeat(40_000));
    let serving = serving_with(&simple(&body_server(body.clone()), ""));
    let answer = asked(&serving, "run", run());
    let headers = answer["requests"][0]["headers"].to_string();
    assert!(headers.contains("149984") && headers.contains("true"), "{headers}");
    let handle = &answer["requests"][0]["body"]["handle"];
    let at = body.find(SECRET).unwrap();
    for (offset, length) in [
        (at - 20, 20 + SECRET.len()),
        (at, SECRET.len()),
        (at + 3, 6),
        (at - 5, 8),
    ] {
        let args = json!({ "handle": handle, "offset": offset, "length": length });
        hides("read_body", &asked(&serving, "read_body", args));
    }

    // The first answer ends inside the login, whatever it is made of.
    for password in [SECRET, "1234567890"] {
        let pad = "x".repeat(BODY_TEXT_BYTES - LEAD.len() - password.len() - 1);
        let serving = serving_with(&simple(
            &body_server(format!("{pad} {LEAD}{password}@a.test/x and")),
            "",
        ));
        let answer = asked(&serving, "run", run());
        let text = answer["requests"][0]["body"]["text"].as_str().unwrap();
        assert!(text.ends_with(&format!("{LEAD}{MASK}")), "{}", &text[text.len() - 60..]);
        // So does a window: digits alone could be a port until the `@` after them is read.
        let args = json!({ "handle": answer["requests"][0]["body"]["handle"], "length": BODY_TEXT_BYTES });
        let window = asked(&serving, "read_body", args);
        assert!(!window["text"].as_str().unwrap().contains(password), "{password}");
    }
}

#[test]
fn given_headers_that_start_long_before_the_window_when_a_body_is_read_then_their_values_do_not_show() {
    let pad = "x".repeat(2 * BODY_TEXT_BYTES);
    let body = json!({ "headers": { "a": pad, "authorization": format!("Bearer {SECRET}") } }).to_string();
    let at = body.find("authorization").unwrap();
    let serving = serving_with(&simple(&body_server(body), ""));
    let answer = asked(&serving, "run", run());

    let args = json!({ "handle": answer["requests"][0]["body"]["handle"], "offset": at });

    hides("read_body", &asked(&serving, "read_body", args));
}

#[test]
fn given_a_mock_called_with_a_long_body_when_the_call_is_read_then_a_login_it_cuts_does_not_show() {
    let serving = serving_with(&simple("http://a.test", ""));
    let started = asked(&serving, "start_mock", json!({}));
    let pad = "x".repeat(BODY_TEXT_BYTES - LEAD.len() - SECRET.len() - 1);
    let body = format!("{pad} {LEAD}{SECRET}@a.test/x");
    send(
        started["address"].as_str().unwrap(),
        &format!(
            "POST /profile?a=1;token={SECRET} HTTP/1.1\r\nHost: localhost\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );

    let call = asked(&serving, "read_mock_call", json!({ "id": 1 }));

    hides("query", &call["query"]);
    hides("body", &call["body"]);
}

#[test]
fn given_a_credential_that_comes_back_when_a_request_runs_then_no_name_or_shape_shows_it() {
    // Under names that say nothing, in a raw request and inside a word.
    let echo = format!(
        "GET / HTTP/1.1\r\nAuthorization: Bearer {SECRET}\r\n\r\n{{\"seen\":\"{SECRET}\",\"id\":\"a-{SECRET}-b\"}}"
    );
    let more = format!(
        "headers:
  - key: Authorization
    value: Bearer {SECRET}
scripts:
  - type: afterResponse
    language: text/javascript
    code: |-
      const sent = pm.request.headers.get(\"Authorization\");
      console.log(pm.request.headers.toString());
      console.log(\"Authorization: \" + sent);
      console.log(\"it was\", sent.split(\" \")[1]);
      console.log(encodeURIComponent(sent));
      console.log(pm.request);
      pm.test(\"h\", () => pm.expect(pm.request.headers.toObject()).to.eql({{}}));
      pm.test(\"g\", () => pm.expect({{ seen: sent }}).to.eql({{}}));
"
    );
    let serving = serving_with(&simple(&body_server(echo), &more));

    let answer = asked(&serving, "run", run());

    hides("run", &answer);
    for part in ["sent", "body", "console", "tests"] {
        hides(part, &answer["requests"][0][part]);
    }
}

#[test]
fn given_a_guess_of_a_value_when_searched_with_a_small_limit_then_the_answer_is_as_for_a_wrong_one() {
    let more = format!("headers:\n  - key: Authorization\n    value: Bearer {SECRET}\n");
    let serving = serving_with(&simple(
        &format!("http://a.test/?token={SECRET}#s3cr3t-v,s3cr3t-w"),
        &more,
    ));
    for (name, guess) in [("Zz1", "s3cr3t-v"), ("Zz2", "s3cr3t-w")] {
        std::fs::write(
            format!("{}/postman/collections/admin/{name}.request.yaml", serving.fixture.root),
            simple(&format!("http://a.test/{guess}"), ""),
        )
        .unwrap();
    }
    let ask = |guess: &str, limit: u64| {
        let found = asked(&serving, "search", json!({ "query": guess, "limit": limit }));
        (found["matches"].as_array().unwrap().len(), found["truncated"].clone())
    };

    for limit in [1, 2, 3] {
        assert_eq!(ask("s3cr3t-v", limit), ask("s3cr3t-w", limit), "{limit}");
    }
    assert_eq!(ask("s3cr3t-v", 1), (1, json!(true)));
    assert_eq!(ask("s3cr3t-v", 5), (2, json!(false)));
}

#[test]
fn given_a_guess_a_line_also_shows_when_searched_then_only_what_it_shows_is_counted() {
    let file = "url: https://a.test/s3c?token=s3c-s3c\n";
    let hit = json!({ "file": "f", "line": 1, "preview": "", "offset": 0 });
    let mut found = json!({ "matches": [hit, hit, hit], "truncated": false });

    mask_matches(&Known::default(), &mut found, "s3c", 5, |_| Some(file.to_owned()));

    assert_eq!(found["matches"].as_array().unwrap().len(), 1, "{found}");
}

#[test]
fn given_a_known_value_under_an_ordinary_name_when_written_back_then_it_stays_there_and_goes_nowhere_else() {
    let known = Known::default();
    known.learn(&json!({ "headers": [["X-Token", "known-value"]] }));
    let file =
        "headers:\n  - key: X-Trace\n    value: known-value\n  - key: X-Token\n    value: known-value\nmethod: GET\n";
    let shown = masked_file(&known, file);
    assert!(!shown.contains("known-value"), "{shown}");

    let post = |text: &str| text.replace("GET", "POST");
    assert_eq!(restored(&known, &post(&shown), file).ok().unwrap(), post(file));
    for row in [
        "- key: X-Token\n      value: \"••••••\"",
        "value: \"••••••\"",
        "value: ••••••",
    ] {
        let copied = format!("{shown}body:\n  type: text\n  content: |-\n    {row}\n");
        assert!(restored(&known, &copied, file).is_err(), "{copied}");
    }
}

#[test]
fn given_a_file_in_any_form_when_masked_then_no_credential_shows_and_the_lines_stay() {
    for file in [
        "url: http://a\nheaders:\n  - key: Authorization\n    value: |-\n      Bearer s3cr3t\nmethod: [\n",
        "url: http://a\nheaders:\n  - key: Authorization\n    value:\n      s3cr3t: s3cr3t\nmethod: [\n",
        "url: http://a\r\nheaders:\r\n  - key: Authorization\r\n    value: Bearer s3cr3t\r\nmethod: [\r\n",
        "auth:\n  type: apikey\n  credentials:\n    - key: key\n      value: X-Key\n    - key: value\n      value: s3cr3t\n",
        "auth:\n  type: hawk\n  credentials:\n    - key: authKey\n      value: s3cr3t\n",
        "url: http://a/:token\npathVariables:\n  - key: token\n    value: s3cr3t\n",
        "$kind: collection\nvariables:\n  - key: token\n    value: s3cr3t\n",
        "url: user:s3cr3t@host/x?next=https://b\n",
        "headers:\n  X-Trace: a\n#  Authorization: Bearer s3cr3t\n",
    ] {
        let shown = file_of(file);
        assert!(!shown.contains("s3cr3t") && shown.contains(MASK), "{shown}");
        assert_eq!(shown.lines().count(), file.lines().count(), "{shown}");
    }
}

#[test]
fn given_a_masked_text_when_written_back_then_a_value_goes_under_its_own_name_or_nowhere() {
    let two = "headers:\n  - value: AAA\n    key: Authorization\n  - value: BBB\n    key: X-Api-Key\nmethod: GET\n";
    let shown = file_of(two);
    let first_gone = shown.replace("  - value: \"••••••\"\n    key: Authorization\n", "");
    assert_eq!(
        written(&first_gone, two).unwrap(),
        "headers:\n  - value: BBB\n    key: X-Api-Key\nmethod: GET\n"
    );
    let swapped = shown
        .replace("Authorization", "Z")
        .replace("X-Api-Key", "Authorization")
        .replace("key: Z", "key: X-Api-Key");
    assert_eq!(
        written(&swapped, two).unwrap(),
        "headers:\n  - value: BBB\n    key: X-Api-Key\n  - value: AAA\n    key: Authorization\nmethod: GET\n"
    );
    let described = "headers:\n  - key: Authorization\n    description: first\n    value: AAA\n  - key: X-Api-Key\n    description: second\n    value: BBB\n";
    let moved = |text: &str| {
        text.replace("first", "z")
            .replace("second", "first")
            .replace(": z", ": second")
    };
    assert_eq!(
        written(&moved(&file_of(described)), described).unwrap(),
        moved(described)
    );

    let one = "headers:\n  - key: Authorization\n    value: AAA\nmethod: GET\n";
    let shown = file_of(one);
    for text in [
        shown.replace("Authorization", "X-Trace"),
        shown.replace("Authorization", "X-Api-Key"),
        shown.replace("headers:", "description:"),
        shown.replace("headers:", "queryParams:"),
        format!("{shown}body:\n  type: text\n  content: |-\n    value: \"••••••\"\n"),
        format!("{shown}# value: \"••••••\"\n"),
        shown.replace("GET", "["),
    ] {
        assert!(written(&text, one).is_none(), "{text}");
    }
}

#[test]
fn given_a_text_with_masks_left_as_they_were_when_written_back_then_the_rest_of_the_edit_is_made() {
    for text in [
        "headers:\n  - key: token\n    value: AAA\nqueryParams:\n  - key: token\n    value: BBB\nmethod: GET\n",
        "headers:\n  - key: token\n    enabled: true\n    value: AAA\n  - key: api_key\n    enabled: true\n    value: BBB\nmethod: GET\n",
        "headers:\n  - key: Cookie\n    value: AAA\n  - key: Cookie\n    value: BBB\nmethod: GET\n",
        "headers:\n  - key: Authorization\n    value: |-\n      Bearer AAA\n      more\nmethod: GET\n",
        "url: https://a.test/v1?token=AAA&page=2\r\nheaders:\r\n  - key: Authorization\r\n    value: AAA\r\nmethod: GET\r\n",
        "headers:\n  - key: Authorization\n    value: AAA # keep me\nmethod: GET\n",
        "headers:\n  Authorization: AAA\n  X-A: b\nmethod: GET\n",
        "url: 'https://ann:AAA@a.test/v1'\nmethod: GET\n",
    ] {
        let shown = file_of(text);
        assert!(shown.contains(MASK) && !shown.contains("AAA"), "{shown}");
        assert_eq!(written(&shown, text).unwrap(), text);
        let edited = |text: &str| text.replace("GET", "POST");
        assert_eq!(written(&edited(&shown), text).unwrap(), edited(text));
    }
}

#[test]
fn given_a_url_without_quotes_when_an_agent_edits_around_its_token_then_the_token_stays() {
    let url = "$kind: http-request\nurl: https://a.test/v1?token=AAA&page=2\nmethod: GET\n";
    for (old, new) in [("/v1?", "/v2?"), ("page=2", "page=3")] {
        let edit = McpTextEdit {
            old_text: old.to_owned(),
            new_text: new.to_owned(),
        };
        let text = edited(&Known::default(), url, &[edit]).ok().unwrap();
        assert_eq!(text, url.replace(old, new));
    }
}

#[test]
fn given_a_tab_with_unsaved_changes_when_a_masked_text_is_written_then_it_is_refused_and_edit_tab_named() {
    let file = simple(
        "http://a.test",
        "headers:\n  - key: Authorization\n    value: Bearer OLD\n",
    );
    let newer = file.replace("OLD", "NEW");
    let post = |read: &Value| read["text"].as_str().unwrap().replace("method: GET", "method: POST");
    let args = |text: String| json!({ "request": "admin/Token", "text": text });

    let serving = serving_with(&file);
    *serving.fixture.tab_text.lock().unwrap() = Some(newer.clone());
    let read = asked(&serving, "read_tab", json!({ "tab": "admin/Token" }));
    let answer = refused(&serving, "write_request", args(post(&read)));
    assert!(answer.contains("edit_tab"), "{answer}");
    assert!(serving.fixture.drafts().is_empty());

    // A draft the agent wrote before is what `read_request` reads, and so what the mask stands for.
    let serving = serving_with(&file);
    let first = asked(&serving, "write_request", args(newer.clone()));
    asked(&serving, "write_request", args(post(&first)));
    assert_eq!(serving.fixture.drafts(), [newer.replace("method: GET", "method: POST")]);
}

#[test]
fn given_an_import_without_a_name_when_its_url_has_a_login_then_it_is_refused() {
    let serving = serving_with(&simple("http://a.test", ""));
    for command in [
        format!("curl https://user:{SECRET}@a.test"),
        format!("curl user:{SECRET}@a.test"),
        format!("curl 'user:{SECRET}@a.test?next=https://b.test/'"),
        format!("curl https://{SECRET}@a.test"),
        format!("curl https://{SECRET}:@a.test"),
        format!("curl https://user%3A{SECRET}@a.test"),
        "curl https://{{user}}:{{password}}@a.test".to_owned(),
    ] {
        let args = json!({ "command": command, "into": "admin" });
        let answer = refused(&serving, "import_request", args);
        assert!(answer.contains("`name`") && !answer.contains("s3cr3t"), "{answer}");
    }
    asked(
        &serving,
        "import_request",
        json!({ "command": "curl https://a.test/users/@me", "into": "admin" }),
    );
    let listed = asked(&serving, "list_requests", json!({})).to_string();
    assert!(!listed.contains("s3cr3t"), "{listed}");
}

#[test]
fn given_a_tool_that_panics_with_a_credential_when_answered_then_it_does_not_show() {
    let serving = serving_with(&simple("http://a.test", ""));
    let server = Server::new(Arc::clone(&serving.mcp.shared));
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();

    let answer = runtime.block_on(server.serve("list_requests", Called::default(), |_| {
        panic!("no answer from https://a.test/?access_token={SECRET}")
    }));

    let error = answer.err().unwrap().message.into_owned();
    assert!(!error.contains("s3cr3t") && error.contains(MASK), "{error}");
}

#[test]
fn given_a_variable_with_a_secret_name_when_read_then_no_exception_shows_it() {
    let serving = serving_with(&simple("http://a.test", ""));
    for name in ["RATELIMIT_SECRET", "FB_PAGE_TOKEN", "PAGE_TOKEN"] {
        asked(
            &serving,
            "set_variable",
            json!({ "scope": "environment", "environment": "QC", "key": name, "value": "k3pt-value" }),
        );
    }

    let read = asked(&serving, "get_variables", json!({ "environment": "QC" }));

    let text = read.to_string();
    assert!(
        !text.contains("k3pt-value") && text.contains("RATELIMIT_SECRET"),
        "{text}"
    );
}

#[test]
fn given_one_name_with_two_values_when_their_block_changed_then_it_is_refused_and_edit_tab_named() {
    let two = "headers:\n  - key: Authorization\n    value: AAA\n    description: dev\n  - key: Authorization\n    value: BBB\n    description: prod\n    disabled: true\nmethod: GET\n";
    let row = |more: &str| format!("  - key: Authorization\n    value: \"••••••\"\n    description: {more}\n");
    let (dev, prod) = (row("dev"), row("prod\n    disabled: true"));
    let kafka = "$kind: kafka-request\nmessages:\n  - topic: a\n    headers:\n      - key: token\n        value: AAA\n  - topic: b\n    headers:\n      - key: token\n        value: BBB\n";
    let swapped = file_of(kafka)
        .replace("topic: a", "topic: z")
        .replace("topic: b", "topic: a")
        .replace("topic: z", "topic: b");

    for (text, original) in [
        (format!("headers:\n{prod}{dev}method: GET\n"), two),
        (format!("headers:\n{prod}method: GET\n"), two),
        (format!("headers:\n{dev}{prod}{dev}method: GET\n"), two),
        (swapped, kafka),
    ] {
        let refusal = restored(&Known::default(), &text, original).err().unwrap();
        assert!(refusal.details.concat().contains("edit_tab"), "{text}");
    }
    // The block is as it was, whatever changed around it.
    let around = |text: &str| format!("description: new\n{}", text.replace("GET", "POST"));
    assert_eq!(written(&around(&file_of(two)), two).unwrap(), around(two));
}

#[test]
fn given_one_name_with_two_values_in_two_parts_when_a_row_moved_then_it_is_refused_and_edit_tab_named() {
    let row = |value: &str, more: &str| format!("  - key: api_key\n    value: {value}\n    description: {more}\n");
    let file = |query: &str, headers: &str| {
        let part = |key: &str, rows: &str| {
            if rows.is_empty() {
                String::new()
            } else {
                format!("{key}:\n{rows}")
            }
        };
        format!(
            "{}{}method: GET\n",
            part("queryParams", query),
            part("headers", headers)
        )
    };
    let original = file(&row("QUERY-VALUE", "query"), &row("HEADER-VALUE", "header"));
    let shown = file_of(&original);
    assert!(!shown.contains("-VALUE"), "{shown}");
    let (query, header) = (row("\"••••••\"", "query"), row("\"••••••\"", "header"));
    let both = format!("{query}{header}");

    for text in [
        file("", &both),
        file(&both, ""),
        file(&query, &both),
        file(&both, &header),
        file("", &query),
        file(&header, ""),
        file(&header, &query),
    ] {
        let refusal = restored(&Known::default(), &text, &original).err();
        let refusal = refusal.unwrap_or_else(|| panic!("written: {text}"));
        assert!(refusal.details.concat().contains("edit_tab"), "{text}");
    }
    // Each part is as it was read, or gone, so no value has moved.
    let around = |text: &str| text.replace("GET", "POST");
    assert_eq!(written(&around(&shown), &original).unwrap(), around(&original));
    assert_eq!(
        written(&file("", &header), &original).unwrap(),
        file("", &row("HEADER-VALUE", "header"))
    );
}

#[test]
fn given_a_known_value_in_rows_that_changed_when_written_back_then_it_is_refused() {
    let known = Known::default();
    known.learn(&json!({ "headers": [["X-Token", "known-one"], ["X-Token", "known-two"]] }));
    let file = "headers:\n  - value: known-one\n    key: X-A\n  - value: known-two\n    key: X-B\nmethod: GET\n";
    let shown = masked_file(&known, file);
    let swapped = shown
        .replace("X-A", "Z")
        .replace("X-B", "X-A")
        .replace("key: Z", "key: X-B");

    assert_eq!(restored(&known, &shown, file).ok().unwrap(), file);
    assert!(restored(&known, &swapped, file).is_err());
}

#[test]
fn given_a_url_with_a_token_when_its_page_changed_then_the_refusal_names_edit_tab() {
    let file = "url: https://a.test/v1?token=AAA&page=2\nmethod: GET\n";
    let text = file_of(file).replace("page=2", "page=3");

    let refusal = restored(&Known::default(), &text, file).err().unwrap();

    assert!(refusal.details.concat().contains("edit_tab"));
}

#[test]
fn given_an_answer_with_more_credentials_than_are_kept_when_masked_then_none_shows() {
    let known = Known::default();
    let token = |index: usize| format!("s3cr3t-value-{index:04}");
    let requests: Vec<Value> = (0..400)
        .map(|index| {
            json!({
                "sent": { "url": "http://a.test/", "headers": [["Authorization", format!("Bearer {}", token(index))]] },
                "headers": [["Set-Cookie", format!("sid=cookie-{index:06}; Path=/")]],
                "body": { "text": format!("{{\"seen\":\"{}\"}}", token(index)) },
            })
        })
        .collect();
    let mut answer = json!({ "requests": requests });

    mask_answer(&known, &mut answer);

    assert!(!answer.to_string().contains("s3cr3t"));
}

#[test]
fn given_a_name_that_is_the_same_word_as_a_credential_when_masked_then_the_name_stays() {
    let known = Known::default();
    known.learn(&json!({ "headers": [["X-Token", "customer"], ["X-Token", "supplier"]] }));
    let file = "headers:\n  - key: customer\n    value: a\nvariables:\n  customer: b\ndescription: customer\n";

    let shown = masked_file(&known, file);
    assert_eq!(shown, file.replace("description: customer", "description: ••••••"));
    let mut answer = json!({
        "values": { "customer": 1, "supplier": 2 },
        "rows": [{ "key": "customer", "value": "customer" }],
        "https://a.test/?token=AAA": 1,
        "https://a.test/?token=BBB": 2,
    });
    mask_answer(&known, &mut answer);
    assert_eq!(answer["values"], json!({ "customer": 1, "supplier": 2 }));
    assert_eq!(answer["rows"], json!([{ "key": "customer", "value": MASK }]));
    let text = answer.to_string();
    assert!(!text.contains("AAA") && !text.contains("BBB"), "{text}");
    assert_eq!(answer.as_object().unwrap().len(), 4, "{text}");
}
