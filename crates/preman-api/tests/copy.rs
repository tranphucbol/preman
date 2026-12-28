//! `copy_selection`: what a command says it leaves out.

mod support;

use preman_api::command::{CopySelectionArgs, copy_selection};
use preman_api::selection::EnvironmentChoice;
use preman_vars::interpolate::NoGenerators;
use support::{FIXTURE_HTTP_WS, clone_of, clone_ws};

fn reason_for(root: &str, selector: &str, field: &str) -> String {
    let args = CopySelectionArgs {
        dir: root.to_owned(),
        selector: Some(selector.to_owned()),
        env: EnvironmentChoice::NoEnvironment,
        vars: [("grpc_url".to_owned(), "localhost:50051".to_owned())]
            .into_iter()
            .collect(),
        ..CopySelectionArgs::default()
    };
    let copy = copy_selection(&args, None, &mut NoGenerators).unwrap();
    copy.plan
        .unexpressed
        .iter()
        .find(|entry| entry.field == field)
        .unwrap_or_else(|| panic!("no {field} in {:?}", copy.plan.unexpressed))
        .reason
        .clone()
}

#[test]
fn given_an_on_message_script_when_copied_then_its_reason_is_about_messages_not_headers() {
    let ws = clone_ws();

    let reason = reason_for(&ws.root, "payment/Ping", "onMessage");

    assert_eq!(
        reason,
        "not run; a command prints the response and runs no script on its messages"
    );
}

#[test]
fn given_a_before_invoke_script_when_copied_then_its_reason_still_names_the_header() {
    let ws = clone_ws();

    let reason = reason_for(
        &ws.root,
        "payment/Ping",
        "collection payment grpc:beforeInvoke",
    );

    assert_eq!(
        reason,
        "not run; a script that sets a header is not in this command"
    );
}

#[test]
fn given_a_kafka_request_when_copied_then_it_says_there_is_no_command_for_it() {
    let ws = clone_ws();
    let file =
        std::path::Path::new(&ws.root).join("postman/collections/payment/Produce.request.yaml");
    std::fs::write(
        file,
        "$kind: kafka-request\nname: Produce\nurl:\n  - localhost:9092\nmode: producer\nmessages:\n  - $kind: kafka-message\n    name: one\n    topic: orders\norder: 9000\n",
    )
    .unwrap();
    let args = CopySelectionArgs {
        dir: ws.root.clone(),
        selector: Some("payment/Produce".to_owned()),
        env: EnvironmentChoice::NoEnvironment,
        ..CopySelectionArgs::default()
    };

    let error = copy_selection(&args, None, &mut NoGenerators).unwrap_err();

    assert_eq!(
        error.message,
        "\"Produce\" is a kafka-request, which has no curl, grpcurl or wscat form"
    );
    assert_eq!(error.details, ["run it with preman run instead"]);
}

fn copy_words(root: &str, name: &str, method: &str, content: &str) -> Vec<String> {
    let file =
        std::path::Path::new(root).join(format!("postman/collections/payment/{name}.request.yaml"));
    std::fs::write(
        file,
        format!(
            "$kind: grpc-request\nname: {name}\nurl: \"{{{{grpc_url}}}}\"\nmethodPath: test.echo.StreamService.{method}\nmessage:\n  content: '{content}'\nschema:\n  source: file\n  location: ../../../src/main/proto/echo/streaming.proto\norder: 9000\n"
        ),
    )
    .unwrap();
    let args = CopySelectionArgs {
        dir: root.to_owned(),
        selector: Some(format!("payment/{name}")),
        env: EnvironmentChoice::NoEnvironment,
        vars: [("grpc_url".to_owned(), "localhost:50051".to_owned())]
            .into_iter()
            .collect(),
        ..CopySelectionArgs::default()
    };
    copy_selection(&args, None, &mut NoGenerators)
        .unwrap()
        .plan
        .words
}

#[test]
fn given_a_bidi_stream_with_an_array_message_when_copied_then_d_carries_one_object_per_message() {
    let ws = clone_ws();

    let words = copy_words(
        &ws.root,
        "Talk",
        "Chat",
        "[{\"text\": \"a\"}, {\"text\": \"b\"}]",
    );

    assert_eq!(
        words[..3],
        ["grpcurl", "-d", "{\"text\":\"a\"} {\"text\":\"b\"}"]
    );
    assert_eq!(words.last().unwrap(), "test.echo.StreamService/Chat");
}

#[test]
fn given_a_server_stream_when_copied_then_d_carries_its_one_message() {
    let ws = clone_ws();

    let words = copy_words(&ws.root, "Down", "Download", "{\"text\": \"a\"}");

    assert_eq!(words[..3], ["grpcurl", "-d", "{\"text\":\"a\"}"]);
}

