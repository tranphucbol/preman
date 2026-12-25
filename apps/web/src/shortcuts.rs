//! The window's keyboard shortcuts: `useShortcuts` in `App.tsx`. A listener on the window, since
//! a key pressed with nothing focused reaches no Dioxus element; it decides synchronously whether
//! the key is ours, so it can stop the webview's default, and hands the rest to the page's loop.

use futures_util::StreamExt;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;

use crate::dom;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    /// Cmd+K, wherever the focus is.
    Palette,
    /// Cmd+Shift+F: the sidebar's workspace search.
    Search,
    /// Cmd+F outside the code editor, which keeps Cmd+F for its own find.
    Filter,
    /// Cmd+B.
    Sidebar,
    /// Cmd+,.
    Settings,
    /// Cmd+Y: request history. Not in Electron, which kept none.
    History,
    /// Cmd+S on the active tab.
    Save,
    /// Cmd+Enter on the active tab.
    Send,
    /// Ctrl+Tab and Ctrl+Shift+Tab: not in Electron, which has no way between tabs from the keys.
    NextTab(isize),
}

/// Where the code editor's own keymap takes over.
const EDITOR_SELECTOR: &str = ".cm-editor";

/// The pure half: which shortcut a key with these modifiers is, if any.
pub fn shortcut(key: &str, command: bool, ctrl: bool, shift: bool, in_editor: bool) -> Option<Shortcut> {
    if ctrl && key == "Tab" {
        return Some(Shortcut::NextTab(if shift { -1 } else { 1 }));
    }
    if !command {
        return None;
    }
    let key = if key.chars().count() == 1 {
        key.to_lowercase()
    } else {
        key.to_owned()
    };
    match (key.as_str(), shift) {
        ("k", _) => Some(Shortcut::Palette),
        ("f", true) => Some(Shortcut::Search),
        ("f", false) if !in_editor => Some(Shortcut::Filter),
        ("b", false) => Some(Shortcut::Sidebar),
        (",", _) => Some(Shortcut::Settings),
        // Ctrl+Y is the code editor's redo off macOS, so there the editor keeps it.
        ("y", false) if !(in_editor && ctrl) => Some(Shortcut::History),
        ("s", false) => Some(Shortcut::Save),
        ("Enter", _) => Some(Shortcut::Send),
        _ => None,
    }
}

/// A label or a shortcut as this system writes its keys. The page's own text names the Mac's.
pub fn shown(text: &str) -> String {
    shown_on(&dom::platform(), text)
}

fn shown_on(platform: &str, text: &str) -> String {
    if platform.starts_with(dom::MAC) {
        text.to_owned()
    } else {
        pc_keys(text)
    }
}

/// The modifiers in the order Linux and Windows write them, whichever order the Mac's glyphs come in.
const MODIFIERS: [(char, &str); 3] = [('⌘', "Ctrl+"), ('⌥', "Alt+"), ('⇧', "Shift+")];

fn pc_keys(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut held = [false; MODIFIERS.len()];
    for letter in text.replace("Cmd", "Ctrl").chars() {
        if let Some(at) = MODIFIERS.iter().position(|(glyph, _)| *glyph == letter) {
            held[at] = true;
            continue;
        }
        for ((_, name), held) in MODIFIERS.iter().zip(&mut held) {
            if std::mem::take(held) {
                shown.push_str(name);
            }
        }
        if letter == '↵' {
            shown.push_str("Enter");
        } else {
            shown.push(letter);
        }
    }
    shown
}

fn of(event: &web_sys::KeyboardEvent) -> Option<Shortcut> {
    if event.default_prevented() {
        return None;
    }
    let in_editor = event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
        .and_then(|element| element.closest(EDITOR_SELECTOR).ok().flatten())
        .is_some();
    shortcut(
        &event.key(),
        event.meta_key() || event.ctrl_key(),
        event.ctrl_key(),
        event.shift_key(),
        in_editor,
    )
}

/// Calls `handler` with every shortcut pressed in the window, for the page's lifetime.
pub async fn listen(mut handler: impl FnMut(Shortcut)) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let (sender, mut pressed) = futures_channel::mpsc::unbounded::<Shortcut>();
    let closure = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |event: web_sys::KeyboardEvent| {
        if let Some(shortcut) = of(&event) {
            event.prevent_default();
            drop(sender.unbounded_send(shortcut));
        }
    });
    if window
        .add_event_listener_with_callback("keydown", closure.as_ref().unchecked_ref())
        .is_err()
    {
        return;
    }
    // The page never removes it: the window outlives every component.
    closure.forget();
    while let Some(shortcut) = pressed.next().await {
        handler(shortcut);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_command_keys_when_read_then_they_match_electron() {
        assert_eq!(shortcut("f", true, false, false, false), Some(Shortcut::Filter));
        assert_eq!(shortcut("F", true, false, false, false), Some(Shortcut::Filter));
        assert_eq!(shortcut("s", true, false, false, false), Some(Shortcut::Save));
        assert_eq!(shortcut("Enter", true, false, false, false), Some(Shortcut::Send));
        assert_eq!(shortcut(",", true, false, false, false), Some(Shortcut::Settings));
        assert_eq!(shortcut("k", true, false, false, true), Some(Shortcut::Palette));
        assert_eq!(shortcut("F", true, false, true, true), Some(Shortcut::Search));
    }

    #[test]
    fn given_cmd_y_when_read_then_it_opens_history_unless_ctrl_y_is_the_editors_redo() {
        assert_eq!(shortcut("y", true, false, false, false), Some(Shortcut::History));
        assert_eq!(shortcut("y", true, false, false, true), Some(Shortcut::History));
        assert_eq!(shortcut("y", true, true, false, false), Some(Shortcut::History));
        assert_eq!(shortcut("y", true, true, false, true), None);
    }

    #[test]
    fn given_the_macs_keys_in_a_label_when_shown_then_only_the_mac_keeps_them() {
        for (mac, pc) in [
            ("⌘⇧O", "Ctrl+Shift+O"),
            ("⌥⌘W", "Ctrl+Alt+W"),
            ("⌘,", "Ctrl+,"),
            ("⌥↵", "Alt+Enter"),
            ("Format (⇧⌥F)", "Format (Alt+Shift+F)"),
            ("Search (Cmd+Shift+F)", "Search (Ctrl+Shift+F)"),
            ("Open one with Cmd+Shift+O.", "Open one with Ctrl+Shift+O."),
            ("Ctrl+Alt+I", "Ctrl+Alt+I"),
            ("Settings", "Settings"),
        ] {
            assert_eq!(shown_on("Win32", mac), pc);
            assert_eq!(shown_on("Linux x86_64", mac), pc);
            assert_eq!(shown_on("MacIntel", mac), mac);
        }
    }

    #[test]
    fn given_the_editor_has_focus_when_cmd_f_then_the_editor_keeps_it() {
        assert_eq!(shortcut("f", true, false, false, true), None);
    }

    #[test]
    fn given_no_command_key_when_read_then_nothing_is_ours() {
        assert_eq!(shortcut("f", false, false, false, false), None);
        assert_eq!(shortcut("Tab", false, false, false, false), None);
        assert_eq!(shortcut("Tab", false, true, true, false), Some(Shortcut::NextTab(-1)));
    }
}
