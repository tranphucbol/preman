//! A WebSocket request's editor (record 152): the url and its one button, the message to send, and
//! what a run without a person sends and when it stops.

use std::rc::Rc;

use dioxus::prelude::*;
use protocol::{CommandFormat, MessageEdit};
use serde_json::Value;

use crate::controls::{Banner, BannerTone, Button, Choice, Field, IconButton, Select, Tier, Variant};
use crate::editor::{self, CodeEditor, EditorEvent};
use crate::icons::{self, ICON_SIZE, glyph};
use crate::menu::{ContextMenu, Entry};
use crate::model::body::CodeLanguage;
use crate::model::command::{HIDE_LABEL, command_title};
use crate::model::format::format_json_template;
use crate::model::messages::{Composer, FORMATS, JSON, MessageDraft, NEW_MESSAGE, byte_count, format_label};
use crate::model::request::{field, read_text};
use crate::model::runs::Connection;
use crate::model::tabs::{SubTab, SubTabEntry};
use crate::model::websocket::{
    HANDSHAKE_TIMEOUT, IDLE_MS, MAX_DURATION_MS, MAX_MESSAGES, MAX_PAYLOAD, edit_number, edit_send, edit_verify,
    read_send, verifies_certificate,
};
use crate::popover::{Align, Anchor};
use crate::request_editor::{SAVE_LABEL, SAVED_LABEL, apply, commit};
use crate::session::{Ask, Failure, SessionStore};
use crate::shell::AppearanceStore;
use crate::token_box::{self, ClickedToken, TokenBox};
use crate::workspace::WorkspaceStore;
use crate::{dom, shortcuts};

pub const WEBSOCKET_SUB_TABS: [SubTabEntry; 7] = [
    SubTabEntry {
        id: SubTab::Params,
        label: "Params",
    },
    SubTabEntry {
        id: SubTab::Auth,
        label: "Auth",
    },
    SubTabEntry {
        id: SubTab::Headers,
        label: "Headers",
    },
    SubTabEntry {
        id: SubTab::Body,
        label: "Message",
    },
    SubTabEntry {
        id: SubTab::Scripts,
        label: "Scripts",
    },
    SubTabEntry {
        id: SubTab::Settings,
        label: "Settings",
    },
    SubTabEntry {
        id: SubTab::Yaml,
        label: "YAML",
    },
];

const URL_PLACEHOLDER: &str = "{{ws_url}}/path";
/// The value of the row that stands for a message no file holds; no file is called this.
const NEW_ROW: &str = "";
const HEADING: &str = "text-xs font-medium text-ink";
const LATER_HEADING: &str = "mt-3 text-xs font-medium text-ink";
const SENT_NOTE: &str = "The CLI, flows and agents send the ticked messages, top to bottom.";
const NO_HANDSHAKE_LIMIT: &str = "0 is no limit";
const DEFAULT_HANDSHAKE: &str = "0";
const DEFAULT_PAYLOAD_MB: &str = "10";
const DEFAULT_IDLE_MS: &str = "2000";
const DEFAULT_DURATION_MS: &str = "30000";
const NO_LIMIT: &str = "none";
const BEAUTIFY_REFUSED: &str = "Beautify left this message as it is.";
const VERIFY_ID: &str = "ws-verify";

