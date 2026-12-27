//! The panel that arranges the sidebar (record 150): which sections show, and in what order. The
//! status bar's button opens it over the sidebar's lower part, where the pointer already is, and
//! every change applies at once.

use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::dom;
use crate::hooks::use_effect;
use crate::icons::{self, ICON_SIZE, glyph};
use crate::layout::LayoutStore;
use crate::model::sidebar::{Arrangement, SECTIONS, Section, drop_at};
use crate::popover::{self, Align, Anchor, Following, MENU_PADDING_PX, PROBE_CLASS, Rect, TRIGGER_OFFSET_PX};
use crate::session::SessionStore;
use crate::sidebar::{DRAG_PILL, DRAG_THRESHOLD_PX, DROP_CLICK_MS};
use crate::token_box::use_dismiss_beside;

pub const CUSTOMIZE_SIDEBAR: &str = "Customize sidebar";
pub const STATUS_BAR_ID: &str = "status-bar";
pub const BUTTON_ID: &str = "customize-sidebar";
const BUTTON: &str = "#customize-sidebar";
const SIDEBAR: &str = "#sidebar";
const STATUS_BAR: &str = "#status-bar";
const PANEL_ID: &str = "customize-panel";
const PANEL: &str = "#customize-panel";
const ROWS_ID: &str = "customize-rows";
const ROWS: &str = "#customize-rows";
const RESET_ID: &str = "reset-sidebar";
/// Every list in the sidebar that scrolls, the tree included.
const SCROLLERS: &str = "#sidebar .overflow-y-auto";
/// `--spacing-island-gap`: the panel's edge stands on the island's. The classic sidebar starts at
/// the window's own edge, and the panel keeps the same gap from it.
const PANEL_INSET_PX: f64 = 5.0;
const PILL_OFFSET_PX: f64 = 8.0;
/// Said to a screen reader, as every move is.
const SIDEBAR_RESET: &str = "Sidebar reset";
const COLLECTIONS_STAYS: &str = "Collections is always shown";

const SURFACE: &str = "surface-enter fixed z-menu w-54 overflow-y-auto overscroll-contain rounded-popover border border-line-strong bg-panel p-1 shadow-popover outline-none select-none";
const ROW: &str = "flex h-row touch-none items-center rounded-sm pr-2 hover:bg-hover";
const ROW_DRAGGED: &str = "flex h-row touch-none items-center rounded-sm pr-2 opacity-40";
const HANDLE: &str =
    "inline-flex size-control shrink-0 cursor-grab items-center justify-center rounded-sm text-glyph hover:text-ink";
const DROP_LINE: &str = "pointer-events-none fixed z-menu h-0.5 -translate-y-px bg-accent";
const RESET: &str = "flex h-row w-full items-center rounded-sm text-left text-xs text-ink hover:bg-hover";
const RESET_OFF: &str = "flex h-row w-full items-center rounded-sm text-left text-xs text-ink-faint";

/// The button's press. WebKit leaves a pressed button unfocused, so closing puts the focus on it,
/// as Escape does.
pub fn toggle(session: SessionStore) {
    let mut customizing = session.customizing;
    customizing.toggle();
    if !*customizing.peek() {
        dom::focus(BUTTON);
    }
}

/// The panel while it is asked for and there is a sidebar to arrange. `present` is whether the
/// sidebar is on the page: it is still leaving for a moment after it shuts.
#[component]
pub fn CustomizeSidebar(present: bool) -> Element {
    let session = use_context::<SessionStore>();
    let layout = use_context::<LayoutStore>();
    use_effect(move || {
        let mut customizing = session.customizing;
        if !(layout.sidebar_open)() && *customizing.peek() {
            customizing.set(false);
        }
    });
    rsx! {
        if present && (layout.sidebar_open)() && (session.customizing)() {
            Panel {}
        }
    }
}

#[derive(Clone, PartialEq)]
struct Drag {
    section: Section,
    start: (f64, f64),
    pointer: (f64, f64),
    /// Where it lands if let go now, and the line that says so: its left, top and width.
    landing: Option<(usize, (f64, f64, f64))>,
    active: bool,
    /// Escape dropped it: the button is still down, and letting go does nothing.
    cancelled: bool,
}

