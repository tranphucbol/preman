//! The Linux window (record 141): one bar the page draws, with the desktop's shadow and resize
//! border around it, or the title bar the desktop draws when the preference asks for that.
//!
//! The window keeps its decorations and gets a header bar that is never shown as its title bar.
//! GTK then draws the shadow and the border and no bar, which `decorations(false)` has neither of.
//! The header bar and not an empty box: a box takes the clicks of the top row of pixels, where a
//! maximised window's Close is.

use std::time::{Duration, Instant};

use protocol::window::{Button, Corners, Frame};

/// The buttons on each side of the bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    left: Vec<Button>,
    right: Vec<Button>,
}

impl Placement {
    /// Names preman draws no button for are left out, and a repeated one is drawn once.
    pub fn of<'a>(left: impl IntoIterator<Item = &'a str>, right: impl IntoIterator<Item = &'a str>) -> Self {
        let mut placement = Self {
            left: Vec::new(),
            right: Vec::new(),
        };
        let named = left
            .into_iter()
            .map(|name| (true, name))
            .chain(right.into_iter().map(|name| (false, name)));
        for (on_left, name) in named {
            let button = match name.trim() {
                "minimize" => Button::Minimize,
                "maximize" => Button::Maximize,
                "close" => Button::Close,
                _ => continue,
            };
            if placement.left.contains(&button) || placement.right.contains(&button) {
                continue;
            }
            if on_left {
                placement.left.push(button);
            } else {
                placement.right.push(button);
            }
        }
        placement
    }

    /// GTK's `gtk-decoration-layout`: the left side, a colon, the right side. A layout that is
    /// missing or empty gets all three buttons; a lone colon asks for none.
    pub fn from_gtk(layout: Option<&str>) -> Self {
        match layout.map(str::trim).filter(|layout| !layout.is_empty()) {
            Some(layout) => {
                let (left, right) = layout.split_once(':').unwrap_or((layout, ""));
                Self::of(left.split(','), right.split(','))
            }
            None => Self::of([], ["minimize", "maximize", "close"]),
        }
    }
}

/// What the window is, as GDK says it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Shown {
    maximized: bool,
    tiled: bool,
    full_screen: bool,
    focused: bool,
    /// Without a compositor nothing is transparent, and a rounded corner is a black one.
    composited: bool,
    system_title_bar: bool,
    /// The desktop draws the whole frame and not GTK. Its line is square at the bottom, and a page
    /// rounded inside it would show the desktop in the corners.
    desktop_frame: bool,
}

fn frame(shown: Shown, placement: &Placement) -> Frame {
    let square = shown.maximized || shown.tiled || shown.full_screen || shown.desktop_frame || !shown.composited;
    let title_bar = !shown.full_screen && !shown.system_title_bar;
    let side = |side: &Vec<Button>| if title_bar { side.clone() } else { Vec::new() };
    Frame {
        left: side(&placement.left),
        right: side(&placement.right),
        maximized: shown.maximized,
        focused: shown.focused,
        corners: match (square, shown.system_title_bar) {
            (true, _) => Corners::None,
            (false, true) => Corners::Bottom,
            (false, false) => Corners::All,
        },
        // Tauri compiles the inspector into debug builds only.
        developer_tools: cfg!(debug_assertions),
        title_bar,
    }
}

/// The desktop's `gtk-titlebar-double-click`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DoubleClick {
    Maximise,
    Minimise,
    Lower,
    WindowMenu,
    Nothing,
}

/// Maximising stands in for the two one-way kinds GTK 3 cannot ask for, and for a missing setting.
fn double_click_kind(setting: Option<&str>) -> DoubleClick {
    match setting {
        Some("none") => DoubleClick::Nothing,
        Some("minimize") => DoubleClick::Minimise,
        Some("lower") => DoubleClick::Lower,
        Some("menu") => DoubleClick::WindowMenu,
        _ => DoubleClick::Maximise,
    }
}

/// `Ctrl+Shift+O` as GTK reads an accelerator.
fn accelerator(keys: &str) -> String {
    let mut parts: Vec<&str> = keys.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    let modifiers: String = parts
        .iter()
        .map(|part| match *part {
            "Ctrl" => "<Control>",
            "Shift" => "<Shift>",
            _ => "<Alt>",
        })
        .collect();
    let key = match key {
        "," => "comma",
        "=" => "equal",
        "-" => "minus",
        key => key,
    };
    format!("{modifiers}{key}")
}

/// Alt pressed and released alone opens the menu. Any key, click, scroll or loss of focus in
/// between makes it part of something else.
#[derive(Default)]
struct AltTap(bool);

impl AltTap {
    fn pressed(&mut self, alt_alone: bool) {
        self.0 = alt_alone;
    }

    fn released(&mut self, alt: bool) -> bool {
        std::mem::take(&mut self.0) && alt
    }
}

/// The part of a monitor a window may use, or a window.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Area {
    fn size(self) -> f64 {
        self.width * self.height
    }

    fn holds_the_middle_of(self, other: Self) -> bool {
        let (x, y) = (other.x + other.width / 2.0, other.y + other.height / 2.0);
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    fn shared_with(self, other: Self) -> f64 {
        let along = |start: f64, length: f64, other: f64, others: f64| {
            ((start + length).min(other + others) - start.max(other)).max(0.0)
        };
        along(self.x, self.width, other.x, other.width) * along(self.y, self.height, other.y, other.height)
    }
}

/// The monitor a window was stored on. The largest when its place is on none of them, or not known:
/// the desktop decides then, and a size too large for its choice is made smaller there.
///
/// None when the place is on the X screen and on no monitor GDK knows. GDK leaves out a monitor
/// without an output, which is how `xrandr` splits a wide screen in two.
fn monitor_of(place: Option<(f64, f64)>, size: (f64, f64), monitors: &[Area], x_screen: Option<Area>) -> Option<Area> {
    let most = |of: &dyn Fn(Area) -> f64| {
        monitors
            .iter()
            .copied()
            .max_by(|one, other| of(*one).total_cmp(&of(*other)))
            .filter(|monitor| of(*monitor) > 0.0)
    };
    let window = place.map(|(x, y)| Area {
        x,
        y,
        width: size.0,
        height: size.1,
    });
    if let Some((window, screen)) = window.zip(x_screen)
        && screen.shared_with(window) >= window.size()
        && !monitors.iter().any(|monitor| monitor.holds_the_middle_of(window))
    {
        return None;
    }
    window
        .and_then(|window| most(&|monitor| monitor.shared_with(window)))
        .or_else(|| most(&Area::size))
}

