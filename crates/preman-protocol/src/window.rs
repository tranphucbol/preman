//! The bar preman draws itself on Linux (record 141) and Windows (record 143): the menu behind its
//! one button, which the page draws and the shell binds the shortcuts of, and what the shell knows
//! of the window. macOS keeps the system's menu and buttons and sends no [`Frame`].

use serde::{Deserialize, Serialize};

/// The window's [`Frame`], sent when it changes and when the page asks with [`FRAME`].
pub const WINDOW_FRAME_EVENT: &str = "window-frame";

pub const FRAME: &str = "frame";
pub const WINDOW_MENU: &str = "window-menu";
pub const APP_MENU: &str = "app-menu";
pub const SETTINGS: &str = "settings";
pub const OPEN_WORKSPACE: &str = "open-workspace";
pub const QUIT: &str = "quit";
pub const UNDO: &str = "undo";
pub const REDO: &str = "redo";
pub const CUT: &str = "cut";
pub const COPY: &str = "copy";
pub const PASTE: &str = "paste";
pub const SELECT_ALL: &str = "select-all";
pub const TOGGLE_DEVTOOLS: &str = "toggle-devtools";
pub const FULL_SCREEN: &str = "full-screen";
pub const MINIMISE: &str = "minimise";
pub const MAXIMISE: &str = "maximise";
pub const CLOSE: &str = "close";

/// One line of a menu; a separator has no id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuLine {
    pub id: &'static str,
    pub label: &'static str,
    /// The shortcut as Linux and Windows write it, empty for none.
    pub keys: &'static str,
}

const LINE: MenuLine = entry("", "", "");

const fn entry(id: &'static str, label: &'static str, keys: &'static str) -> MenuLine {
    MenuLine { id, label, keys }
}

/// The menus of `apps/desktop/src/menu.rs` as Linux and Windows show them. The Edit shortcuts belong to the
/// webview, which has them already; the shell binds every other one.
pub const MENUS: [(&str, &[MenuLine]); 4] = [
    (
        "File",
        &[
            entry("new-request", "New Request…", "Ctrl+T"),
            entry(OPEN_WORKSPACE, "Open Workspace…", "Ctrl+Shift+O"),
            entry("create-workspace", "Create New Workspace…", ""),
            entry("migrate-postman", "Migrate from Postman…", ""),
            entry("import-command", "Import from cURL, grpcurl or wscat…", ""),
            entry("copy-command", "Copy as cURL, grpcurl or wscat", ""),
            LINE,
            entry("close-tab", "Close Tab", "Ctrl+W"),
            entry("force-close-tab", "Force Close Tab", "Ctrl+Alt+W"),
            LINE,
            entry(SETTINGS, "Settings…", "Ctrl+,"),
            LINE,
            entry(QUIT, "Quit", "Ctrl+Q"),
        ],
    ),
    (
        "Edit",
        &[
            entry(UNDO, "Undo", "Ctrl+Z"),
            entry(REDO, "Redo", "Ctrl+Shift+Z"),
            LINE,
            entry(CUT, "Cut", "Ctrl+X"),
            entry(COPY, "Copy", "Ctrl+C"),
            entry(PASTE, "Paste", "Ctrl+V"),
            entry(SELECT_ALL, "Select All", "Ctrl+A"),
        ],
    ),
    (
        "View",
        &[
            entry("reload", "Reload", "Ctrl+R"),
            entry("force-reload", "Force Reload", "Ctrl+Shift+R"),
            entry(TOGGLE_DEVTOOLS, "Toggle Developer Tools", "Ctrl+Alt+I"),
            LINE,
            entry("toggle-beside", "Toggle Response Beside Request", "Ctrl+J"),
            LINE,
            entry("reset-zoom", "Actual Size", "Ctrl+0"),
            entry("zoom-in", "Zoom In", "Ctrl+="),
            entry("zoom-out", "Zoom Out", "Ctrl+-"),
            LINE,
            entry(FULL_SCREEN, "Toggle Full Screen", "F11"),
        ],
    ),
    (
        "Window",
        &[entry(MINIMISE, "Minimize", ""), entry(MAXIMISE, "Maximize", "")],
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

/// The corners of the window the page rounds; the shadow outside them is the desktop's.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    #[default]
    None,
    All,
    /// Under a title bar the desktop draws.
    Bottom,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Frame {
    /// The buttons to draw on each side, in order. None in full screen, nor under a title bar the
    /// desktop draws.
    pub left: Vec<Button>,
    pub right: Vec<Button>,
    pub maximized: bool,
    pub focused: bool,
    pub corners: Corners,
    /// Only a build that has the developer tools offers them.
    pub developer_tools: bool,
    /// The page's bar is the window's only title bar, so it has to work whatever lies over the
    /// page. Not in full screen, nor under a title bar the desktop draws.
    pub title_bar: bool,
    /// The window's buttons look and lie as Windows draws them. The shell has a window of its own
    /// over them, so the page hears of the pointer from it alone.
    pub caption_buttons: bool,
    /// The one of them under the pointer, and whether it is held down.
    pub over: Option<Button>,
    pub pressed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn given_the_menus_when_read_then_no_id_and_no_shortcut_is_there_twice() {
        let lines = || MENUS.iter().flat_map(|(_, lines)| lines.iter());
        for read in [|line: &MenuLine| line.id, |line: &MenuLine| line.keys] {
            let all: Vec<&str> = lines().map(read).filter(|text| !text.is_empty()).collect();
            assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len(), "{all:?}");
        }
    }

    #[test]
    fn given_a_frame_when_sent_then_the_page_reads_the_same_one() {
        let frame = Frame {
            left: vec![Button::Close],
            right: vec![Button::Minimize, Button::Maximize],
            maximized: true,
            focused: true,
            corners: Corners::Bottom,
            developer_tools: false,
            title_bar: true,
            caption_buttons: true,
            over: Some(Button::Close),
            pressed: false,
        };
        let json = serde_json::to_string(&frame).unwrap_or_default();
        assert_eq!(
            json,
            r#"{"left":["close"],"right":["minimize","maximize"],"maximized":true,"focused":true,"corners":"bottom","developerTools":false,"titleBar":true,"captionButtons":true,"over":"close","pressed":false}"#
        );
        assert_eq!(serde_json::from_str::<Frame>(&json).ok(), Some(frame));
    }
}
