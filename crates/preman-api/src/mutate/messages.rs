//! A WebSocket request keeps its saved messages in a folder its `messages` names (record 152), so a
//! copy, a move or a delete of the request has to do the same to them. Only message files are
//! touched: a path written by hand may name a folder that holds more.

use preman_errors::PremanError;
use preman_workspace::messages::{MESSAGES_KEY, free_messages_folder, message_files};
use preman_workspace::path;
use preman_workspace::paths::RESOURCES_DIR;
use preman_workspace::request_file::WEBSOCKET_KIND;
use preman_yaml::Value;

use super::{exists, io_error, is_request_file, is_within, mkdir_p, read_dir, rename_path};
use super::{read_document, set_field, to_js};

/// The request's own `messages`, when it is a WebSocket request that names a folder.
fn named(text: &str) -> Option<String> {
    let document = to_js(text);
    if document.get("$kind").and_then(Value::as_str) != Some(WEBSOCKET_KIND) {
        return None;
    }
    let named = document.get(MESSAGES_KEY)?.as_str()?;
    (!named.is_empty()).then(|| named.to_owned())
}

/// As Postman joins it: a leading slash means nothing.
fn folder(dir: &str, named: &str) -> String {
    path::join(&[dir, named])
}

/// Whether the folder is this request's alone: beside it under `.resources`, and no other request
/// there names it. Anything else is shared, and stays where it is.
fn is_own(request: &str, messages: &str) -> Result<bool, PremanError> {
    let dir = path::dirname(request);
    let resources = path::join(&[&dir, RESOURCES_DIR]);
    if !is_within(&resources, messages) || path::relative(&resources, messages).is_empty() {
        return Ok(false);
    }
    for (name, kind) in read_dir(&dir)? {
        let other = path::join(&[&dir, &name]);
        if !kind.is_file() || !is_request_file(&other) || other == request {
            continue;
        }
        let shared = read_document(&other)
            .ok()
            .and_then(|text| named(&text))
            .is_some_and(|theirs| path::relative(&folder(&dir, &theirs), messages).is_empty());
        if shared {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Empties out a folder whose messages are gone, and the request's folder above it.
fn remove_if_empty(messages: &str) {
    // A folder that still holds something refuses, which is what is wanted.
    let _ =
        std::fs::remove_dir(messages).and_then(|()| std::fs::remove_dir(path::dirname(messages)));
}

/// Gives each message to `each` with the place it gets beside `file`, and names that folder.
fn placed(
    text: &str,
    messages: &str,
    file: &str,
    each: impl Fn(&str, &str) -> Result<(), PremanError>,
) -> Result<String, PremanError> {
    let next = free_messages_folder(file)?;
    let to = folder(&path::dirname(file), &next);
    mkdir_p(&to)?;
    for message in message_files(messages)? {
        each(&message, &path::join(&[&to, &path::basename(&message)]))?;
    }
    set_field(text, MESSAGES_KEY, Value::Str(next))
}

/// The text of a copy at `file` of the request at `source`, with messages of its own: two requests on
/// one folder would edit each other's.
pub(super) fn copied(source: &str, text: &str, file: &str) -> Result<String, PremanError> {
    let Some(named) = named(text) else {
        return Ok(text.to_owned());
    };
    let messages = folder(&path::dirname(source), &named);
    if !exists(&messages) {
        return Ok(text.to_owned());
    }
    placed(text, &messages, file, |from, to| {
        std::fs::copy(from, to)
            .map(drop)
            .map_err(|e| io_error(&e, "copy", from))
    })
}

/// The text of a request that moved from `was` to `file`: its own messages come along, a shared
/// folder is named from the new place.
pub(super) fn carried(was: &str, text: &str, file: &str) -> Result<String, PremanError> {
    let (from, to) = (path::dirname(was), path::dirname(file));
    let Some(named) = named(text) else {
        return Ok(text.to_owned());
    };
    let messages = folder(&from, &named);
    if path::relative(&from, &to).is_empty() || !exists(&messages) || !is_own(was, &messages)? {
        return rebased(text, &from, &to, None);
    }
    let text = placed(text, &messages, file, rename_path)?;
    remove_if_empty(&messages);
    Ok(text)
}

/// `messages` from the request's new folder. One inside `moved_group` moved with the request.
pub(super) fn rebased(
    text: &str,
    from_dir: &str,
    to_dir: &str,
    moved_group: Option<&str>,
) -> Result<String, PremanError> {
    let Some(named) = named(text) else {
        return Ok(text.to_owned());
    };
    let messages = folder(from_dir, &named);
    let moved_too = moved_group.is_some_and(|group| is_within(group, &messages));
    if moved_too || path::relative(&folder(to_dir, &named), &messages).is_empty() {
        return Ok(text.to_owned());
    }
    set_field(
        text,
        MESSAGES_KEY,
        Value::Str(path::relative(to_dir, &messages)),
    )
}

/// Removes the messages only the request at `target` has. A request that does not parse says nothing
/// about its messages, so they stay.
pub(super) fn delete_of(target: &str) -> Result<(), PremanError> {
    let Some(named) = read_document(target).ok().and_then(|text| named(&text)) else {
        return Ok(());
    };
    let messages = folder(&path::dirname(target), &named);
    if !exists(&messages) || !is_own(target, &messages)? {
        return Ok(());
    }
    for message in message_files(&messages)? {
        std::fs::remove_file(&message).map_err(|e| io_error(&e, "unlink", &message))?;
    }
    remove_if_empty(&messages);
    Ok(())
}