/// What moving a section in the page loses: a node put elsewhere scrolls to its top, and the
/// focus inside it is dropped.
#[derive(Clone, Default)]
struct Kept {
    scrolled: Vec<(web_sys::Element, i32)>,
    focused: Option<web_sys::HtmlElement>,
}

impl Kept {
    fn now() -> Self {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return Self::default();
        };
        let scrolled = document
            .query_selector_all(SCROLLERS)
            .ok()
            .map_or_else(Vec::new, |lists| {
                (0..lists.length())
                    .filter_map(|at| lists.item(at)?.dyn_into::<web_sys::Element>().ok())
                    .map(|list| {
                        let top = list.scroll_top();
                        (list, top)
                    })
                    .filter(|(_, top)| *top > 0)
                    .collect()
            });
        let focused = document
            .active_element()
            .filter(|element| dom::within(element, PANEL))
            .and_then(|element| element.dyn_into().ok());
        Self { scrolled, focused }
    }

    fn put_back(self) {
        for (list, top) in self.scrolled {
            list.set_scroll_top(top);
        }
        if let Some(focused) = self.focused {
            let _ = focused.focus();
        }
    }
}

/// Over the sidebar, from its left edge and just above the status bar. The button is not the
/// anchor: it stands further in.
fn anchor() -> Option<(Anchor, f64)> {
    let sidebar = Rect::of(&dom::query(SIDEBAR)?);
    let bar = Rect::of(&dom::query(STATUS_BAR)?);
    let hung = Rect {
        left: sidebar.left + PANEL_INSET_PX,
        width: sidebar.width,
        ..bar
    };
    let room = (bar.top - TRIGGER_OFFSET_PX - sidebar.top).max(0.0);
    Some((Anchor::below(hung, Align::Start), room))
}

/// Where a section let go at `y` lands, with the line to draw there. The line stays inside a list
/// that is scrolled.
fn landing(arrangement: &Arrangement, section: Section, y: f64) -> Option<(usize, (f64, f64, f64))> {
    let rows = Rect::of(&dom::query(ROWS)?);
    let panel = Rect::of(&dom::query(PANEL)?);
    let row = rows.height / SECTIONS.len() as f64;
    let gap = drop_at(y, rows.top, row);
    let at = arrangement.landing(section, gap)?;
    let line = (rows.top + gap as f64 * row).clamp(panel.top, panel.top + panel.height);
    Some((at, (rows.left, line, rows.width)))
}

fn handle_id(section: Section) -> String {
    format!("move-{}", section.id())
}

