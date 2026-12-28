//! A pasted `wscat` command to a WebSocket request and its saved messages (record 152).

mod support;

use preman_api::import::{ImportPlan, PlanImportArgs, apply_import_plan, plan_import_in};
use preman_api::mutate::saved_messages;
use support::{Clone, clone_of, collection_path, read};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/websocket-ws"
);
const NO_SHARED_ROOT: &str = "/nowhere";

fn plan(clone: &Clone, text: &str) -> ImportPlan {
    let args = PlanImportArgs {
        root: clone.root.clone(),
        text: text.to_owned(),
        format: None,
        parent_dir: Some(orders(clone)),
    };
    plan_import_in(&args, NO_SHARED_ROOT).unwrap()
}

fn orders(clone: &Clone) -> String {
    collection_path(&clone.root, &["orders"])
}

#[test]
fn given_a_wscat_command_when_planned_then_the_file_holds_what_the_handshake_needs() {
    let clone = clone_of(FIXTURE);

    let plan = plan(
        &clone,
        r#"wscat -n -c wss://orders.test/live -H 'X-Team: a:b' -s orders.v2 -s orders.v1 --auth reader:secret -x '{"action":"subscribe"}' -x ping"#,
    );

    assert_eq!(
        plan.contents,
        r#"$kind: websocket-request
name: live
url: wss://orders.test/live
headers:
  - key: X-Team
    value: a:b
  - key: Sec-WebSocket-Protocol
    value: orders.v2, orders.v1
auth:
  type: basic
  credentials:
    username: reader
    password: secret
settings:
  strictSSL: false
preman:
  send:
    - Message 1
    - Message 2
"#
    );
    let messages: Vec<_> = plan
        .messages
        .iter()
        .map(|message| (message.name.as_str(), message.content_type.as_str()))
        .collect();
    assert_eq!(messages, [("Message 1", "json"), ("Message 2", "text")]);
    assert!(plan.dropped.is_empty() && plan.warnings.is_empty());
}

#[test]
fn given_a_planned_wscat_when_applied_then_each_x_is_a_saved_message_the_request_sends() {
    let clone = clone_of(FIXTURE);
    let plan = plan(
        &clone,
        r#"wscat -c ws://127.0.0.1:8090/live -x '{"a": 1}' -x ' two  spaces '"#,
    );

    let file = apply_import_plan(&clone.root, &orders(&clone), &plan, Some("Prices")).unwrap();

    assert_eq!(
        file,
        collection_path(&clone.root, &["orders", "Prices.request.yaml"])
    );
    let text = read(&file);
    assert!(text.contains("name: Prices"), "{text}");
    assert!(
        text.contains("messages: ./.resources/Prices.resources/messages"),
        "{text}"
    );
    let saved: Vec<_> = saved_messages(&clone.root, &file)
        .unwrap()
        .messages
        .into_iter()
        .map(|message| (message.name, message.content_type, message.content))
        .collect();
    assert_eq!(
        saved,
        [
            ("Message 1".into(), "json".into(), r#"{"a": 1}"#.into()),
            ("Message 2".into(), "text".into(), " two  spaces ".into()),
        ]
    );
}

#[test]
fn given_a_wscat_with_no_message_when_planned_then_nothing_is_said_of_messages() {
    let clone = clone_of(FIXTURE);

    let plan = plan(&clone, "wscat -c localhost:8090");

    assert!(!plan.contents.contains("preman:"), "{}", plan.contents);
    let sent = serde_json::to_value(&plan).unwrap();
    assert!(sent.get("messages").is_none(), "{sent}");
}

#[test]
fn given_a_message_that_cannot_be_written_when_applied_then_nothing_of_the_import_is_left() {
    let clone = clone_of(FIXTURE);
    let mut plan = plan(&clone, "wscat -c ws://127.0.0.1:8090/live -x one -x two");
    plan.messages[1].name = plan.messages[0].name.clone();

    let error = apply_import_plan(&clone.root, &orders(&clone), &plan, None).unwrap_err();

    assert!(
        error
            .message
            .contains("already has a saved message named \"Message 1\""),
        "{error:?}"
    );
    for left in ["live.request.yaml", ".resources/live.resources"] {
        let left = collection_path(&clone.root, &["orders", left]);
        assert!(!std::path::Path::new(&left).exists(), "{left}");
    }
}

#[test]
fn given_an_address_with_a_login_when_imported_then_no_part_of_it_is_in_the_name_or_the_file_name()
{
    for (address, name) in [
        ("ws://reader:secret@orders.test", "orders.test"),
        ("wss://reader:sec/ret@orders.test", "orders.test"),
        ("reader:secret@orders.test", "orders.test"),
        ("wss://reader:secret@orders.test/updates?x=a@b", "updates"),
    ] {
        let clone = clone_of(FIXTURE);
        let plan = plan(&clone, &format!("wscat -c '{address}'"));

        let file = apply_import_plan(&clone.root, &orders(&clone), &plan, None).unwrap();

        assert_eq!(plan.name, name, "{address}");
        assert!(
            file.ends_with(&format!("/{name}.request.yaml")),
            "{address}: {file}"
        );
        assert!(plan.contents.contains(address), "{}", plan.contents);
    }
}
