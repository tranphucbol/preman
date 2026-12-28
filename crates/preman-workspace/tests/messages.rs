//! A WebSocket request's saved messages: which files are read and in what order, how `preman.send`
//! picks from them, and what saving one changes on disk.

use std::fs;
use std::path::Path;

use preman_errors::PremanError;
use preman_workspace::collections::{RequestEntry, list_requests};
use preman_workspace::discover::require_workspace;
use preman_workspace::messages::{
    MessageEntry, messages_of, pick_messages, read_messages, write_message,
};
use preman_workspace::schemas::{WEBSOCKET_MESSAGE, WEBSOCKET_REQUEST};
use preman_yaml::check::{Schema, safe_parse};
use preman_yaml::parse::{Mode, parse};
use tempfile::TempDir;

const COLLECTION: &str = "postman/collections/shop";
const REQUEST: &str = "postman/collections/shop/Order Updates.request.yaml";
const FOLDER: &str = "./.resources/Order Updates.resources/messages";
const ON_DISK: &str = "postman/collections/shop/.resources/Order Updates.resources/messages";

/// Every field Postman 12.42.3's reader takes for a request.
const POSTMAN_REQUEST: &str = r#"$kind: websocket-request
name: Order Updates
description: optional
url: "{{ws_url}}/orders/updates"
order: 1000
headers:
  - key: Sec-WebSocket-Protocol
    value: orders.v2, orders.v1
queryParams:
  - key: channel
    value: orders
    disabled: true
settings:
  handshakeTimeout: 0
  maxPayload: 10
  retryCount: 0
  retryDelay: 5000
  strictSSL: true
messages: ./.resources/Order Updates.resources/messages
examples: ./.resources/Order Updates.resources/examples
"#;

struct Shop {
    dir: TempDir,
    request: RequestEntry,
}

impl Shop {
    fn new(request: &str) -> Shop {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::create_dir_all(dir.path().join(".postman")).expect("mkdir");
        fs::create_dir_all(dir.path().join(COLLECTION)).expect("mkdir");
        fs::write(dir.path().join(".postman/resources.yaml"), "workspace:\n").expect("write");
        fs::write(dir.path().join(REQUEST), request).expect("write");
        let workspace = require_workspace(&dir.path().to_string_lossy()).expect("workspace");
        let request = list_requests(&workspace).expect("requests").remove(0);
        Shop { dir, request }
    }

    /// The request file as the workspace found it, so both sides name the root the same way.
    fn root(&self) -> &Path {
        Path::new(
            self.request
                .file_path
                .strip_suffix(&format!("/{}", self.request.file))
                .expect("the request is in the workspace"),
        )
    }

    fn save(&self, file: &str, text: &str) {
        let full = self.dir.path().join(file);
        fs::create_dir_all(full.parent().expect("parent")).expect("mkdir");
        fs::write(full, text).expect("write");
    }

    fn text(&self, file: &str) -> String {
        fs::read_to_string(self.dir.path().join(file)).expect("read")
    }

    fn messages(&self, named: Option<&str>) -> Result<Vec<MessageEntry>, PremanError> {
        messages_of(self.root(), &self.request, named)
    }
}

fn message(name: Option<&str>, order: Option<i32>) -> String {
    let name = name.map_or(String::new(), |n| format!("name: {n}\n"));
    let order = order.map_or(String::new(), |o| format!("order: {o}\n"));
    format!("$kind: websocket-message\n{name}contentType: text\ncontent: hello\n{order}")
}

fn names(messages: &[MessageEntry]) -> Vec<&str> {
    messages.iter().map(|m| m.name.as_str()).collect()
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_string()).collect()
}

