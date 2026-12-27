//! A copy, a move, a rename and a delete of a WebSocket request take its saved messages along
//! (record 152).

mod support;

use std::path::Path;

use preman_api::mutate::{
    create_folder, delete_node, duplicate_request_file, move_node, rename_node,
};
use preman_workspace::collections::{RequestEntry, list_requests};
use preman_workspace::discover::require_workspace;
use preman_workspace::messages::{read_messages, write_message};
use support::{Clone, clone_of, collection_path, read};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/websocket-ws"
);
const ORDER_UPDATES: &str = "Order Updates.request.yaml";
const MESSAGES: [&str; 3] = ["Subscribe", "Raw Frame", "Unsubscribe"];

fn orders(clone: &Clone, segments: &[&str]) -> String {
    let mut all = vec!["orders"];
    all.extend_from_slice(segments);
    collection_path(&clone.root, &all)
}

fn entry(clone: &Clone, file: &str) -> RequestEntry {
    let workspace = require_workspace(&clone.root).unwrap();
    list_requests(&workspace)
        .unwrap()
        .into_iter()
        .find(|entry| entry.file_path == file)
        .unwrap_or_else(|| panic!("no request at {file}"))
}

/// The names of the messages the request at `file` has, and whether its folder is missing.
fn saved(clone: &Clone, file: &str) -> (Vec<String>, bool) {
    let document =
        preman_yaml::parse::parse(&read(file), preman_yaml::parse::Mode::Strict).unwrap();
    let named = document
        .get("messages")
        .and_then(preman_yaml::Value::as_str);
    let read = read_messages(Path::new(&clone.root), &entry(clone, file), named).unwrap();
    assert!(read.unreadable.is_empty());
    let names = read.messages.into_iter().map(|message| message.name);
    (names.collect(), read.no_folder)
}

fn has_all(clone: &Clone, file: &str) {
    assert_eq!(
        saved(clone, file),
        (MESSAGES.map(str::to_owned).to_vec(), false)
    );
}

fn write(path: &str, text: &str) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn given_a_request_with_messages_when_duplicated_then_each_has_its_own() {
    let clone = clone_of(FIXTURE);
    let source = orders(&clone, &[ORDER_UPDATES]);

    let copy = duplicate_request_file(&source, None).unwrap();
    write_message(
        Path::new(&clone.root),
        &entry(&clone, &copy),
        "Only Here",
        "text",
        "x",
    )
    .unwrap();

    has_all(&clone, &source);
    let (names, _) = saved(&clone, &copy);
    assert_eq!(names.len(), MESSAGES.len() + 1);
    assert!(read(&copy).contains("messages: ./.resources/Order Updates copy.resources/messages"));
}

#[test]
fn given_a_request_with_messages_when_moved_then_they_come_along() {
    let clone = clone_of(FIXTURE);
    let folder = create_folder(&orders(&clone, &[]), "later", None).unwrap();

    let moved = move_node(&orders(&clone, &[ORDER_UPDATES]), &folder, None).unwrap();

    has_all(&clone, &moved);
    assert!(moved.contains("/later/"));
    assert!(read(&moved).contains("messages: ./.resources/Order Updates.resources/messages"));
    assert!(!Path::new(&orders(&clone, &[".resources", "Order Updates.resources"])).exists());
}

#[test]
fn given_a_folder_two_requests_share_when_one_moves_or_goes_then_the_other_keeps_it() {
    let clone = clone_of(FIXTURE);
    let source = orders(&clone, &[ORDER_UPDATES]);
    let other = orders(&clone, &["Same Folder.request.yaml"]);
    write(
        &other,
        "$kind: websocket-request\nname: Same Folder\nurl: x\nmessages: ./.resources/Order Updates.resources/messages\n",
    );
    let folder = create_folder(&orders(&clone, &[]), "later", None).unwrap();

    let moved = move_node(&other, &folder, None).unwrap();
    has_all(&clone, &source);
    has_all(&clone, &moved);

    let again = move_node(&moved, &orders(&clone, &[]), None).unwrap();
    has_all(&clone, &again);
    delete_node(&again).unwrap();
    has_all(&clone, &source);
}

#[test]
fn given_a_group_when_moved_then_its_requests_still_find_messages_in_and_outside_it() {
    let clone = clone_of(FIXTURE);
    let group = create_folder(&orders(&clone, &[]), "group", None).unwrap();
    let target = create_folder(&orders(&clone, &[]), "target", None).unwrap();
    let inside = move_node(&orders(&clone, &[ORDER_UPDATES]), &group, None).unwrap();
    write(
        &format!("{group}/Outside.request.yaml"),
        "$kind: websocket-request\nname: Outside\nurl: x\nmessages: ../.resources/Checked Updates.resources/messages\n",
    );

    let moved = move_node(&group, &target, None).unwrap();

    assert!(!Path::new(&inside).exists());
    has_all(&clone, &format!("{moved}/{ORDER_UPDATES}"));
    assert_eq!(
        saved(&clone, &format!("{moved}/Outside.request.yaml")),
        (vec!["Subscribe".to_owned()], false)
    );
}

#[test]
fn given_a_request_with_messages_when_renamed_then_it_keeps_them_and_a_new_one_gets_none() {
    let clone = clone_of(FIXTURE);

    let renamed = rename_node(&orders(&clone, &[ORDER_UPDATES]), "Renamed").unwrap();
    let fresh = orders(&clone, &[ORDER_UPDATES]);
    write(
        &fresh,
        "$kind: websocket-request\nname: Order Updates\nurl: x\n",
    );
    write_message(
        Path::new(&clone.root),
        &entry(&clone, &fresh),
        "New",
        "text",
        "x",
    )
    .unwrap();

    has_all(&clone, &renamed);
    assert_eq!(saved(&clone, &fresh), (vec!["New".to_owned()], false));
}

#[test]
fn given_a_request_when_deleted_then_its_messages_go_and_nothing_else_does() {
    let clone = clone_of(FIXTURE);
    let resources = orders(&clone, &[".resources", "Order Updates.resources"]);
    write(&format!("{resources}/messages/notes.txt"), "kept");

    delete_node(&orders(&clone, &[ORDER_UPDATES])).unwrap();

    let left: Vec<_> = std::fs::read_dir(format!("{resources}/messages"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["notes.txt"]);

    delete_node(&orders(&clone, &["Checked Updates.request.yaml"])).unwrap();
    assert!(
        !Path::new(&orders(
            &clone,
            &[".resources", "Checked Updates.resources"]
        ))
        .exists()
    );
    assert!(Path::new(&orders(&clone, &[".resources", "definition.yaml"])).exists());
}