/// A stored size the window could not open with, and the one it got. Until the user chooses
/// another, the stored one stays, for the day its monitor is back.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fit {
    asked: (f64, f64),
    got: (f64, f64),
}

impl Fit {
    fn of(asked: (f64, f64), got: (f64, f64)) -> Option<Self> {
        (asked != got).then_some(Self { asked, got })
    }

    fn stored(self, size: (f64, f64)) -> (f64, f64) {
        if size == self.got { self.asked } else { size }
    }
}

/// How long the desktop may still change the size a window opens with.
const OPENING: Duration = Duration::from_secs(1);

/// How long a window has to stay as it is before that counts as the user's doing.
const REST: Duration = Duration::from_millis(300);

/// Where the user left the window. X11 tells a window its maximised size before it says that the
/// window is maximised, so what came just before the desktop took the window is not the user's.
struct Rested<T> {
    kept: Option<T>,
    seen: Option<(T, Instant)>,
}

impl<T: Copy + PartialEq> Rested<T> {
    const NONE: Self = Self { kept: None, seen: None };

    /// The window is free and like this.
    fn free(&mut self, value: T, at: Instant) {
        if self.seen.is_none_or(|(seen, _)| seen != value) {
            self.taken(at);
            self.seen = Some((value, at));
        }
    }

    /// The desktop has maximised or tiled the window, or made it full screen.
    fn taken(&mut self, at: Instant) {
        if let Some((value, since)) = self.seen.take()
            && at.duration_since(since) >= REST
        {
            self.kept = Some(value);
        }
    }

    fn now(&self) -> Option<T> {
        self.seen.map(|(value, _)| value).or(self.kept)
    }
}

/// Where a window goes back to whose title bar changed while the desktop had taken it. The window
/// manager works that out from a window with the other title bar, and is off by the bar or the shadow.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Return<T> {
    to: T,
    since: Instant,
    /// The window came back maximised, which X11 says only after the window is on the screen.
    taken: bool,
}

#[derive(Debug, PartialEq)]
enum Next<T> {
    Wait(Return<T>),
    /// Mutter names a maximised window free for a moment as it comes back, so an early one keeps what
    /// a later one goes back to.
    GoBack(T, Option<Return<T>>),
    /// The window came back free, so there is nothing to go back from.
    Over,
}

impl<T: Copy> Return<T> {
    fn next(self, taken: bool, at: Instant) -> Next<T> {
        let early = at.duration_since(self.since) < OPENING;
        match (taken, self.taken) {
            (true, _) => Next::Wait(Self { taken: true, ..self }),
            (false, true) => Next::GoBack(self.to, early.then_some(Self { taken: false, ..self })),
            (false, false) if early => Next::Wait(self),
            (false, false) => Next::Over,
        }
    }
}

/// The size to open with: at least the minimum, and no larger than the screen. Earlier versions
/// stored the shadow and the title bar with the size, so theirs grew at every start.
fn fitted_size(stored: (f64, f64), least: (f64, f64), screen: Option<(f64, f64)>) -> (f64, f64) {
    let fit = |stored: f64, least: f64, screen: Option<f64>| stored.min(screen.unwrap_or(stored)).max(least);
    (
        fit(stored.0, least.0, screen.map(|screen| screen.0)),
        fit(stored.1, least.1, screen.map(|screen| screen.1)),
    )
}

#[cfg(target_os = "linux")]
pub use on_screen::*;

#[cfg(target_os = "linux")]
mod on_screen {
    use std::cell::{Cell, RefCell};
    use std::time::{Duration, Instant};

