//! The texts the runner parses before it sends anything, judged by lint as the runner judges them
//! (record 123): a gRPC message, GraphQL variables, a json body and the request's scripts. Each
//! test breaks one file of a cloned fixture.

mod support;

use preman_api::lint::{LintAt, LintFinding, LintSeverity, lint_workspace_in};
use support::{FIXTURE_HTTP_WS, FIXTURE_WS, clone_of, collection_path, read};

fn findings_of(root: &str, name: &str) -> Vec<LintFinding> {
    let shared = tempfile::tempdir().unwrap();
    let report = lint_workspace_in(root, &shared.path().to_string_lossy()).unwrap();
    let suffix = format!("/{name}.request.yaml");
    report
        .requests
        .into_iter()
        .find(|request| request.file.ends_with(&suffix))
        .map(|request| request.findings)
        .unwrap_or_default()
}

fn rules_of(findings: &[LintFinding]) -> Vec<(&str, Option<&str>)> {
    findings
        .iter()
        .map(|finding| (finding.rule, finding.field.as_deref()))
        .collect()
}

/// The http fixture with one more request in it.
fn http_with(name: &str, request: &str) -> support::Clone {
    let ws = clone_of(FIXTURE_HTTP_WS);
    let file = collection_path(&ws.root, &["admin", &format!("{name}.request.yaml")]);
    std::fs::write(file, request).unwrap();
    ws
}

fn http_request(name: &str, body: &str) -> String {
    format!(
        "$kind: http-request\nname: {name}\nurl: http://127.0.0.1:1/echo\nmethod: POST\n{body}auth:\n  type: noauth\norder: 2000\n"
    )
}

/// The gRPC fixture with Echo's message replaced.
fn echo_with_message(content: &str) -> support::Clone {
    let ws = clone_of(FIXTURE_WS);
    let file = collection_path(&ws.root, &["payment", "Echo.request.yaml"]);
    let text = read(&file);
    let start = text.find("  content: |-\n").unwrap();
    let end = text.find("metadata:").unwrap();
    let indented: String = content
        .lines()
        .map(|line| format!("    {line}\n"))
        .collect();
    let edited = format!(
        "{}  content: |-\n{indented}{}",
        &text[..start],
        &text[end..]
    );
    std::fs::write(file, edited).unwrap();
    ws
}

#[test]
fn given_a_message_the_runner_rejects_when_linted_then_message_json_invalid() {
    let ws = echo_with_message("{\n  \"text\": \"{{greeting}}\"\n  \"amount\": \"1\"\n}");
    let findings = findings_of(&ws.root, "Echo");
    assert_eq!(
        rules_of(&findings),
        [("message-json-invalid", Some("message.content"))]
    );
    let finding = &findings[0];
    assert_eq!(finding.severity, LintSeverity::Error);
    assert_eq!(finding.at, Some(LintAt { line: 3, column: 3 }));
    assert_eq!(
        finding.message,
        "message.content is not valid JSON at line 3, column 3: expected ',' or '}' after property value"
    );
    assert_eq!(
        finding.remedy,
        "fix the JSON; the request fails before it is sent"
    );
}

#[test]
fn given_a_message_with_comments_when_linted_then_nothing() {
    let ws = echo_with_message(
        "{\n  // who says it\n  \"text\": \"{{greeting}}\", /* why */\n  \"amount\": {{amount}}\n}",
    );
    assert_eq!(rules_of(&findings_of(&ws.root, "Echo")), []);
}

#[test]
fn given_a_message_the_runner_rejects_when_parsed_by_the_runner_then_it_fails_too() {
    let broken = "{\n  \"a\": 1,\n}";
    assert!(preman_grpc::message::parse_message_body(broken, "Echo").is_err());
    let ws = echo_with_message(broken);
    assert_eq!(
        rules_of(&findings_of(&ws.root, "Echo")),
        [("message-json-invalid", Some("message.content"))]
    );
}

