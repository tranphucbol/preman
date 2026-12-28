//! What preman says of a WebSocket request without sending it (record 152): its place in the
//! catalog, and what lint finds.

mod support;

use std::path::Path;

use preman_api::catalog::build_catalog;
use preman_api::lint::{LintFinding, LintSeverity, lint_workspace_in};
use support::{Clone, clone_of, collection_path};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/websocket-ws"
);

fn orders(clone: &Clone, segments: &[&str]) -> String {
    let mut all = vec!["orders"];
    all.extend_from_slice(segments);
    collection_path(&clone.root, &all)
}

fn write(path: &str, text: &str) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn given_a_websocket_request_when_listed_then_its_protocol_and_label_say_so() {
    let clone = clone_of(FIXTURE);

    let catalog = build_catalog(&clone.root).unwrap();

    let text = serde_json::to_string(&catalog).unwrap();
    assert!(text.contains("\"protocol\":\"websocket\""), "{text}");
    assert!(text.contains("\"label\":\"WS\""), "{text}");
}

/// Lints one request with these lines and message files.
fn linted(yaml: &str, messages: &[(&str, &str)]) -> Vec<LintFinding> {
    let clone = clone_of(FIXTURE);
    let requests = orders(&clone, &[]);
    std::fs::remove_dir_all(&requests).unwrap();
    write(
        &format!("{requests}/Linted.request.yaml"),
        &format!("$kind: websocket-request\nname: Linted\n{yaml}"),
    );
    for (file, text) in messages {
        write(&format!("{requests}/saved/{file}"), text);
    }
    let shared = format!("{}/shared", clone.root);
    let mut report = lint_workspace_in(&clone.root, &shared).unwrap();
    report
        .requests
        .pop()
        .map_or_else(Vec::new, |request| request.findings)
}

fn rules(findings: &[LintFinding]) -> Vec<(&str, &LintSeverity)> {
    findings
        .iter()
        .map(|finding| (finding.rule, &finding.severity))
        .collect()
}

fn message(kind: &str, content: &str) -> String {
    format!("$kind: websocket-message\nname: M\ncontentType: {kind}\ncontent: \"{content}\"\n")
}

#[test]
fn given_a_whole_request_when_linted_then_nothing_is_said() {
    let findings = linted(
        "url: wss://example.com/orders\nmessages: ./saved\npreman:\n  send: [M]\n  stopAfter: {maxMessages: 1, idleMs: 0, maxDurationMs: 5000}\nsettings: {maxPayload: 0, handshakeTimeout: 0, retryCount: 0, strictSSL: false}\n",
        &[("M.message.yaml", &message("hex", "0a ff"))],
    );
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn given_a_url_that_reaches_no_server_when_linted_then_it_is_an_error() {
    for yaml in ["", "url: ''\n", "url: ftp://example.com\n"] {
        let findings = linted(yaml, &[]);
        assert_eq!(
            rules(&findings),
            [("websocket-url-invalid", &LintSeverity::Error)],
            "{yaml:?}"
        );
    }
    assert!(linted("url: '{{wsUrl}}/x'\n", &[]).is_empty());
}

#[test]
fn given_odd_hex_when_linted_then_the_message_is_named() {
    let findings = linted(
        "url: ws://x\nmessages: ./saved\n",
        &[
            ("M.message.yaml", &message("hex", "0ab")),
            ("Later.message.yaml", &message("hex", "{{bytes}}")),
        ],
    );
    assert_eq!(
        rules(&findings),
        [("websocket-message-invalid", &LintSeverity::Error)]
    );
    assert!(
        findings[0]
            .message
            .starts_with("message \"M\" is not valid hex"),
        "{}",
        findings[0].message
    );
}

#[test]
fn given_messages_that_are_not_there_when_linted_then_each_is_said() {
    let missing = linted("url: ws://x\nmessages: ./gone\n", &[]);
    assert_eq!(
        rules(&missing),
        [("websocket-messages-folder", &LintSeverity::Warning)]
    );
    assert!(missing[0].message.contains("\"./gone\""));

    let outside = linted("url: ws://x\nmessages: ../../../../..\n", &[]);
    assert_eq!(
        rules(&outside),
        [("websocket-messages-folder", &LintSeverity::Error)]
    );

    let unknown = linted(
        "url: ws://x\nmessages: ./saved\npreman: {send: [Mm]}\n",
        &[("M.message.yaml", &message("text", "x"))],
    );
    assert_eq!(
        rules(&unknown),
        [("websocket-message-unknown", &LintSeverity::Error)]
    );
    assert!(unknown[0].remedy.contains("saved message: M"));
}

#[test]
fn given_a_limit_no_run_takes_when_linted_then_the_field_is_named() {
    let findings = linted(
        "url: ws://x\npreman: {stopAfter: {maxMessages: 0, idleMs: 1.5}}\nsettings: {maxPayload: -1}\n",
        &[],
    );
    let fields: Vec<_> = findings
        .iter()
        .map(|finding| (finding.rule, finding.field.as_deref().unwrap()))
        .collect();
    assert_eq!(
        fields,
        [
            ("websocket-limit-invalid", "preman.stopAfter.maxMessages"),
            ("websocket-limit-invalid", "preman.stopAfter.idleMs"),
            ("websocket-limit-invalid", "settings.maxPayload"),
        ]
    );
}

#[test]
fn given_auth_or_scripts_when_linted_then_it_warns_that_postman_may_drop_them() {
    let findings = linted(
        "url: ws://x\nauth: {type: noauth}\nscripts: [{type: onMessage, code: '1'}]\n",
        &[],
    );
    assert_eq!(
        rules(&findings),
        [("websocket-postman-drops", &LintSeverity::Warning); 2]
    );
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("may drop"))
    );
}

#[test]
fn given_retries_and_the_handshakes_own_headers_when_linted_then_they_are_said_to_do_nothing() {
    let findings = linted(
        "url: ws://x\nsettings: {retryCount: 3}\nheaders: [{key: sec-websocket-key, value: a}, {key: Sec-WebSocket-Protocol, value: a}]\n",
        &[],
    );
    assert_eq!(
        rules(&findings),
        [
            ("websocket-retry-ignored", &LintSeverity::Warning),
            ("websocket-header-ignored", &LintSeverity::Warning),
        ]
    );
}

#[test]
fn given_a_script_that_does_not_parse_when_linted_then_it_is_an_error() {
    let findings = linted(
        "url: ws://x\nscripts: [{type: onMessage, code: 'const ='}]\n",
        &[],
    );
    assert!(
        rules(&findings).contains(&("script-syntax", &LintSeverity::Error)),
        "{findings:#?}"
    );
}

#[test]
fn given_a_mistyped_key_of_premans_own_when_linted_then_it_is_said_to_be_ignored() {
    let findings = linted(
        "url: ws://x\nid: known-to-postman\npreman: {sends: [A], stopAfter: {messages: 2, idleMs: 50}}\n",
        &[],
    );

    let said: Vec<_> = findings
        .iter()
        .map(|finding| (finding.rule, finding.field.as_deref().unwrap_or_default()))
        .collect();
    assert_eq!(
        said,
        [
            ("websocket-unknown-key", "preman.sends"),
            ("websocket-unknown-key", "preman.stopAfter.messages"),
        ]
    );
    assert_eq!(findings[0].severity, LintSeverity::Warning);
    assert!(
        findings[1]
            .remedy
            .contains("maxMessages, idleMs, maxDurationMs")
    );
}