/// The bar over a WebSocket request: its url, and one button for the connection.
#[component]
pub fn WebSocketRequestBar(node_id: String, data: Value, dirty: bool) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let session = use_context::<SessionStore>();
    let mut clicked = use_signal(|| None::<ClickedToken>);
    let url = read_text(&data, field::URL);
    let connection = session.runs.read().connection_for(&node_id);
    let command_open = (session.command_open)();
    let button_node = node_id.clone();
    rsx! {
        div { class: "flex shrink-0 items-center gap-1.5 border-b border-line px-gutter py-2",
            // The window's top-corner alerts hang below this row, clear of Connect.
            "data-alert-anchor": "",
            div { class: "min-w-0 flex-1",
                Field {
                    id: "ws-url",
                    value: url.clone(),
                    placeholder: URL_PLACEHOLDER,
                    label: "WebSocket URL",
                    mono: true,
                    on_token: move |token| clicked.set(Some(token)),
                    on_commit: {
                        let node_id = node_id.clone();
                        move |typed: String| commit(workspace, &node_id, field::URL, &url, typed)
                    },
                }
            }
            // One element through every state, so the focus stays on it.
            Button {
                id: "ws-connect",
                variant: if matches!(connection, Connection::Idle | Connection::Starting) { Variant::Primary } else { Variant::Neutral },
                onclick: {
                    let connection = connection.clone();
                    move |_| match &connection {
                        // Read again: a second click can come before the first one is painted.
                        Connection::Idle => {
                            let idle = session.runs.peek().connection_for(&button_node) == Connection::Idle;
                            if idle {
                                session.send_from_editor(workspace, &button_node);
                            }
                        }
                        Connection::Starting => {}
                        Connection::Open(run_id) => session.stream_close(&button_node, run_id),
                        Connection::Connecting(run_id) | Connection::Ending(run_id) => session.cancel(run_id),
                    }
                },
                match connection {
                    Connection::Idle | Connection::Starting => rsx! {
                        {glyph(icons::PLUG, ICON_SIZE, "")}
                        "Connect"
                    },
                    Connection::Connecting(_) => rsx! {
                        {icons::cancel()}
                        "Cancel"
                    },
                    Connection::Open(_) | Connection::Ending(_) => rsx! {
                        {icons::cancel()}
                        "Disconnect"
                    },
                }
            }
            IconButton {
                id: "request-save",
                label: if dirty { shortcuts::shown(SAVE_LABEL) } else { SAVED_LABEL.into() },
                disabled: !dirty,
                onclick: {
                    let node_id = node_id.clone();
                    move |_| session.save(workspace, &node_id)
                },
                {glyph(icons::SAVE, ICON_SIZE, "")}
            }
            IconButton {
                id: "request-command",
                label: if command_open { HIDE_LABEL } else { command_title(CommandFormat::Wscat) },
                active: command_open,
                onclick: move |_| {
                    let mut open = session.command_open;
                    open.toggle();
                },
                {glyph(icons::COMMAND, ICON_SIZE, "")}
            }
        }
        for token in clicked().into_iter() {
            TokenBox { key: "{token.name}", clicked: token.clone(), on_dismiss: move |()| clicked.set(None) }
        }
    }
}

fn update(workspace: WorkspaceStore, node_id: &str, change: impl FnOnce(&mut Composer)) {
    let mut tabs = workspace.tabs;
    tabs.write().update_messages(node_id, change);
}

