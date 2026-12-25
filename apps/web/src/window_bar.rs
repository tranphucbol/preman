//! What preman draws of the window itself on Linux (record 141) and Windows (record 143): its
//! buttons, on the side and in the order the desktop has them, and the menu behind one button. The
//! shell says how the window is and carries every pick out; there is nothing here on macOS.

use dioxus::prelude::*;
use protocol::window::{
    Button, CLOSE, Corners, FRAME, Frame, MAXIMISE, MENUS, MINIMISE, REDO, TOGGLE_DEVTOOLS, UNDO, WINDOW_MENU,
};

use crate::bridge;
use crate::controls::icon_button_class;
use crate::dom;
use crate::icons::{self, ICON_SIZE, glyph};
use crate::menu::{ContextMenu, Entry};
use crate::popover::{Align, Anchor};
use crate::shell::AppearanceStore;

const MENU_BUTTON: &str = "app-menu";
const MENU_LABEL: &str = "Menu (F10)";
/// The window's buttons keep 12 px from preman's own: this and the bar's gap.
const AFTER_BUTTONS: &str = "window-buttons no-drag mr-1 flex items-center gap-1";
const BEFORE_BUTTONS: &str = "window-buttons no-drag ml-1 flex items-center gap-1";
/// The buttons of Windows, up to the window's edge. `shell.css` draws them.
const CAPTION_BUTTONS: &str = "caption-buttons no-drag -mr-2 flex h-bar";

#[derive(Clone, Copy)]
pub struct WindowStore {
    /// `None` on macOS.
    pub frame: Signal<Option<Frame>>,
    /// Where the open menu hangs, and the row it starts on when a key opened it.
    menu: Signal<Option<(Anchor, Option<usize>)>>,
    /// What had the focus when the menu opened: an Edit entry acts on it.
    focused: Signal<Option<dom::Focused>>,
}

impl WindowStore {
    pub fn new(frame: Option<Frame>) -> Self {
        round(frame.as_ref());
        Self {
            frame: Signal::new(frame),
            menu: Signal::new(None),
            focused: Signal::new(None),
        }
    }

    /// Follows the window from now on. The shell is asked once, because a window can open
    /// maximized or tiled before the page hears of it.
    pub async fn follow(mut self) {
        if self.frame.peek().is_none() {
            return;
        }
        let _ = bridge::listen(protocol::window::WINDOW_FRAME_EVENT, move |frame: Frame| {
            round(Some(&frame));
            self.frame.set(Some(frame));
        })
        .await;
        bridge::control_window(FRAME);
    }

    pub fn toggle_menu(mut self, first: Option<usize>) {
        if self.menu.peek().is_some() {
            self.close_menu();
            return;
        }
        if dom::modal_is_open() {
            return;
        }
        dom::close_popover();
        self.focused.set(dom::focused());
        self.menu
            .set(Anchor::below_element("#app-menu", Align::Start).map(|anchor| (anchor, first)));
    }

    pub fn close_menu(mut self) {
        if self.menu.take().is_some()
            && let Some(focused) = self.focused.take()
        {
            focused.restore();
        }
    }
}

/// Tells the stylesheet which corners of the window are round.
fn round(frame: Option<&Frame>) {
    if let Some(frame) = frame {
        dom::mark(
            "corners",
            match frame.corners {
                Corners::None => "none",
                Corners::All => "all",
                Corners::Bottom => "bottom",
            },
        );
    }
}

fn entries(frame: &Frame) -> Vec<Entry<&'static str>> {
    MENUS
        .iter()
        .map(|(title, lines)| {
            let lines = lines
                .iter()
                .filter(|line| frame.developer_tools || line.id != TOGGLE_DEVTOOLS)
                .map(|line| {
                    if line.id.is_empty() {
                        return Entry::Separator;
                    }
                    let label = if frame.maximized && line.id == MAXIMISE {
                        RESTORE
                    } else {
                        line.label
                    };
                    let item = Entry::item(label, VNode::empty(), line.id);
                    if line.keys.is_empty() {
                        item
                    } else {
                        item.shortcut(line.keys)
                    }
                })
                .collect();
            Entry::submenu(*title, VNode::empty(), lines)
        })
        .collect()
}