#[component]
fn Panel() -> Element {
    let session = use_context::<SessionStore>();
    let layout = use_context::<LayoutStore>();
    let mut customizing = session.customizing;
    let mut drag = use_signal(|| None::<Drag>);
    let mut dropped_at = use_signal(|| f64::NEG_INFINITY);
    let mut moved = use_signal(String::new);
    let mut kept = use_signal(Kept::default);
    let following = use_hook(Following::default);

    let shut = use_callback(move |()| customizing.set(false));
    let on_escape = use_callback(move |()| {
        let carried = drag.peek().clone().filter(|drag| drag.active);
        if let Some(carried) = carried {
            drag.set(Some(Drag {
                active: false,
                cancelled: true,
                ..carried
            }));
            return;
        }
        customizing.set(false);
        dom::focus(BUTTON);
    });
    let mut content = use_dismiss_beside(Some(BUTTON), shut, on_escape);

    // A resize moves the sidebar out from under the panel.
    let resized = use_hook(|| {
        let resized = Closure::<dyn FnMut()>::new(move || shut.call(()));
        if let Some(window) = web_sys::window() {
            let _ = window.add_event_listener_with_callback("resize", resized.as_ref().unchecked_ref());
        }
        std::rc::Rc::new(resized)
    });
    use_drop(move || {
        if let Some(window) = web_sys::window() {
            let _ = window.remove_event_listener_with_callback("resize", resized.as_ref().as_ref().unchecked_ref());
        }
    });

    let mut place = move |section: Section, at: usize| {
        kept.set(Kept::now());
        let mut arrangement = layout.arrangement;
        arrangement.write().move_to(section, at);
        moved.set(format!("{}, {} of {}", section.label(), at + 1, SECTIONS.len()));
    };
    use_effect(move || {
        drop(layout.arrangement.read());
        kept.take().put_back();
    });

    let arrangement = layout.arrangement.read().clone();
    let first = arrangement.order().first().copied().map(handle_id);
    let carried = drag.read().clone().filter(|drag| drag.active);
    let dragged = carried.as_ref().map(|drag| drag.section);
    let untouched = arrangement.is_default();
    let rows = arrangement.order().to_vec().into_iter().map(|section| {
        let label = section.label();
        let hint = format!("Move {label}");
        rsx! {
            div {
                key: "{section.id()}",
                role: "listitem",
                class: if dragged == Some(section) { ROW_DRAGGED } else { ROW },
                "data-section": section.id(),
                onpointerdown: move |event| {
                    if event.trigger_button() != Some(MouseButton::Primary) {
                        return;
                    }
                    let point = event.client_coordinates();
                    drag.set(Some(Drag {
                        section,
                        start: (point.x, point.y),
                        pointer: (point.x, point.y),
                        landing: None,
                        active: false,
                        cancelled: false,
                    }));
                },
                button {
                    r#type: "button",
                    id: handle_id(section),
                    class: HANDLE,
                    aria_label: "{hint}",
                    title: "{hint}",
                    onkeydown: move |event| {
                        let down = match event.key() {
                            Key::ArrowUp => false,
                            Key::ArrowDown => true,
                            _ => return,
                        };
                        event.prevent_default();
                        let from = layout.arrangement.peek().position(section);
                        let to = if down { from + 1 } else { from.wrapping_sub(1) };
                        if to < SECTIONS.len() {
                            place(section, to);
                        }
                    },
                    {glyph(icons::GRIP, ICON_SIZE, "")}
                }
                label {
                    class: "flex h-full min-w-0 flex-1 items-center gap-2",
                    title: (!section.hides()).then_some(COLLECTIONS_STAYS),
                    span { class: "min-w-0 flex-1 truncate text-xs text-ink", "{label}" }
                    input {
                        r#type: "checkbox",
                        // A disabled box swallows the press that would drag its row.
                        class: "size-3 shrink-0 accent-accent disabled:pointer-events-none",
                        checked: !arrangement.is_hidden(section),
                        disabled: !section.hides(),
                        onchange: move |event| {
                            let mut arrangement = layout.arrangement;
                            arrangement.write().set_hidden(section, !event.checked());
                        },
                    }
                }
            }
        }
    });

    rsx! {
        div { class: PROBE_CLASS, "aria-hidden": "true" }
        div {
            id: PANEL_ID,
            class: SURFACE,
            role: "dialog",
            aria_label: CUSTOMIZE_SIDEBAR,
            tabindex: "-1",
            onmounted: move |event| {
                if let Some(element) = dom::element_of(&event.data()) {
                    if let Some(((anchor, room), surface)) =
                        anchor().zip(element.dyn_ref::<web_sys::HtmlElement>())
                    {
                        let _ = surface.style().set_property("max-height", &format!("{room}px"));
                        following.set(popover::follow(&element, anchor, MENU_PADDING_PX, |_, _| {}));
                    }
                    content.set(Some(element));
                }
                async move {
                    let _ = event.set_focus(true).await;
                }
            },
            // The panel hides controls Tab can still reach, so it goes when the focus does. Losing
            // the focus to nothing is not leaving: a moved row drops it, and so does another app.
            onfocusout: move |event| {
                let next = event
                    .data()
                    .downcast::<web_sys::FocusEvent>()
                    .and_then(web_sys::FocusEvent::related_target)
                    .and_then(|target| target.dyn_into::<web_sys::Element>().ok());
                if next.is_some_and(|next| !dom::within(&next, PANEL) && !dom::within(&next, BUTTON)) {
                    customizing.set(false);
                }
            },
            onkeydown: move |event| {
                // WebKitGTK names no key for Shift+Tab, only the one pressed.
                let key = if event.code() == Code::Tab { Key::Tab } else { event.key() };
                match key {
                    // Claimed here, or the pane behind (Settings, Variables) would close with it.
                    Key::Escape => event.prevent_default(),
                    Key::Tab => {
                        let on = web_sys::window()
                            .and_then(|window| window.document()?.active_element())
                            .map(|element| element.id());
                        let back = event.modifiers().shift();
                        let leaving = if back {
                            on == first || on.as_deref() == Some(PANEL_ID)
                        } else {
                            on.as_deref() == Some(RESET_ID)
                        };
                        if leaving {
                            // The panel is last in the page but belongs to its button: back lands on
                            // the button, and forward goes on from it.
                            if back {
                                event.prevent_default();
                            }
                            dom::focus(BUTTON);
                            customizing.set(false);
                        }
                    }
                    _ => {}
                }
            },
            div {
                id: ROWS_ID,
                role: "list",
                onpointermove: move |event| {
                    let Some(mut state) = drag.peek().clone().filter(|drag| !drag.cancelled) else {
                        return;
                    };
                    if event.held_buttons().is_empty() {
                        drag.set(None);
                        return;
                    }
                    let point = event.client_coordinates();
                    if !state.active {
                        if (point.x - state.start.0).hypot(point.y - state.start.1) < DRAG_THRESHOLD_PX {
                            return;
                        }
                        dom::capture_pointer(&event);
                        state.active = true;
                    }
                    state.pointer = (point.x, point.y);
                    state.landing = landing(&layout.arrangement.peek(), state.section, point.y);
                    drag.set(Some(state));
                },
                onpointerup: move |_| {
                    let Some(state) = drag.take() else {
                        return;
                    };
                    if state.active || state.cancelled {
                        dropped_at.set(dom::now());
                    }
                    if let Some((at, _)) = state.landing.filter(|_| state.active) {
                        place(state.section, at);
                    }
                },
                onpointerleave: move |_| {
                    if drag.peek().as_ref().is_some_and(|drag| !drag.active) {
                        drag.set(None);
                    }
                },
                onpointercancel: move |_| drag.set(None),
                // The click that ends a drag would tick the box it began on.
                onclick: move |event| {
                    if dom::now() - *dropped_at.peek() < DROP_CLICK_MS {
                        event.prevent_default();
                    }
                },
                {rows}
            }
            div { role: "separator", class: "-mx-1 my-1 h-px bg-line" }
            button {
                r#type: "button",
                id: RESET_ID,
                class: if untouched { RESET_OFF } else { RESET },
                // Not `disabled`: that would drop the focus of the press that reset it.
                aria_disabled: untouched.then_some("true"),
                onclick: move |_| {
                    if !layout.arrangement.peek().is_default() {
                        kept.set(Kept::now());
                        let mut arrangement = layout.arrangement;
                        arrangement.set(Arrangement::default());
                        moved.set(SIDEBAR_RESET.to_owned());
                    }
                },
                span { class: "inline-flex size-control shrink-0 items-center justify-center",
                    {glyph(icons::UNDO, ICON_SIZE, "")}
                }
                "Reset sidebar"
            }
        }
        // Beside the panel, not in it: its entrance is a transform, which would hold a fixed child.
        if let Some(drag) = carried {
            if let Some((_, (left, top, width))) = drag.landing {
                div { class: DROP_LINE, style: "left: {left}px; top: {top}px; width: {width}px" }
            }
            div {
                class: DRAG_PILL,
                style: "left: {drag.pointer.0 + PILL_OFFSET_PX}px; top: calc({drag.pointer.1}px - var(--spacing-row) / 2); z-index: var(--z-index-menu)",
                span { class: "truncate", "{drag.section.label()}" }
            }
        }
        span { role: "status", class: "sr-only", "{moved}" }
    }
}