fn add_to(root: &str, file: &str, text: &str) {
    let file = std::path::Path::new(root).join(file);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    std::fs::write(file, before + text).unwrap();
}

/// The words of the copied command, and each value in it with the scope it came from.
fn copied(root: &str, selector: &str, vars: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
    let args = CopySelectionArgs {
        dir: root.to_owned(),
        selector: Some(selector.to_owned()),
        env: EnvironmentChoice::NoEnvironment,
        vars: vars
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        ..CopySelectionArgs::default()
    };
    let plan = copy_selection(&args, None, &mut NoGenerators).unwrap().plan;
    let revealed = plan
        .revealed
        .iter()
        .map(|entry| format!("{} {}", entry.name, entry.scope))
        .collect();
    (plan.words, revealed)
}

const ADMIN: &str = "postman/collections/admin/.resources/definition.yaml";
const PAGE: &str = "postman/collections/admin/deep/Page.request.yaml";

#[test]
fn given_collection_variables_when_an_http_request_is_copied_then_they_resolve_with_their_scope() {
    let ws = clone_of(FIXTURE_HTTP_WS);
    add_to(
        &ws.root,
        ADMIN,
        "variables:\n  - key: page_path\n    value: profile\n  - key: token\n    value: tok\n  - key: off\n    value: x\n    disabled: true\n",
    );
    add_to(
        &ws.root,
        "postman/collections/admin/deep/.resources/definition.yaml",
        "$kind: folder\nname: deep\nvariables:\n  - key: page_path\n    value: from-folder\n",
    );
    add_to(
        &ws.root,
        PAGE,
        "$kind: http-request\nname: Page\nurl: \"http://127.0.0.1:1/{{page_path}}\"\nmethod: POST\nheaders:\n  x-page: \"{{page_path}}\"\n  x-off: \"{{off}}\"\nbody:\n  type: json\n  content: '{\"page\": \"{{page_path}}\"}'\n",
    );

    let (words, revealed) = copied(&ws.root, "admin/deep/Page", &[]);

    assert_eq!(words.last().unwrap(), "http://127.0.0.1:1/profile");
    assert!(words.contains(&"x-page: profile".to_owned()), "{words:?}");
    assert!(words.contains(&"{\"page\": \"profile\"}".to_owned()));
    assert!(words.contains(&"Authorization: Bearer tok".to_owned()));
    assert!(words.contains(&"x-off: {{off}}".to_owned()), "{words:?}");
    assert!(
        revealed.contains(&"page_path collection".to_owned()),
        "{revealed:?}"
    );
    assert!(revealed.contains(&"token collection".to_owned()));
}

#[test]
fn given_a_name_in_several_scopes_when_copied_then_the_one_a_run_would_read_wins() {
    let ws = clone_of(FIXTURE_HTTP_WS);
    add_to(
        &ws.root,
        "postman/globals/workspace.globals.yaml",
        "name: Globals\nvalues:\n  - key: page_path\n    value: from-globals\n",
    );
    add_to(
        &ws.root,
        ADMIN,
        "variables:\n  - key: page_path\n    value: from-collection\n",
    );
    add_to(
        &ws.root,
        PAGE,
        "$kind: http-request\nname: Page\nurl: \"http://127.0.0.1:1/{{page_path}}\"\nmethod: GET\nauth:\n  type: noauth\n",
    );

    let (words, revealed) = copied(&ws.root, "admin/deep/Page", &[]);
    assert_eq!(words.last().unwrap(), "http://127.0.0.1:1/from-collection");
    assert_eq!(revealed, ["page_path collection"]);

    let (words, revealed) = copied(&ws.root, "admin/deep/Page", &[("page_path", "from-var")]);
    assert_eq!(words.last().unwrap(), "http://127.0.0.1:1/from-var");
    assert_eq!(revealed, ["page_path local"]);

    add_to(
        &ws.root,
        "postman/environments/Page.environment.yaml",
        "name: Page\nvalues:\n  - key: page_path\n    value: from-environment\n",
    );
    let args = CopySelectionArgs {
        dir: ws.root.clone(),
        selector: Some("admin/deep/Page".to_owned()),
        env: EnvironmentChoice::Named("Page".to_owned()),
        ..CopySelectionArgs::default()
    };
    let plan = copy_selection(&args, None, &mut NoGenerators).unwrap().plan;
    assert_eq!(
        plan.words.last().unwrap(),
        "http://127.0.0.1:1/from-environment"
    );
}