const RESTORE: &str = "Restore";

#[component]
pub fn MenuButton() -> Element {
    let window = use_context::<WindowStore>();
    let open = window.menu.read().is_some();
    rsx! {
        button {
            id: MENU_BUTTON,
            r#type: "button",
            class: "{icon_button_class(false)} aria-expanded:bg-hover aria-expanded:text-ink",
            title: MENU_LABEL,
            aria_label: MENU_LABEL,
            aria_haspopup: "menu",
            aria_expanded: open,
            onmousedown: move |event| event.prevent_default(),
            onclick: move |_| window.toggle_menu(None),
            {glyph(icons::MENU, ICON_SIZE, "")}
        }
    }
}

/// The open menu, drawn outside the bar so a press in it never moves the window.
#[component]
pub fn AppMenu() -> Element {
    let window = use_context::<WindowStore>();
    let frame = (window.frame)().unwrap_or_default();
    rsx! {
        for (anchor , first) in (window.menu)() {
            ContextMenu {
                key: "{first:?}",
                anchor,
                first,
                entries: entries(&frame),
                on_pick: run,
                on_dismiss: move |()| window.close_menu(),
            }
        }
    }
}

fn run(id: &'static str) {
    let done = match id {
        UNDO => dom::ask_editor("historyUndo"),
        REDO => dom::ask_editor("historyRedo"),
        _ => false,
    };
    if !done {
        bridge::control_window(id);
    }
}

