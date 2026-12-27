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

/// A second request on the first one's messages.
const SHARING: &str = "$kind: websocket-request
name: Same Folder
url: x
messages: ./.resources/Order Updates.resources/messages
";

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
    write(&other, SHARING);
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

/// The owner of a folder of messages, and a request in `later/` that uses it too.
fn shared_from_another_folder(clone: &Clone) -> (String, String) {
    let sharing = orders(clone, &["Same Folder.request.yaml"]);
    write(&sharing, SHARING);
    let later = create_folder(&orders(clone, &[]), "later", None).unwrap();
    let sharing = move_node(&sharing, &later, None).unwrap();
    (orders(clone, &[ORDER_UPDATES]), sharing)
}

/// Every file of the workspace with its text.
fn snapshot(clone: &Clone) -> Vec<(String, String)> {
    snapshot_of(Path::new(&clone.root))
}

fn snapshot_of(root: &Path) -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            out.push((path.display().to_string(), String::new()));
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.last_mut().unwrap().1 = std::fs::read_to_string(&path).unwrap();
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out.sort();
    out
}

#[test]
fn given_messages_shared_from_another_folder_when_their_owner_goes_then_they_stay() {
    let clone = clone_of(FIXTURE);
    let (owner, sharing) = shared_from_another_folder(&clone);

    delete_node(&owner).unwrap();

    assert!(!Path::new(&owner).exists());
    has_all(&clone, &sharing);
}

#[test]
fn given_messages_shared_from_another_folder_when_their_owner_moves_then_both_have_them() {
    let clone = clone_of(FIXTURE);
    let (owner, sharing) = shared_from_another_folder(&clone);
    let target = create_folder(&orders(&clone, &[]), "target", None).unwrap();

    let moved = move_node(&owner, &target, None).unwrap();

    has_all(&clone, &sharing);
    has_all(&clone, &moved);
}

#[test]
fn given_a_request_that_does_not_read_when_another_moves_or_goes_then_no_message_does() {
    for unreadable in [
        "$kind: websocket-request\nname: [\n",
        "$kind: websocket-request\nname: x\nurl: x\nmessages: [./.resources]\n",
    ] {
        let clone = clone_of(FIXTURE);
        let folder = orders(
            &clone,
            &[".resources", "Order Updates.resources", "messages"],
        );
        let target = create_folder(&orders(&clone, &[]), "target", None).unwrap();
        // In a folder of its own, not beside the request.
        write(
            &orders(&clone, &["later", "Broken.request.yaml"]),
            unreadable,
        );

        let moved = move_node(&orders(&clone, &[ORDER_UPDATES]), &target, Some(1.0)).unwrap();
        let after = |folder: &str| std::fs::read_dir(folder).unwrap().count();
        assert_eq!(after(&folder), MESSAGES.len());
        assert!(read(&moved).contains("messages: ../.resources/Order Updates.resources/messages"));

        delete_node(&moved).unwrap();
        assert_eq!(after(&folder), MESSAGES.len());
    }
}

#[test]
fn given_a_request_another_spells_its_folder_differently_when_deleted_then_the_messages_stay() {
    let clone = clone_of(FIXTURE);
    let sharing = orders(&clone, &["Same Folder.request.yaml"]);
    let other_case = SHARING.replace("Order Updates.res", "order updates.res");
    write(&sharing, &other_case);
    // Only a file system that ignores case takes both for one folder.
    if saved(&clone, &sharing).1 {
        return;
    }

    delete_node(&orders(&clone, &[ORDER_UPDATES])).unwrap();

    has_all(&clone, &sharing);
}

#[test]
fn given_a_request_that_would_not_validate_when_moved_then_nothing_changes() {
    let clone = clone_of(FIXTURE);
    let file = orders(&clone, &[ORDER_UPDATES]);
    let target = create_folder(&orders(&clone, &[]), "target", None).unwrap();
    write(
        &file,
        &read(&file).replace("name: Order Updates", "name: 7"),
    );
    let before = snapshot(&clone);

    let error = move_node(&file, &target, Some(1.0)).unwrap_err();

    assert!(error.details.last().unwrap().contains("left untouched"));
    assert_eq!(snapshot(&clone), before);
}

#[test]
#[cfg(unix)]
fn given_a_move_that_fails_half_way_when_it_ends_then_the_first_steps_are_undone() {
    use std::os::unix::fs::PermissionsExt;
    // First the messages leave and the request cannot, then the messages cannot either.
    for locked in ["", ".resources/Order Updates.resources/messages"] {
        let clone = clone_of(FIXTURE);
        let target = create_folder(&orders(&clone, &[]), "target", None).unwrap();
        let source = create_folder(&orders(&clone, &[]), "source", None).unwrap();
        let file = move_node(&orders(&clone, &[ORDER_UPDATES]), &source, None).unwrap();
        let before = snapshot(&clone);
        let locked = Path::new(&source).join(locked);
        let mode = |mode| {
            std::fs::set_permissions(&locked, PermissionsExt::from_mode(mode)).unwrap();
        };
        mode(0o555);

        let moved = move_node(&file, &target, Some(1.0));
        mode(0o755);

        assert!(moved.is_err());
        assert_eq!(snapshot(&clone), before, "{}", locked.display());
    }
}

