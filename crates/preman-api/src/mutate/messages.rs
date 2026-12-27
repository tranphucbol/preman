//! A WebSocket request keeps its saved messages in a folder its `messages` names (record 152), so a
//! copy, a move or a delete of the request has to do the same to them. Only message files are
//! touched: a path written by hand may name a folder that holds more.

use std::path::Path;

use preman_errors::PremanError;
use preman_workspace::discover::find_workspace;
use preman_workspace::messages::{MESSAGES_KEY, free_messages_folder, message_files};
use preman_workspace::path;
use preman_workspace::paths::{RESOURCES_DIR, collections_dir_for};
use preman_workspace::request_file::WEBSOCKET_KIND;
use preman_yaml::Value;

use super::journal::Journal;
use super::{exists, io_error, is_request_file, is_within, read_dir, usage};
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

/// The messages folder another request of the workspace names.
enum Uses {
    Nothing,
    Folder(String),
    /// The file does not read, so it may name any.
    Unknown,
}

fn uses_of(file: &str) -> Uses {
    let Ok(text) = read_document(file) else {
        return Uses::Unknown;
    };
    let document = to_js(&text);
    match document.get("$kind") {
        Some(Value::Str(kind)) if kind != WEBSOCKET_KIND => return Uses::Nothing,
        _ => {}
    }
    match document.get(MESSAGES_KEY) {
        None | Some(Value::Null) => Uses::Nothing,
        Some(Value::Str(named)) if named.is_empty() => Uses::Nothing,
        Some(Value::Str(named)) => Uses::Folder(folder(&path::dirname(file), named)),
        Some(_) => Uses::Unknown,
    }
}

fn requests_under(dir: &str, out: &mut Vec<String>) -> Result<(), PremanError> {
    for (name, kind) in read_dir(dir)? {
        let full = path::join(&[dir, &name]);
        if name.starts_with('.') {
            continue;
        }
        if kind.is_dir() {
            requests_under(&full, out)?;
        } else if is_request_file(&full) {
            out.push(full);
        }
    }
    Ok(())
}

/// Every request of the workspace `node` is in, but the ones at or under `node`. `None` when they
/// cannot all be found.
fn others(node: &str) -> Option<Vec<String>> {
    let workspace = find_workspace(&path::dirname(node))?;
    let mut all = Vec::new();
    requests_under(&collections_dir_for(&workspace.root), &mut all).ok()?;
    all.retain(|file| !is_within(node, file));
    Some(all)
}

/// The way from `parent` to `child` when `child` is `parent` or inside it, links and the case of a
/// name included.
fn way_inside(parent: &str, child: &str) -> Option<String> {
    if is_within(parent, child) {
        return Some(path::relative(parent, child));
    }
    let parent = std::fs::canonicalize(parent).ok()?;
    let is_parent = |at: &&Path| std::fs::canonicalize(at).is_ok_and(|at| at == parent);
    let child = Path::new(child);
    // By the written path first: a link inside `parent` leads out of it.
    let resolved = std::fs::canonicalize(child).ok();
    let inside = match child.ancestors().find(is_parent) {
        Some(at) => child.strip_prefix(at),
        None => resolved.as_ref()?.strip_prefix(&parent),
    }
    .ok()?;
    let names: Vec<_> = inside.iter().map(|name| name.to_string_lossy()).collect();
    Some(names.join("/"))
}

fn holds(parent: &str, child: &str) -> bool {
    way_inside(parent, child).is_some()
}

fn is_same(one: &str, other: &str) -> bool {
    holds(one, other) && holds(other, one)
}

/// Whether a link is on the way from `dir` down to `messages`, or is one of the messages. What it
/// leads to is somebody else's.
fn is_linked(dir: &str, messages: &str) -> bool {
    let is_link = |file: &str| Path::new(file).is_symlink();
    let mut at = dir.to_owned();
    path::relative(dir, messages).split('/').any(|name| {
        at = path::join(&[&at, name]);
        is_link(&at)
    }) || message_files(messages).map_or(true, |files| files.iter().any(|file| is_link(file)))
}