    use gtk::gdk;
    use gtk::gdk::{ModifierType, WindowState};
    use gtk::gio;
    use gtk::glib;
    use gtk::glib::Propagation;
    use gtk::prelude::*;
    use protocol::window::{APP_MENU, Frame, MENUS, WINDOW_FRAME_EVENT};
    use tauri::window::Color;
    use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};
    use webkit2gtk::WebViewExt;

    use super::{AltTap, Area, DoubleClick, Fit, Next, OPENING, Placement, Rested, Return, Shown};
    use crate::store::WindowBounds;
    use crate::window::{MAIN_LABEL, TITLE};

    /// Forces the desktop's title bar whatever the preference says, for a desktop where preman's bar
    /// cannot be used to change it.
    const SYSTEM_TITLE_BAR_ENV: &str = "PREMAN_SYSTEM_TITLE_BAR";
    /// How GTK names what `F10` and Alt open.
    const MENU_KEY: &str = "F10";
    const EDIT_MENU: &str = "Edit";
    /// The class GTK gives a window whose frame it draws itself.
    const GTK_FRAME: &str = "csd";
    /// How long the page may leave a question open before it counts as hanging.
    const ANSWER: Duration = Duration::from_secs(3);
    /// How long a window may take to its place after the window manager gave its word on it.
    const ARRIVAL: Duration = Duration::from_millis(100);
    /// The states in which the desktop decides the window's size and not the user.
    const TAKEN: WindowState = WindowState::MAXIMIZED
        .union(WindowState::TILED)
        .union(WindowState::FULLSCREEN);
    const WHOLE_SCREEN: WindowState = WindowState::MAXIMIZED.union(WindowState::FULLSCREEN);
    const ALL_EDGES: WindowState = WindowState::TOP_TILED
        .union(WindowState::RIGHT_TILED)
        .union(WindowState::BOTTOM_TILED)
        .union(WindowState::LEFT_TILED);

    thread_local! {
        /// The last press in the page, which a window menu has to be asked with.
        static PRESS: RefCell<Option<gdk::Event>> = const { RefCell::new(None) };
        static ALT: RefCell<AltTap> = RefCell::new(AltTap::default());
        /// The portal's own placement, which outranks GTK's.
        static PLACEMENT: RefCell<Option<Placement>> = const { RefCell::new(None) };
        static SYSTEM: Cell<bool> = const { Cell::new(false) };
        /// The desktop's title bar is there in place of a page that does not answer.
        static STAND_IN: Cell<bool> = const { Cell::new(false) };
        /// The page has painted, and its process has not ended since.
        static PAINTED: Cell<bool> = const { Cell::new(false) };
        /// When the page was asked for a sign of life it has not given yet.
        static ASKED: Cell<Option<Instant>> = const { Cell::new(None) };
        static HANGS: Cell<bool> = const { Cell::new(false) };
        /// Where the page is loaded from. WebKit forgets it when a page stops before it began to load.
        static ADDRESS: RefCell<Option<glib::GString>> = const { RefCell::new(None) };
        /// The window's place and its size without the shadow, as the user left them.
        static BOUNDS: RefCell<Rested<WindowBounds>> = const { RefCell::new(Rested::NONE) };
        /// The place the window was made for. GTK keeps it less the shadow, so it is asked for again
        /// when the title bar changes before the window was ever on the screen.
        static OPENS_AT: Cell<Option<(f64, f64)>> = const { Cell::new(None) };
        static GOES_BACK_TO: Cell<Option<Return<WindowBounds>>> = const { Cell::new(None) };
        /// The window is about to go back there, and how it is until then is nobody's choice.
        static GOES_BACK: Cell<bool> = const { Cell::new(false) };
        /// Whether the place is about to be read again.
        static LOOKS_AGAIN: Cell<bool> = const { Cell::new(false) };
        static FIT: Cell<Option<Fit>> = const { Cell::new(None) };
        /// When the window first came on the screen.
        static OPENED: Cell<Option<Instant>> = const { Cell::new(None) };
        /// What the window is filled with while no page covers it.
        static FILL: Cell<Option<Color>> = const { Cell::new(None) };
        /// The last frame told, so a state event that changes nothing sends nothing.
        static TOLD: RefCell<Option<Frame>> = const { RefCell::new(None) };
    }

    /// Whether the window should have the desktop's title bar.
    pub fn wants_system_title_bar(preference: bool) -> bool {
        preference || std::env::var_os(SYSTEM_TITLE_BAR_ENV).is_some_and(|value| value == "1")
    }

    /// Fills the window behind the page. Not Tauri's `set_background_color`: on a transparent window
    /// tao 0.37 hands cairo the channels as 0 to 255 where it takes 0 to 1, so every colour is white.
    pub fn fill<R: Runtime>(window: &WebviewWindow<R>, colour: Option<Color>) -> tauri::Result<()> {
        FILL.set(colour);
        window.gtk_window()?.queue_draw();
        Ok(())
    }

    fn hidden_title_bar() -> gtk::Widget {
        let bar = gtk::HeaderBar::new();
        // GTK names the window after its header bar, an unnamed one after the program's file.
        bar.set_title(Some(TITLE));
        // tao shows a window with everything in it.
        bar.set_no_show_all(true);
        bar.upcast()
    }

    pub fn opening_size(place: Option<(f64, f64)>, stored: (f64, f64), least: (f64, f64)) -> (f64, f64) {
        let Some(display) = gdk::Display::default() else {
            return stored;
        };
        let monitors: Vec<Area> = (0..display.n_monitors())
            .filter_map(|index| display.monitor(index))
            .map(|monitor| monitor.workarea())
            .map(|area| Area {
                x: area.x().into(),
                y: area.y().into(),
                width: area.width().into(),
                height: area.height().into(),
            })
            .collect();
        // Every window on Wayland is told it is at 0,0.
        let place = place.filter(|_| !display.backend().is_wayland());
        let x_screen = gdk::Screen::default()
            .and_then(|screen| screen.root_window())
            .map(|root| Area {
                x: 0.0,
                y: 0.0,
                width: root.width().into(),
                height: root.height().into(),
            });
        let screen = super::monitor_of(place, stored, &monitors, x_screen).map(|area| (area.width, area.height));
        let size = super::fitted_size(stored, least, screen);
        FIT.set(Fit::of(stored, size));
        size
    }

    /// Puts the window where the user left it. tauri does so while it builds the window, when there
    /// is no shadow around it yet, so the shadow's corner lands there and not the window's.
    pub fn put(window: &WebviewWindow<impl Runtime>, place: (f64, f64)) -> tauri::Result<()> {
        OPENS_AT.set(Some(place));
        place_at(&window.gtk_window()?, place);
        Ok(())
    }

    fn place_at(gtk_window: &gtk::ApplicationWindow, (x, y): (f64, f64)) {
        if !on_wayland(gtk_window) {
            gtk_window.move_(x as i32, y as i32);
        }
    }

    /// Wayland tells no window its place and takes none.
    fn on_wayland(gtk_window: &gtk::ApplicationWindow) -> bool {
        gtk_window.display().backend().is_wayland()
    }

    /// The frame of a window not built yet, for the page's first paint: it opens free and focused,
    /// and is told when a tiling window manager had it otherwise.
    pub fn first_frame(system_title_bar: bool) -> Frame {
        let composited = gdk::Screen::default().is_some_and(|screen| screen.is_composited());
        super::frame(
            Shown {
                focused: true,
                composited,
                system_title_bar,
                // Known once the window is on the screen. Square is right on every desktop.
                desktop_frame: system_title_bar,
                ..Shown::default()
            },
            &placement(),
        )
    }

    fn placement() -> Placement {
        PLACEMENT.with_borrow(Clone::clone).unwrap_or_else(|| {
            let layout = gtk::Settings::default().and_then(|settings| settings.gtk_decoration_layout());
            Placement::from_gtk(layout.as_deref())
        })
    }

    /// Turns the window tauri built, not yet shown, into preman's. `run` does what a shortcut says,
    /// and `page` hears that the page stopped answering, or answers again.
    pub fn attach<R: Runtime>(
        window: &WebviewWindow<R>,
        system_title_bar: bool,
        least: (f64, f64),
        run: fn(&AppHandle<R>, &str),
        page: fn(&AppHandle<R>, bool),
    ) -> tauri::Result<()> {
        let gtk_window = window.gtk_window()?;
        // On the content and not the window: GTK counts a window's own minimum with the shadow in.
        window.default_vbox()?.set_size_request(least.0 as i32, least.1 as i32);
        SYSTEM.set(system_title_bar);
        STAND_IN.set(false);
        PAINTED.set(false);
        TOLD.take();
        if !system_title_bar {
            gtk_window.set_titlebar(Some(&hidden_title_bar()));
        }
        bind_shortcuts(&gtk_window, window.app_handle(), run);

        BOUNDS.replace(Rested::NONE);
        GOES_BACK_TO.set(None);
        OPENS_AT.set(None);
        OPENED.take();
        gtk_window.connect_size_allocate(|gtk_window, _| observe(gtk_window));
        // The window manager's word on the place, which comes without a new size. Openbox gives it
        // while the window is still on its way there, with no word after it, so it is read again.
        gtk_window.connect_configure_event(|gtk_window, _| {
            observe(gtk_window);
            if !LOOKS_AGAIN.replace(true) {
                let gtk_window = gtk_window.clone();
                glib::timeout_add_local_once(ARRIVAL, move || {
                    LOOKS_AGAIN.set(false);
                    observe(&gtk_window);
                });
            }
            false
        });
        FILL.take();
        // On the content and not the window: tao clears a transparent window in a handler of its own,
        // connected after this one.
        window.default_vbox()?.connect_draw(|_, context| {
            if let Some(Color(red, green, blue, _)) = FILL.get() {
                let [red, green, blue] = [red, green, blue].map(|channel| f64::from(channel) / f64::from(u8::MAX));
                context.set_source_rgb(red, green, blue);
                let _ = context.paint();
            }
            Propagation::Proceed
        });
        let app = window.app_handle().clone();
        gtk_window.connect_window_state_event(move |gtk_window, _| {
            observe(gtk_window);
            tell(&app);
            Propagation::Proceed
        });
        // GTK's own word and not the FOCUSED state: some X11 window managers never set that one.
        let app = window.app_handle().clone();
        gtk_window.connect_is_active_notify(move |_| {
            ALT.take();
            tell(&app);
        });
        let app = window.app_handle().clone();
        if let Some(screen) = gdk::Screen::default() {
            screen.connect_composited_changed(move |_| tell(&app));
        }
        if let Some(settings) = gtk::Settings::default() {
            let app = window.app_handle().clone();
            settings.connect_gtk_decoration_layout_notify(move |_| tell(&app));
        }

        gtk_window.connect_key_press_event(|_, event| {
            let bare = !event
                .state()
                .intersects(ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK | ModifierType::SUPER_MASK);
            ALT.with_borrow_mut(|alt| alt.pressed(is_alt(event) && bare));
            Propagation::Proceed
        });
        let app = window.app_handle().clone();
        gtk_window.connect_key_release_event(move |_, event| {
            if ALT.with_borrow_mut(|alt| alt.released(is_alt(event))) {
                run(&app, APP_MENU);
            }
            Propagation::Proceed
        });
        // A window manager that takes Alt and a press for itself takes the pointer with it, and that
        // is all the window hears of the press.
        gtk_window.add_events(gdk::EventMask::LEAVE_NOTIFY_MASK);
        gtk_window.connect_leave_notify_event(|_, _| {
            ALT.take();
            Propagation::Proceed
        });
        let app = window.app_handle().clone();
        window.with_webview(move |webview| {
            let webview = webview.inner();
            watch_page(&webview, &app, page);
            // The signal every event comes through first: wry answers the back and forward buttons
            // itself, and a handler for presses would never hear of them.
            webview.connect_event(|_, event| {
                match event.event_type() {
                    gdk::EventType::ButtonPress => {
                        ALT.take();
                        PRESS.replace(Some(event.clone()));
                    }
                    gdk::EventType::Scroll => {
                        ALT.take();
                    }
                    _ => {}
                }
                Propagation::Proceed
            });
        })
    }

    /// Says when the page's process ended, and when the page hangs. A hang is found by asking the page
    /// after a press or a key: WebKit's own signal for it never came (record 141). The title bar
    /// changes after WebKit's call and not inside it, for that takes the webview off the screen.
    fn watch_page<R: Runtime>(webview: &webkit2gtk::WebView, app: &AppHandle<R>, page: fn(&AppHandle<R>, bool)) {
        ASKED.take();
        HANGS.set(false);
        ADDRESS.replace(webview.uri());
        let ended = app.clone();
        webview.connect_web_process_terminated(move |_, _| {
            PAINTED.set(false);
            ASKED.take();
            HANGS.set(false);
            let app = ended.clone();
            glib::idle_add_local_once(move || page(&app, false));
        });
        let ask = {
            let app = app.clone();
            move |webview: &webkit2gtk::WebView| ask_page(webview, &app, page)
        };
        let pressed = ask.clone();
        webview.connect_button_press_event(move |webview, _| {
            pressed(webview);
            Propagation::Proceed
        });
        if let Some(toplevel) = webview.toplevel() {
            let webview = webview.clone();
            toplevel.connect_key_press_event(move |_, _| {
                ask(&webview);
                Propagation::Proceed
            });
        }
    }

    /// One question at a time; an answer that comes late still ends the hang.
    ///
    /// `run_javascript` is deprecated since WebKitGTK 2.40, but its successor would make 2.40 the
    /// oldest the app starts on.
    #[allow(deprecated)]
    fn ask_page<R: Runtime>(webview: &webkit2gtk::WebView, app: &AppHandle<R>, page: fn(&AppHandle<R>, bool)) {
        if ASKED.get().is_some() || !PAINTED.get() {
            return;
        }
        let asked = Instant::now();
        ASKED.set(Some(asked));
        let answered = app.clone();
        webview.run_javascript("0", None::<&gio::Cancellable>, move |_| {
            if ASKED.get() != Some(asked) {
                return;
            }
            ASKED.take();
            if HANGS.replace(false) {
                glib::idle_add_local_once(move || page(&answered, PAINTED.get()));
            }
        });
        let app = app.clone();
        glib::timeout_add_local_once(ANSWER, move || {
            if ASKED.get() == Some(asked) {
                HANGS.set(true);
                page(&app, false);
            }
        });
    }

    /// Loads the page again. One that hangs would never do it, so its process ends first, and so does
    /// that of a page that has not painted: nobody asked that one whether it hangs.
    pub fn reload<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
        window.with_webview(|webview| {
            let webview = webview.inner();
            let painted = PAINTED.get();
            if HANGS.get() || !painted {
                webview.terminate_web_process();
            }
            match ADDRESS.with_borrow(Clone::clone).filter(|_| !painted) {
                Some(address) => webview.load_uri(&address),
                None => webview.reload(),
            }
        })
    }

    /// The page has painted: a new one, or the one that was late.
    pub fn page_painted() {
        PAINTED.set(true);
    }

    /// Whether the desktop's title bar stands in for the page's, whatever the preference says.
    pub fn stand_in(on: bool) {
        STAND_IN.set(on);
    }

    fn is_alt(event: &gdk::EventKey) -> bool {
        matches!(
            event.keyval(),
            gdk::keys::constants::Alt_L | gdk::keys::constants::Alt_R
        )
    }

    /// Every shortcut of the menu but Edit's, which the webview answers itself.
    fn bind_shortcuts<R: Runtime>(window: &gtk::ApplicationWindow, app: &AppHandle<R>, run: fn(&AppHandle<R>, &str)) {
        let group = gtk::AccelGroup::new();
        let lines = MENUS
            .iter()
            .filter(|(menu, _)| *menu != EDIT_MENU)
            .flat_map(|(_, lines)| lines.iter())
            .filter(|line| !line.keys.is_empty())
            .map(|line| (line.id, line.keys))
            .chain([(APP_MENU, MENU_KEY)]);
        for (id, keys) in lines {
            let (key, modifiers) = gtk::accelerator_parse(&super::accelerator(keys));
            let app = app.clone();
            group.connect_accel_group(key, modifiers, gtk::AccelFlags::empty(), move |_, _, _, _| {
                run(&app, id);
                true
            });
        }
        window.add_accel_group(&group);
    }

    /// The window's frame now. On the main thread, as everything here is.
    fn frame<R: Runtime>(window: &WebviewWindow<R>) -> Option<Frame> {
        let gtk_window = window.gtk_window().ok()?;
        let state = state(&gtk_window);
        Some(super::frame(
            Shown {
                maximized: state.contains(WindowState::MAXIMIZED),
                tiled: state.contains(WindowState::TILED),
                full_screen: state.contains(WindowState::FULLSCREEN),
                focused: gtk_window.is_active(),
                composited: WidgetExt::screen(&gtk_window).is_some_and(|screen| screen.is_composited()),
                system_title_bar: SYSTEM.get(),
                desktop_frame: SYSTEM.get() && !gtk_window.style_context().has_class(GTK_FRAME),
            },
            &placement(),
        ))
    }

    /// Tells the page its frame when it is another one than the last told.
    fn tell<R: Runtime>(app: &AppHandle<R>) {
        let Some(frame) = app.get_webview_window(MAIN_LABEL).and_then(|window| frame(&window)) else {
            return;
        };
        if TOLD.with_borrow(|told| told.as_ref() != Some(&frame)) {
            let sent = app.emit(WINDOW_FRAME_EVENT, &frame).is_ok();
            TOLD.replace(sent.then_some(frame));
        }
    }

    /// Tells the page its frame whatever was told before: it asks once it listens, and a tiling
    /// window manager had the window's state changed before that.
    pub fn tell_again<R: Runtime>(app: &AppHandle<R>) {
        TOLD.take();
        tell(app);
    }

    pub fn place_buttons<R: Runtime>(app: &AppHandle<R>, placement: Option<Placement>) {
        PLACEMENT.replace(placement);
        tell(app);
    }

    /// Changes between preman's bar and the desktop's without a new page. The window leaves the
    /// screen for it: GTK takes a title bar only from a window that is not realized, and a
    /// compositor decides whose title bar it draws when the window appears.
    pub fn set_system_title_bar<R: Runtime>(window: &WebviewWindow<R>, on: bool) -> tauri::Result<()> {
        let on = on || STAND_IN.get();
        if SYSTEM.replace(on) == on {
            return Ok(());
        }
        let gtk_window = window.gtk_window()?;
        let shown = gtk_window.is_visible();
        // A maximized window stays maximized through this, and has to know what to go back to.
        observe(&gtk_window);
        let pending = GOES_BACK_TO.get().map(|back| back.to);
        let left = pending.or_else(|| BOUNDS.with_borrow(Rested::now));
        if pending.is_some() || state(&gtk_window).intersects(TAKEN) {
            GOES_BACK_TO.set(left.map(|to| Return {
                to,
                since: Instant::now(),
                taken: false,
            }));
        }
        gtk_window.hide();
        gtk_window.unrealize();
        if on {
            gtk_window.set_titlebar(None::<&gtk::Widget>);
        } else {
            gtk_window.set_titlebar(Some(&hidden_title_bar()));
        }
        let (width, height) = left.map_or_else(
            || gtk_window.size(),
            |bounds| (bounds.width as i32, bounds.height as i32),
        );
        gtk_window.resize(width, height);
        if let Some(place) = left.map_or_else(|| OPENS_AT.get(), |bounds| bounds.x.zip(bounds.y)) {
            place_at(&gtk_window, place);
        }
        if shown {
            gtk_window.show();
            gtk_window.present();
        }
        tell(window.app_handle());
        Ok(())
    }

    pub fn double_click<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
        let setting = gtk::Settings::default().and_then(|settings| settings.gtk_titlebar_double_click());
        match super::double_click_kind(setting.as_deref()) {
            DoubleClick::Maximise => crate::window::toggle_maximised(window),
            DoubleClick::Minimise => window.minimize(),
            DoubleClick::Lower => {
                if let Some(surface) = window.gtk_window()?.window() {
                    surface.lower();
                }
                Ok(())
            }
            DoubleClick::WindowMenu => window_menu(window),
            DoubleClick::Nothing => Ok(()),
        }
    }

    /// The desktop's own menu for the window, at the last press. Openbox and other window managers
    /// have none to show for a window that asks, and there preman shows a short one of its own.
    pub fn window_menu<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
        let gtk_window = window.gtk_window()?;
        if let (Some(mut press), Some(surface)) = (PRESS.with_borrow(Clone::clone), gtk_window.window())
            && !surface.show_window_menu(&mut press)
        {
            own_window_menu(window, &gtk_window, &press)?;
        }
        Ok(())
    }

    /// What a line of that menu does to the window.
    type Act<R> = fn(&WebviewWindow<R>) -> tauri::Result<()>;

    fn own_window_menu<R: Runtime>(
        window: &WebviewWindow<R>,
        gtk_window: &gtk::ApplicationWindow,
        press: &gdk::Event,
    ) -> tauri::Result<()> {
        let size = if window.is_maximized()? { "Restore" } else { "Maximize" };
        let lines: [(&str, Act<R>); 3] = [
            ("Minimize", WebviewWindow::minimize),
            (size, crate::window::toggle_maximised),
            ("Close", WebviewWindow::close),
        ];
        let menu = gtk::Menu::new();
        for (label, act) in lines {
            let line = gtk::MenuItem::with_label(label);
            let window = window.clone();
            line.connect_activate(move |_| {
                let _ = act(&window);
            });
            menu.append(&line);
        }
        menu.set_attach_widget(Some(gtk_window));
        // The picked line acts after this signal, so the menu may not go inside it.
        menu.connect_selection_done(|menu| {
            let menu = menu.clone();
            glib::idle_add_local_once(move || menu.detach());
        });
        menu.show_all();
        menu.popup_at_pointer(Some(press));
        Ok(())
    }

    /// Runs one of WebKit's editing commands on what has the focus in the page.
    pub fn edit<R: Runtime>(window: &WebviewWindow<R>, command: &'static str) -> tauri::Result<()> {
        window.with_webview(move |webview| webview.inner().execute_editing_command(command))
    }

    /// Where the user left the window, with the size without the shadow: that is what `inner_size`
    /// takes when the window is made, and what `window.inner_size()` adds the shadow to.
    pub fn bounds<R: Runtime>(window: &WebviewWindow<R>) -> Option<WindowBounds> {
        observe(&window.gtk_window().ok()?);
        let mut bounds = BOUNDS.with_borrow(Rested::now)?;
        if let Some(fit) = FIT.get() {
            (bounds.width, bounds.height) = fit.stored((bounds.width, bounds.height));
        }
        Some(bounds)
    }

    /// Notes how the window is. A minimised one, or one off the screen, is not how it should reopen.
    fn observe(gtk_window: &gtk::ApplicationWindow) {
        let state = state(gtk_window);
        if !gtk_window.is_mapped() || state.contains(WindowState::ICONIFIED) || GOES_BACK.get() {
            return;
        }
        if let Some(back) = GOES_BACK_TO.take() {
            match back.next(state.intersects(TAKEN), Instant::now()) {
                Next::Wait(back) => GOES_BACK_TO.set(Some(back)),
                Next::GoBack(to, still) => {
                    GOES_BACK_TO.set(still);
                    return go_back(gtk_window, to);
                }
                Next::Over => {}
            }
        }
        // GTK's place and not the surface's, which has the shadow around the window in it.
        // On Wayland it is only the shadow's width, which a later X11 session would take for a place.
        let (x, y) = if on_wayland(gtk_window) {
            (0, 0)
        } else {
            gtk_window.position()
        };
        let (width, height) = gtk_window.size();
        let opened = OPENED.get().unwrap_or_else(Instant::now);
        OPENED.set(Some(opened));
        if let Some(fit) = FIT.get()
            && opened.elapsed() < OPENING
        {
            FIT.set(Some(Fit {
                got: (width.into(), height.into()),
                ..fit
            }));
        }
        BOUNDS.with_borrow_mut(|bounds| {
            if state.intersects(TAKEN) {
                bounds.taken(Instant::now());
            } else {
                let free = WindowBounds {
                    x: Some(x.into()),
                    y: Some(y.into()),
                    width: width.into(),
                    height: height.into(),
                };
                bounds.free(free, Instant::now());
            }
        });
    }

    fn go_back(gtk_window: &gtk::ApplicationWindow, to: WindowBounds) {
        GOES_BACK.set(true);
        let gtk_window = gtk_window.clone();
        let since = Instant::now();
        glib::idle_add_local_once(move || ask_for(&gtk_window, to, since));
    }

    /// Asks for the bounds until the window has them, for `OPENING` at most: a request that crosses
    /// the window manager's news of another shadow comes out larger or smaller by that shadow.
    fn ask_for(gtk_window: &gtk::ApplicationWindow, to: WindowBounds, since: Instant) {
        let place = to.x.zip(to.y).filter(|_| !on_wayland(gtk_window));
        let has_them = gtk_window.size() == (to.width as i32, to.height as i32)
            && place.is_none_or(|(x, y)| gtk_window.position() == (x as i32, y as i32));
        let asked = since.elapsed() >= ARRIVAL;
        // A window pulled off the top of the screen is in the user's hand.
        let held = is_held(gtk_window);
        if state(gtk_window).intersects(TAKEN)
            || !gtk_window.is_mapped()
            || (asked && (has_them || held || since.elapsed() >= OPENING))
        {
            GOES_BACK.set(false);
            return observe(gtk_window);
        }
        let (width, height) = (to.width as i32, to.height as i32);
        let shown = gtk_window.size();
        gtk_window.resize(width, height);
        // GTK sends no request for the size it asked for last, and the switch asked for this one.
        // The surface has the shadow around the window in it.
        if !on_wayland(gtk_window)
            && let Some(surface) = gtk_window.window()
        {
            surface.resize(width + surface.width() - shown.0, height + surface.height() - shown.1);
        }
        if let Some(place) = place
            && !held
        {
            place_at(gtk_window, place);
        }
        let gtk_window = gtk_window.clone();
        glib::timeout_add_local_once(ARRIVAL, move || ask_for(&gtk_window, to, since));
    }

    fn is_held(gtk_window: &gtk::ApplicationWindow) -> bool {
        let pointer = gtk_window.display().default_seat().and_then(|seat| seat.pointer());
        gtk_window.window().zip(pointer).is_some_and(|(surface, pointer)| {
            let (_, _, _, held) = surface.device_position(&pointer);
            held.contains(gdk::ModifierType::BUTTON1_MASK)
        })
    }

    fn state(gtk_window: &gtk::ApplicationWindow) -> WindowState {
        let state = gtk_window
            .window()
            .map_or(WindowState::empty(), |surface| surface.state());
        without_stale_tiles(state, on_wayland(gtk_window))
    }

    /// GNOME on X11 goes on naming a window tiled at all four edges after it was maximised under
    /// the desktop's title bar and restored. No X11 window manager tiles a window that way without
    /// maximising it, so there it is a free window. A tiling Wayland desktop does, and is believed.
    fn without_stale_tiles(state: WindowState, wayland: bool) -> WindowState {
        let stale = !wayland && state.contains(ALL_EDGES) && !state.intersects(WHOLE_SCREEN);
        if stale {
            state.difference(ALL_EDGES.union(WindowState::TILED))
        } else {
            state
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn given_every_edge_tiled_when_read_on_x11_then_only_a_window_that_fills_the_screen_is_taken() {
            let all = ALL_EDGES.union(WindowState::TILED);
            let half = all.difference(WindowState::RIGHT_TILED);

            assert!(!without_stale_tiles(all, false).intersects(TAKEN));
            assert!(without_stale_tiles(all, true).intersects(TAKEN));
            assert!(without_stale_tiles(half, false).intersects(TAKEN));
            for whole in [WindowState::MAXIMIZED, WindowState::FULLSCREEN] {
                assert_eq!(without_stale_tiles(all | whole, false), all | whole);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::window::MENUS;

    fn placed(layout: &str) -> (Vec<Button>, Vec<Button>) {
        let Placement { left, right } = Placement::from_gtk(Some(layout));
        (left, right)
    }

    const ALL: [Button; 3] = [Button::Minimize, Button::Maximize, Button::Close];

    #[test]
    fn given_a_desktops_layout_when_read_then_its_sides_and_order_are_kept() {
        assert_eq!(placed("menu:close"), (vec![], vec![Button::Close]));
        assert_eq!(placed("icon:minimize,maximize,close"), (vec![], ALL.to_vec()));
        assert_eq!(
            placed("close,minimize,maximize:"),
            (vec![Button::Close, Button::Minimize, Button::Maximize], vec![])
        );
        assert_eq!(
            placed("close:minimize,maximize"),
            (vec![Button::Close], vec![Button::Minimize, Button::Maximize])
        );
    }

    #[test]
    fn given_names_unknown_or_repeated_when_read_then_each_button_is_drawn_once() {
        assert_eq!(
            placed("close,shade, close :spacer,minimize,close,minimize"),
            (vec![Button::Close], vec![Button::Minimize])
        );
    }

    #[test]
    fn given_no_layout_when_read_then_three_buttons_and_for_a_lone_colon_none() {
        for missing in [None, Some(""), Some("  ")] {
            assert_eq!(Placement::from_gtk(missing).right, ALL.to_vec());
        }
        assert_eq!(placed(":"), (vec![], vec![]));
    }

    #[test]
    fn given_the_windows_state_when_told_then_only_a_free_window_has_round_corners() {
        let free = Shown {
            composited: true,
            focused: true,
            ..Shown::default()
        };
        let placement = Placement::from_gtk(None);
        let corners = |shown| frame(shown, &placement).corners;
        assert_eq!(corners(free), Corners::All);
        let system = Shown {
            system_title_bar: true,
            ..free
        };
        assert_eq!(corners(system), Corners::Bottom);
        assert_eq!(
            corners(Shown {
                desktop_frame: true,
                ..system
            }),
            Corners::None
        );
        for base in [free, system] {
            assert_eq!(
                corners(Shown {
                    maximized: true,
                    ..base
                }),
                Corners::None
            );
            assert_eq!(corners(Shown { tiled: true, ..base }), Corners::None);
            assert_eq!(
                corners(Shown {
                    full_screen: true,
                    ..base
                }),
                Corners::None
            );
            assert_eq!(
                corners(Shown {
                    composited: false,
                    ..base
                }),
                Corners::None
            );
        }
    }

    #[test]
    fn given_full_screen_or_the_desktops_title_bar_when_told_then_the_page_draws_no_buttons() {
        let placement = Placement::from_gtk(Some("close:minimize,maximize"));
        let drawn = |shown| {
            let frame = frame(shown, &placement);
            (frame.left.len(), frame.right.len())
        };
        assert_eq!(drawn(Shown::default()), (1, 2));
        assert_eq!(
            drawn(Shown {
                full_screen: true,
                ..Shown::default()
            }),
            (0, 0)
        );
        assert_eq!(
            drawn(Shown {
                system_title_bar: true,
                ..Shown::default()
            }),
            (0, 0)
        );
    }

    #[test]
    fn given_the_desktops_double_click_when_read_then_an_unknown_one_maximises() {
        assert_eq!(double_click_kind(Some("none")), DoubleClick::Nothing);
        assert_eq!(double_click_kind(Some("minimize")), DoubleClick::Minimise);
        assert_eq!(double_click_kind(Some("lower")), DoubleClick::Lower);
        assert_eq!(double_click_kind(Some("menu")), DoubleClick::WindowMenu);
        for other in [None, Some("toggle-maximize"), Some("toggle-maximize-vertically")] {
            assert_eq!(double_click_kind(other), DoubleClick::Maximise);
        }
    }

    #[test]
    fn given_a_shortcut_as_shown_when_bound_then_gtk_reads_it() {
        assert_eq!(accelerator("Ctrl+Shift+O"), "<Control><Shift>O");
        assert_eq!(accelerator("Ctrl+Alt+W"), "<Control><Alt>W");
        assert_eq!(accelerator("Ctrl+,"), "<Control>comma");
        assert_eq!(accelerator("Ctrl+-"), "<Control>minus");
        assert_eq!(accelerator("F11"), "F11");
        for line in MENUS.iter().flat_map(|(_, lines)| lines.iter()) {
            let bound = accelerator(line.keys);
            let key = bound.rsplit('>').next().unwrap_or_default();
            assert!(key.chars().all(|letter| letter.is_ascii_alphanumeric()), "{bound}");
        }
    }

    #[test]
    fn given_alt_when_released_then_only_a_press_of_its_own_counts() {
        let mut alt = AltTap::default();
        alt.pressed(true);
        assert!(alt.released(true));
        assert!(!alt.released(true), "one press opens once");
        alt.pressed(true);
        alt.pressed(false);
        assert!(!alt.released(true), "Alt+F4 is not Alt");
        alt.pressed(true);
        assert!(!alt.released(false));
    }

    #[test]
    fn given_a_size_told_before_the_window_is_maximised_when_asked_then_the_users_own_is_given() {
        let start = Instant::now();
        let after = |millis| start + Duration::from_millis(millis);
        let mut window = Rested::NONE;
        window.free((1200, 800), start);
        window.free((1920, 1080), after(5000));
        window.taken(after(5010));
        assert_eq!(window.now(), Some((1200, 800)));
        // Free again: X11 has the maximised size for a moment more.
        window.free((1920, 1080), after(9000));
        window.free((1200, 800), after(9010));
        window.taken(after(9020));
        assert_eq!(window.now(), Some((1200, 800)));
    }

    #[test]
    fn given_a_window_the_user_resized_when_asked_then_the_last_size_is_given() {
        let start = Instant::now();
        let mut window = Rested::NONE;
        assert_eq!(window.now(), None);
        window.free((1200, 800), start);
        window.free((1100, 700), start + Duration::from_millis(50));
        assert_eq!(window.now(), Some((1100, 700)));
        window.free((1100, 700), start + Duration::from_millis(400));
        window.taken(start + Duration::from_millis(410));
        assert_eq!(window.now(), Some((1100, 700)));
    }

    #[test]
    fn given_a_window_never_free_when_asked_then_there_is_nothing_to_store() {
        let start = Instant::now();
        let mut window = Rested::NONE;
        window.free((1920, 1080), start);
        window.taken(start + Duration::from_millis(20));
        assert_eq!(window.now(), None);
    }

    const LAPTOP: Area = Area {
        x: 0.0,
        y: 0.0,
        width: 1280.0,
        height: 1024.0,
    };
    const DESK: Area = Area {
        x: 1280.0,
        y: 0.0,
        width: 2560.0,
        height: 1440.0,
    };

    #[test]
    fn given_two_monitors_when_a_window_is_opened_then_the_one_it_was_on_limits_it() {
        let both = [LAPTOP, DESK];
        let large = (2200.0, 1200.0);
        assert_eq!(monitor_of(Some((1400.0, 100.0)), large, &both, None), Some(DESK));
        assert_eq!(monitor_of(Some((1200.0, 100.0)), large, &both, None), Some(DESK));
        assert_eq!(
            monitor_of(Some((100.0, 100.0)), (900.0, 600.0), &both, None),
            Some(LAPTOP)
        );
        assert_eq!(monitor_of(None, large, &both, None), Some(DESK));
        assert_eq!(monitor_of(Some((9000.0, 100.0)), large, &both, None), Some(DESK));
        assert_eq!(monitor_of(Some((1400.0, 100.0)), large, &[LAPTOP], None), Some(LAPTOP));
        assert_eq!(monitor_of(None, large, &[], None), None);
    }

    #[test]
    fn given_a_screen_split_by_xrandr_when_a_window_was_on_the_part_gdk_leaves_out_then_nothing_limits_it() {
        let split = Some(Area {
            x: 0.0,
            y: 0.0,
            width: 3840.0,
            height: 1440.0,
        });
        let large = (2200.0, 1200.0);
        assert_eq!(monitor_of(Some((1400.0, 60.0)), large, &[LAPTOP], split), None);
        assert_eq!(
            monitor_of(Some((100.0, 100.0)), (900.0, 600.0), &[LAPTOP], split),
            Some(LAPTOP)
        );
        // The screen shrinks when the monitor is unplugged.
        assert_eq!(
            monitor_of(Some((1400.0, 60.0)), large, &[LAPTOP], Some(LAPTOP)),
            Some(LAPTOP)
        );
    }

    #[test]
    fn given_a_size_made_smaller_to_open_when_stored_then_only_the_users_own_change_counts() {
        let (asked, got) = ((2200.0, 1200.0), (1280.0, 1024.0));
        let fit = Fit::of(asked, got).expect("the sizes differ");
        assert_eq!(fit.stored(got), asked);
        assert_eq!(fit.stored((1000.0, 700.0)), (1000.0, 700.0));
        assert_eq!(Fit::of(got, got), None);
    }

    #[test]
    fn given_a_stored_size_when_opened_then_it_is_kept_inside_the_minimum_and_the_screen() {
        let least = (900.0, 560.0);
        let screen = Some((1920.0, 1080.0));
        assert_eq!(fitted_size((1200.0, 800.0), least, screen), (1200.0, 800.0));
        assert_eq!(fitted_size((2064.0, 1378.0), least, screen), (1920.0, 1080.0));
        assert_eq!(fitted_size((400.0, 300.0), least, screen), least);
        assert_eq!(
            fitted_size((1200.0, 800.0), least, Some((800.0, 600.0))),
            (900.0, 600.0)
        );
        assert_eq!(fitted_size((3000.0, 800.0), least, None), (3000.0, 800.0));
    }

    #[test]
    fn given_a_title_bar_changed_while_maximised_when_the_window_is_free_again_then_it_goes_back() {
        let since = Instant::now();
        let back = Return {
            to: 7,
            since,
            taken: false,
        };
        // X11 shows the window free at first, and maximised right after.
        assert_eq!(back.next(false, since), Next::Wait(back));
        let maximised = Return { taken: true, ..back };
        assert_eq!(back.next(true, since), Next::Wait(maximised));
        assert_eq!(maximised.next(false, since + OPENING * 9), Next::GoBack(7, None));
    }

    #[test]
    fn given_a_window_named_free_for_a_moment_when_it_is_restored_later_then_it_still_goes_back() {
        let since = Instant::now();
        let maximised = Return {
            to: 7,
            since,
            taken: true,
        };
        let Next::GoBack(7, Some(still)) = maximised.next(false, since) else {
            panic!("an early free state keeps where to go back to");
        };
        let Next::Wait(again) = still.next(true, since) else {
            panic!("the window is maximised after all");
        };
        assert_eq!(again.next(false, since + OPENING * 9), Next::GoBack(7, None));
    }

    #[test]
    fn given_a_title_bar_changed_while_tiled_when_the_window_came_back_free_then_nothing_moves_it_later() {
        let since = Instant::now();
        let back = Return {
            to: 7,
            since,
            taken: false,
        };
        assert_eq!(back.next(false, since + OPENING), Next::Over);
    }
}