#[test]
fn given_an_empty_message_when_linted_then_nothing_as_the_runner_sends_braces() {
    assert!(preman_grpc::message::parse_message_body("   ", "Echo").is_ok());
    let ws = echo_with_message("   ");
    assert_eq!(rules_of(&findings_of(&ws.root, "Echo")), []);
}

#[test]
fn given_graphql_variables_with_a_trailing_comma_when_linted_then_body_graphql_variables_invalid() {
    let body = "body:\n  type: graphql\n  graphql:\n    query: \"query { me { id } }\"\n    variables: |-\n      {\n        \"id\": \"{{id}}\",\n      }\n";
    let ws = http_with("Graph", &http_request("Graph", body));
    let findings = findings_of(&ws.root, "Graph");
    assert_eq!(
        rules_of(&findings),
        [(
            "body-graphql-variables-invalid",
            Some("body.graphql.variables")
        )]
    );
    assert_eq!(findings[0].severity, LintSeverity::Error);
    assert_eq!(findings[0].at.map(|at| at.line), Some(3));
}

#[test]
fn given_a_json_body_with_a_comment_when_linted_then_body_json_comment_warns() {
    let body = "body:\n  type: json\n  content: |-\n    {\n      // the user\n      \"user\": \"{{user}}\"\n    }\n";
    let ws = http_with("Commented", &http_request("Commented", body));
    let findings = findings_of(&ws.root, "Commented");
    assert_eq!(
        rules_of(&findings),
        [("body-json-comment", Some("body.content"))]
    );
    assert_eq!(findings[0].severity, LintSeverity::Warning);
    assert_eq!(
        findings[0].message,
        "body.content has a comment at line 2, column 3; a json body is sent as written, so the server receives it"
    );
    assert_eq!(
        findings[0].remedy,
        "remove it; only gRPC messages and GraphQL variables may carry comments"
    );
}

#[test]
fn given_a_json_body_with_a_comment_and_a_missing_comma_when_linted_then_both_rules() {
    let body = "body:\n  type: json\n  content: |-\n    {\n      \"a\": 1 // one\n      \"b\": 2 /* two */\n    }\n";
    let ws = http_with("Both", &http_request("Both", body));
    let findings = findings_of(&ws.root, "Both");
    assert_eq!(
        rules_of(&findings),
        [
            ("body-json-comment", Some("body.content")),
            ("body-json-invalid", Some("body.content")),
        ]
    );
    assert!(
        findings[0].message.contains(", and 1 more;"),
        "{}",
        findings[0].message
    );
    assert_eq!(findings[1].severity, LintSeverity::Warning);
    assert_eq!(findings[1].at, Some(LintAt { line: 3, column: 3 }));
}

#[test]
fn given_an_xml_body_that_is_not_json_when_linted_then_nothing() {
    let body = "body:\n  type: xml\n  content: \"<a>{ not json // here</a>\"\n";
    let ws = http_with("Xml", &http_request("Xml", body));
    assert_eq!(rules_of(&findings_of(&ws.root, "Xml")), []);
}

#[test]
fn given_a_bare_token_value_when_linted_then_nothing() {
    let body = "body:\n  type: json\n  content: |-\n    {\n      {{key}}: {{value}},\n      \"n\": -{{n}},\n      \"list\": [{{a}}{{b}}, {{c}}],\n      \"url\": \"{{host}}/x\"\n    }\n";
    let ws = http_with("Tokens", &http_request("Tokens", body));
    assert_eq!(rules_of(&findings_of(&ws.root, "Tokens")), []);
}

#[test]
fn given_an_error_right_after_a_token_when_linted_then_nothing() {
    let body = "body:\n  type: json\n  content: |-\n    {\"a\": {{a}}\"b\": 1}\n";
    let ws = http_with("After", &http_request("After", body));
    assert_eq!(rules_of(&findings_of(&ws.root, "After")), []);
}