/// Whether the folder is this request's alone: beside it under `.resources` and not through a link,
/// and no other request of the workspace names it. A folder that may be shared is not: its messages
/// are never taken away.
fn is_own(request: &str, messages: &str) -> bool {
    let dir = path::dirname(request);
    let resources = path::join(&[&dir, RESOURCES_DIR]);
    is_within(&resources, messages)
        && !path::relative(&resources, messages).is_empty()
        && !is_linked(&dir, messages)
        && others(request).is_some_and(|others| {
            others.iter().all(|other| match uses_of(other) {
                Uses::Nothing => true,
                Uses::Folder(theirs) => !is_same(&theirs, messages),
                Uses::Unknown => false,
            })
        })
}

/// Empties out a folder whose messages are gone, and the request's folder above it.
fn remove_if_empty(messages: &str) {
    // A folder that still holds something refuses, which is what is wanted.
    let _ =
        std::fs::remove_dir(messages).and_then(|()| std::fs::remove_dir(path::dirname(messages)));
}

/// The messages of one request on their way to a folder beside `file`.
pub(super) struct Transfer {
    from: String,
    to: String,
}

impl Transfer {
    /// The transfer, and the request's text once it names the new folder. Nothing is touched yet.
    fn plan(text: &str, from: String, file: &str) -> Result<(String, Self), PremanError> {
        let next = free_messages_folder(file)?;
        let to = folder(&path::dirname(file), &next);
        let text = set_field(text, MESSAGES_KEY, Value::Str(next))?;
        Ok((text, Self { from, to }))
    }

    fn each(
        &self,
        journal: &mut Journal,
        step: impl Fn(&mut Journal, &str, &str) -> Result<(), PremanError>,
    ) -> Result<(), PremanError> {
        journal.make_dir(&self.to)?;
        for message in message_files(&self.from)? {
            let to = path::join(&[&self.to, &path::basename(&message)]);
            step(journal, &message, &to)?;
        }
        Ok(())
    }

    pub(super) fn copy(&self, journal: &mut Journal) -> Result<(), PremanError> {
        self.each(journal, Journal::copy)
    }

    pub(super) fn carry(&self, journal: &mut Journal) -> Result<(), PremanError> {
        self.each(journal, Journal::rename)
    }

    /// Removes the folder a carry left behind.
    pub(super) fn tidy(&self) {
        remove_if_empty(&self.from);
    }
}

/// The text of a copy at `file` of the request at `source`, with messages of its own: two requests on
/// one folder would edit each other's.
pub(super) fn copied(
    source: &str,
    text: &str,
    file: &str,
) -> Result<(String, Option<Transfer>), PremanError> {
    let messages = named(text)
        .map(|named| folder(&path::dirname(source), &named))
        .filter(|messages| exists(messages));
    let Some(messages) = messages else {
        return Ok((text.to_owned(), None));
    };
    let (text, transfer) = Transfer::plan(text, messages, file)?;
    Ok((text, Some(transfer)))
}

