//! The caret beside a request's connection and the list it opens (records 133 and 137): the saved
//! connections of the request's kind, where each reaches in the active environment, and one last
//! command.

use dioxus::prelude::*;
use protocol::connection::ConnectionKind;

use crate::connections::{self, place_mark};
use crate::controls::IconButton;
use crate::icons::{self, ICON_SIZE, glyph};
use crate::model::connection::place_reach;
use crate::session::SessionStore;
use crate::workspace::WorkspaceStore;

const PICK_CONNECTION_LABEL: &str = "Pick a connection";
const NO_CONNECTIONS: &str = "No connections yet.";
const NEW_CONNECTION: &str = "New connection";
const EDIT_CONNECTION: &str = "Edit connection";

/// The last row of the list when it is not `New connection`.
#[derive(Clone, PartialEq)]
pub struct PickerCommand {
    pub id: &'static str,
    pub icon: &'static str,
    pub label: String,
}

/// `prefix` starts every element's id, so each kind's list is found by its own name.
#[component]
pub fn ConnectionPicker(
    prefix: &'static str,
    kind: ConnectionKind,
    /// The side the list hangs from: `left-0` or `right-0`.
    side: &'static str,
    /// The connection the request runs on now, when the page knows it.
    current: Option<String>,
    #[props(default)] command: Option<PickerCommand>,
    #[props(default)] on_open: EventHandler<()>,
    on_pick: EventHandler<String>,
    #[props(default)] on_command: EventHandler<()>,
) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let session = use_context::<SessionStore>();
    let mut picking = use_signal(|| false);
    let environment = connections::environment(session);
    let places: Vec<_> = if picking() {
        let all = workspace.connections.read();
        all.iter()
            .filter(|place| place.spec.kind() == Some(kind))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let last = command.unwrap_or_else(|| PickerCommand {
        id: "new",
        icon: icons::ADD,
        label: NEW_CONNECTION.to_owned(),
    });
    let creates = last.id == "new";
    rsx! {
        IconButton {
            id: format!("{prefix}-connections"),
            label: PICK_CONNECTION_LABEL,
            active: picking(),
            onclick: move |_| {
                let open = !*picking.peek();
                picking.set(open);
                if open {
                    on_open.call(());
                }
            },
            {glyph(icons::CARET_DOWN, ICON_SIZE, "")}
        }
        if picking() {
            div { class: "fixed inset-0 z-menu", onclick: move |_| picking.set(false) }
            div {
                id: "{prefix}-connection-list",
                role: "listbox",
                "aria-label": PICK_CONNECTION_LABEL,
                tabindex: "-1",
                class: "surface-enter absolute top-full {side} z-menu mt-1 flex max-h-80 w-[32rem] flex-col overflow-y-auto rounded-popover border border-line-strong bg-panel p-1 shadow-popover focus:outline-none",
                // The list takes focus so Escape reaches it: WebKit leaves a clicked button unfocused.
                onmounted: move |event| async move {
                    let _ = event.set_focus(true).await;
                },
                onkeydown: move |event| {
                    if event.key() == Key::Escape {
                        picking.set(false);
                    }
                },
                if places.is_empty() {
                    p { class: "px-2 py-1.5 text-2xs text-ink-faint", "{NO_CONNECTIONS}" }
                }
                for place in places {
                    div {
                        key: "{place.name}",
                        role: "option",
                        "aria-selected": "{current.as_deref() == Some(place.name.as_str())}",
                        "data-connection": "{place.name}",
                        class: "group grid grid-cols-[1.25rem_minmax(0,1fr)_auto_1.75rem] items-center gap-2 rounded-sm pl-2 hover:bg-hover aria-selected:bg-hover",
                        button {
                            r#type: "button",
                            class: "col-span-3 grid grid-cols-subgrid items-center py-1.5 text-left",
                            title: place.spec.as_sql().map(|sql| sql.url.clone()),
                            onclick: {
                                let name = place.name.clone();
                                move |_| {
                                    on_pick.call(name.clone());
                                    picking.set(false);
                                }
                            },
                            {place_mark(&place)}
                            span { class: "flex min-w-0 flex-col",
                                span { class: "truncate font-mono text-xs text-ink", "{place.name}" }
                                if let Some(label) = &place.label {
                                    span { class: "truncate text-2xs text-ink-faint", "{label}" }
                                }
                            }
                            match place_reach(&place, environment.as_deref()) {
                                Ok(reach) => rsx! { span { class: "truncate text-right font-mono text-2xs text-ink-faint", "{reach}" } },
                                Err(why) => rsx! { span { class: "truncate text-right text-2xs text-warn", "{why}" } },
                            }
                        }
                        if current.as_deref() == Some(place.name.as_str()) {
                            IconButton {
                                id: format!("{prefix}-connection-edit"),
                                label: EDIT_CONNECTION,
                                onclick: {
                                    let name = place.name.clone();
                                    move |_| {
                                        picking.set(false);
                                        connections::open(workspace, session, &name);
                                    }
                                },
                                {glyph(icons::RENAME, ICON_SIZE, "")}
                            }
                        }
                    }
                }
                div { class: "-mx-1 my-1 h-px bg-line", role: "separator" }
                button {
                    r#type: "button",
                    id: "{prefix}-connection-{last.id}",
                    class: "flex h-control w-full shrink-0 items-center gap-2 rounded-sm px-2 text-left text-xs text-ink-dim hover:bg-hover hover:text-ink",
                    onclick: move |_| {
                        picking.set(false);
                        if creates {
                            connections::create(workspace, kind);
                        } else {
                            on_command.call(());
                        }
                    },
                    {glyph(last.icon, ICON_SIZE, "")}
                    "{last.label}"
                }
            }
        }
    }
}
