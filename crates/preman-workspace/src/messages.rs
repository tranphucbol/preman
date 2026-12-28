//! A WebSocket request's saved messages: Postman's `websocket-message` files, one per message, in the
//! folder the request's `messages` names. A request without `messages` has none, as in Postman.

use std::path::Path;

use preman_errors::{Exit, PremanError, SourceLocation};
use preman_yaml::Value;
use preman_yaml::check::safe_parse;
use preman_yaml::edit_in::{Step, set_in};
use preman_yaml::emit::stringify;
use preman_yaml::parse::{Mode, parse};
use preman_yaml::value::Map;

use super::atomic::write_file_atomic;
use super::collections::{RequestEntry, read_dir};
use super::discover::{ROOT_PATH, or_empty};
use super::path;
use super::paths::{
    ORDER_STEP, REQUEST_SUFFIX, RESOURCES_DIR, next_order, node_id_for, resolve_collision,
    resolve_collision_with, sanitise_segment, within_dir,
};
use super::request_file::WEBSOCKET_KIND;
use super::schemas::{WEBSOCKET_MESSAGE, WEBSOCKET_REQUEST};
use super::text::{exists, read_utf8, trim};

pub const MESSAGE_SUFFIX: &str = ".message.yaml";
/// What Postman reads as a message file, in any case.
const MESSAGE_SUFFIXES: [&str; 2] = [MESSAGE_SUFFIX, ".message.yml"];
pub const MESSAGE_KIND: &str = "websocket-message";
pub const MESSAGES_KEY: &str = "messages";
const MESSAGES_DIR: &str = "messages";
/// Postman sorts a message without an `order` as if it were 0.
const NO_ORDER: f64 = 0.0;

#[derive(Clone, Debug, PartialEq)]
pub struct MessageEntry {
    /// Posix path relative to the workspace root; unique.
    pub file: String,
    /// `name` from the YAML, falling back to the file name less its suffix.
    pub name: String,
    pub order: Option<f64>,
    /// `text`, `json`, `xml`, `html`, `hex` or `base64`; the schema lets nothing else through.
    pub content_type: String,
    /// As written, before variables are filled.
    pub content: String,
}

/// A request's messages in Postman's order, and what kept the other files from being read.
#[derive(Debug, Default)]
pub struct SavedMessages {
    pub messages: Vec<MessageEntry>,
    pub unreadable: Vec<PremanError>,
    /// The request names a folder that is not there. It has no messages then, as in Postman.
    pub no_folder: bool,
}

/// The folder `named`, the request's own `messages`, stands for. Postman joins it to the request's
/// folder even when it starts with a slash. A path that leaves the workspace is refused, as for other
/// files a request names; a link inside it is followed.
fn messages_dir(root: &str, request: &RequestEntry, named: &str) -> Result<String, PremanError> {
    let dir = path::join(&[&path::dirname(&request.file_path), named]);
    if path::relative(root, &dir).is_empty() || within_dir(root, &dir).is_some() {
        return Ok(dir);
    }
    Err(PremanError::new(format!(
        "the messages folder of \"{}\" is outside the workspace",
        request.path
    ))
    .with_details([format!("messages: {named}"), format!("workspace: {root}")])
    .with_location(at(&request.file_path)))
}

fn at(file: &str) -> Option<SourceLocation> {
    Some(SourceLocation {
        file: file.to_string(),
        line: None,
        column: None,
    })
}

/// Reads the folder `named` by the request's `messages`. A file Postman would skip without a word is
/// kept in `unreadable`, for lint to list each and a run to stop at the first.
pub fn read_messages(
    root: &Path,
    request: &RequestEntry,
    named: Option<&str>,
) -> Result<SavedMessages, PremanError> {
    let root = root.to_string_lossy();
    let mut out = SavedMessages::default();
    let Some(named) = named.filter(|n| !n.is_empty()) else {
        return Ok(out);
    };
    let dir = messages_dir(&root, request, named)?;
    if !exists(&dir) {
        out.no_folder = true;
        return Ok(out);
    }
    for full in message_files(&dir)? {
        let base = path::basename(&full);
        match read_message(&root, &full, stem_of(&base).unwrap_or(&base)) {
            Ok(message) => out.messages.push(message),
            Err(error) => out.unreadable.push(error),
        }
    }
    // Postman compares the names with `<`, not in the order of a language.
    out.messages.sort_by(|a, b| {
        let order = |message: &MessageEntry| message.order.unwrap_or(NO_ORDER);
        order(a)
            .total_cmp(&order(b))
            .then_with(|| a.name.encode_utf16().cmp(b.name.encode_utf16()))
    });
    Ok(out)
}

/// The files of a folder that Postman takes as messages.
pub fn message_files(dir: &str) -> Result<Vec<String>, PremanError> {
    Ok(read_dir(dir)?
        .into_iter()
        .filter(|(base, _)| stem_of(base).is_some())
        .map(|(base, _)| path::join(&[dir, &base]))
        .filter(|full| Path::new(full).is_file())
        .collect())
}