/// The message as it shows, the focused editor's last keystroke included.
async fn shown_now(workspace: WorkspaceStore, node_id: &str) -> Option<MessageDraft> {
    editor::flush();
    dom::sleep(0).await;
    workspace.tabs.peek().get(node_id).map(|tab| tab.messages.shown())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MessageAction {
    Rename,
    Duplicate,
    Delete,
}

fn act(session: SessionStore, workspace: WorkspaceStore, node_id: String, shown: MessageDraft, action: MessageAction) {
    // Refused before the dialog asks for a name; the edit checks again, as a draft may come meanwhile.
    if shown.file.is_some() && session.refuses_message_edit(workspace, &node_id) {
        return;
    }
    match action {
        MessageAction::Rename => {
            let initial = match &shown.file {
                Some(_) => shown.name,
                None => workspace
                    .tabs
                    .peek()
                    .get(&node_id)
                    .map(|tab| tab.messages.new_name())
                    .unwrap_or_default(),
            };
            session.ask(Ask::Name {
                title: "Rename message".to_owned(),
                label: "Name".to_owned(),
                initial,
                submit: "Rename".to_owned(),
                on_confirm: Rc::new(move |name| match shown.file.clone() {
                    Some(file) => session.edit_message(workspace, &node_id, MessageEdit::Rename { file, name }),
                    // No file yet, so the name waits for Save with the text.
                    None => update(workspace, &node_id, |composer| {
                        let name = composer.free_name(&name);
                        composer.write(None, |draft| draft.name = name);
                    }),
                }),
                check: None,
                note: None,
            });
        }
        MessageAction::Duplicate => {
            let Some(name) = workspace
                .tabs
                .peek()
                .get(&node_id)
                .map(|tab| tab.messages.free_name(&format!("{} copy", shown.name)))
            else {
                return;
            };
            session.edit_message(
                workspace,
                &node_id,
                MessageEdit::Create {
                    name,
                    content_type: shown.content_type,
                    content: shown.content,
                },
            );
        }
        MessageAction::Delete => match shown.file {
            Some(file) => session.ask(Ask::Confirm {
                title: format!("Delete {}?", shown.name),
                body: "Its file is deleted. This cannot be undone.".to_owned(),
                submit: "Delete".to_owned(),
                on_confirm: Rc::new(move || {
                    session.edit_message(workspace, &node_id, MessageEdit::Delete { file: file.clone() });
                }),
            }),
            None => update(workspace, &node_id, |composer| composer.deleted(None)),
        },
    }
}

/// The message to send: which one, its format and its text. Send stands here only while connected.
#[component]
pub fn WebSocketMessagePane(node_id: String, messages: Composer) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let session = use_context::<SessionStore>();
    let mut more = use_signal(|| None::<Anchor>);
    let shown = messages.shown();
    let is_new = shown.file.is_none();
    let new_is_work = messages.unsaved().iter().any(|draft| draft.file.is_none());
    let mut choices: Vec<Choice> = messages
        .saved()
        .iter()
        .map(|message| {
            // The format as the editor has it, which may not be saved yet.
            let format = messages
                .drafts()
                .iter()
                .find(|draft| draft.file.as_ref() == Some(&message.file))
                .map_or(&message.content_type, |draft| &draft.content_type);
            Choice {
                end: Some(format_label(format).to_owned()),
                ..Choice::new(&message.file, &message.name)
            }
        })
        .collect();
    let separator_before = (!choices.is_empty()).then_some(choices.len());
    choices.push(if new_is_work {
        Choice::new(NEW_ROW, messages.new_name())
    } else {
        Choice::command(NEW_ROW, NEW_MESSAGE, icons::ADD)
    });
    let open_run = match session.runs.read().connection_for(&node_id) {
        Connection::Open(run_id) => Some(run_id),
        _ => None,
    };
    let bytes = byte_count(&shown.content_type, &shown.content);
    let file = shown.file.clone();
    let format_file = file.clone();
    let format_node = node_id.clone();
    let pick_node = node_id.clone();
    let beautify_node = node_id.clone();
    let act_node = node_id.clone();
    let send_node = node_id.clone();
    rsx! {
        div { id: "ws-message-pane", class: "flex min-h-0 flex-1 flex-col",
            div { class: "flex h-tab shrink-0 items-center gap-1.5 border-b border-line px-gutter",
                div { class: "min-w-0",
                    Select {
                        id: "ws-message",
                        label: "Saved message",
                        tier: Tier::Chrome,
                        value: file.clone().unwrap_or_else(|| NEW_ROW.to_owned()),
                        choices,
                        separator_before,
                        on_change: move |picked: String| {
                            let node_id = pick_node.clone();
                            async move {
                                // What the open editor holds goes to its own message first.
                                shown_now(workspace, &node_id).await;
                                update(workspace, &node_id, |composer| {
                                    if picked == NEW_ROW { composer.pick_new() } else { composer.pick(&picked) }
                                });
                            }
                        },
                    }
                }
                Select {
                    id: "ws-format",
                    label: "Message format",
                    tier: Tier::Chrome,
                    value: shown.content_type.clone(),
                    choices: FORMATS.iter().map(|(id, label)| Choice::new(*id, *label)).collect::<Vec<_>>(),
                    on_change: move |format: String| {
                        let (node_id, file) = (format_node.clone(), format_file.clone());
                        async move {
                            shown_now(workspace, &node_id).await;
                            update(workspace, &node_id, |composer| {
                                composer.write(file.as_deref(), |draft| draft.content_type = format);
                            });
                        }
                    },
                }
                div { class: "ml-auto flex shrink-0 items-center gap-1",
                    if shown.content_type == JSON {
                        IconButton {
                            id: "ws-beautify",
                            label: "Beautify",
                            onclick: move |_| {
                                let node_id = beautify_node.clone();
                                async move {
                                    let Some(shown) = shown_now(workspace, &node_id).await else {
                                        return;
                                    };
                                    match format_json_template(&shown.content) {
                                        Ok(text) => update(workspace, &node_id, |composer| {
                                            composer.write(shown.file.as_deref(), |draft| draft.content = text);
                                        }),
                                        Err(reason) => session.fail_on(&node_id, Failure {
                                            message: BEAUTIFY_REFUSED.to_owned(),
                                            details: vec![reason],
                                            source: None,
                                            request: None,
                                        }),
                                    }
                                }
                            },
                            {glyph(icons::FORMAT, ICON_SIZE, "")}
                        }
                    }
                    IconButton {
                        id: "ws-more",
                        label: "Rename, duplicate or delete",
                        active: Some(more.read().is_some()),
                        disabled: is_new && !new_is_work,
                        onclick: move |_| more.set(Anchor::below_element("#ws-more", Align::End)),
                        {glyph(icons::MORE, ICON_SIZE, "")}
                    }
                    if let Some(run_id) = open_run {
                        Button {
                            id: "ws-send",
                            variant: Variant::Primary,
                            tier: Tier::Chrome,
                            onclick: move |_| session.stream_send(workspace, &send_node, &run_id),
                            {icons::send()}
                            "Send"
                        }
                    }
                }
            }
            if let Some((problem, others)) = messages.problems.split_first() {
                Banner { tone: BannerTone::Warn, message: problem.clone(), details: others.to_vec() }
            }
            // Keyed on the message and its format: another one is another editor, with its own undo.
            for key in std::iter::once(format!("{} {}", shown.content_type, file.as_deref().unwrap_or(NEW_ROW))) {
                MessageText { key: "{key}", node_id: node_id.clone(), shown: shown.clone() }
            }
            if let Some(bytes) = bytes {
                div { id: "ws-bytes", class: "flex h-row shrink-0 items-center border-t border-line px-gutter text-2xs text-ink-faint",
                    if bytes == 1 { "1 byte" } else { "{bytes} bytes" }
                }
            }
        }
        if let Some(anchor) = more() {
            ContextMenu {
                anchor,
                entries: vec![
                    Entry::item("Rename…", glyph(icons::RENAME, ICON_SIZE, ""), MessageAction::Rename),
                    Entry::item("Duplicate", glyph(icons::DUPLICATE, ICON_SIZE, ""), MessageAction::Duplicate).disabled(is_new),
                    Entry::Separator,
                    Entry::item("Delete", glyph(icons::DELETE, ICON_SIZE, ""), MessageAction::Delete).danger(),
                ],
                on_pick: move |action| {
                    let node_id = act_node.clone();
                    spawn(async move {
                        if let Some(shown) = shown_now(workspace, &node_id).await {
                            act(session, workspace, node_id, shown, action);
                        }
                    });
                },
                on_dismiss: move |()| more.set(None),
            }
        }
    }
}