/// Checks `text` and that the schema declares each of its fields, one level into its maps.
fn assert_declared(schema: &'static Schema, text: &str) {
    let value = parse(text, Mode::Strict).expect("yaml");
    safe_parse(schema, &value).expect("accepted");
    for (key, value) in value.as_map().expect("a map").iter() {
        let field = schema
            .field(key)
            .unwrap_or_else(|| panic!("{key} is declared"));
        for (inner, _) in value.as_map().into_iter().flat_map(|map| map.iter()) {
            assert!(
                field.schema.field(inner).is_some(),
                "{key}.{inner} is declared"
            );
        }
    }
}

#[test]
fn given_every_field_postman_writes_when_checked_then_each_is_accepted_and_declared() {
    assert_declared(&WEBSOCKET_REQUEST, POSTMAN_REQUEST);
    assert_declared(
        &WEBSOCKET_MESSAGE,
        "$kind: websocket-message\nname: Subscribe\norder: 1000\ncontentType: json\ncontent: |-\n  {\"type\": \"subscribe\"}\n",
    );
}

#[test]
fn given_query_parameters_without_a_key_when_checked_then_they_are_accepted_as_in_postman() {
    for row in ["{value: a}", "{key: null, value: a}"] {
        let text = format!("$kind: websocket-request\nqueryParams: [{row}]\n");
        safe_parse(
            &WEBSOCKET_REQUEST,
            &parse(&text, Mode::Strict).expect("yaml"),
        )
        .expect(row);
    }
}

#[test]
fn given_files_with_and_without_order_when_read_then_they_come_in_postmans_order() {
    let shop = Shop::new(POSTMAN_REQUEST);
    for (file, name, order) in [
        ("b.message.yaml", Some("Late"), Some(2000)),
        ("c.message.yml", Some("Early"), Some(-1)),
        ("Zed.MESSAGE.YAML", None, None),
        ("a.message.yaml", Some("Also first"), Some(0)),
        // After "Zed": Postman compares code units, where every capital comes first.
        ("d.message.yaml", Some("also last"), Some(0)),
    ] {
        shop.save(&format!("{ON_DISK}/{file}"), &message(name, order));
    }
    shop.save(&format!("{ON_DISK}/notes.yaml"), "not: a message\n");
    shop.save(
        &format!("{ON_DISK}/deeper/x.message.yaml"),
        &message(Some("Deeper"), None),
    );

    let read = shop.messages(Some(FOLDER)).expect("messages");

    assert_eq!(
        names(&read),
        ["Early", "Also first", "Zed", "also last", "Late"]
    );
    assert_eq!(read[2].file, format!("{ON_DISK}/Zed.MESSAGE.YAML"));
}

#[test]
fn given_no_messages_key_or_no_folder_when_read_then_there_are_none() {
    let shop = Shop::new(POSTMAN_REQUEST);
    let read = read_messages(shop.root(), &shop.request, Some(FOLDER)).expect("no folder");
    assert!(read.messages.is_empty() && read.no_folder);

    shop.save(&format!("{ON_DISK}/a.message.yaml"), &message(None, None));
    assert_eq!(shop.messages(None).expect("no key"), []);
    assert_eq!(shop.messages(Some("")).expect("empty key"), []);
}

#[test]
fn given_a_folder_with_a_leading_slash_when_read_then_it_is_beside_the_request() {
    let shop = Shop::new(POSTMAN_REQUEST);
    shop.save(
        &format!("{COLLECTION}/said/a.message.yaml"),
        &message(None, None),
    );

    assert_eq!(
        names(&shop.messages(Some("/said")).expect("messages")),
        ["a"]
    );
}

#[test]
fn given_a_folder_outside_the_workspace_when_read_then_it_is_refused() {
    let shop = Shop::new(POSTMAN_REQUEST);

    let error = shop
        .messages(Some("../../../../elsewhere"))
        .expect_err("outside");

    assert_eq!(
        error.message,
        "the messages folder of \"shop/Order Updates\" is outside the workspace"
    );
    assert_eq!(error.details[0], "messages: ../../../../elsewhere");
}

