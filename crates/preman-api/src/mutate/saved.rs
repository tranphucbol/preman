//! One saved message of a WebSocket request, written from its tab: a new one, an edited one, another
//! name, or gone (record 152). What the request names in `preman.send` follows its messages.

use std::path::Path;

use preman_errors::PremanError;
use preman_workspace::collections::{RequestEntry, entry_at};
use preman_workspace::discover::require_workspace;
use preman_workspace::messages::{
    MESSAGE_SUFFIX, MESSAGES_KEY, MessageEntry, SavedMessages, read_messages, write_message,
};
use preman_workspace::path;
use preman_workspace::paths::{resolve_collision, sanitise_segment};
use preman_workspace::schemas::WEBSOCKET_MESSAGE;
use preman_workspace::text::trim;
use preman_yaml::Value;
use preman_yaml::edit_in::{Step, delete_in, set_in};

use super::journal::Journal;
use super::{
    NAME_KEY, exists, io_error, read_document, set_field, to_js, usage, validate_against,
    validate_request, yaml_error,
};

const CONTENT_TYPE_KEY: &str = "contentType";
const CONTENT_KEY: &str = "content";
const PREMAN_KEY: &str = "preman";
const SEND_KEY: &str = "send";

/// What the message bar of a request's tab does to one saved message. `file` is a
/// [`MessageEntry::file`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageEdit {
    Create {
        name: String,
        content_type: String,
        content: String,
    },
    Save {
        file: String,
        content_type: String,
        content: String,
    },
    Rename {
        file: String,
        name: String,
    },
    Delete {
        file: String,
    },
}

fn request_at(root: &str, file: &str, text: &str) -> Result<RequestEntry, PremanError> {
    entry_at(&require_workspace(root)?, file, &to_js(text))
}

fn folder_of(document: &Value) -> Option<&str> {
    document
        .get(MESSAGES_KEY)
        .and_then(Value::as_str)
        .filter(|named| !named.is_empty())
}

/// The messages of the request at `file`. One that is not saved yet has none.
pub fn saved_messages(root: &str, file: &str) -> Result<SavedMessages, PremanError> {
    if !exists(file) {
        return Ok(SavedMessages::default());
    }
    let text = read_document(file)?;
    let document = to_js(&text);
    read_messages(
        Path::new(root),
        &request_at(root, file, &text)?,
        folder_of(&document),
    )
}

/// Does `edit` to a message of the request at `request`, and answers the message as it is now, or
/// nothing once it is gone.
pub fn edit_message(
    root: &str,
    request: &str,
    edit: &MessageEdit,
) -> Result<Option<MessageEntry>, PremanError> {
    let text = read_document(request)?;
    let entry = request_at(root, request, &text)?;
    let file = match edit {
        MessageEdit::Create {
            name,
            content_type,
            content,
        } => return write_message(Path::new(root), &entry, name, content_type, content).map(Some),
        MessageEdit::Save { file, .. }
        | MessageEdit::Rename { file, .. }
        | MessageEdit::Delete { file } => file,
    };
    let document = to_js(&text);
    // Only a message of this request, so an edit cannot name another file of the workspace.
    let messages = saved_messages(root, request)?.messages;
    let message = messages
        .iter()
        .find(|message| message.file == *file)
        .ok_or_else(|| {
            usage(
                format!("\"{}\" has no saved message at {file}", entry.path),
                ["it was moved or deleted outside preman"],
            )
        })?;
    let full = path::join(&[root, file]);
    let now = match edit {
        MessageEdit::Create { .. } => return Ok(None),
        MessageEdit::Save {
            content_type,
            content,
            ..
        } => {
            save(&full, message, content_type, content)?;
            file.clone()
        }
        MessageEdit::Rename { name, .. } => {
            let name = trim(name);
            if messages
                .iter()
                .any(|other| other.name == name && other.file != *file)
            {
                return Err(usage(
                    format!(
                        "\"{}\" already has a saved message named \"{name}\"",
                        entry.path
                    ),
                    ["pick another name"],
                ));
            }
            rename(
                &full,
                name,
                request,
                &sending(request, &text, &message.name, Some(name))?,
            )?
        }
        MessageEdit::Delete { .. } => {
            delete(
                &full,
                request,
                &sending(request, &text, &message.name, None)?,
            )?;
            return Ok(None);
        }
    };
    let named = path::basename(&now);
    // The file is written, so a neighbour that does not read must not make this a failure.
    let after = read_messages(Path::new(root), &entry, folder_of(&document))?;
    Ok(after
        .messages
        .into_iter()
        .find(|message| path::basename(&message.file) == named))
}

