//! A Redis request's editor (record 138): the connection it runs on, its one command, and whether
//! it may write.

use dioxus::prelude::*;
use protocol::connection::{ConnectionKind, url};
use serde_json::Value;

use crate::connection_picker::ConnectionPicker;
use crate::controls::{Field, Switch};
use crate::editor::{CodeEditor, EditorEvent};
use crate::editor_tokens::use_editor_tokens;
use crate::icons::{self, ICON_SIZE, glyph};
use crate::method::REDIS_CLASS;
use crate::model::body::CodeLanguage;
use crate::model::redis::{DEFAULT_TIMEOUT_MS, TIMEOUT_MS, edit_command, read_command};
use crate::model::sql::{edit_connection, edit_mutations, read_connection, read_mutations, read_setting};
use crate::model::tabs::{SubTab, SubTabEntry};
use crate::request_editor::apply;
use crate::shell::AppearanceStore;
use crate::sql_editor::{RunControls, SettingField};
use crate::token_box::{ClickedToken, TokenBox};
use crate::workspace::WorkspaceStore;

pub const REDIS_SUB_TABS: [SubTabEntry; 4] = [
    SubTabEntry {
        id: SubTab::Body,
        label: "Command",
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

const REDIS_NAME: &str = "Redis";
const CONNECTION_PLACEHOLDER: &str = "sessions";
const COMMAND_PLACEHOLDER: &str = "GET order:{{orderId}}";
const HEADING: &str = "text-xs font-medium text-ink";
const WRITES_TITLE: &str = "Allow writes";
const WRITES_DETAIL: &str =
    "A command that changes data is sent as it is and cannot be rolled back. Off, preman refuses it.";
const TIMEOUT_HINT: &str = "preman stops waiting after this. 0 waits forever.";

/// The bar over a Redis request: what it talks to, the connection and Run.
#[component]
pub fn RedisRequestBar(node_id: String, data: Value, dirty: bool) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let mut clicked = use_signal(|| None::<ClickedToken>);
    let connection = read_connection(&data);
    // A name that holds a variable is the engine's to resolve, so no row of the picker is marked.
    let picked = Some(connection.clone()).filter(|name| url::token_names(name).is_empty());
    let current = connection.clone();
    rsx! {
        div { class: "flex shrink-0 items-center gap-1.5 border-b border-line px-gutter py-2",
            "data-alert-anchor": "",
            span { id: "redis-target", class: "flex h-control shrink-0 items-center gap-1.5 px-1.5 text-xs font-medium {REDIS_CLASS}",
                {glyph(icons::REDIS_REQUEST, ICON_SIZE, "")}
                "{REDIS_NAME}"
            }
            div { class: "relative flex min-w-0 flex-1 items-center gap-1",
                div { class: "min-w-0 flex-1",
                    Field {
                        id: "redis-connection",
                        value: connection,
                        placeholder: CONNECTION_PLACEHOLDER,
                        label: "Connection",
                        mono: true,
                        on_token: move |token: ClickedToken| clicked.set(Some(token)),
                        on_commit: {
                            let node_id = node_id.clone();
                            move |typed: String| {
                                if typed != current {
                                    apply(workspace, &node_id, vec![edit_connection(&typed)]);
                                }
                            }
                        },
                    }
                }
                for token in clicked().into_iter() {
                    TokenBox { key: "{token.name}", clicked: token.clone(), on_dismiss: move |()| clicked.set(None) }
                }
                ConnectionPicker {
                    prefix: "redis",
                    kind: ConnectionKind::Redis,
                    side: "right-0",
                    current: picked,
                    on_pick: {
                        let node_id = node_id.clone();
                        move |name: String| apply(workspace, &node_id, vec![edit_connection(&name)])
                    },
                }
            }
            RunControls { node_id, dirty }
        }
    }
}

/// The command, with the workspace's variables.
#[component]
pub fn RedisCommandPane(node_id: String, data: Value) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let store = use_context::<AppearanceStore>();
    let variant = use_memo(move || store.variant());
    let tokens = use_editor_tokens();
    let command = read_command(&data);
    let current = command.clone();
    rsx! {
        div { id: "redis-command", class: "flex min-h-0 flex-1 flex-col",
            CodeEditor {
                doc: command,
                variant,
                language: CodeLanguage::Redis,
                placeholder: COMMAND_PLACEHOLDER,
                token_clicks: true,
                variables: tokens.variables,
                on_event: move |event: EditorEvent| {
                    tokens.on_event(&event);
                    if let EditorEvent::Commit { doc } = event && doc != current {
                        apply(workspace, &node_id, vec![edit_command(&doc)]);
                    }
                },
            }
            {tokens.token_box(None)}
        }
    }
}

/// The request's `settings`: writes and the timeout.
#[component]
pub fn RedisSettings(node_id: String, data: Value) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let writes = read_mutations(&data);
    rsx! {
        div { id: "redis-settings", class: "flex flex-col gap-3",
            h3 { class: HEADING, "Command" }
            Switch {
                id: "redis-writes",
                title: WRITES_TITLE,
                detail: WRITES_DETAIL,
                checked: writes,
                on_change: {
                    let node_id = node_id.clone();
                    move |on: bool| {
                        if on != writes {
                            apply(workspace, &node_id, vec![edit_mutations(on)]);
                        }
                    }
                },
            }
            div { class: "w-40",
                SettingField {
                    node_id: node_id.clone(),
                    id: "redis-timeout",
                    label: "Timeout (ms)",
                    hint: TIMEOUT_HINT,
                    value: read_setting(&data, TIMEOUT_MS),
                    placeholder: DEFAULT_TIMEOUT_MS,
                    key_name: TIMEOUT_MS,
                    number: true,
                }
            }
        }
    }
}
