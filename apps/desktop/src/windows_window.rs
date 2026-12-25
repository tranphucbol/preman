//! The Windows window (record 143): one bar the page draws, inside the frame Windows draws, or the
//! title bar of Windows when the preference asks for that.
//!
//! The page draws the window's buttons and a child window lies over them, as in Windows Terminal.
//! It names its parts to Windows as the system's own buttons, which is what offers Snap Layouts,
//! and it answers presses while the page hangs.

use protocol::window::{APP_MENU, Button, Corners, Frame, MENUS};

/// Windows draws its buttons this wide at every height of the title bar.
const BUTTON_WIDTH: f64 = 46.0;
const BUTTONS: [Button; 3] = [Button::Minimize, Button::Maximize, Button::Close];
/// What a division that comes out whole may be off by.
const ROUNDING: f64 = 1e-3;
/// What `F10` and Alt open.
const MENU_KEY: &str = "F10";
/// The webview answers this menu's shortcuts itself.
const EDIT_MENU: &str = "Edit";

/// What the window is, as Windows says it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Shown {
    maximized: bool,
    full_screen: bool,
    focused: bool,
    system_title_bar: bool,
    over: Option<Button>,
    pressed: bool,
}

fn frame(shown: Shown) -> Frame {
    let title_bar = !shown.full_screen && !shown.system_title_bar;
    Frame {
        left: Vec::new(),
        right: if title_bar { BUTTONS.to_vec() } else { Vec::new() },
        maximized: shown.maximized,
        focused: shown.focused,
        // Windows 11 rounds the window itself, and Windows 10 has square ones.
        corners: Corners::None,
        // Tauri compiles the inspector into debug builds only.
        developer_tools: cfg!(debug_assertions),
        title_bar,
        caption_buttons: true,
        over: shown.over,
        pressed: shown.pressed,
    }
}

/// The size of the child window over the buttons, in pixels of the screen.
fn buttons_size(bar_height: f64, scale: f64) -> (i32, i32) {
    let pixels = |length: f64| (length * scale).round() as i32;
    (pixels(BUTTON_WIDTH * BUTTONS.len() as f64), pixels(bar_height))
}

/// How wide WebView2 draws the page in a window of `width` pixels: whole points of the display's
/// scale, so at a fractional scale the page's right end lies a pixel or two outside the window.
fn drawn_width(width: i32, scale: f64) -> i32 {
    let points = (f64::from(width) / scale - ROUNDING).ceil();
    (points * scale - ROUNDING).ceil() as i32
}

/// The button at `x` pixels from the left end of the three. A point beyond an end is on the button
/// there: the last column of the screen belongs to Close.
fn button_at(x: i32, width: i32) -> Button {
    let last = BUTTONS.len() as i32 - 1;
    let index = (x * BUTTONS.len() as i32).checked_div(width).unwrap_or(last);
    BUTTONS[index.clamp(0, last) as usize]
}

/// A length in pixels at one count of dots per inch, at another.
fn scaled(length: i32, before: u32, now: u32) -> i32 {
    (f64::from(length) * f64::from(now) / f64::from(before.max(1))).round() as i32
}

/// The modifier keys that are down with a key.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Held {
    ctrl: bool,
    shift: bool,
    alt: bool,
}

/// The virtual key and the modifiers of `Ctrl+Shift+O`.
fn parse(keys: &str) -> Option<(u16, Held)> {
    let mut held = Held::default();
    let mut parts: Vec<&str> = keys.split('+').collect();
    let key = parts.pop()?;
    for part in parts {
        match part {
            "Ctrl" => held.ctrl = true,
            "Shift" => held.shift = true,
            "Alt" => held.alt = true,
            _ => return None,
        }
    }
    // The names are `VK_OEM_COMMA`, `VK_OEM_PLUS`, `VK_OEM_MINUS` and `VK_F1`. A letter or a digit
    // is its own virtual key.
    let key = match key {
        "," => 0xBC,
        "=" => 0xBB,
        "-" => 0xBD,
        key => match (
            key.as_bytes(),
            key.strip_prefix('F').and_then(|number| number.parse::<u16>().ok()),
        ) {
            (_, Some(number @ 1..=24)) => 0x70 + number - 1,
            (&[letter], _) if letter.is_ascii_uppercase() || letter.is_ascii_digit() => letter.into(),
            _ => return None,
        },
    };
    Some((key, held))
}

/// The entry a key belongs to.
fn shortcut(key: u16, held: Held) -> Option<&'static str> {
    MENUS
        .iter()
        .filter(|(menu, _)| *menu != EDIT_MENU)
        .flat_map(|(_, lines)| lines.iter())
        .map(|line| (line.id, line.keys))
        .chain([(APP_MENU, MENU_KEY)])
        .find(|(_, keys)| parse(keys) == Some((key, held)))
        .map(|(id, _)| id)
}

/// Whether holding the key down does the entry again and again. A held `Ctrl+W` closes one tab
/// after the other, as it did before; the menu and full screen would only flicker.
fn repeats(id: &str) -> bool {
    !matches!(id, APP_MENU | protocol::window::FULL_SCREEN)
}

/// Whether a key writes something, from what Windows made of it: how many units it wrote, or a
/// negative number for an accent that waits for its letter.
fn writes(count: i32, text: &[u16]) -> bool {
    let written = usize::try_from(count).map(|count| &text[..count.min(text.len())]);
    written.is_ok_and(|text| char::decode_utf16(text.iter().copied()).any(|unit| unit.is_ok_and(|c| !c.is_control())))
        || count < 0
}

#[cfg(windows)]
pub use on_screen::*;

#[cfg(windows)]
mod on_screen {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::time::Duration;