/// The request's messages, all of them readable: a run that lost one would send something else than
/// the file says.
pub fn messages_of(
    root: &Path,
    request: &RequestEntry,
    named: Option<&str>,
) -> Result<Vec<MessageEntry>, PremanError> {
    let read = read_messages(root, request, named)?;
    match read.unreadable.into_iter().next() {
        Some(error) => Err(error),
        None => Ok(read.messages),
    }
}

/// The messages `names` picks, in the order of `names`; a name may come twice. One that no message
/// has, or that several have, is an error that lists what there is.
pub fn pick_messages<'a>(
    request: &RequestEntry,
    messages: &'a [MessageEntry],
    names: &[String],
) -> Result<Vec<&'a MessageEntry>, PremanError> {
    names
        .iter()
        .map(|name| {
            let mut found = messages.iter().filter(|message| message.name == *name);
            match (found.next(), found.next()) {
                (Some(message), None) => Ok(message),
                (None, _) => Err(unknown_message(request, messages, name)),
                (Some(_), Some(_)) => Err(PremanError::new(format!(
                    "\"{}\" has several saved messages named \"{name}\"",
                    request.path
                ))
                .with_details(
                    messages
                        .iter()
                        .filter(|message| message.name == *name)
                        .map(|message| message.file.clone()),
                )
                .with_location(at(&request.file_path))),
            }
        })
        .collect()
}

fn unknown_message(request: &RequestEntry, messages: &[MessageEntry], name: &str) -> PremanError {
    let details = if messages.is_empty() {
        vec!["it has no saved messages".to_string()]
    } else {
        messages
            .iter()
            .map(|message| format!("saved message: {}", message.name))
            .collect()
    };
    PremanError::new(format!(
        "\"{}\" has no saved message named \"{name}\"",
        request.path
    ))
    .with_details(details)
    .with_location(at(&request.file_path))
}

/// Saves a new message of `request`, after its others, and reads it back. The first message of a
/// request that names no folder also adds `messages` to the request file, the one value changed
/// there (record 069): Postman reads no folder a request does not name.
pub fn write_message(
    root: &Path,
    request: &RequestEntry,
    name: &str,
    content_type: &str,
    content: &str,
) -> Result<MessageEntry, PremanError> {
    let name = trim(name);
    let base = sanitise_segment(name)?;
    let text = read_utf8(&request.file_path)
        .map_err(|message| PremanError::new(message).with_location(at(&request.file_path)))?;
    let document = or_empty(parse(&text, Mode::Strict).map_err(|message| {
        PremanError::new(format!("failed to parse {}: {message}", request.file_path))
            .with_location(at(&request.file_path))
    })?);
    if document.get("$kind").and_then(Value::as_str) != Some(WEBSOCKET_KIND) {
        return Err(PremanError::new(format!(
            "\"{}\" is not a {WEBSOCKET_KIND}, so it has no saved messages",
            request.path
        ))
        .with_exit_code(Exit::Cli));
    }
    let named = document
        .get(MESSAGES_KEY)
        .and_then(Value::as_str)
        .filter(|named| !named.is_empty());
    let existing = read_messages(root, request, named)?;
    if existing.messages.iter().any(|message| message.name == name) {
        return Err(PremanError::new(format!(
            "\"{}\" already has a saved message named \"{name}\"",
            request.path
        ))
        .with_exit_code(Exit::Cli)
        .with_details(["pick another name"]));
    }
    let unread: Vec<Unread> = existing.unreadable.iter().filter_map(unread).collect();
    if let Some(unread) = unread.iter().find(|unread| unread.name == name) {
        return Err(PremanError::new(format!(
            "\"{}\" may already have a saved message named \"{name}\"",
            request.path
        ))
        .with_exit_code(Exit::Cli)
        .with_details([
            format!("{} does not read", unread.file),
            "mend that file, or pick another name".to_string(),
        ]));
    }
    let order = order_after(&existing.messages, &unread);
    let message = message_document(name, content_type, content, order)?;
    let root = root.to_string_lossy();
    let (folder, edited) = match named {
        Some(named) => (named.to_string(), None),
        None => {
            let folder = free_messages_folder(&request.file_path)?;
            let edited = with_messages_folder(request, &text, &folder)?;
            (folder, Some(edited))
        }
    };
    let dir = messages_dir(&root, request, &folder)?;
    let full = resolve_collision(&dir, &base, MESSAGE_SUFFIX)?;
    // The message first: a request that names a folder which is not there yet is only empty, while a
    // failure between the two leaves the request as it was.
    write_file_atomic(&full, &stringify(&message))?;
    if let Some(edited) = edited {
        write_file_atomic(&request.file_path, &edited)?;
    }
    read_message(&root, &full, &base)
}

/// A message file that does not read. Its name and its place stay its own until somebody mends it.
struct Unread {
    file: String,
    name: String,
    /// `None` when that cannot be told.
    order: Option<f64>,
}