#[test]
fn given_a_script_that_does_not_parse_when_linted_then_script_syntax_names_its_event() {
    let scripts = "body:\n  type: none\nscripts:\n  - type: afterResponse\n    language: text/javascript\n    code: |-\n      const body = pm.response.json();\n      pm.test(\"ok\", () => {\n        pm.expect(body.ok).to.equal(true));\n      });\n  - type: beforeRequest\n    language: text/javascript\n    code: \"   \"\n";
    let ws = http_with("Scripted", &http_request("Scripted", scripts));
    let findings = findings_of(&ws.root, "Scripted");
    assert_eq!(
        rules_of(&findings),
        [("script-syntax", Some("scripts.afterResponse"))]
    );
    assert_eq!(findings[0].severity, LintSeverity::Error);
    assert_eq!(findings[0].at.map(|at| at.line), Some(3));
    assert!(
        findings[0]
            .message
            .starts_with("scripts.afterResponse does not parse at line 3, column "),
        "{}",
        findings[0].message
    );
}

#[test]
fn given_a_script_of_the_other_protocol_when_linted_then_it_is_not_judged() {
    let scripts = "body:\n  type: none\nscripts:\n  - type: grpc:beforeInvoke\n    language: text/javascript\n    code: \"(\"\n";
    let ws = http_with("Other", &http_request("Other", scripts));
    assert_eq!(rules_of(&findings_of(&ws.root, "Other")), []);
}

#[test]
fn given_only_json_body_warnings_when_linted_then_no_errors_are_counted() {
    let body = "body:\n  type: json\n  content: \"{ // note\\n}\"\n";
    let ws = http_with("Warned", &http_request("Warned", body));
    let shared = tempfile::tempdir().unwrap();
    let report = lint_workspace_in(&ws.root, &shared.path().to_string_lossy()).unwrap();
    assert_eq!(report.errors, 0);
    assert!(report.warnings >= 1);
}

#[test]
fn given_a_finding_without_a_position_when_serialized_then_at_is_absent() {
    let ws = clone_of(FIXTURE_HTTP_WS);
    let findings = findings_of(&ws.root, "Profile");
    let json = serde_json::to_string(&findings).unwrap();
    assert!(!findings.is_empty());
    assert!(!json.contains("\"at\""), "{json}");
}

#[test]
fn given_a_finding_with_a_position_when_serialized_then_at_follows_the_remedy() {
    let ws = echo_with_message("{\"a\" 1}");
    let findings = findings_of(&ws.root, "Echo");
    let json = serde_json::to_string(&findings[0]).unwrap();
    assert!(
        json.ends_with(",\"at\":{\"line\":1,\"column\":6}}"),
        "{json}"
    );
}

#[test]
fn given_a_kafka_request_when_linted_then_its_auth_preman_key_headers_and_values_are_judged() {
    let ws = http_with(
        "Kafka Lint",
        "$kind: kafka-request\nname: Kafka Lint\nurl:\n  - localhost:9092\nmode: producer\nauth:\n  type: bearer\nmessages:\n  - $kind: kafka-message\n    name: one\n    topic: orders\n    key:\n      contentType: text\n      content: k\n    value:\n      contentType: json\n      content: '{ not json'\n    headers:\n      - key: source\n        value: a\n      - key: source\n        value: b\n  - $kind: kafka-message\n    name: two\n    topic: orders\n    value:\n      content: |-\n        {\n          // the order\n          \"id\": \"o-1\"\n        }\n    preman:\n      value:\n        format: protobuf\n        proto: order.proto\n        message: shop.v1.Order\n  - $kind: kafka-message\n    name: three\n    topic: orders\n    value:\n      content: '{ id: 1 }'\n    preman:\n      value:\n        format: avro\norder: 2001\n",
    );

    let findings = findings_of(&ws.root, "Kafka Lint");

    assert_eq!(
        rules_of(&findings),
        [
            ("kafka-auth-unsupported", Some("auth.type")),
            ("kafka-header-repeated", Some("messages[0].headers")),
            ("body-json-invalid", Some("messages[0].value.content")),
            ("kafka-preman-fields", Some("messages[1].preman")),
            ("kafka-preman-fields", Some("messages[2].preman")),
            ("message-json-invalid", Some("messages[2].value.content")),
        ]
    );
    let severity = |rule: &str| {
        findings
            .iter()
            .find(|finding| finding.rule == rule)
            .map(|finding| finding.severity)
    };
    assert_eq!(
        severity("kafka-auth-unsupported"),
        Some(LintSeverity::Error)
    );
    assert_eq!(severity("kafka-preman-fields"), Some(LintSeverity::Warning));
    assert_eq!(severity("message-json-invalid"), Some(LintSeverity::Error));
}