#[test]
fn given_broken_files_when_read_then_each_is_named_and_the_rest_are_kept() {
    let shop = Shop::new(POSTMAN_REQUEST);
    shop.save(&format!("{ON_DISK}/a.message.yaml"), "content: [\n");
    shop.save(
        &format!("{ON_DISK}/b.message.yaml"),
        "$kind: websocket-message\ncontentType: yaml\ncontent: hello\n",
    );
    shop.save(&format!("{ON_DISK}/c.message.yaml"), &message(None, None));

    let read = read_messages(shop.root(), &shop.request, Some(FOLDER)).expect("folder");

    assert_eq!(names(&read.messages), ["c"]);
    let files: Vec<&str> = read
        .unreadable
        .iter()
        .map(|e| e.location().expect("location").file.as_str())
        .collect();
    assert_eq!(files.len(), 2);
    assert!(files[0].ends_with("/a.message.yaml"), "{files:?}");
    assert!(files[1].ends_with("/b.message.yaml"), "{files:?}");
    assert!(read.unreadable[1].details[0].contains("contentType"));

    let error = shop.messages(Some(FOLDER)).expect_err("a run stops");
    assert_eq!(error.message, read.unreadable[0].message);
}

#[test]
fn given_names_when_picked_then_they_come_in_the_order_asked_and_may_repeat() {
    let shop = Shop::new(POSTMAN_REQUEST);
    shop.save(
        &format!("{ON_DISK}/a.message.yaml"),
        &message(Some("Hello"), Some(1)),
    );
    shop.save(
        &format!("{ON_DISK}/b.message.yaml"),
        &message(Some("Bye"), Some(2)),
    );
    let saved = shop.messages(Some(FOLDER)).expect("messages");

    let picked =
        pick_messages(&shop.request, &saved, &owned(&["Bye", "Hello", "Bye"])).expect("all there");

    let picked: Vec<&str> = picked.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(picked, ["Bye", "Hello", "Bye"]);
}

#[test]
fn given_a_name_nothing_or_several_have_when_picked_then_the_error_lists_the_candidates() {
    let shop = Shop::new(POSTMAN_REQUEST);
    let pick = |saved: &[MessageEntry], name: &str| {
        pick_messages(&shop.request, saved, &owned(&[name])).expect_err("refused")
    };
    assert_eq!(pick(&[], "Hello").details, ["it has no saved messages"]);

    shop.save(
        &format!("{ON_DISK}/a.message.yaml"),
        &message(Some("Hello"), None),
    );
    shop.save(
        &format!("{ON_DISK}/b.message.yaml"),
        &message(Some("Hello"), None),
    );
    let saved = shop.messages(Some(FOLDER)).expect("messages");

    let missing = pick(&saved, "hello");
    assert_eq!(
        missing.message,
        "\"shop/Order Updates\" has no saved message named \"hello\""
    );
    assert_eq!(
        missing.details,
        ["saved message: Hello", "saved message: Hello"]
    );

    let ambiguous = pick(&saved, "Hello");
    assert_eq!(
        ambiguous.message,
        "\"shop/Order Updates\" has several saved messages named \"Hello\""
    );
    assert_eq!(
        ambiguous.details,
        [
            format!("{ON_DISK}/a.message.yaml"),
            format!("{ON_DISK}/b.message.yaml")
        ]
    );
}

#[test]
fn given_a_request_that_names_no_folder_when_a_message_is_saved_then_only_that_key_is_added() {
    let request =
        "$kind: websocket-request\n# where orders come from\nurl:   'ws://127.0.0.1:1/x'\n";
    let shop = Shop::new(request);

    let first = write_message(
        shop.root(),
        &shop.request,
        " Subscribe a/b ",
        "json",
        "{\n  \"a\": 1 // one\n}",
    )
    .expect("saved");
    let second = write_message(shop.root(), &shop.request, "Ping", "hex", "00ff").expect("saved");

    assert_eq!(shop.text(REQUEST), format!("{request}messages: {FOLDER}\n"));
    assert_eq!(first.name, "Subscribe a/b");
    assert_eq!(first.file, format!("{ON_DISK}/Subscribe a b.message.yaml"));
    assert_eq!(first.content, "{\n  \"a\": 1 // one\n}");
    assert_eq!(
        shop.messages(Some(FOLDER)).expect("messages"),
        [first, second]
    );
}