#[test]
fn given_a_definition_that_would_not_validate_when_its_group_moves_or_is_renamed_then_nothing_changes()
 {
    let clone = clone_of(FIXTURE);
    let group = create_folder(&orders(&clone, &[]), "group", None).unwrap();
    let target = create_folder(&orders(&clone, &[]), "target", None).unwrap();
    write(
        &format!("{group}/.resources/definition.yaml"),
        "$kind: collection\nname: group\ndescription: 7\n",
    );
    let before = snapshot(&clone);

    move_node(&group, &target, Some(1.0)).unwrap_err();
    rename_node(&group, "other").unwrap_err();

    assert_eq!(snapshot(&clone), before);
}

#[test]
fn given_messages_in_a_group_used_from_outside_when_the_group_moves_or_is_renamed_then_they_are_found()
 {
    let clone = clone_of(FIXTURE);
    let group = create_folder(&orders(&clone, &[]), "group", None).unwrap();
    let target = create_folder(&orders(&clone, &[]), "target", None).unwrap();
    let inside = move_node(&orders(&clone, &[ORDER_UPDATES]), &group, None).unwrap();
    let outside = orders(&clone, &["Same Folder.request.yaml"]);
    write(
        &outside,
        &SHARING.replace("./.resources", "./group/.resources"),
    );

    let renamed = rename_node(&group, "renamed").unwrap();
    has_all(&clone, &outside);
    let moved = move_node(&renamed, &target, None).unwrap();
    has_all(&clone, &outside);
    has_all(&clone, &format!("{moved}/{ORDER_UPDATES}"));
    assert!(!Path::new(&inside).exists());
}

#[test]
fn given_messages_in_a_group_used_from_outside_when_the_group_is_deleted_then_it_is_refused() {
    let clone = clone_of(FIXTURE);
    let group = create_folder(&orders(&clone, &[]), "group", None).unwrap();
    move_node(&orders(&clone, &[ORDER_UPDATES]), &group, None).unwrap();
    let outside = orders(&clone, &["Same Folder.request.yaml"]);
    write(
        &outside,
        &SHARING.replace("./.resources", "./group/.resources"),
    );
    let before = snapshot(&clone);

    let error = delete_node(&group).unwrap_err();
    assert!(error.details[0].contains("Same Folder.request.yaml"));
    assert_eq!(snapshot(&clone), before);

    std::fs::remove_file(&outside).unwrap();
    delete_node(&group).unwrap();
    assert!(!Path::new(&group).exists());
}

/// Puts `text` at `outside`, and the first request with its messages in a group.
fn group_used_by(clone: &Clone, outside: &str, text: &str) -> String {
    let group = create_folder(&orders(clone, &[]), "group", None).unwrap();
    move_node(&orders(clone, &[ORDER_UPDATES]), &group, None).unwrap();
    write(outside, text);
    group
}

#[test]
fn given_a_refused_group_delete_when_its_hint_is_followed_then_the_group_goes() {
    let clone = clone_of(FIXTURE);
    let outside = orders(&clone, &["Same Folder.request.yaml"]);
    let named = SHARING.replace("./.resources", "./group/.resources");
    let group = group_used_by(&clone, &outside, &named);
    let error = delete_node(&group).unwrap_err();
    assert!(error.details[1].contains("duplicate such a request and delete the first"));

    let copy = duplicate_request_file(&outside, None).unwrap();
    delete_node(&outside).unwrap();
    delete_node(&group).unwrap();

    has_all(&clone, &copy);
}

#[test]
fn given_a_request_that_names_a_missing_folder_in_a_group_when_the_group_is_deleted_then_it_goes() {
    let clone = clone_of(FIXTURE);
    let outside = orders(&clone, &["Same Folder.request.yaml"]);
    let named = SHARING.replace("./.resources", "./group/.resources/gone");
    let group = group_used_by(&clone, &outside, &named);

    delete_node(&group).unwrap();

    assert!(!Path::new(&group).exists());
}

#[test]
fn given_a_group_used_from_outside_when_renamed_to_its_own_name_then_the_other_file_is_unchanged() {
    let clone = clone_of(FIXTURE);
    let outside = orders(&clone, &["Same Folder.request.yaml"]);
    let named = SHARING.replace("./.resources", "./group/.resources");
    let group = group_used_by(&clone, &outside, &named);

    assert_eq!(rename_node(&group, "group").unwrap(), group);

    assert_eq!(read(&outside), named);
}

#[test]
fn given_a_request_that_spells_the_group_differently_when_the_group_moves_then_it_follows() {
    let clone = clone_of(FIXTURE);
    let outside = orders(&clone, &["Same Folder.request.yaml"]);
    let named = SHARING.replace("./.resources", "./GROUP/.resources");
    let group = group_used_by(&clone, &outside, &named);
    // Only a file system that ignores case takes both for one folder.
    if saved(&clone, &outside).1 {
        return;
    }
    let target = create_folder(&orders(&clone, &[]), "target", None).unwrap();

    let renamed = rename_node(&group, "renamed").unwrap();
    has_all(&clone, &outside);
    move_node(&renamed, &target, None).unwrap();

    has_all(&clone, &outside);
}