#[test]
fn given_a_consumer_that_never_stops_and_reads_no_topic_when_linted_then_both_are_errors() {
    let ws = http_with(
        "Kafka Read Lint",
        "$kind: kafka-request\nname: Kafka Read Lint\nurl:\n  - localhost:9092\nmode: consumer\nauth:\n  type: noauth\ntopics:\n  - name: orders\n    disabled: true\nstartPosition:\n  type: end\npreman:\n  stopAfter: never\norder: 2002\n",
    );

    let findings = findings_of(&ws.root, "Kafka Read Lint");

    assert_eq!(
        rules_of(&findings),
        [
            ("kafka-read-no-topic", Some("topics")),
            ("kafka-preman-fields", Some("preman")),
            ("kafka-read-unbounded", Some("preman.stopAfter")),
        ]
    );
    assert!(
        findings
            .iter()
            .filter(|finding| finding.rule != "kafka-preman-fields")
            .all(|finding| finding.severity == LintSeverity::Error)
    );
}

#[test]
fn given_a_consumer_that_never_stops_within_a_time_when_linted_then_only_the_preman_key_is_noted() {
    let ws = http_with(
        "Kafka Tail Lint",
        "$kind: kafka-request\nname: Kafka Tail Lint\nurl:\n  - localhost:9092\nmode: consumer\nauth:\n  type: noauth\ntopics:\n  - name: orders\nstartPosition:\n  type: end\nstopAfter:\n  maxDurationMs: 60000\npreman:\n  stopAfter: never\n  filter:\n    valueContains: paid\norder: 2003\n",
    );

    let findings = findings_of(&ws.root, "Kafka Tail Lint");

    assert_eq!(
        rules_of(&findings),
        [("kafka-preman-fields", Some("preman"))]
    );
}

const ON_A_CONNECTION: &str =
    "$kind: kafka-request\nname: On Connection\nmode: consumer\ntopics:\n  - name: orders\n";
const EVENTS_CONNECTION: &str = "orders_events:\n  kind: kafka\n  brokers:\n    - localhost:9092\n";

fn on_a_connection(rest: &str) -> Vec<LintFinding> {
    let ws = http_with("On Connection", &format!("{ON_A_CONNECTION}{rest}"));
    std::fs::create_dir_all(format!("{}/.postman", ws.root)).unwrap();
    std::fs::write(
        format!("{}/.postman/connections.yaml", ws.root),
        EVENTS_CONNECTION,
    )
    .unwrap();
    findings_of(&ws.root, "On Connection")
}

#[test]
fn given_a_consumer_on_a_connection_when_linted_then_neither_its_key_nor_the_folders_auth_counts() {
    let findings = on_a_connection("preman:\n  connection: orders_events\n");

    assert_eq!(rules_of(&findings), []);
}

#[test]
fn given_a_connection_the_workspace_has_not_when_linted_then_it_is_an_error_with_the_candidates() {
    let findings = on_a_connection("preman:\n  connection: refunds\n");

    assert_eq!(
        rules_of(&findings),
        [("kafka-connection-unknown", Some("preman.connection"))]
    );
    assert_eq!(findings[0].severity, LintSeverity::Error);
    assert_eq!(findings[0].message, "no connection named \"refunds\"");
    assert!(findings[0].remedy.contains("orders_events"));
}

#[test]
fn given_a_connection_beside_the_requests_own_brokers_when_linted_then_the_fields_are_named() {
    let findings = on_a_connection(
        "url:\n  - localhost:9092\nsettings:\n  strictSSL: false\npreman:\n  connection: orders_events\n",
    );

    assert_eq!(
        rules_of(&findings),
        [("kafka-connection-mixed", Some("url"))]
    );
    assert!(findings[0].message.contains("url, settings.strictSSL"));
}

