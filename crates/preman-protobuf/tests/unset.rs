//! The fields a decoded response leaves out because they hold their default.

use std::path::Path;

use preman_protobuf::load_proto_file;
use serde_json::{Value, json};

fn unset(response: &Value) -> Value {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let file = fixtures.join("unset.proto");
    let schema = load_proto_file(
        &file.to_string_lossy(),
        &[fixtures.to_string_lossy().into_owned()],
    )
    .expect("loads");
    let service = schema.service("unset.Unset").expect("the service");
    let method = schema.method(&service, "Get").expect("the method");
    serde_json::to_value(method.unset_fields(response)).expect("json")
}

#[test]
fn given_an_empty_response_when_asked_then_only_fields_that_cannot_say_unset_are_listed() {
    assert_eq!(
        unset(&json!({})),
        json!({
            "": {
                "can_bypass": false,
                "state": "UNKNOWN",
                "amount": "0",
                "text": "",
                "raw": "",
                "items": [],
                "tags": [],
                "by_name": {},
                "ratio": 0,
            }
        })
    );
}

#[test]
fn given_nested_messages_when_asked_then_each_place_lists_what_any_message_there_left_out() {
    let listed = unset(&json!({
        "can_bypass": true,
        "item": {"count": "1"},
        "items": [{"count": "1", "state": "DONE"}, {"state": "DONE"}],
        "by_name": {"a": {"count": "1"}},
    }));
    assert_eq!(listed[""].get("can_bypass"), None);
    assert_eq!(listed["item"], json!({"state": "UNKNOWN"}));
    assert_eq!(listed["items.*"], json!({"count": "0"}));
    assert_eq!(listed["by_name.*"], json!({"state": "UNKNOWN"}));
    assert_eq!(listed.get("missing"), None);
}