/// `copy` for the buttons a [`Scrim`] draws over the bar's own: Tab and a screen reader know only
/// the first ones.
#[component]
pub fn WindowButtons(left: bool, #[props(default)] copy: bool) -> Element {
    let window = use_context::<WindowStore>();
    let frame = (window.frame)().unwrap_or_default();
    let buttons = if left { frame.left } else { frame.right };
    if buttons.is_empty() {
        return rsx! {};
    }
    rsx! {
        div {
            class: if frame.caption_buttons { CAPTION_BUTTONS } else if left { AFTER_BUTTONS } else { BEFORE_BUTTONS },
            role: "group",
            aria_label: "Window",
            onmousedown: move |event| event.prevent_default(),
            for button in buttons {
                {
                    let (label, path, action) = match button {
                        Button::Minimize => ("Minimize", icons::MINUS, MINIMISE),
                        Button::Maximize if frame.maximized => (RESTORE, icons::COPY, MAXIMISE),
                        Button::Maximize => ("Maximize", icons::MAXIMIZE, MAXIMISE),
                        Button::Close => ("Close window", icons::CLOSE, CLOSE),
                    };
                    let over = (frame.over == Some(button)).then_some(if frame.pressed { "pressed" } else { "" });
                    rsx! {
                        button {
                            key: "{action}",
                            r#type: "button",
                            class: if !frame.caption_buttons { icon_button_class(false) },
                            title: label,
                            aria_label: label,
                            "data-over": over,
                            tabindex: copy.then_some("-1"),
                            onclick: move |_| bridge::control_window(action),
                            if frame.caption_buttons {
                                {caption_glyph(button, frame.maximized)}
                            } else {
                                {glyph(path, ICON_SIZE, "")}
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The character of the icon font of Windows, which draws its own buttons with it.
fn caption_glyph(button: Button, maximized: bool) -> &'static str {
    match button {
        Button::Minimize => "\u{e921}",
        Button::Maximize if maximized => "\u{e923}",
        Button::Maximize => "\u{e922}",
        Button::Close => "\u{e8bb}",
    }
}

/// What dims the page behind a dialog. The bar under it can be the window's title bar, so its
/// place still moves the window and shows the window's buttons, and a press there leaves the
/// dialog open and the focus in it.
#[component]
pub fn Scrim(class: &'static str, onclick: EventHandler<()>) -> Element {
    let window = use_context::<WindowStore>();
    let store = use_context::<AppearanceStore>();
    let press = use_bar_press();
    let frame = window.frame.read();
    let bar = frame.as_ref().filter(|frame| frame.title_bar);
    rsx! {
        div { class, onclick: move |_| onclick.call(()),
            if let Some(bar) = bar {
                div {
                    class: "window-strip drag-region absolute inset-x-0 top-0 flex h-bar items-center gap-2 px-2",
                    class: if store.islands() { "[--color-hover:var(--color-frame-raised)]" },
                    aria_hidden: "true",
                    "data-unfocused": (!bar.focused).then_some(""),
                    onclick: move |event| event.stop_propagation(),
                    oncontextmenu: move |event| press.window_menu(&event),
                    onmousedown: move |event| {
                        event.prevent_default();
                        press.pressed(&event);
                    },
                    onmouseup: move |event| press.released(&event),
                    WindowButtons { left: true, copy: true }
                    div { class: "h-full flex-1" }
                    WindowButtons { left: false, copy: true }
                }
            }
        }
    }
}

const DRAG_WINDOW: &str = "drag";
const DOUBLE_CLICK_TITLE_BAR: &str = "title-bar-double-click";

/// The presses on a title bar that move the window, zoom it or open the desktop's window menu.
///
/// It holds where the second press of a double click landed: the zoom waits for its release there,
/// as AppKit's title bar does, so a double click that turns into a drag is still a drag.
#[derive(Clone, Copy)]
pub struct BarPress(Signal<Option<(f64, f64)>>);

pub fn use_bar_press() -> BarPress {
    BarPress(use_signal(|| None))
}

impl BarPress {
    pub fn pressed(mut self, event: &MouseEvent) {
        let Some(press) = drag_press(event) else {
            return;
        };
        if press.detail == 1 {
            bridge::control_window(DRAG_WINDOW);
        } else if press.detail == 2 {
            self.0.set(Some((press.x, press.y)));
        }
    }

    pub fn released(mut self, event: &MouseEvent) {
        let Some(pressed) = self.0.take() else {
            return;
        };
        if drag_press(event).is_some_and(|release| release.detail == 2 && (release.x, release.y) == pressed) {
            bridge::control_window(DOUBLE_CLICK_TITLE_BAR);
        }
    }

    pub fn window_menu(self, event: &MouseEvent) {
        if press_on_bar(event).is_some() {
            event.prevent_default();
            bridge::control_window(WINDOW_MENU);
        }
    }
}

/// A primary press on the title bar itself.
struct DragPress {
    detail: i32,
    x: f64,
    y: f64,
}

/// The event when it is on the bare title bar: where `-webkit-app-region: drag` reaches, which is
/// everything in the header but what sits inside a `no-drag` group. WebView2 knows that property and
/// gives the presses there to Windows, so the page hears of none.
fn press_on_bar(event: &MouseEvent) -> Option<web_sys::MouseEvent> {
    use wasm_bindgen::JsCast;
    let native = event.data().downcast::<web_sys::MouseEvent>()?.clone();
    let target = native.target()?.dyn_into::<web_sys::Element>().ok()?;
    target.closest(".no-drag").ok().flatten().is_none().then_some(native)
}

fn drag_press(event: &MouseEvent) -> Option<DragPress> {
    let native = press_on_bar(event).filter(|native| native.button() == 0)?;
    Some(DragPress {
        detail: native.detail(),
        x: f64::from(native.client_x()),
        y: f64::from(native.client_y()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(frame: &Frame) -> Vec<String> {
        entries(frame)
            .into_iter()
            .flat_map(|menu| match menu {
                Entry::Submenu { label, entries, .. } => {
                    let mut labels = vec![label.into_owned()];
                    labels.extend(entries.into_iter().filter_map(|entry| match entry {
                        Entry::Item { label, .. } => Some(label.into_owned()),
                        _ => None,
                    }));
                    labels
                }
                _ => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn given_the_window_when_the_menu_is_drawn_then_it_offers_what_the_window_can_do() {
        let plain = labels(&Frame::default());
        assert!(plain.contains(&"Maximize".to_owned()) && plain.contains(&"Quit".to_owned()));
        assert!(!plain.contains(&"Toggle Developer Tools".to_owned()));
        let maximized = labels(&Frame {
            maximized: true,
            developer_tools: true,
            ..Frame::default()
        });
        assert!(maximized.contains(&RESTORE.to_owned()) && !maximized.contains(&"Maximize".to_owned()));
        assert!(maximized.contains(&"Toggle Developer Tools".to_owned()));
    }
}
