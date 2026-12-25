# 143: One bar on Windows, with Windows' own buttons

Status: Accepted

## Decision

On Windows the page's bar is the only bar of the window, as on Linux ([record 141](141-one-bar-on-linux-drawn-by-the-page.md)).
The menu button, the list of entries, the setting, `F10`, `Alt`, `PREMAN_SYSTEM_TITLE_BAR=1` and what a
dialog leaves in reach are the same. This record holds what is different.

- The window has no decorations and keeps Windows' shadow. Windows still draws the frame line, the
  shadow and, on Windows 11, the round corners, so the page rounds nothing and the window is not transparent.
- The buttons look as Windows draws its own: 46px wide, as high as the bar, without a gap, at the very
  corner, with the glyphs of the system's icon font and a red Close. They do not follow a setting,
  because Windows has none.
- The page draws the buttons, and a child window of the shell lies over them and takes the mouse. It
  answers Windows' question what is under the pointer with minimise, maximise and close, does what
  the press asks, and tells the page which button to light up. Its size follows the display's scale,
  Windows' text size and preman's zoom.
- The bar is moved by the CSS `app-region`, which WebView2 turns into a real title bar: dragging, snapping,
  the double click and the window menu are Windows' own.
- The shell takes the shortcuts of `MENUS` before the webview does. It also takes `Alt+F4` and
  `Alt+Space`, which would otherwise wait for a page that hangs. A shortcut with Ctrl and Alt is left to
  the page where the keyboard layout writes a character with these keys, as `Ctrl+Alt+W` does in Hungarian.
- `Alt+Space` opens Windows' own window menu as a popup below the bar's left end. Opened the usual way,
  Windows treats it as part of a menu bar, and after `Escape` it swallows the next key.
- **Use the system title bar** puts Windows' title bar above preman's bar, at once and without a blink.
  On Windows 11 it has the theme's colours. Windows 10 has no way to say so, and keeps its own.
- WebView2 says when the page crashed or hangs. Windows' title bar then stands in until a page
  answers again, and `Ctrl+R` loads it, ending a hanging page's process first. When all of WebView2 has
  ended, no page can be loaded in this process any more, so `Ctrl+R` starts preman again.
- The size is not stored while the window is maximised or the title bar stands in.

## Rationale

preman showed three bars on Windows too: the title bar, the menu bar and its own. That was 92px, and is
now 40px.

A child window over the buttons is what Windows Terminal does. Two smaller ways were tried on Windows
Server 2025 and 2022. Buttons in the page stop working when the page hangs, and Windows does not learn
which one is Maximize, which is what it needs to show its snap layouts there. The CSS
`app-region: maximize` would tell it, and WebView2 does not support it (131 and 158).

Moving the window from the page's own mouse events was tried beside `app-region`. A first double click was
lost, and nothing moved while the page hung.

A menu bar that is there but hidden was the smaller change for the shortcuts. With the focus in the
page, a key never reached it: WebView2 takes the key first, and what the page lets go does not come
back. So the shell asks WebView2 for the keys.

The caption buttons use the font Windows ships for them. It costs no bytes, and gives Windows 10 and 11 the
glyphs each is used to.

## Consequences

- `windows_window.rs` is the second module that may write `unsafe` ([record 073](073-one-module-may-be-unsafe.md)
  has the first): a child window and WebView2's events have no safe interface.
- The top 4px of the bar resize the window, above the buttons too, as in other Windows apps. A
  maximised window has no such edge.
- WebView2 reports a hang about 17 seconds after the first input the page leaves unanswered. Until then the
  window's buttons, `Alt+F4`, `Alt+Space` and `Ctrl+R` work, because they need no page.
- Changing the setting keeps the window's outer size, so the page gets smaller or larger by the title bar.
- Starting again brings back the workspace, the tabs, the drafts and the window's place from the profile.
  The page stores a change after 0.8 seconds, so one made later than that is lost.
- While Alt is down the shell listens to the whole system's mouse wheel, because no message tells it that
  the page was scrolled. Without that, Alt and the wheel would open the menu.
- The page gets no mouse events on the bare bar. An open menu takes the bar for itself, so that a press
  there still closes it.
- `Ctrl+Shift+Z` redoes in the code editor on Windows too, because the menu names it. `Ctrl+Y` stays.
- An Alt that is part of something else, as with Shift or the wheel, does nothing. The shell keeps it from
  Windows, which would look for a menu bar and leave the page silent until the next key or click.
- When the display's scale changes while preman fills the screen, the shell gives the window its size again
  at the new scale. Windows and tao bring back the old number of pixels.
- Snap layouts under the pointer, the round corners of Windows 11, a finger on the bar and several monitors
  could not be tried: the machines at hand were servers without them.
- Vietnamese typed as Unikey sends it, a Backspace and then the finished letter, comes out right in the
  address, the editor and the filter. Microsoft's own Telex could not be tried: on the server it composed
  nothing in Notepad either.
- Windows 10 was not tried. Windows Server 2022, which has its window frame, was.