#[test]
fn given_a_kafka_request_without_auth_under_a_bearer_collection_when_linted_then_the_inherited_auth_is_an_error()
 {
    let ws = http_with(
        "Kafka Inherit Lint",
        "$kind: kafka-request\nname: Kafka Inherit Lint\nurl:\n  - localhost:9092\nmode: producer\nmessages:\n  - $kind: kafka-message\n    name: one\n    topic: orders\n    value:\n      contentType: text\n      content: hello\norder: 2004\n",
    );

    let findings = findings_of(&ws.root, "Kafka Inherit Lint");

    assert_eq!(rules_of(&findings), [("kafka-auth-unsupported", None)]);
    assert_eq!(findings[0].severity, LintSeverity::Error);
    assert_eq!(
        findings[0].message,
        "auth type \"bearer\", inherited from collection admin, is not supported for a Kafka request; it throws before it connects"
    );
    assert_eq!(
        findings[0].remedy,
        "give the request its own auth, one of: noauth, sasl"
    );
}

#[test]
fn given_a_kafka_request_with_its_own_noauth_under_a_bearer_collection_when_linted_then_nothing_is_reported()
 {
    let ws = http_with(
        "Kafka Own Auth Lint",
        "$kind: kafka-request\nname: Kafka Own Auth Lint\nurl:\n  - localhost:9092\nmode: producer\nauth:\n  type: noauth\nmessages:\n  - $kind: kafka-message\n    name: one\n    topic: orders\n    value:\n      contentType: text\n      content: hello\norder: 2005\n",
    );

    assert_eq!(findings_of(&ws.root, "Kafka Own Auth Lint"), Vec::new());
}

#[test]
fn given_a_consumer_topic_that_is_a_pattern_when_linted_then_it_is_an_error() {
    let ws = http_with(
        "Kafka Pattern Lint",
        "$kind: kafka-request\nname: Kafka Pattern Lint\nurl:\n  - localhost:9092\nmode: consumer\nauth:\n  type: noauth\ntopics:\n  - name: payments\n  - name: ^orders-.*\nstartPosition:\n  type: end\nstopAfter:\n  maxDurationMs: 1000\norder: 2006\n",
    );

    let findings = findings_of(&ws.root, "Kafka Pattern Lint");

    assert_eq!(
        rules_of(&findings),
        [("kafka-topic-pattern", Some("topics[1].name"))]
    );
    assert_eq!(findings[0].severity, LintSeverity::Error);
    assert_eq!(
        findings[0].message,
        "topic \"^orders-.*\" is a pattern; preman reads named topics only, so running it fails"
    );
}

const CACHE: &str = "cache:\n  kind: redis\n  url: redis://localhost:6379\n";

/// The http fixture with one Redis request, and the connection it names.
fn redis_with(request: &str) -> support::Clone {
    redis_beside(request, CACHE)
}

fn redis_beside(request: &str, connections: &str) -> support::Clone {
    let ws = http_with("Orders", request);
    let postman = format!("{}/.postman", ws.root);
    std::fs::create_dir_all(&postman).unwrap();
    std::fs::write(format!("{postman}/connections.yaml"), connections).unwrap();
    ws
}

fn redis_request(command: &str, settings: &str) -> String {
    let command: String = command.lines().map(|line| format!("  {line}\n")).collect();
    format!(
        "$kind: redis-request\nname: Orders\nconnection: cache\ncommand: |-\n{command}{settings}order: 2000\n"
    )
}

const WRITES_ON: &str = "settings:\n  mutationsEnabled: true\n";

#[test]
fn given_a_redis_request_that_only_reads_when_linted_then_it_has_no_findings() {
    for command in [
        "# what the queue holds\nGET {{key}}",
        "HGETALL \"order\n  1\"",
        "{{command}} x",
        "CONFIG {{word}} x",
    ] {
        let ws = redis_with(&redis_request(command, ""));
        assert_eq!(rules_of(&findings_of(&ws.root, "Orders")), [], "{command}");
    }
}