#[test]
fn given_a_request_outside_that_does_not_read_when_a_group_with_messages_moves_then_it_is_named() {
    let clone = clone_of(FIXTURE);
    let outside = orders(&clone, &["Broken.request.yaml"]);
    let unreadable = "$kind: websocket-request\nname: [\n";
    let group = group_used_by(&clone, &outside, unreadable);
    let target = create_folder(&orders(&clone, &[]), "target", Some(9.0)).unwrap();
    let before = snapshot(&clone);

    for error in [
        move_node(&group, &target, Some(1.0)).unwrap_err(),
        rename_node(&group, "renamed").unwrap_err(),
    ] {
        assert!(error.details[0].contains("Broken.request.yaml"));
    }
    assert_eq!(snapshot(&clone), before);
}

#[test]
#[cfg(unix)]
fn given_messages_behind_a_link_when_their_request_moves_or_goes_then_they_stay() {
    // The messages folder, the request's folder above it, or `.resources` itself.
    for linked in [
        ".resources/Order Updates.resources/messages",
        ".resources/Order Updates.resources",
        ".resources",
    ] {
        let clone = clone_of(FIXTURE);
        let at = orders(&clone, &[linked]);
        let behind = format!("{}/elsewhere", clone.root);
        std::fs::rename(&at, &behind).unwrap();
        std::os::unix::fs::symlink(&behind, &at).unwrap();
        let target = create_folder(&orders(&clone, &[]), "target", Some(9.0)).unwrap();
        let before = snapshot_of(Path::new(&behind));

        let moved = move_node(&orders(&clone, &[ORDER_UPDATES]), &target, Some(1.0)).unwrap();
        assert_eq!(snapshot_of(Path::new(&behind)), before, "{linked}");
        has_all(&clone, &moved);
        delete_node(&moved).unwrap();
        assert_eq!(snapshot_of(Path::new(&behind)), before, "{linked}");
    }
    // Deleted from where it is.
    let clone = clone_of(FIXTURE);
    let messages = orders(&clone, &[".resources/Order Updates.resources/messages"]);
    let behind = format!("{}/elsewhere", clone.root);
    std::fs::rename(&messages, &behind).unwrap();
    std::os::unix::fs::symlink(&behind, &messages).unwrap();
    let before = snapshot_of(Path::new(&behind));
    delete_node(&orders(&clone, &[ORDER_UPDATES])).unwrap();
    assert_eq!(snapshot_of(Path::new(&behind)), before);
}

#[test]
#[cfg(unix)]
fn given_a_message_that_is_a_link_when_its_request_moves_then_it_is_still_found() {
    let clone = clone_of(FIXTURE);
    let messages = orders(&clone, &[".resources/Order Updates.resources/messages"]);
    let link = format!("{messages}/Subscribe.message.yaml");
    std::fs::rename(&link, format!("{messages}/../kept.yaml")).unwrap();
    std::os::unix::fs::symlink("../kept.yaml", &link).unwrap();
    let target = create_folder(&orders(&clone, &[]), "target", None).unwrap();

    let moved = move_node(&orders(&clone, &[ORDER_UPDATES]), &target, None).unwrap();

    has_all(&clone, &moved);
}

#[test]
#[cfg(unix)]
fn given_a_group_whose_messages_are_behind_a_link_when_used_from_outside_then_it_counts_too() {
    for spelled in ["group", "GROUP"] {
        let clone = clone_of(FIXTURE);
        let text = SHARING.replace("./.resources", &format!("./{spelled}/.resources"));
        let outside = orders(&clone, &["Same Folder.request.yaml"]);
        let group = group_used_by(&clone, &outside, &text);
        let messages = format!("{group}/.resources/Order Updates.resources/messages");
        let behind = format!("{}/elsewhere", clone.root);
        std::fs::rename(&messages, &behind).unwrap();
        std::os::unix::fs::symlink(&behind, &messages).unwrap();
        // Only a file system that ignores case takes both for one folder.
        if saved(&clone, &outside).1 {
            continue;
        }

        let error = delete_node(&group).unwrap_err();
        assert!(error.details[0].contains("Same Folder.request.yaml"));
        rename_node(&group, "renamed").unwrap();
        has_all(&clone, &outside);
    }
}

#[test]
#[cfg(unix)]
fn given_a_group_with_a_link_and_no_messages_when_another_file_does_not_read_then_it_still_goes() {
    let clone = clone_of(FIXTURE);
    let group = create_folder(&orders(&clone, &[]), "group", None).unwrap();
    std::os::unix::fs::symlink(&clone.root, format!("{group}/protos")).unwrap();
    write(&orders(&clone, &["Broken.request.yaml"]), "name: [");

    let renamed = rename_node(&group, "renamed").unwrap();
    delete_node(&renamed).unwrap();

    assert!(!Path::new(&renamed).exists());
    assert!(Path::new(&clone.root).exists());
}