fn language_of(format: &str) -> CodeLanguage {
    match format {
        JSON => CodeLanguage::JsonTemplate,
        "xml" | "html" => CodeLanguage::Xml,
        _ => CodeLanguage::Text,
    }
}

#[component]
fn MessageText(node_id: String, shown: MessageDraft) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let store = use_context::<AppearanceStore>();
    let variant = use_memo(move || store.variant());
    let suggest = crate::suggest::use_suggest();
    let mut focused = use_signal(|| false);
    let variables = use_memo(move || if focused() { suggest.names() } else { None });
    let mut clicked = use_signal(|| None::<ClickedToken>);
    let file = shown.file.clone();
    let current = shown.content.clone();
    rsx! {
        CodeEditor {
            doc: shown.content.clone(),
            variant,
            language: language_of(&shown.content_type),
            token_clicks: shown.content_type == JSON,
            variables,
            on_event: move |event: EditorEvent| match event {
                EditorEvent::Commit { doc } if doc != current => {
                    update(workspace, &node_id, |composer| {
                        composer.write(file.as_deref(), |draft| draft.content = doc);
                    });
                }
                EditorEvent::Focus => {
                    if !*focused.peek() {
                        focused.set(true);
                    }
                    suggest.want();
                }
                EditorEvent::TokenClick { name, at } => clicked.set(Some(ClickedToken {
                    name,
                    at: token_box::Anchor {
                        left: at.left,
                        top: at.top,
                        width: at.width,
                        height: at.height,
                    },
                })),
                _ => {}
            },
        }
        for token in clicked().into_iter() {
            TokenBox { key: "{token.name}", clicked: token.clone(), on_dismiss: move |()| clicked.set(None) }
        }
    }
}