    use appearance::color::rgb;
    use appearance::preferences::Preferences;
    use appearance::theme::Variant;
    use protocol::window::{APP_MENU, Button, Frame, WINDOW_FRAME_EVENT};
    use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE, COREWEBVIEW2_PROCESS_KIND,
        COREWEBVIEW2_PROCESS_KIND_RENDERER, ICoreWebView2, ICoreWebView2_2, ICoreWebView2Controller,
        ICoreWebView2Controller3, ICoreWebView2Environment8,
    };
    use webview2_com::{
        AcceleratorKeyPressedEventHandler, ExecuteScriptCompletedHandler, ProcessFailedEventHandler,
        RasterizationScaleChangedEventHandler, ZoomFactorChangedEventHandler,
    };
    use windows::Win32::Foundation::{COLORREF, CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{ClientToScreen, ValidateRect};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    use windows::Win32::UI::Controls::WM_MOUSELEAVE;
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetKeyState, GetKeyboardLayout, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS,
        KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyExW, ReleaseCapture, SendInput, TME_LEAVE,
        TME_NONCLIENT, TRACKMOUSEEVENT, ToUnicodeEx, TrackMouseEvent, VIRTUAL_KEY, VK_CONTROL, VK_F4, VK_LBUTTON,
        VK_LCONTROL, VK_LMENU, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RMENU, VK_SHIFT, VK_SPACE,
    };
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, EnableMenuItem, FindWindowExW, GUITHREADINFO, GWL_STYLE,
        GetClientRect, GetGUIThreadInfo, GetParent, GetSystemMenu, GetWindowLongW, GetWindowPlacement, GetWindowRect,
        GetWindowThreadProcessId, HHOOK, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_TOP,
        IDC_ARROW, IsZoomed, KillTimer, LoadCursorW, MF_BYCOMMAND, MF_ENABLED, MF_GRAYED, PostMessageW,
        RegisterClassExW, SC_CLOSE, SC_KEYMENU, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE, SM_CXSIZEFRAME,
        SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW, SetMenuDefaultItem,
        SetTimer, SetWindowPlacement, SetWindowPos, SetWindowsHookExW, TPM_RETURNCMD, TrackPopupMenu,
        UnhookWindowsHookEx, WH_MOUSE_LL, WINDOW_EX_STYLE, WINDOWPLACEMENT, WM_APP, WM_DPICHANGED, WM_ERASEBKGND,
        WM_KEYDOWN, WM_KEYUP, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_NCACTIVATE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK,
        WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_PAINT, WM_SIZE, WM_STYLECHANGED,
        WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_SIZEBOX,
        WS_VISIBLE,
    };
    use windows::core::{BOOL, Interface, PCWSTR, w};

    use super::{Held, Shown};
    use crate::Shell;
    use crate::diagnostics::Level;
    use crate::menu::RELOAD;
    use crate::store::WindowBounds;
    use crate::window::AltTap;

    const BUTTONS_CLASS: PCWSTR = w!("PREMAN_CAPTION_BUTTONS");
    /// Tauri's strip along the top edge of a window without a title bar.
    const TOP_EDGE_CLASS: PCWSTR = w!("TAURI_DRAG_RESIZE_BORDERS");
    const WINDOW_SUBCLASS: usize = 1;
    const TOP_EDGE_SUBCLASS: usize = 2;
    /// The child window's own message: there is [`Work`] to do.
    const WM_WORK: u32 = WM_APP + 1;
    const ANSWER_TIMER: usize = 1;
    /// How long a page asked to load again may take to answer before its process is ended.
    const ANSWER: Duration = Duration::from_secs(1);
    /// Windows counts scales from this many dots per inch.
    const DPI: f64 = 96.0;
    /// The rest of a system command's number is for Windows itself.
    const SYSTEM_COMMAND: u32 = 0xFFF0;
    /// The bit of a key's state that says it is down, and the one that it was pressed since asked.
    const DOWN: i16 = i16::MIN;
    const PRESSED_SINCE: i16 = 1;
    /// The bit of a key message that says the key was down already.
    const REPEATED: u32 = 1 << 30;
    /// Asks Windows what a key writes without the key counting as pressed.
    const KEEP_KEYBOARD_STATE: u32 = 1 << 2;
    /// The bit of a key in a table of them that says it is down.
    const KEY_DOWN: u8 = 1 << 7;
    /// Windows answers with this many units at most.
    const WRITTEN: usize = 8;

    /// What a message asks for that may not be done inside it: Windows, tao and WebView2 all wait
    /// for the answer to a message, and some with a lock held.
    enum Work {
        /// An entry of the menu.
        Run(&'static str),
        /// The page stopped answering, or answers again.
        Page(bool),
        Tell,
        LayOut,
        WindowMenu,
        /// The page's process is still there, though it was to end.
        NotEnded(windows::core::Error),
    }

    type Do = Rc<dyn Fn(Work)>;

    thread_local! {
        static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
        /// The child window over the buttons.
        static CHILD: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
        static WORK: RefCell<VecDeque<Work>> = const { RefCell::new(VecDeque::new()) };
        static DO: RefCell<Option<Do>> = const { RefCell::new(None) };
        static WEBVIEW: RefCell<Option<ICoreWebView2Controller>> = const { RefCell::new(None) };
        static SYSTEM: Cell<bool> = const { Cell::new(false) };
        /// The title bar of Windows is there in place of a page that does not answer.
        static STAND_IN: Cell<bool> = const { Cell::new(false) };
        static FOCUSED: Cell<bool> = const { Cell::new(true) };
        static BAR_HEIGHT: Cell<f64> = const { Cell::new(0.0) };
        /// The dots per inch when the window last began to fill the screen, or stopped to.
        static FILLED_AT: Cell<u32> = const { Cell::new(0) };
        /// The button under the pointer.
        static OVER: Cell<Option<Button>> = const { Cell::new(None) };
        /// The button that is held down, wherever the pointer is.
        static HELD: Cell<Option<Button>> = const { Cell::new(None) };
        /// Windows will say when the pointer leaves the buttons.
        static TRACKED: Cell<bool> = const { Cell::new(false) };
        static ALT: RefCell<AltTap> = RefCell::new(AltTap::default());
        /// There while Alt is down.
        static WHEEL: RefCell<Option<Wheel>> = const { RefCell::new(None) };
        /// The page's process has ended and no new page is on its way.
        static CRASHED: Cell<bool> = const { Cell::new(false) };
        /// All of WebView2 has ended, and this window's webview with it.
        static LOST: Cell<bool> = const { Cell::new(false) };
        /// The page hangs, so its process is being ended to load it again.
        static ENDING: Cell<bool> = const { Cell::new(false) };
        /// The last frame told, so a message that changes nothing tells nothing.
        static TOLD: RefCell<Option<Frame>> = const { RefCell::new(None) };
    }

    /// The frame of a window not built yet, for the page's first paint.
    pub fn first_frame(system_title_bar: bool) -> Frame {
        super::frame(Shown {
            focused: true,
            system_title_bar,
            ..Shown::default()
        })
    }

    /// Turns the window tauri built, not yet shown, into preman's. `run` does what an entry of the
    /// menu says, and `page` hears that the page stopped answering, or answers again.
    pub fn attach<R: Runtime>(
        window: &WebviewWindow<R>,
        system_title_bar: bool,
        run: fn(&AppHandle<R>, &str),
        page: fn(&AppHandle<R>, bool),
    ) -> tauri::Result<()> {
        let hwnd = window.hwnd()?;
        WINDOW.set(hwnd);
        SYSTEM.set(system_title_bar);
        STAND_IN.set(false);
        CRASHED.set(false);
        LOST.set(false);
        ENDING.set(false);
        TOLD.take();
        CHILD.set(create_child(hwnd)?);
        let app = window.app_handle().clone();
        DO.set(Some(Rc::new(move |work| match work {
            Work::Run(id) => run(&app, id),
            Work::Page(answers) => page(&app, answers),
            Work::Tell => tell(&app),
            Work::LayOut => lay_out(),
            Work::WindowMenu => open_window_menu(),
            Work::NotEnded(cause) => {
                let line = format!("the hanging page's process could not be ended: {cause}");
                app.state::<Shell>().note(Level::Warn, &line);
                page(&app, false);
            }
        })));
        // SAFETY: `hwnd` is this thread's own window, and the procedure lives as long as the program.
        unsafe { SetWindowSubclass(hwnd, Some(window_proc), WINDOW_SUBCLASS, 0) }
            .ok()
            .map_err(windows_error)?;
        window.with_webview(|webview| {
            let controller = webview.controller();
            if let Err(error) = watch(&controller) {
                eprintln!("preman: the webview takes no listener: {error}");
            }
            WEBVIEW.set(Some(controller));
            lay_out();
        })
    }

    fn windows_error(error: windows::core::Error) -> tauri::Error {
        tauri::Error::Io(std::io::Error::other(error))
    }

    fn create_child(parent: HWND) -> tauri::Result<HWND> {
        // SAFETY: plain calls on this thread, with a class name and a procedure that live as long
        // as the program. Registering the class again for a second window fails and changes nothing.
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None).map_err(windows_error)?.0);
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(child_proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: BUTTONS_CLASS,
                ..WNDCLASSEXW::default()
            });
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                BUTTONS_CLASS,
                // A screen reader finds this window under the pointer, and not the page's buttons.
                w!("Minimize, Maximize, Close"),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                Some(parent),
                None,
                Some(instance),
                None,
            )
            .map_err(windows_error)
        }
    }

    fn later(work: Work) {
        WORK.with_borrow_mut(|waiting| waiting.push_back(work));
        // SAFETY: a posted message carries no pointer.
        let _ = unsafe { PostMessageW(Some(CHILD.get()), WM_WORK, WPARAM(0), LPARAM(0)) };
    }

    fn work() {
        while let Some(work) = WORK.with_borrow_mut(VecDeque::pop_front) {
            if let Some(act) = DO.with_borrow(Clone::clone) {
                act(work);
            }
        }
    }

    /* The window */

    fn now() -> Shown {
        Shown {
            // SAFETY: a question about this thread's own window.
            maximized: unsafe { IsZoomed(WINDOW.get()) }.as_bool(),
            full_screen: fills_the_screen(),
            focused: FOCUSED.get(),
            system_title_bar: SYSTEM.get(),
            // While one button is held down the others show nothing.
            over: OVER.get().filter(|over| HELD.get().is_none_or(|held| held == *over)),
            pressed: HELD.get().is_some() && HELD.get() == OVER.get(),
        }
    }

    /// tao takes the edges from a window in full screen, and from no other.
    fn fills_the_screen() -> bool {
        // SAFETY: a question about this thread's own window.
        unsafe { GetWindowLongW(WINDOW.get(), GWL_STYLE) as u32 & WS_SIZEBOX.0 == 0 }
    }

    /// Tells the page its frame when it is another one than the last told.
    fn tell<R: Runtime>(app: &AppHandle<R>) {
        let frame = super::frame(now());
        if TOLD.with_borrow(|told| told.as_ref() != Some(&frame)) {
            let sent = app.emit(WINDOW_FRAME_EVENT, &frame).is_ok();
            TOLD.replace(sent.then_some(frame));
        }
    }

    /// Tells the page its frame whatever was told before: it asks once it listens.
    pub fn tell_again<R: Runtime>(app: &AppHandle<R>) {
        TOLD.take();
        tell(app);
    }

    /// Changes between preman's bar and the title bar of Windows without a new page.
    pub fn set_system_title_bar<R: Runtime>(window: &WebviewWindow<R>, on: bool) -> tauri::Result<()> {
        let on = on || STAND_IN.get();
        if SYSTEM.replace(on) != on {
            window.set_decorations(on)?;
            lay_out();
            later(Work::Tell);
        }
        Ok(())
    }

    /// Whether the title bar of Windows stands in for the page's, whatever the preference says.
    pub fn stand_in(on: bool) {
        STAND_IN.set(on);
    }

    /// Whether the window is as the user made it, and not as large as the screen or with a title
    /// bar for a page that is gone.
    pub fn is_free() -> bool {
        // SAFETY: a question about this thread's own window.
        !unsafe { IsZoomed(WINDOW.get()) }.as_bool() && !STAND_IN.get()
    }

    /// The height of the page's bar, which the buttons have too, and the colours of the title bar
    /// Windows draws. Windows 10 knows none of the colours and keeps its own.
    pub fn paint<R: Runtime>(window: &WebviewWindow<R>, preferences: &Preferences) -> tauri::Result<()> {
        BAR_HEIGHT.set(preferences.bar_height_px());
        lay_out();
        let hwnd = window.hwnd()?;
        let theme = preferences.theme();
        let colour = |value: &str| {
            let colour = rgb(value);
            COLORREF(u32::from_le_bytes([colour.r as u8, colour.g as u8, colour.b as u8, 0]))
        };
        if set_attribute(hwnd, DWMWA_CAPTION_COLOR, &colour(&preferences.window_background())) {
            if let Some(ink) = theme.color("ink") {
                set_attribute(hwnd, DWMWA_TEXT_COLOR, &colour(ink));
            }
            // The hover of the buttons there.
            set_attribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &BOOL::from(theme.variant == Variant::Dark),
            );
        }
        Ok(())
    }

    /// Whether Windows knows the attribute.
    fn set_attribute<T>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: &T) -> bool {
        // SAFETY: Windows reads `size_of::<T>()` bytes at `value` during the call and keeps nothing.
        unsafe { DwmSetWindowAttribute(hwnd, attribute, std::ptr::from_ref(value).cast(), size_of::<T>() as u32) }
            .is_ok()
    }

    /// The menu Windows has for a window, as `Alt+Space` opens it.
    pub fn window_menu<R: Runtime>(_: &WebviewWindow<R>) -> tauri::Result<()> {
        later(Work::WindowMenu);
        Ok(())
    }

    /// Windows' own menu of the window, below the bar's left end. Asked to open it for a key, Windows
    /// does so as part of a menu bar, and after `Escape` that bar, which preman does not have,
    /// swallows the next key.
    fn open_window_menu() {
        let window = WINDOW.get();
        let shown = now();
        let free = !shown.maximized && !shown.full_screen;
        let entries = [
            (SC_RESTORE, shown.maximized),
            (SC_MOVE, free),
            (SC_SIZE, free),
            (SC_MINIMIZE, true),
            (SC_MAXIMIZE, free),
            (SC_CLOSE, true),
        ];
        // SAFETY: plain calls on this thread's own window. The menu is Windows', which keeps it.
        let picked = unsafe {
            let menu = GetSystemMenu(window, false);
            for (entry, works) in entries {
                let state = if works { MF_ENABLED } else { MF_GRAYED };
                let _ = EnableMenuItem(menu, entry, MF_BYCOMMAND | state);
            }
            let _ = SetMenuDefaultItem(menu, SC_CLOSE, 0);
            let mut at = POINT::default();
            if super::frame(shown).title_bar {
                let buttons = rect_of(CHILD.get());
                at.y = buttons.bottom - buttons.top;
            }
            let _ = ClientToScreen(window, &mut at);
            TrackPopupMenu(menu, TPM_RETURNCMD, at.x, at.y, None, window, None).0
        };
        if picked != 0 {
            system_command(window, picked as u32, LPARAM(0));
        }
    }

    fn system_command(hwnd: HWND, command: u32, detail: LPARAM) {
        // SAFETY: a posted message carries no pointer.
        let _ = unsafe { PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(command as usize), detail) };
    }

    /* The child window over the buttons */

    /// The display's scale with Windows' text size in it, and preman's zoom.
    fn page_scales() -> (f64, f64) {
        let scales = |controller: ICoreWebView2Controller| {
            let (mut display, mut zoom) = (0.0, 0.0);
            // SAFETY: the controller is alive, and writes one number each time.
            unsafe {
                controller
                    .cast::<ICoreWebView2Controller3>()?
                    .RasterizationScale(&mut display)?;
                controller.ZoomFactor(&mut zoom)?;
            }
            windows::core::Result::Ok((display, zoom))
        };
        let webview = WEBVIEW.with_borrow(Clone::clone);
        webview
            .and_then(|controller| scales(controller).ok())
            .unwrap_or_else(|| (f64::from(dpi()) / DPI, 1.0))
    }

    fn dpi() -> u32 {
        // SAFETY: a question about this thread's own window.
        unsafe { GetDpiForWindow(WINDOW.get()) }
    }

    /// The page has just been zoomed, which WebView2 tells only when it did so itself.
    pub fn zoomed<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
        window.with_webview(|_| lay_out())
    }

    /// Fills the screen, or stops to. Windows gives a window its old size back in pixels of the
    /// screen, which is another size when the display's scale has changed in the meantime.
    pub fn fill_screen<R: Runtime>(window: &WebviewWindow<R>, on: bool) -> tauri::Result<()> {
        window.set_fullscreen(on)?;
        window.with_webview(move |_| {
            let before = FILLED_AT.replace(dpi());
            if !on && before != dpi() {
                scale_free_size(before, dpi());
            }
        })
    }

    fn scale_free_size(before: u32, now: u32) {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..WINDOWPLACEMENT::default()
        };
        // SAFETY: plain calls on this thread's own window, with pointers to a local.
        unsafe {
            if GetWindowPlacement(WINDOW.get(), &mut placement).is_err() {
                return;
            }
            let free = &mut placement.rcNormalPosition;
            free.right = free.left + super::scaled(free.right - free.left, before, now);
            free.bottom = free.top + super::scaled(free.bottom - free.top, before, now);
            let _ = SetWindowPlacement(WINDOW.get(), &placement);
        }
    }

    /// Puts the child window over the buttons of the page, and Tauri's top edge above that: the
    /// edge resizes the window there too.
    fn lay_out() {
        let (window, child) = (WINDOW.get(), CHILD.get());
        let (display, zoom) = page_scales();
        let (width, height) = super::buttons_size(BAR_HEIGHT.get(), display * zoom);
        // SAFETY: plain calls on this thread's own windows, with pointers to locals.
        unsafe {
            let mut client = RECT::default();
            let _ = GetClientRect(window, &mut client);
            let shown = if super::frame(now()).title_bar {
                SWP_SHOWWINDOW
            } else {
                SWP_HIDEWINDOW
            };
            let _ = SetWindowPos(
                child,
                Some(HWND_TOP),
                super::drawn_width(client.right, display) - width,
                0,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | shown,
            );
            // Tauri makes the edge anew with every change of the title bar.
            if let Ok(edge) = FindWindowExW(Some(window), None, TOP_EDGE_CLASS, PCWSTR::null()) {
                let _ = SetWindowSubclass(edge, Some(top_edge_proc), TOP_EDGE_SUBCLASS, 0);
                let keep = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
                let _ = SetWindowPos(edge, Some(HWND_TOP), 0, 0, 0, 0, keep);
            }
        }
    }

    /// The pointer of a mouse message, in pixels of the screen.
    fn pointer(lparam: LPARAM) -> POINT {
        POINT {
            x: i32::from(lparam.0 as i16),
            y: i32::from((lparam.0 >> 16) as i16),
        }
    }

    fn rect_of(hwnd: HWND) -> RECT {
        let mut rect = RECT::default();
        // SAFETY: writes one rectangle.
        let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
        rect
    }

    fn point_at(over: Option<Button>, held: Option<Button>) {
        if (OVER.replace(over), HELD.replace(held)) != (over, held) {
            later(Work::Tell);
        }
    }

    fn press(button: Button) {
        let window = WINDOW.get();
        // SAFETY: a question about this thread's own window.
        let maximized = unsafe { IsZoomed(window) }.as_bool();
        let command = match button {
            Button::Minimize => SC_MINIMIZE,
            Button::Maximize if maximized => SC_RESTORE,
            Button::Maximize => SC_MAXIMIZE,
            Button::Close => SC_CLOSE,
        };
        system_command(window, command, LPARAM(0));
    }

    unsafe extern "system" fn child_proc(child: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let button = || {
            let rect = rect_of(child);
            super::button_at(pointer(lparam).x - rect.left, rect.right - rect.left)
        };
        match message {
            WM_WORK => work(),
            WM_TIMER if wparam.0 == ANSWER_TIMER => end_page(),
            WM_NCHITTEST => {
                let part = match button() {
                    Button::Minimize => HTMINBUTTON,
                    Button::Maximize => HTMAXBUTTON,
                    Button::Close => HTCLOSE,
                };
                return LRESULT(part as isize);
            }
            WM_NCMOUSEMOVE => {
                if !TRACKED.replace(true) {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: child,
                        dwHoverTime: 0,
                    };
                    // SAFETY: reads the one struct.
                    let _ = unsafe { TrackMouseEvent(&mut track) };
                }
                point_at(Some(button()), HELD.get());
                // Snap Layouts come from the default answer.
                // SAFETY: the arguments of this very call.
                return unsafe { DefWindowProcW(child, message, wparam, lparam) };
            }
            WM_NCMOUSELEAVE | WM_MOUSELEAVE => {
                TRACKED.set(false);
                point_at(None, None);
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => point_at(Some(button()), Some(button())),
            WM_NCLBUTTONUP => {
                let held = HELD.get();
                point_at(Some(button()), None);
                if held == Some(button()) {
                    press(button());
                }
            }
            WM_ERASEBKGND => return LRESULT(1),
            // Never paints, so the page's buttons show through.
            WM_PAINT => {
                // SAFETY: this thread's own window.
                let _ = unsafe { ValidateRect(Some(child), None) };
            }
            // SAFETY: the arguments of this very call.
            _ => return unsafe { DefWindowProcW(child, message, wparam, lparam) },
        }
        LRESULT(0)
    }

    /// The corner a point of the top edge belongs to: Tauri's strip knows the edge alone.
    fn corner(edge: HWND, lparam: LPARAM) -> Option<u32> {
        // SAFETY: questions about this thread's own window.
        let reach = unsafe { 2 * GetSystemMetricsForDpi(SM_CXSIZEFRAME, GetDpiForWindow(edge)) };
        let (rect, x) = (rect_of(edge), pointer(lparam).x);
        match x {
            _ if x < rect.left + reach => Some(HTTOPLEFT),
            _ if x >= rect.right - reach => Some(HTTOPRIGHT),
            _ => None,
        }
    }

    unsafe extern "system" fn top_edge_proc(
        edge: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        // Tauri answers every press here as one on the edge.
        if message == WM_NCLBUTTONDOWN && wparam.0 != HTTOP as usize {
            // SAFETY: plain calls, and a posted message that carries no pointer.
            unsafe {
                let _ = ReleaseCapture();
                if let Ok(window) = GetParent(edge) {
                    let _ = PostMessageW(Some(window), message, wparam, lparam);
                }
            }
            return LRESULT(0);
        }
        // SAFETY: the arguments of this very call.
        let answer = unsafe { DefSubclassProc(edge, message, wparam, lparam) };
        match corner(edge, lparam) {
            Some(corner) if message == WM_NCHITTEST && answer.0 == HTTOP as isize => LRESULT(corner as isize),
            _ => answer,
        }
    }

    unsafe extern "system" fn window_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        // The keys while the webview does not have the focus, as after a crash.
        let key = match message {
            WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
            WM_KEYUP | WM_SYSKEYUP => Some(false),
            _ => None,
        };
        if let Some(down) = key
            && take_key(wparam.0 as u16, down, lparam.0 as u32 & REPEATED != 0)
        {
            return LRESULT(0);
        }
        // Windows would drag a window that fills the screen off it.
        if message == WM_SYSCOMMAND && wparam.0 as u32 & SYSTEM_COMMAND == SC_MOVE && fills_the_screen() {
            return LRESULT(0);
        }
        // An Alt that opened no menu of preman's would still open Windows' menu bar. There is none, and
        // the page would answer nothing until the next key or click.
        if message == WM_SYSCOMMAND && wparam.0 as u32 & SYSTEM_COMMAND == SC_KEYMENU && lparam.0 == 0 {
            return LRESULT(0);
        }
        // SAFETY: the arguments of this very call.
        let answer = unsafe { DefSubclassProc(window, message, wparam, lparam) };
        match message {
            WM_NCACTIVATE => {
                FOCUSED.set(wparam.0 != 0);
                forget_alt();
                later(Work::Tell);
            }
            WM_SIZE | WM_STYLECHANGED | WM_DPICHANGED => {
                lay_out();
                later(Work::Tell);
            }
            _ => {}
        }
        answer
    }

    /* The keys */

    fn is_down(key: VIRTUAL_KEY) -> bool {
        // SAFETY: a question without pointers.
        unsafe { GetKeyState(key.0.into()) & DOWN != 0 }
    }

    /// Whether the pointer or Shift was pressed since this was last asked, which no key message of
    /// the webview tells.
    fn something_else_pressed() -> bool {
        [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_SHIFT]
            .into_iter()
            // SAFETY: a question without pointers.
            .fold(false, |pressed, key| {
                (unsafe { GetAsyncKeyState(key.0.into()) } & PRESSED_SINCE != 0) | pressed
            })
    }

    /// Hears the wheel, which no message of preman's tells of either: it goes to the webview. It lives
    /// only while Alt is down, because the whole system's mouse goes through it.
    struct Wheel(HHOOK);

    impl Wheel {
        fn listen() -> Option<Self> {
            // SAFETY: the procedure lives as long as the program, and runs on this thread.
            // Windows refuses a hook of the whole system that names no module.
            unsafe {
                let program = GetModuleHandleW(None).ok()?;
                SetWindowsHookExW(WH_MOUSE_LL, Some(wheel_proc), Some(program.into()), 0)
            }
            .ok()
            .map(Self)
        }
    }

    impl Drop for Wheel {
        fn drop(&mut self) {
            // SAFETY: the hook is this one's own, and is given back once.
            let _ = unsafe { UnhookWindowsHookEx(self.0) };
        }
    }

    unsafe extern "system" fn wheel_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if [WM_MOUSEWHEEL, WM_MOUSEHWHEEL].contains(&(wparam.0 as u32)) {
            ALT.take();
        }
        // SAFETY: the arguments of this very call.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    /// Alt is part of something else, or up.
    fn forget_alt() {
        ALT.take();
        WHEEL.take();
    }

    /// Whether the keyboard writes something with these keys. Ctrl and the left Alt together are
    /// AltGr to Windows, and what they write differs from one language to the next.
    fn is_written(key: u16, held: Held) -> bool {
        // SAFETY: plain calls that write to locals, about the window that has the keys now.
        unsafe {
            let mut focus = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..GUITHREADINFO::default()
            };
            let _ = GetGUIThreadInfo(0, &mut focus);
            let layout = GetKeyboardLayout(GetWindowThreadProcessId(focus.hwndFocus, None));
            let scan_code = MapVirtualKeyExW(key.into(), MAPVK_VK_TO_VSC, Some(layout));
            let mut state = [0; 256];
            for (down, keys) in [
                (held.ctrl, &[VK_CONTROL, VK_LCONTROL][..]),
                (held.alt, &[VK_MENU, VK_LMENU]),
                (held.shift, &[VK_SHIFT]),
            ] {
                for key in keys.iter().filter(|_| down) {
                    state[usize::from(key.0)] = KEY_DOWN;
                }
            }
            let mut text = [0; WRITTEN];
            let count = ToUnicodeEx(
                key.into(),
                scan_code,
                &state,
                &mut text,
                KEEP_KEYBOARD_STATE,
                Some(layout),
            );
            super::writes(count, &text)
        }
    }

    /// Whether preman does something with the key, and then nobody else may.
    fn take_key(key: u16, down: bool, repeated: bool) -> bool {
        let is_alt = key == VK_MENU.0;
        let held = Held {
            ctrl: is_down(VK_CONTROL),
            shift: is_down(VK_SHIFT),
            alt: is_down(VK_MENU),
        };
        if !down {
            let tapped = ALT.with_borrow_mut(|alt| alt.released(is_alt)) && !something_else_pressed();
            WHEEL.take();
            if tapped {
                later(Work::Run(APP_MENU));
            }
            return tapped;
        }
        if is_alt {
            if !repeated {
                something_else_pressed();
                ALT.with_borrow_mut(|alt| alt.pressed(!held.ctrl && !held.shift));
                WHEEL.set(Wheel::listen());
            }
            return false;
        }
        forget_alt();
        // Windows' own two keys: the webview gives them to the page first, and one that hangs keeps
        // them.
        if held.alt && !held.ctrl && !held.shift && (key == VK_F4.0 || key == VK_SPACE.0) {
            if !repeated && key == VK_F4.0 {
                system_command(WINDOW.get(), SC_CLOSE, LPARAM(0));
            } else if !repeated {
                later(Work::WindowMenu);
            }
            return true;
        }
        // AltGr is Ctrl and the right Alt, and writes a letter.
        if held.alt && is_down(VK_RMENU) {
            return false;
        }
        let Some(id) = super::shortcut(key, held) else {
            return false;
        };
        if held.ctrl && held.alt && is_written(key, held) {
            return false;
        }
        if !repeated || super::repeats(id) {
            later(Work::Run(id));
        }
        true
    }

    /// Presses the keys of one of the webview's editing commands for what has the focus in the page:
    /// a page may not paste by itself.
    pub fn edit<R: Runtime>(window: &WebviewWindow<R>, command: &'static str) -> tauri::Result<()> {
        let (letter, shift) = match command {
            "Undo" => (b'Z', false),
            "Redo" => (b'Z', true),
            "Cut" => (b'X', false),
            "Copy" => (b'C', false),
            "Paste" => (b'V', false),
            _ => (b'A', false),
        };
        window.set_focus()?;
        let mut keys = vec![VK_CONTROL];
        keys.extend(shift.then_some(VK_SHIFT));
        keys.push(VIRTUAL_KEY(letter.into()));
        let input = |key: &VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: *key,
                    dwFlags: flags,
                    ..KEYBDINPUT::default()
                },
            },
        };
        let down = keys.iter().map(|key| input(key, KEYBD_EVENT_FLAGS::default()));
        let up = keys.iter().rev().map(|key| input(key, KEYEVENTF_KEYUP));
        let inputs: Vec<INPUT> = down.chain(up).collect();
        // SAFETY: Windows copies the inputs during the call.
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        Ok(())
    }

    /* The page */

    fn watch(controller: &ICoreWebView2Controller) -> windows::core::Result<()> {
        let mut token = 0;
        // SAFETY: the webview calls the handlers on this thread, and they own all they use.
        unsafe {
            controller.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(|_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let (mut kind, mut key, mut detail) = (COREWEBVIEW2_KEY_EVENT_KIND::default(), 0, 0);
                    args.KeyEventKind(&mut kind)?;
                    args.VirtualKey(&mut key)?;
                    args.KeyEventLParam(&mut detail)?;
                    let down = [
                        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
                        COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
                    ]
                    .contains(&kind);
                    if take_key(key as u16, down, detail as u32 & REPEATED != 0) {
                        args.SetHandled(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            controller.add_ZoomFactorChanged(
                &ZoomFactorChangedEventHandler::create(Box::new(|_, _| {
                    later(Work::LayOut);
                    Ok(())
                })),
                &mut token,
            )?;
            controller
                .cast::<ICoreWebView2Controller3>()?
                .add_RasterizationScaleChanged(
                    &RasterizationScaleChangedEventHandler::create(Box::new(|_, _| {
                        later(Work::LayOut);
                        Ok(())
                    })),
                    &mut token,
                )?;
            controller.CoreWebView2()?.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(|webview, args| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    if let Some(args) = args {
                        args.ProcessFailedKind(&mut kind)?;
                    }
                    page_failed(webview, kind);
                    Ok(())
                })),
                &mut token,
            )
        }
    }

    fn page_failed(webview: Option<ICoreWebView2>, kind: COREWEBVIEW2_PROCESS_FAILED_KIND) {
        match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                LOST.set(true);
                later(if ENDING.replace(false) {
                    Work::Run(RELOAD)
                } else {
                    Work::Page(false)
                });
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => {
                if ENDING.replace(false) {
                    load();
                } else {
                    CRASHED.set(true);
                    later(Work::Page(false));
                }
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                later(Work::Page(false));
                // Answered once the page is done with what it hangs on.
                if let Some(webview) = webview {
                    ask(&webview, || {
                        if !CRASHED.get() {
                            later(Work::Page(true));
                        }
                    });
                }
            }
            _ => {}
        }
    }

    /// `answered` runs when the page has run a script.
    fn ask(webview: &ICoreWebView2, answered: fn()) {
        let answer = ExecuteScriptCompletedHandler::create(Box::new(move |done, _| {
            if done.is_ok() {
                answered();
            }
            Ok(())
        }));
        // SAFETY: the webview calls the handler on this thread, and it owns all it uses.
        let _ = unsafe { webview.ExecuteScript(w!("0"), &answer) };
    }

    fn webview() -> Option<ICoreWebView2> {
        // SAFETY: a question to a controller that is alive.
        WEBVIEW.with_borrow(|controller| unsafe { controller.as_ref()?.CoreWebView2().ok() })
    }

    fn load() {
        CRASHED.set(false);
        if let Some(webview) = webview() {
            // SAFETY: a call without arguments.
            let _ = unsafe { webview.Reload() };
        }
    }

    /// Whether all of WebView2 has ended. This window's webview will not load anything again.
    pub fn is_lost() -> bool {
        LOST.get()
    }

    fn stop_waiting() {
        // SAFETY: this thread's own window. Stopping a timer that does not run does nothing.
        let _ = unsafe { KillTimer(Some(CHILD.get()), ANSWER_TIMER) };
    }

    /// Loads the page again. One that hangs would never do it, so its process ends first.
    pub fn reload<R: Runtime>(_: &WebviewWindow<R>) -> tauri::Result<()> {
        if CRASHED.get() {
            load();
        } else if let Some(webview) = webview() {
            // SAFETY: this thread's own window.
            unsafe { SetTimer(Some(CHILD.get()), ANSWER_TIMER, ANSWER.as_millis() as u32, None) };
            ask(&webview, || {
                stop_waiting();
                load();
            });
        }
        Ok(())
    }

    /// The page did not answer in time. A page in the middle of a script takes no message to stop
    /// either, so its process is ended from outside, and the webview then says that it is gone.
    fn end_page() {
        stop_waiting();
        ENDING.set(true);
        if let Some(webview) = webview()
            && let Err(cause) = end_renderers(&webview)
        {
            ENDING.set(false);
            later(Work::NotEnded(cause));
        }
    }

    /// Only preman's own pages: every profile folder has a browser of its own.
    fn end_renderers(webview: &ICoreWebView2) -> windows::core::Result<()> {
        // SAFETY: questions to a webview that is alive, each writing to a local. The handle is of a
        // process the webview named just now, and it is closed here.
        unsafe {
            let environment: ICoreWebView2Environment8 = webview.cast::<ICoreWebView2_2>()?.Environment()?.cast()?;
            let processes = environment.GetProcessInfos()?;
            let mut count = 0;
            processes.Count(&mut count)?;
            for index in 0..count {
                let process = processes.GetValueAtIndex(index)?;
                let mut kind = COREWEBVIEW2_PROCESS_KIND::default();
                process.Kind(&mut kind)?;
                if kind != COREWEBVIEW2_PROCESS_KIND_RENDERER {
                    continue;
                }
                let mut id = 0;
                process.ProcessId(&mut id)?;
                let handle = OpenProcess(PROCESS_TERMINATE, false, id as u32)?;
                let ended = TerminateProcess(handle, 1);
                let _ = CloseHandle(handle);
                ended?;
            }
        }
        Ok(())
    }

    /// The page has painted: a new one, or the one that was late.
    pub fn page_painted() {
        CRASHED.set(false);
        ENDING.set(false);
    }

    /// Where the window reopens, and None while it is not as the user made it.
    pub fn bounds<R: Runtime>(window: &WebviewWindow<R>) -> Option<WindowBounds> {
        is_free().then(|| crate::window::place_and_size(window)).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::window::{FULL_SCREEN, OPEN_WORKSPACE, QUIT};

    const CTRL: Held = Held {
        ctrl: true,
        shift: false,
        alt: false,
    };

    #[test]
    fn given_the_window_when_read_then_its_buttons_are_there_only_in_a_bar_of_its_own() {
        let free = frame(Shown::default());
        assert_eq!((free.left.len(), free.right), (0, BUTTONS.to_vec()));
        assert!(free.title_bar);
        for shown in [
            Shown {
                full_screen: true,
                ..Shown::default()
            },
            Shown {
                system_title_bar: true,
                ..Shown::default()
            },
        ] {
            let frame = frame(shown);
            assert!(
                frame.right.is_empty() && !frame.title_bar && frame.caption_buttons,
                "{shown:?}"
            );
        }
    }

    #[test]
    fn given_a_scale_when_measured_then_the_buttons_cover_what_the_page_draws() {
        assert_eq!(buttons_size(40.0, 1.0), (138, 40));
        assert_eq!(buttons_size(36.0, 1.25), (173, 45));
        assert_eq!(buttons_size(44.0, 1.5), (207, 66));
    }

    #[test]
    fn given_a_fractional_scale_when_measured_then_the_page_ends_where_webview2_draws_it() {
        for (width, scale, drawn) in [
            (1100, 1.0, 1100),
            (1100, 1.1, 1100),
            (1100, 1.5, 1101),
            (1650, 1.5, 1650),
            (1652, 1.5, 1653),
            (1652, 1.65, 1654),
            (1652, 2.25, 1654),
            (1652, 3.0, 1653),
        ] {
            assert_eq!(drawn_width(width, scale), drawn, "{width} at {scale}");
        }
    }

    #[test]
    fn given_another_scale_when_the_screen_is_left_then_the_size_goes_with_it() {
        assert_eq!(scaled(1116, 96, 144), 1674);
        assert_eq!(scaled(1674, 144, 96), 1116);
    }

    #[test]
    fn given_a_point_when_read_then_the_ends_belong_to_the_outer_buttons() {
        for (x, button) in [
            (-1, Button::Minimize),
            (0, Button::Minimize),
            (45, Button::Minimize),
            (46, Button::Maximize),
            (91, Button::Maximize),
            (92, Button::Close),
            (137, Button::Close),
            (138, Button::Close),
        ] {
            assert_eq!(button_at(x, 138), button, "{x}");
        }
        assert_eq!(button_at(0, 0), Button::Close);
    }

    #[test]
    fn given_every_shortcut_of_the_menu_when_pressed_then_its_entry_runs() {
        for (menu, lines) in MENUS {
            for line in lines.iter().filter(|line| !line.keys.is_empty()) {
                let (key, held) = parse(line.keys).unwrap_or_else(|| panic!("{} has no key", line.keys));
                let expected = (menu != EDIT_MENU).then_some(line.id);
                assert_eq!(shortcut(key, held), expected, "{}", line.keys);
            }
        }
    }

    #[test]
    fn given_a_key_when_pressed_then_only_its_own_modifiers_run_an_entry() {
        let shift = Held { shift: true, ..CTRL };
        assert_eq!(shortcut(b'O'.into(), shift), Some(OPEN_WORKSPACE));
        assert_eq!(shortcut(b'O'.into(), CTRL), None);
        assert_eq!(shortcut(b'Q'.into(), CTRL), Some(QUIT));
        assert_eq!(shortcut(b'Q'.into(), Held::default()), None);
        assert_eq!(shortcut(0xBC, CTRL), Some("settings"));
        assert_eq!(shortcut(0x79, Held::default()), Some(APP_MENU));
        assert_eq!(shortcut(0x7A, Held::default()), Some(FULL_SCREEN));
    }

    #[test]
    fn given_what_a_key_writes_when_read_then_letters_and_waiting_accents_count() {
        let wrote = |text: &str| {
            let text: Vec<u16> = text.encode_utf16().collect();
            writes(text.len() as i32, &text)
        };
        for text in ["å", "|", "𝄞"] {
            assert!(wrote(text), "{text}");
        }
        assert!(writes(-1, &[0xB4, 0]), "an accent");
        assert!(!wrote(""));
        assert!(!wrote("\u{17}"), "Ctrl+W");
        assert!(!writes(0, &[u16::from(b'w')]), "nothing but what was there before");
    }

    #[test]
    fn given_a_held_key_when_it_repeats_then_the_menu_and_full_screen_do_not() {
        assert!(repeats("zoom-in"));
        assert!(!repeats(APP_MENU));
        assert!(!repeats(FULL_SCREEN));
    }
}