#[test]
fn given_a_name_already_used_when_saved_then_it_is_refused_and_nothing_changes() {
    let shop = Shop::new(POSTMAN_REQUEST);
    shop.save(
        &format!("{ON_DISK}/other.message.yaml"),
        &message(Some("Hello"), None),
    );

    let error =
        write_message(shop.root(), &shop.request, "Hello", "text", "again").expect_err("taken");

    assert_eq!(
        error.message,
        "\"shop/Order Updates\" already has a saved message named \"Hello\""
    );
    assert_eq!(shop.text(REQUEST), POSTMAN_REQUEST);
    assert_eq!(shop.messages(Some(FOLDER)).expect("messages").len(), 1);
}

#[test]
fn given_a_format_postman_does_not_know_when_saved_then_it_is_refused_and_nothing_changes() {
    let shop = Shop::new("$kind: websocket-request\nurl: ws://127.0.0.1:1\n");

    let error =
        write_message(shop.root(), &shop.request, "Hello", "yaml", "a: 1").expect_err("refused");

    assert_eq!(error.message, "\"Hello\" cannot be saved as a message");
    assert!(!shop.text(REQUEST).contains("messages"));
    assert!(!shop.dir.path().join(ON_DISK).exists());
}

#[test]
fn given_a_folder_left_by_a_deleted_request_when_a_message_is_saved_then_it_is_not_taken_over() {
    let shop = Shop::new("$kind: websocket-request\nurl: ws://127.0.0.1:1\n");
    shop.save(
        &format!("{ON_DISK}/old.message.yaml"),
        &message(Some("Old"), None),
    );

    write_message(shop.root(), &shop.request, "New", "text", "hello").expect("saved");

    let folder = format!("{FOLDER} (2)");
    assert!(
        shop.text(REQUEST)
            .ends_with(&format!("messages: {folder}\n"))
    );
    assert_eq!(
        names(&shop.messages(Some(&folder)).expect("messages")),
        ["New"]
    );
}

#[test]
fn given_neighbours_that_do_not_read_when_a_message_is_added_then_it_takes_no_name_or_place_of_theirs()
 {
    let shop = Shop::new(POSTMAN_REQUEST);
    shop.save(
        &format!("{ON_DISK}/a.message.yaml"),
        &message(Some("Hello"), Some(1000)),
    );
    let broken = "name: \"Later on\"\norder: 5000\ncontent: [\n";
    shop.save(&format!("{ON_DISK}/b.message.yaml"), broken);
    let add = |name: &str| write_message(shop.root(), &shop.request, name, "text", "hi");

    let added = add("New").expect("saved");

    assert_eq!((added.name.as_str(), added.order), ("New", Some(6000.0)));
    assert_eq!(shop.text(&format!("{ON_DISK}/b.message.yaml")), broken);

    shop.save(&format!("{ON_DISK}/Lost.message.yaml"), "name: [\n");
    for (name, file) in [("Later on", "b"), ("Lost", "Lost")] {
        let error = add(name).expect_err("it may be there already");
        assert_eq!(
            error.message,
            format!("\"shop/Order Updates\" may already have a saved message named \"{name}\"")
        );
        assert!(
            error.details[0].ends_with(&format!("/{file}.message.yaml does not read")),
            "{:?}",
            error.details
        );
    }
    assert_eq!(add("Next").expect("saved").order, Some(8000.0));
}