/// One number of the settings: its name, the field, its unit and what its default means.
#[component]
fn NumberSetting(
    node_id: String,
    data: Value,
    id: &'static str,
    label: &'static str,
    path: &'static [&'static str],
    placeholder: &'static str,
    #[props(default)] unit: &'static str,
    #[props(default)] note: &'static str,
) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let value = read_text(&data, path);
    let current = value.clone();
    rsx! {
        div { class: "flex items-center gap-3",
            label { r#for: id, class: "w-44 shrink-0 text-xs text-ink", "{label}" }
            div { class: "w-24 shrink-0",
                Field {
                    id,
                    value,
                    placeholder,
                    label,
                    mono: true,
                    on_commit: move |typed: String| {
                        if typed != current {
                            apply(workspace, &node_id, vec![edit_number(path, &typed)]);
                        }
                    },
                }
            }
            if !unit.is_empty() {
                span { class: "w-8 shrink-0 text-xs text-ink-dim", "{unit}" }
            }
            if !note.is_empty() {
                span { class: "min-w-0 text-2xs text-ink-faint", "{note}" }
            }
        }
    }
}

#[component]
pub fn WebSocketSettings(node_id: String, data: Value) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let saved = workspace
        .tabs
        .read()
        .get(&node_id)
        .map(|tab| tab.messages.saved().to_vec())
        .unwrap_or_default();
    let ticked = read_send(&data);
    let names: Vec<String> = saved.iter().map(|message| message.name.clone()).collect();
    let verify_node = node_id.clone();
    let verified = verifies_certificate(&data);
    rsx! {
        div { id: "ws-settings", class: "flex flex-col gap-3",
            h3 { class: HEADING, "Connection" }
            NumberSetting {
                node_id: node_id.clone(),
                data: data.clone(),
                id: "ws-handshake-timeout",
                label: "Handshake timeout",
                path: HANDSHAKE_TIMEOUT,
                placeholder: DEFAULT_HANDSHAKE,
                unit: "ms",
                note: NO_HANDSHAKE_LIMIT,
            }
            NumberSetting {
                node_id: node_id.clone(),
                data: data.clone(),
                id: "ws-max-payload",
                label: "Largest message",
                path: MAX_PAYLOAD,
                placeholder: DEFAULT_PAYLOAD_MB,
                unit: "MB",
            }
            div { class: "flex items-center gap-3",
                label { r#for: VERIFY_ID, class: "w-44 shrink-0 text-xs text-ink", "Verify the certificate" }
                input {
                    id: VERIFY_ID,
                    r#type: "checkbox",
                    role: "switch",
                    checked: verified,
                    onchange: move |event| apply(workspace, &verify_node, vec![edit_verify(event.checked())]),
                }
            }
            h3 { class: LATER_HEADING, "Sent in a run" }
            p { class: "text-xs text-ink-dim", "{SENT_NOTE}" }
            if !saved.is_empty() {
                div { id: "ws-sent", role: "group", "aria-label": "Sent in a run", class: "rounded-sm border border-line",
                    for message in saved {
                        label { key: "{message.file}", class: "flex h-row cursor-default items-center gap-2 px-2 hover:bg-hover",
                            input {
                                r#type: "checkbox",
                                class: "size-3 shrink-0 accent-accent",
                                checked: ticked.contains(&message.name),
                                onchange: {
                                    let (node_id, data, names) = (node_id.clone(), data.clone(), names.clone());
                                    let name = message.name.clone();
                                    move |event: FormEvent| {
                                        let shown: Vec<&str> = names.iter().map(String::as_str).collect();
                                        apply(workspace, &node_id, vec![edit_send(&data, &shown, &name, event.checked())]);
                                    }
                                },
                            }
                            span { class: "min-w-0 flex-1 truncate text-xs text-ink", "{message.name}" }
                            span { class: "shrink-0 text-2xs text-ink-faint", "{format_label(&message.content_type)}" }
                        }
                    }
                }
            }
            h3 { class: LATER_HEADING, "End a run after" }
            NumberSetting {
                node_id: node_id.clone(),
                data: data.clone(),
                id: "ws-max-messages",
                label: "Messages received",
                path: MAX_MESSAGES,
                placeholder: NO_LIMIT,
            }
            NumberSetting {
                node_id: node_id.clone(),
                data: data.clone(),
                id: "ws-idle",
                label: "Quiet time",
                path: IDLE_MS,
                placeholder: DEFAULT_IDLE_MS,
                unit: "ms",
            }
            NumberSetting {
                node_id,
                data,
                id: "ws-duration",
                label: "Total time",
                path: MAX_DURATION_MS,
                placeholder: DEFAULT_DURATION_MS,
                unit: "ms",
            }
        }
    }
}
