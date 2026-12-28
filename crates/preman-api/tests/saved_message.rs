//! One saved message written from its request's tab (record 152).

mod support;

use std::path::Path;

use preman_api::mutate::{MessageEdit, edit_message, saved_messages};
use support::{Clone, clone_of, collection_path, read};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/websocket-ws"
);
const FOLDER: &str = ".resources/Order Updates.resources/messages";

fn request(clone: &Clone) -> String {
    collection_path(&clone.root, &["orders", "Order Updates.request.yaml"])
}

fn message(clone: &Clone, name: &str) -> String {
    let named = format!("{FOLDER}/{name}.message.yaml");
    collection_path(&clone.root, &["orders", &named])
}

/// A message's file as the page names it.
fn id(name: &str) -> String {
    format!("postman/collections/orders/{FOLDER}/{name}.message.yaml")
}

fn names(clone: &Clone) -> Vec<String> {
    let saved = saved_messages(&clone.root, &request(clone)).unwrap();
    saved.messages.into_iter().map(|m| m.name).collect()
}

#[test]
fn given_an_edited_message_when_saved_then_only_what_changed_is_written() {
    let clone = clone_of(FIXTURE);
    let before = read(&message(&clone, "Subscribe"));
    let commented = format!("# kept\n{before}");
    std::fs::write(message(&clone, "Subscribe"), &commented).unwrap();

    let edit = MessageEdit::Save {
        file: id("Subscribe"),
        content_type: "text".into(),
        content: "hello".into(),
    };
    let now = edit_message(&clone.root, &request(&clone), &edit)
        .unwrap()
        .unwrap();

    assert_eq!(
        (now.content_type.as_str(), now.content.as_str()),
        ("text", "hello")
    );
    let after = read(&message(&clone, "Subscribe"));
    assert!(after.starts_with("# kept\n"), "{after}");
    assert!(after.contains("name: Subscribe"), "{after}");
}

#[test]
fn given_a_message_a_run_sends_when_renamed_then_the_run_still_sends_it() {
    let clone = clone_of(FIXTURE);
    let edit = MessageEdit::Rename {
        file: id("Subscribe"),
        name: "Join".into(),
    };

    let now = edit_message(&clone.root, &request(&clone), &edit)
        .unwrap()
        .unwrap();

    assert_eq!((now.name.as_str(), now.file), ("Join", id("Join")));
    assert!(!Path::new(&message(&clone, "Subscribe")).exists());
    let text = read(&request(&clone));
    assert!(text.contains("    - Join\n    - Raw Frame\n"), "{text}");
}

#[test]
fn given_messages_a_run_sends_when_they_are_deleted_then_the_request_stops_naming_them() {
    let clone = clone_of(FIXTURE);
    for name in ["Subscribe", "Raw Frame"] {
        let edit = MessageEdit::Delete { file: id(name) };
        assert_eq!(
            edit_message(&clone.root, &request(&clone), &edit).unwrap(),
            None
        );
    }

    assert_eq!(names(&clone), ["Unsubscribe"]);
    let text = read(&request(&clone));
    assert!(!text.contains("send"), "{text}");
    assert!(text.contains("maxMessages: 2"), "{text}");
}

#[test]
fn given_a_name_in_use_or_a_file_that_is_no_message_when_edited_then_nothing_changes() {
    let clone = clone_of(FIXTURE);
    let before = (read(&request(&clone)), read(&message(&clone, "Subscribe")));
    let taken = MessageEdit::Rename {
        file: id("Subscribe"),
        name: "Unsubscribe".into(),
    };
    let foreign = MessageEdit::Delete {
        file: "postman/collections/orders/Order Updates.request.yaml".into(),
    };
    let wrong = MessageEdit::Save {
        file: id("Subscribe"),
        content_type: "csv".into(),
        content: String::new(),
    };
    for (edit, says) in [
        (taken, "already has a saved message"),
        (foreign, "has no saved message at"),
        (wrong, "would make"),
    ] {
        let error = edit_message(&clone.root, &request(&clone), &edit).unwrap_err();
        assert!(error.message.contains(says), "{}", error.message);
    }
    assert_eq!(
        before,
        (read(&request(&clone)), read(&message(&clone, "Subscribe")))
    );
    assert_eq!(names(&clone).len(), 3);
}

#[test]
fn given_a_name_in_other_letters_when_renamed_then_it_keeps_its_file() {
    let clone = clone_of(FIXTURE);
    let edit = MessageEdit::Rename {
        file: id("Subscribe"),
        name: "SUBSCRIBE".into(),
    };

    let now = edit_message(&clone.root, &request(&clone), &edit)
        .unwrap()
        .unwrap();

    assert_eq!(
        (now.name.as_str(), now.file),
        ("SUBSCRIBE", id("Subscribe"))
    );
}

#[test]
fn given_a_request_not_saved_yet_when_asked_for_its_messages_then_it_has_none() {
    let clone = clone_of(FIXTURE);
    let file = collection_path(&clone.root, &["orders", "Later.request.yaml"]);

    assert!(
        saved_messages(&clone.root, &file)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn given_a_neighbour_that_does_not_read_when_a_message_is_saved_or_renamed_then_it_is_done() {
    let clone = clone_of(FIXTURE);
    std::fs::write(message(&clone, "Broken"), "name: [").unwrap();
    let save = MessageEdit::Save {
        file: id("Subscribe"),
        content_type: "text".into(),
        content: "hello".into(),
    };
    let rename = MessageEdit::Rename {
        file: id("Subscribe"),
        name: "Join".into(),
    };

    let saved = edit_message(&clone.root, &request(&clone), &save).unwrap();
    let renamed = edit_message(&clone.root, &request(&clone), &rename).unwrap();

    assert_eq!(saved.map(|m| m.content), Some("hello".to_owned()));
    assert_eq!(
        renamed.map(|m| (m.name, m.file, m.content)),
        Some(("Join".to_owned(), id("Join"), "hello".to_owned()))
    );
}