#[test]
fn given_a_redis_write_when_linted_then_it_is_an_error_only_while_mutations_are_off() {
    let ws = redis_with(&redis_request("# lock\nSET {{key}} 1", ""));
    let findings = findings_of(&ws.root, "Orders");
    assert_eq!(rules_of(&findings), [("redis-read-only", Some("command"))]);
    assert_eq!(findings[0].severity, LintSeverity::Error);
    assert_eq!(
        findings[0].message,
        "SET changes data, and this request is read-only"
    );
    assert_eq!(findings[0].at, Some(LintAt { line: 2, column: 1 }));

    let ws = redis_with(&redis_request("SET {{key}} 1", WRITES_ON));
    assert_eq!(rules_of(&findings_of(&ws.root, "Orders")), []);
}

#[test]
fn given_a_redis_text_that_cannot_run_when_linted_then_the_place_is_named() {
    for (command, rule, line, column) in [
        ("SUBSCRIBE orders", "redis-stream-command", 1, 1),
        ("GET a\nGET b", "redis-multiple-commands", 2, 1),
        ("GET \"😀\"x", "redis-syntax", 1, 9),
        ("# nothing yet", "redis-no-command", 1, 1),
    ] {
        let ws = redis_with(&redis_request(command, WRITES_ON));
        let findings = findings_of(&ws.root, "Orders");
        assert_eq!(rules_of(&findings), [(rule, Some("command"))]);
        assert_eq!(findings[0].at, Some(LintAt { line, column }), "{command}");
    }
}

#[test]
fn given_a_redis_connection_that_is_not_there_when_linted_then_it_is_an_error() {
    let ws = redis_beside(
        &redis_request("GET a", ""),
        "shop:\n  url: sqlite:shop.db\ncache:\n  url: sqlite:cache.db\n",
    );
    let findings = findings_of(&ws.root, "Orders");
    assert_eq!(
        rules_of(&findings),
        [("redis-connection-unknown", Some("connection"))]
    );
    assert_eq!(
        findings[0].message,
        "\"cache\" is a SQL connection, not a Redis one"
    );
}

#[test]
fn given_a_setting_that_is_no_count_when_linted_then_it_warns_for_redis_and_sql_alike() {
    let sql = |name: &str, number: &str| {
        format!(
            "$kind: sql-request\nname: Orders\nconnection: shop\nquery: SELECT 1\nsettings:\n  {name}: {number}\norder: 2000\n"
        )
    };
    let redis =
        |number: &str| redis_request("GET a", &format!("settings:\n  timeoutMs: {number}\n"));
    let connections = format!("{CACHE}shop:\n  url: sqlite://shop.db\n");
    let rules = |request: &str| {
        let ws = redis_beside(request, &connections);
        rules_of(&findings_of(&ws.root, "Orders"))
            .into_iter()
            .map(|(rule, _)| rule.to_owned())
            .collect::<Vec<_>>()
    };

    for number in ["-5", "1.5", "1e30"] {
        for request in [
            redis(number),
            sql("queryTimeoutMs", number),
            sql("rowLimit", number),
        ] {
            assert_eq!(rules(&request), ["setting-number-invalid"], "{request}");
        }
    }
    for number in ["0", "5000"] {
        assert!(rules(&redis(number)).is_empty(), "{number}");
        assert!(rules(&sql("queryTimeoutMs", number)).is_empty(), "{number}");
    }
}

#[test]
fn given_a_key_a_redis_request_does_not_have_when_linted_then_it_warns() {
    for (extra, count) in [
        ("url: redis://cache.test\nbody: GET a\n", 2),
        ("settings:\n  queryTimeoutMs: 5\n", 1),
        (
            "description: what the queue holds\nsettings:\n  timeoutMs: 5\n",
            0,
        ),
    ] {
        let ws = redis_with(&redis_request("GET a", extra));
        let findings = findings_of(&ws.root, "Orders");
        let rules: Vec<&str> = rules_of(&findings).iter().map(|(rule, _)| *rule).collect();
        assert_eq!(rules, vec!["redis-unknown-key"; count], "{extra}");
    }
}