#[test]
fn given_collection_variables_when_a_grpc_request_is_copied_then_grpcurl_gets_the_values() {
    let ws = clone_ws();
    add_to(
        &ws.root,
        "postman/collections/payment/.resources/definition.yaml",
        "variables:\n  - key: grpc_url\n    value: localhost:50051\n  - key: greeting\n    value: hello\n",
    );
    add_to(
        &ws.root,
        "postman/collections/payment/Greet.request.yaml",
        "$kind: grpc-request\nname: Greet\nurl: \"{{grpc_url}}\"\nmethodPath: test.echo.StreamService.Chat\nmessage:\n  content: '{\"text\": \"{{greeting}}\"}'\nmetadata:\n  - key: x-greeting\n    value: \"{{greeting}}\"\nschema:\n  source: file\n  location: ../../../src/main/proto/echo/streaming.proto\n",
    );

    let (words, revealed) = copied(&ws.root, "payment/Greet", &[]);

    assert!(words.contains(&"localhost:50051".to_owned()), "{words:?}");
    assert!(words.contains(&"x-greeting: hello".to_owned()), "{words:?}");
    assert!(words.iter().any(|word| word.contains("\"hello\"")));
    assert_eq!(revealed, ["grpc_url collection", "greeting collection"]);
}

const FIXTURE_WEBSOCKET_WS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/websocket-ws"
);
const WEBSOCKET_VARS: [(&str, &str); 3] = [
    ("wsUrl", "ws://localhost:8765"),
    ("orderId", "1001"),
    ("token", "tok"),
];

fn copied_websocket(root: &str, selector: &str) -> preman_api::command::plan::CommandPlan {
    let args = CopySelectionArgs {
        dir: root.to_owned(),
        selector: Some(selector.to_owned()),
        env: EnvironmentChoice::NoEnvironment,
        vars: WEBSOCKET_VARS
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        ..CopySelectionArgs::default()
    };
    copy_selection(&args, None, &mut NoGenerators).unwrap().plan
}

#[test]
fn given_a_websocket_that_sends_one_text_when_copied_then_wscat_connects_and_sends_it() {
    let ws = clone_of(FIXTURE_WEBSOCKET_WS);

    let plan = copied_websocket(&ws.root, "orders/Checked Updates");

    assert_eq!(
        plan.words,
        [
            "wscat",
            "-c",
            "ws://localhost:8765/echo",
            "-H",
            "Authorization: Bearer tok",
            "-x",
            r#"{"action": "subscribe", "orderId": "1001"}"#,
        ]
    );
    let revealed: Vec<_> = plan
        .revealed
        .iter()
        .map(|each| each.name.as_str())
        .collect();
    assert_eq!(revealed, ["auth", "wsUrl", "token", "orderId"]);
    let left: Vec<_> = plan
        .unexpressed
        .iter()
        .map(|each| each.field.as_str())
        .collect();
    for field in ["redirects", "preman.stopAfter", "onMessage"] {
        assert!(left.contains(&field), "{field} in {left:?}");
    }
}

#[test]
fn given_a_websocket_that_sends_several_when_copied_then_none_is_sent_and_each_is_named() {
    let ws = clone_of(FIXTURE_WEBSOCKET_WS);

    let plan = copied_websocket(&ws.root, "orders/Order Updates");

    assert_eq!(
        plan.words,
        ["wscat", "-c", "ws://localhost:8765/echo", "-s", "orders.v1"]
    );
    let left: Vec<_> = plan
        .unexpressed
        .iter()
        .filter(|each| each.field.starts_with("message "))
        .map(|each| (each.field.as_str(), each.reason.as_str()))
        .collect();
    assert_eq!(
        left,
        [
            (
                "message \"Subscribe\"",
                "wscat before 6.1 sends only one message with -x; type it once it has connected"
            ),
            ("message \"Raw Frame\"", "wscat sends text only"),
        ]
    );
    assert!(plan.revealed.iter().all(|each| each.name != "orderId"));
}

#[test]
fn given_an_unchecked_certificate_and_a_header_twice_when_copied_then_n_is_there_and_the_loss_is_said()
 {
    let ws = clone_of(FIXTURE_WEBSOCKET_WS);
    add_to(
        &ws.root,
        "postman/collections/orders/Loose.request.yaml",
        "$kind: websocket-request\nname: Loose\nurl: https://orders.test/live\nheaders:\n  - key: X-Team\n    value: a\n  - key: x-team\n    value: b\n  - key: Upgrade\n    value: h2c\nsettings:\n  strictSSL: false\n  maxPayload: 4\n",
    );

    let plan = copied_websocket(&ws.root, "orders/Loose");

    assert_eq!(
        plan.words,
        [
            "wscat",
            "-c",
            "wss://orders.test/live",
            "-H",
            "X-Team: a",
            "-H",
            "x-team: b",
            "-n",
        ]
    );
    assert!(
        plan.warnings.contains(
            &"header x-team comes more than once, and wscat sends only the last".to_owned()
        ),
        "{:?}",
        plan.warnings
    );
    assert!(
        plan.unexpressed
            .iter()
            .any(|each| each.field == "settings.maxPayload")
    );
}
