# 141: One bar on Linux, drawn by the page

Status: Accepted

## Decision

On Linux the page's bar is the only bar of the window. It holds a menu button with File, Edit, View
and Window, preman's own controls, and the window's buttons.

- The window keeps its decorations and gets a GTK header bar that is never shown as its title bar.
  GTK then draws the desktop's shadow and the resize border around the page, and no bar.
- The window is transparent and the page rounds its own corners. They are square while the window is
  maximised, tiled or full screen, and where nothing composites the screen. Under the system title bar
  the bottom corners are round where GTK draws the frame, and square where the desktop draws it: KWin's
  outline is square at the bottom, and round corners would leave gaps in it.
- The buttons take the desktop's order and side and follow a change while preman runs. They are read
  from the portal's `button-placement`, then from GTK's `gtk-decoration-layout`, and without either
  they are minimise, maximise and close on the right.
- **Settings → Appearance → Title bar → Use the system title bar** gives the desktop's own bar back,
  above preman's. It is off by default and applies at once.
- There is no menu bar. `MENUS` in `preman-protocol` is the one list of entries: the page draws it
  and the shell binds its shortcuts to the window.
- When the page has not painted after three seconds the window opens with the desktop's title bar. The
  same bar takes over when the page crashed or no longer answers, and goes when a page answers
  again. `PREMAN_SYSTEM_TITLE_BAR=1` asks for it whatever the setting says.
- A dialog covers the page's bar but not what the bar does for the window: the buttons, moving, the
  double click and the window menu work over it. The menu, the workspace picker and Settings wait.
- A right click on the bar asks the desktop for its window menu. Openbox has none for a window that asks,
  and there preman shows one of its own with Minimize, Maximize and Close.
- What is stored is GTK's size of the window, and the smallest size is set on the content. Both leave
  the shadow out. A size is stored once it has rested for 300 ms while the window is free, because X11
  tells the maximised size before it tells that the window is maximised. A size made smaller to fit a
  monitor is not stored: the stored one stays until the user changes the window. The place is GTK's too,
  the one of the window the user sees, and it is read once more shortly after each move, because some
  window managers tell a place while the window is still on its way.
- `F10` or `Alt` alone opens the menu. Another open menu closes first, and behind a dialog the keys do
  nothing.

## Rationale

preman showed three bars on Linux: the title bar, the menu bar and its own. macOS has shown one since
the first release.

`decorations(false)` is the way Tauri offers. It was tried on GNOME and KDE beside this one. The window
has no shadow and square corners, and the resize border lies inside the page, where it takes the
clicks and the scrollbar of the outer 5 px, in full screen too. A shadow drawn by the page would be a
third way, and was not needed.

The header bar is a header bar and not an empty box because a box takes the clicks of the top row of
pixels, where the Close button of a maximised window is.

GTK only takes a title bar from a window that is not realized. Changing the setting therefore hides the
window, unrealizes it, changes its title bar and shows it again. The page keeps running, with its tabs
and its text. Building the window again would have reloaded it.

A hidden GTK menu bar was the smaller change for the menu. On Wayland and X11 its shortcuts stop when
it is hidden, so the shell needs its own accelerators either way, and one list then serves both.

## Consequences

- Changing the setting makes the window blink, and on Wayland the compositor places it anew. On X11
  preman puts it back where it was.
- No automatic test covers a switch while the window is maximised. Without the code for it GNOME on X11
  gives the window back too small, and the headless box has Openbox. Try it on GNOME after a change there.
- A hang is noticed only after a press or a key: the shell then asks the page, and three seconds
  without an answer count as a hang. WebKit's own signal for it, `is-web-process-responsive`, had not
  come 15 seconds after a click on a stopped page (WebKitGTK 2.52 and 2.54). `Ctrl+R` ends the
  process of a page that hangs, or that has not painted yet, because such a page would never load
  again by itself.
- A crashed page leaves the window empty under the desktop's title bar until `Ctrl+R` loads it again:
  preman does not reload by itself, because a page that crashes at once would do so for ever.
- A window cannot be moved by a finger on the bar: neither GTK nor Tauri turns a touch into a move. It
  can be moved with the system title bar on.
- GNOME does not tile preman to half of a screen narrower than 1800 px, because preman is at least 900
  px wide. That was so before.
- Xfwm takes `Alt` with the wheel for itself and the window hears nothing of it, so letting go of `Alt`
  then opens the menu. It closes with `Escape` or `Alt`.
- On X11, KWin does not tell a window that it is tiled, so its corners stay round there.
- On X11 without a compositor there is no shadow: GTK draws a 5 px border inside the window, in the bar's
  colour. Changing the setting while the window is not maximised makes the page 10 px smaller there, and
  on Openbox the window lands 5 px to the right and 5 px lower.
- GTK 3 knows whole scales only. At 125% the outermost half pixel of a window that is not maximised
  belongs to the resize border.
- The page draws what the desktop drew, so a new desktop convention needs work here.
- macOS and Windows keep the window and the menu they had. [Record 143](143-one-bar-on-windows.md) later gave
  Windows one bar too.