fn unread(error: &PremanError) -> Option<Unread> {
    let file = error.location()?.file.clone();
    let text = read_utf8(&file).unwrap_or_default();
    // The rest of the file may be broken, so each field is read from its own line.
    let field = |key: &str| {
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("{key}:")))?;
        parse(line, Mode::Strict).ok()?.get(key).cloned()
    };
    let base = path::basename(&file);
    let name = match field("name") {
        Some(Value::Str(name)) if !name.is_empty() => name,
        _ => stem_of(&base).unwrap_or(&base).to_string(),
    };
    let order = match field("order") {
        Some(Value::Num(order)) => Some(order),
        _ => None,
    };
    Some(Unread { file, name, order })
}

/// The place after every message, with one left free for each file whose own is not known.
fn order_after(messages: &[MessageEntry], unread: &[Unread]) -> f64 {
    let orders: Vec<Option<f64>> = messages
        .iter()
        .map(|message| message.order)
        .chain(unread.iter().map(|unread| unread.order))
        .collect();
    let unknown = unread.iter().filter(|unread| unread.order.is_none());
    unknown.fold(next_order(&orders), |order, _| order + ORDER_STEP)
}

fn message_document(
    name: &str,
    content_type: &str,
    content: &str,
    order: f64,
) -> Result<Value, PremanError> {
    let mut document = Map::new();
    document.insert("$kind", Value::Str(MESSAGE_KIND.into()));
    document.insert("name", Value::Str(name.into()));
    document.insert("contentType", Value::Str(content_type.into()));
    document.insert("content", Value::Str(content.into()));
    document.insert("order", Value::Num(order));
    let document = Value::Map(document);
    safe_parse(&WEBSOCKET_MESSAGE, &document).map_err(|issues| {
        PremanError::new(format!("\"{name}\" cannot be saved as a message"))
            .with_exit_code(Exit::Cli)
            .with_details(issues.iter().map(|i| i.line(ROOT_PATH)))
    })?;
    Ok(document)
}

/// `./.resources/<stem>.resources/messages`, beside the examples of the request at `file`. A folder
/// already there that the request does not name was left by a deleted request: its messages are not
/// this one's, so another is taken.
pub fn free_messages_folder(file: &str) -> Result<String, PremanError> {
    let base = path::basename(file);
    let stem = base.strip_suffix(REQUEST_SUFFIX).unwrap_or(&base);
    let parent = format!("{RESOURCES_DIR}/{stem}{RESOURCES_DIR}");
    let dir = path::join(&[&path::dirname(file), &parent]);
    let free = resolve_collision_with(
        |candidate| exists(&path::join(&[&dir, candidate])),
        MESSAGES_DIR,
        "",
    )?;
    Ok(format!("./{parent}/{free}"))
}

fn with_messages_folder(
    request: &RequestEntry,
    text: &str,
    folder: &str,
) -> Result<String, PremanError> {
    let refused = |details: Vec<String>| {
        PremanError::new(format!(
            "{} cannot name a messages folder",
            request.file_path
        ))
        .with_exit_code(Exit::Cli)
        .with_details(details)
    };
    let edited = set_in(
        text,
        &[Step::Key(MESSAGES_KEY.into())],
        &Value::Str(folder.into()),
    )
    .map_err(|message| refused(vec![message]))?;
    let value = parse(&edited, Mode::Strict).map_err(|message| refused(vec![message]))?;
    safe_parse(&WEBSOCKET_REQUEST, &value)
        .map_err(|issues| refused(issues.iter().map(|i| i.line(ROOT_PATH)).collect()))?;
    Ok(edited)
}

/// The file name less its suffix, for a name Postman takes as a message file.
fn stem_of(base: &str) -> Option<&str> {
    MESSAGE_SUFFIXES.iter().find_map(|suffix| {
        let cut = base.len().checked_sub(suffix.len())?;
        let (stem, end) = (base.get(..cut)?, base.get(cut..)?);
        end.eq_ignore_ascii_case(suffix).then_some(stem)
    })
}

fn read_message(root: &str, full: &str, stem: &str) -> Result<MessageEntry, PremanError> {
    let raw = read_utf8(full)
        .and_then(|text| parse(&text, Mode::Strict))
        .map_err(|message| {
            PremanError::new(format!("failed to parse {full}: {message}")).with_location(at(full))
        })?;
    let parsed = safe_parse(&WEBSOCKET_MESSAGE, &or_empty(raw)).map_err(|issues| {
        PremanError::new(format!("unexpected shape in {full}"))
            .with_details(issues.iter().map(|i| i.line(ROOT_PATH)))
            .with_location(at(full))
    })?;
    let text = |key: &str| parsed.get(key).and_then(Value::as_str).unwrap_or_default();
    Ok(MessageEntry {
        file: node_id_for(root, full),
        name: Some(text("name"))
            .filter(|name| !name.is_empty())
            .unwrap_or(stem)
            .to_string(),
        order: match parsed.get("order") {
            Some(Value::Num(n)) => Some(*n),
            _ => None,
        },
        content_type: text("contentType").to_string(),
        content: text("content").to_string(),
    })
}