fn save(
    full: &str,
    message: &MessageEntry,
    content_type: &str,
    content: &str,
) -> Result<(), PremanError> {
    let mut text = read_document(full)?;
    if message.content_type != content_type {
        text = set_field(&text, CONTENT_TYPE_KEY, Value::Str(content_type.into()))?;
    }
    if message.content != content {
        text = set_field(&text, CONTENT_KEY, Value::Str(content.into()))?;
    }
    validate_against(full, &text, &WEBSOCKET_MESSAGE)?;
    Journal::all_or_nothing(|journal| journal.write(full, &text))
}

/// The file takes the new name too, as a renamed request's does.
fn rename(
    full: &str,
    name: &str,
    request: &str,
    request_text: &Option<String>,
) -> Result<String, PremanError> {
    let base = sanitise_segment(name)?;
    let text = set_field(&read_document(full)?, NAME_KEY, Value::Str(name.into()))?;
    validate_against(full, &text, &WEBSOCKET_MESSAGE)?;
    let stays = path::basename(full).eq_ignore_ascii_case(&format!("{base}{MESSAGE_SUFFIX}"));
    let to = if stays {
        full.to_owned()
    } else {
        resolve_collision(&path::dirname(full), &base, MESSAGE_SUFFIX)?
    };
    Journal::all_or_nothing(|journal| {
        journal.write(full, &text)?;
        if !stays {
            journal.rename(full, &to)?;
        }
        match request_text {
            Some(text) => journal.write(request, text),
            None => Ok(()),
        }
    })?;
    Ok(to)
}

fn delete(full: &str, request: &str, request_text: &Option<String>) -> Result<(), PremanError> {
    Journal::all_or_nothing(|journal| {
        if let Some(text) = request_text {
            journal.write(request, text)?;
        }
        std::fs::remove_file(full).map_err(|e| io_error(&e, "unlink", full))
    })
}

/// The request's text with `was` in `preman.send` as `now`, or left out. `None` when it does not
/// send that message in a run.
fn sending(
    file: &str,
    text: &str,
    was: &str,
    now: Option<&str>,
) -> Result<Option<String>, PremanError> {
    let key = |key: &str| Step::Key(key.into());
    let document = to_js(text);
    let at = [key(PREMAN_KEY), key(SEND_KEY)];
    let edited = match document.get(PREMAN_KEY).and_then(|own| own.get(SEND_KEY)) {
        Some(Value::Str(one)) if one == was => match now {
            Some(name) => set_in(text, &at, &Value::Str(name.into())),
            None => delete_in(text, &at),
        },
        Some(Value::Seq(names)) => {
            let is_it = |name: &Value| name.as_str() == Some(was);
            if !names.iter().any(is_it) {
                return Ok(None);
            }
            let names: Vec<Value> = names
                .iter()
                .filter(|name| now.is_some() || !is_it(name))
                .map(|name| match now {
                    Some(now) if is_it(name) => Value::Str(now.into()),
                    _ => name.clone(),
                })
                .collect();
            if names.is_empty() {
                delete_in(text, &at)
            } else {
                set_in(text, &at, &Value::Seq(names))
            }
        }
        _ => return Ok(None),
    }
    .map_err(yaml_error)?;
    validate_request(file, &edited)?;
    Ok(Some(edited))
}
