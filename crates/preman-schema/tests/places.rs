//! The path a type names is where preman looks: a file saved at any place that fits it is found.

use std::fs;
use std::path::Path;

use glob::{MatchOptions, Pattern};
use preman_api::lint::lint_workspace_in;
use preman_schema::{FILE_TYPES, FileType, REQUEST};
use preman_workspace::collections::{RequestEntry, list_requests};
use preman_workspace::connections::load_connections;
use preman_workspace::discover::{Workspace, load_preman_config, require_workspace};
use preman_workspace::environments::list_environments;
use preman_workspace::examples::examples_of;
use preman_workspace::messages::read_messages;
use preman_workspace::mocks::code_mocks;
use preman_workspace::resources::load_resources_file;

/// What stands for each `*`.
const NAME: &str = "any";
/// What `**` can be: no folder, one or more.
const FOLDERS: [&str; 3] = ["", "later/", "later/still/"];
const PROTO: &str = r#"syntax = "proto3";
package shop.v1;
service OrderService { rpc GetOrder (Order) returns (Order); }
message Order { string id = 1; }
"#;

fn put(root: &Path, place: &str, text: &str) {
    let path = root.join(place);
    fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
    fs::write(path, text).expect("the file");
}

fn place(file: &FileType, folders: &str) -> String {
    file.path.replace("**/", folders).replace('*', NAME)
}

fn found(file: &FileType, ws: &Workspace) -> bool {
    let requests = || -> Vec<RequestEntry> { list_requests(ws).expect("the requests") };
    match file.name {
        "collection" => {
            // The folder's own name is `any`, so this one comes from the file.
            let request = &requests()[0];
            request
                .ancestors
                .last()
                .is_some_and(|group| group.name == "Orders")
        }
        "example" => {
            examples_of(Path::new(&ws.root), &requests()[0]).is_ok_and(|all| all.len() == 1)
        }
        "websocket-message" => {
            let named = format!("./.resources/{NAME}.resources/messages");
            read_messages(Path::new(&ws.root), &requests()[0], Some(&named))
                .is_ok_and(|read| read.unreadable.is_empty() && read.messages.len() == 1)
        }
        "environment" => list_environments(ws).is_ok_and(|all| all.len() == 1),
        "mock" => code_mocks(ws).is_ok_and(|all| all.mocks.len() == 1),
        "resources" => load_resources_file(ws).is_ok_and(|read| read.specs.len() == 1),
        "connections" => load_connections(&ws.root).is_ok_and(|read| read.list.len() == 3),
        "preman" => load_preman_config(ws)
            .is_ok_and(|read| read.is_some_and(|read| !read.include_dirs.is_empty())),
        _ => requests()
            .iter()
            .any(|request| Some(request.kind.as_str()) == file.kind()),
    }
}

#[test]
fn given_an_example_saved_where_its_type_says_when_read_then_preman_finds_it() {
    for file in &FILE_TYPES {
        for folders in FOLDERS {
            let dir = tempfile::tempdir().expect("a temp dir");
            // The request beside it: what an example belongs to and a collection holds.
            put(dir.path(), &place(&REQUEST, folders), REQUEST.example);
            let place = place(file, folders);
            put(dir.path(), &place, file.example);
            let ws = require_workspace(&dir.path().to_string_lossy()).expect("a workspace");
            assert!(found(file, &ws), "{}: {place} is not found", file.name);
        }
    }
}

#[test]
fn given_the_path_of_a_type_when_used_as_a_glob_then_it_fits_the_places_preman_reads_alone() {
    let fits = |file: &FileType, place: &str| {
        let options = MatchOptions {
            require_literal_separator: true,
            ..MatchOptions::new()
        };
        Pattern::new(file.path)
            .expect("a glob")
            .matches_with(place, options)
    };
    for file in FILE_TYPES.iter().chain([&REQUEST]) {
        for folders in FOLDERS {
            assert!(fits(file, &place(file, folders)), "{}", file.name);
        }
        // Files preman passes over without a word.
        for passed_over in [
            "postman/collections/root.request.yaml",
            "postman/collections/.resources/definition.yaml",
            "postman/collections/Orders/created.example.yaml",
            "postman/collections/Orders/.resources/created.example.yaml",
            "postman/collections/Orders/subscribe.message.yaml",
            "postman/environments/later/local.environment.yaml",
            "postman/mocks/config.yaml",
        ] {
            assert!(!fits(file, passed_over), "{}: {passed_over}", file.name);
        }
    }
}

#[test]
fn given_a_workspace_of_every_example_when_linted_then_nothing_is_said() {
    let dir = tempfile::tempdir().expect("a temp dir");
    for file in &FILE_TYPES {
        let place = if file.path == REQUEST.path {
            format!("postman/collections/{NAME}/{}.request.yaml", file.name)
        } else {
            place(file, "")
        };
        put(dir.path(), &place, file.example);
    }
    // What the examples name on disk.
    let message = FILE_TYPES
        .iter()
        .find(|file| file.name == "websocket-message")
        .expect("the type of a message");
    let saved = ".resources/Order updates.resources/messages/Subscribe.message.yaml";
    put(
        dir.path(),
        &format!("postman/collections/{NAME}/{saved}"),
        message.example,
    );
    put(dir.path(), &place(&REQUEST, ""), REQUEST.example);
    put(dir.path(), "protos/shop/v1/orders.proto", PROTO);
    put(dir.path(), "certs/ca.pem", "");
    put(dir.path(), &format!("postman/mocks/{NAME}/default.js"), "");
    let shared = dir.path().join("shared").display().to_string();
    let report = lint_workspace_in(&dir.path().to_string_lossy(), &shared).expect("a report");
    assert!(report.workspace.is_empty(), "{:#?}", report.workspace);
    assert!(report.requests.is_empty(), "{:#?}", report.requests);
    assert_eq!(report.checked, 7);
}