/// The text of a request that moves from `was` to `file`: its own messages come along, a shared
/// folder is named from the new place.
pub(super) fn carried(
    was: &str,
    text: &str,
    file: &str,
) -> Result<(String, Option<Transfer>), PremanError> {
    let (from, to) = (path::dirname(was), path::dirname(file));
    let Some(named) = named(text) else {
        return Ok((text.to_owned(), None));
    };
    let messages = folder(&from, &named);
    if path::relative(&from, &to).is_empty() || !exists(&messages) || !is_own(was, &messages) {
        return Ok((rebased(text, &from, &to, None)?, None));
    }
    let (text, transfer) = Transfer::plan(text, messages, file)?;
    Ok((text, Some(transfer)))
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

/// The requests outside `group` that name a messages folder inside it, with the text that names it
/// once the group is at `next`. One that does not read cannot be told, so a group with messages stays.
pub(super) fn followers(group: &str, next: &str) -> Result<Vec<(String, String)>, PremanError> {
    let mut out = Vec::new();
    if group == next {
        return Ok(out);
    }
    let holding = holding(group)?;
    if holding == Holding::Nothing {
        return Ok(out);
    }
    let mut unknown = Vec::new();
    for file in others_of(group)? {
        let messages = match uses_of(&file) {
            Uses::Folder(messages) => messages,
            Uses::Nothing => continue,
            Uses::Unknown => {
                if holding == Holding::Messages {
                    unknown.push(does_not_read(&file));
                }
                continue;
            }
        };
        let Some(inside) = way_inside(group, &messages) else {
            continue;
        };
        let moved = path::join(&[next, &inside]);
        let named = path::relative(&path::dirname(&file), &moved);
        let text = set_field(&read_document(&file)?, MESSAGES_KEY, Value::Str(named))?;
        out.push((file, text));
    }
    if unknown.is_empty() {
        return Ok(out);
    }
    let hint = "correct the file, or delete it".to_owned();
    Err(used_outside(group, unknown.into_iter().chain([hint])))
}

fn does_not_read(file: &str) -> String {
    format!("{file} does not read, so it may send them")
}

fn used_outside(group: &str, details: impl IntoIterator<Item = String>) -> PremanError {
    let name = path::basename(group);
    usage(
        format!("{name} holds saved messages that a request outside it may send"),
        details,
    )
}

/// The requests outside a group that holds messages.
fn others_of(group: &str) -> Result<Vec<String>, PremanError> {
    others(group).ok_or_else(|| {
        let unknown = "the other requests of the workspace could not be listed".to_owned();
        used_outside(group, [unknown])
    })
}

/// What a group has that a request outside it may name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Holding {
    Nothing,
    /// A link, which may lead to messages. They are not looked for: it may lead to anything.
    Link,
    Messages,
}

/// The most that is anywhere in the directory, the hidden folders included.
fn holding(dir: &str) -> Result<Holding, PremanError> {
    if !message_files(dir)?.is_empty() {
        return Ok(Holding::Messages);
    }
    let mut most = Holding::Nothing;
    for (name, kind) in read_dir(dir)? {
        most = most.max(if kind.is_symlink() {
            Holding::Link
        } else if kind.is_dir() {
            holding(&path::join(&[dir, &name]))?
        } else {
            Holding::Nothing
        });
        if most == Holding::Messages {
            break;
        }
    }
    Ok(most)
}

/// Refuses to delete a group whose saved messages a request outside it may send.
pub(super) fn refuse_if_used_outside(group: &str) -> Result<(), PremanError> {
    let holding = holding(group)?;
    if holding == Holding::Nothing {
        return Ok(());
    }
    let users: Vec<String> = others_of(group)?
        .iter()
        .filter_map(|file| match uses_of(file) {
            Uses::Folder(messages) if may_exist(&messages) && holds(group, &messages) => {
                Some(format!("{file} sends messages saved in it"))
            }
            Uses::Unknown if holding == Holding::Messages => Some(does_not_read(file)),
            _ => None,
        })
        .collect();
    if users.is_empty() {
        return Ok(());
    }
    let hint = "duplicate such a request and delete the first, so the copy has messages of its own, or \
                correct the file";
    Err(used_outside(
        group,
        users.into_iter().chain([hint.to_owned()]),
    ))
}

/// A folder that cannot be looked at may be there.
fn may_exist(dir: &str) -> bool {
    Path::new(dir).try_exists().unwrap_or(true)
}

/// The message files only the request at `target` has. A request that does not parse says nothing
/// about its messages, so they stay.
pub(super) fn own_files(target: &str) -> Result<Vec<String>, PremanError> {
    let Some(named) = read_document(target).ok().and_then(|text| named(&text)) else {
        return Ok(Vec::new());
    };
    let messages = folder(&path::dirname(target), &named);
    if !exists(&messages) || !is_own(target, &messages) {
        return Ok(Vec::new());
    }
    message_files(&messages)
}

pub(super) fn delete(files: &[String]) -> Result<(), PremanError> {
    for file in files {
        std::fs::remove_file(file).map_err(|e| io_error(&e, "unlink", file))?;
    }
    if let Some(file) = files.first() {
        remove_if_empty(&path::dirname(file));
    }
    Ok(())
}
