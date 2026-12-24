//! Whether the system is in light or dark mode, read and watched (record 140).
//!
//! preman never sets a mode of its own on the window: Tauri's `set_theme` would make macOS answer
//! with preman's choice instead of the system's. So nothing here can feed back, and a mode that
//! is already known repaints nothing.

use std::sync::Mutex;

use appearance::preferences::Preferences;
use appearance::system_mode::SystemMode;
use tauri::{AppHandle, Emitter, Manager, Runtime, State, WebviewWindow, WindowEvent};

use crate::diagnostics::Level;
use crate::{Shell, lock, window};

/// The portal the tests answer from, shared with the end-to-end spec's.
#[cfg(all(test, target_os = "linux"))]
#[path = "../examples/fake_portal/serve.rs"]
mod fake;

/// The mode the system changed to (`SystemMode`).
const SYSTEM_MODE_EVENT: &str = "system-mode";

/// The last mode read, for the window, its title bar and the page.
#[derive(Default)]
pub struct Known {
    mode: Mutex<SystemMode>,
    /// A spec names the mode itself, and what this machine is in no longer counts.
    #[cfg(feature = "e2e")]
    held: std::sync::atomic::AtomicBool,
}

impl Known {
    pub fn mode(&self) -> SystemMode {
        *lock(&self.mode)
    }

    /// These preferences in the theme to paint now.
    pub fn painted(&self, preferences: &Preferences) -> Preferences {
        preferences.painted(self.mode())
    }
}

/// The mode to change to after a read, or `None` for one that changes nothing. A read that failed
/// keeps the mode known before it, so a service that stops does not flip the app.
fn settle(known: SystemMode, read: SystemMode) -> Option<SystemMode> {
    (read != known && read != SystemMode::Unreadable).then_some(read)
}

/// Takes a mode the system reported: repaints the window's own surfaces and tells the page.
fn seen<R: Runtime>(app: &AppHandle<R>, read: SystemMode) {
    let known = app.state::<Known>();
    #[cfg(feature = "e2e")]
    if known.held.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let mode = {
        let mut current = lock(&known.mode);
        let Some(mode) = settle(*current, read) else {
            return;
        };
        *current = mode;
        mode
    };
    announce(app, mode);
}

fn announce<R: Runtime>(app: &AppHandle<R>, mode: SystemMode) {
    let shell = app.state::<Shell>();
    let preferences = shell.store.preferences();
    if preferences.follow_system
        && let Err(error) = window::apply_chrome(app, &preferences.painted(mode))
    {
        shell.note(
            Level::Warn,
            &format!("the window could not follow the system's mode: {error}"),
        );
    }
    let _ = app.emit(SYSTEM_MODE_EVENT, mode);
}

/// The page asks after it listens, so a mode read while it loaded is not missed.
#[tauri::command]
pub fn system_mode(known: State<'_, Known>) -> SystemMode {
    known.mode()
}

/// Puts the app in a mode as if the system had said so, the unreadable one included.
#[cfg(feature = "e2e")]
#[tauri::command]
pub fn e2e_system_mode(app: AppHandle, known: State<'_, Known>, mode: SystemMode) {
    known.held.store(true, std::sync::atomic::Ordering::SeqCst);
    *lock(&known.mode) = mode;
    announce(&app, mode);
}

/// Reads the mode before the window exists, where that is possible, so its first frame is right.
#[cfg_attr(
    not(target_os = "linux"),
    expect(unused_variables, reason = "the window is what knows")
)]
pub fn before_window<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "linux")]
    portal::start(app);
}

/// Reads the mode from the new window, which the page has yet to show. Once is enough: tao keeps
/// the answer and renews it only as it sends `ThemeChanged`, so a later read says nothing new.
#[cfg_attr(
    target_os = "linux",
    expect(unused_variables, reason = "the portal knows, not the window")
)]
pub fn from_window<R: Runtime>(window: &WebviewWindow<R>) {
    #[cfg(not(target_os = "linux"))]
    if let Ok(theme) = window.theme() {
        seen(window.app_handle(), mode_of(theme));
    }
}

/// The window's news of the mode: on macOS and Windows that it changed, on Linux that it has the
/// focus, when the portal is asked again for a change it did not announce.
pub fn on_window_event<R: Runtime>(app: &AppHandle<R>, event: &WindowEvent) {
    match event {
        // Not on Linux, where it says light for a desktop that states nothing and for one that did
        // not answer.
        #[cfg(not(target_os = "linux"))]
        WindowEvent::ThemeChanged(theme) => seen(app, mode_of(*theme)),
        #[cfg(target_os = "linux")]
        WindowEvent::Focused(true) => portal::ask(app),
        _ => {}
    }
}

#[cfg(not(target_os = "linux"))]
fn mode_of(theme: tauri::Theme) -> SystemMode {
    match theme {
        tauri::Theme::Dark => SystemMode::Dark,
        _ => SystemMode::Light,
    }
}

/// The desktop portal's `color-scheme`, asked over D-Bus and not through tao, which answers light
/// for no preference and for no answer alike.
#[cfg(target_os = "linux")]
mod portal {
    use std::cell::{Cell, OnceCell};
    use std::rc::Rc;

    use appearance::system_mode::SystemMode;
    use gtk::gio::prelude::*;
    use gtk::gio::{BusType, Cancellable, DBusCallFlags, DBusConnection, DBusSignalFlags};
    use gtk::glib::{Error, Variant, VariantTy};
    use tauri::{AppHandle, Runtime};

    use crate::linux_window::{Placement, place_buttons};

    const NAME: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const SETTINGS: &str = "org.freedesktop.portal.Settings";
    const NAMESPACE: &str = "org.freedesktop.appearance";
    const KEY: &str = "color-scheme";
    /// The window buttons of each side, in order. New enough that most portals do not know it.
    const PLACEMENT_KEY: &str = "button-placement";
    const READ: &str = "ReadOne";
    /// The same question to a portal older than version 2, which wraps the answer once more.
    const OLD_READ: &str = "Read";
    /// What that portal says to `READ`. gio's binding has no code for it, only this name in the text.
    const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
    const CHANGED: &str = "SettingChanged";
    const PREFER_DARK: u32 = 1;
    const PREFER_LIGHT: u32 = 2;
    /// How long the window waits for the portal. A slower answer repaints it.
    const FIRST_READ_MS: i32 = 200;
    /// D-Bus's own patience, for a portal that is still starting.
    const DEFAULT_TIMEOUT: i32 = -1;

    thread_local! {
        /// The session bus, kept because the subscription ends with it. `None` when there is none.
        static BUS: OnceCell<Option<DBusConnection>> = const { OnceCell::new() };
    }

    fn unwrapped(value: &Variant) -> Variant {
        let mut value = value.clone();
        // Not `as_variant`, which makes GLib log a critical for the number inside.
        while value.is_type(VariantTy::VARIANT) {
            value = value.child_value(0);
        }
        value
    }

    fn placement_of(value: &Variant) -> Option<Placement> {
        let (left, right) = unwrapped(value).get::<(Vec<String>, Vec<String>)>()?;
        Some(Placement::of(
            left.iter().map(String::as_str),
            right.iter().map(String::as_str),
        ))
    }

    fn mode_of(value: &Variant) -> SystemMode {
        match unwrapped(value).get::<u32>() {
            Some(PREFER_DARK) => SystemMode::Dark,
            Some(PREFER_LIGHT) => SystemMode::Light,
            Some(_) => SystemMode::NoPreference,
            None => SystemMode::Unreadable,
        }
    }

    fn answered(reply: Result<Variant, Error>) -> SystemMode {
        match reply {
            Ok(reply) if reply.n_children() > 0 => mode_of(&reply.child_value(0)),
            _ => SystemMode::Unreadable,
        }
    }

    fn is_old(reply: &Result<Variant, Error>) -> bool {
        matches!(reply, Err(error) if error.message().contains(UNKNOWN_METHOD))
    }

    fn question(key: &str) -> Variant {
        (NAMESPACE, key).to_variant()
    }

    pub(super) fn read(bus: &DBusConnection, timeout_ms: i32) -> SystemMode {
        let read = |method| {
            bus.call_sync(
                Some(NAME),
                PATH,
                SETTINGS,
                method,
                Some(&question(KEY)),
                None::<&VariantTy>,
                DBusCallFlags::NONE,
                timeout_ms,
                Cancellable::NONE,
            )
        };
        let reply = read(READ);
        answered(if is_old(&reply) { read(OLD_READ) } else { reply })
    }

    fn call(bus: &DBusConnection, method: &str, key: &str, then: impl FnOnce(Result<Variant, Error>) + 'static) {
        bus.call(
            Some(NAME),
            PATH,
            SETTINGS,
            method,
            Some(&question(key)),
            None::<&VariantTy>,
            DBusCallFlags::NONE,
            DEFAULT_TIMEOUT,
            Cancellable::NONE,
            then,
        );
    }

    /// `call` in the method this portal has.
    fn look_up(bus: &DBusConnection, key: &'static str, then: impl FnOnce(Result<Variant, Error>) + 'static) {
        let again = bus.clone();
        call(bus, READ, key, move |reply| {
            if is_old(&reply) {
                call(&again, OLD_READ, key, then);
            } else {
                then(reply);
            }
        });
    }

    pub(super) fn watch(bus: &DBusConnection, key: &'static str, seen: impl Fn(&Variant) + 'static) {
        bus.signal_subscribe(
            Some(NAME),
            Some(SETTINGS),
            Some(CHANGED),
            Some(PATH),
            Some(NAMESPACE),
            DBusSignalFlags::NONE,
            move |_, _, _, _, _, change| {
                if change.n_children() > 2 && change.child_value(1).str() == Some(key) {
                    seen(&change.child_value(2));
                }
            },
        );
    }

    /// The setting as it stands and each change after it. An answer that comes after a change was
    /// told is older than it, and is dropped.
    fn follow(bus: &DBusConnection, key: &'static str, seen: impl Fn(&Variant) + 'static) {
        let seen = Rc::new(seen);
        let changed = Rc::new(Cell::new(false));
        let (told, later) = (seen.clone(), changed.clone());
        watch(bus, key, move |value| {
            later.set(true);
            told(value);
        });
        look_up(bus, key, move |reply| {
            if let Ok(reply) = reply
                && reply.n_children() > 0
                && !changed.get()
            {
                seen(&reply.child_value(0));
            }
        });
    }

    fn bus() -> Option<DBusConnection> {
        BUS.with(|bus| bus.get().cloned().flatten())
    }

    /// The first read and the watch, once for the process. On the main thread, whose loop
    /// delivers the signal.
    pub fn start<R: Runtime>(app: &AppHandle<R>) {
        let fresh = BUS.with(|bus| {
            let fresh = bus.get().is_none();
            bus.get_or_init(|| gtk::gio::bus_get_sync(BusType::Session, Cancellable::NONE).ok());
            fresh
        });
        let Some(bus) = bus().filter(|_| fresh) else {
            return;
        };
        let handle = app.clone();
        watch(&bus, KEY, move |value| super::seen(&handle, mode_of(value)));
        place(app, &bus);
        match read(&bus, FIRST_READ_MS) {
            SystemMode::Unreadable => ask(app),
            mode => super::seen(app, mode),
        }
    }

    /// The window's buttons, without waiting: GTK's own setting stands until the portal has one.
    fn place<R: Runtime>(app: &AppHandle<R>, bus: &DBusConnection) {
        let handle = app.clone();
        follow(bus, PLACEMENT_KEY, move |value| {
            place_buttons(&handle, placement_of(value));
        });
    }

    /// Asks again without waiting.
    pub fn ask<R: Runtime>(app: &AppHandle<R>) {
        let Some(bus) = bus() else {
            return;
        };
        let app = app.clone();
        look_up(&bus, KEY, move |reply| super::seen(&app, answered(reply)));
    }

    #[cfg(test)]
    mod tests {
        use std::cell::RefCell;
        use std::error::Error as StdError;
        use std::fs;
        use std::io::{self, BufRead, BufReader};
        use std::process::{Child, Command, Stdio};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, mpsc};
        use std::thread;
        use std::time::{Duration, Instant};

        use gtk::glib::{LogLevels, MainContext, log_remove_handler, log_set_handler};

        use super::super::fake;
        use super::*;

        type Outcome = Result<(), Box<dyn StdError>>;

        /// No service directories, so nothing on this machine is started to answer.
        const BUS_CONFIG: &str = r#"<busconfig>
            <type>session</type>
            <listen>unix:tmpdir=/tmp</listen>
            <policy context="default">
              <allow send_destination="*" eavesdrop="true"/>
              <allow eavesdrop="true"/>
              <allow own="*"/>
            </policy>
          </busconfig>"#;
        const PATIENCE_MS: i32 = 5_000;
        const PATIENCE: Duration = Duration::from_secs(5);
        const SHORT_MS: i32 = 100;

        /// A session bus of the test's own, gone with it.
        struct Bus {
            daemon: Child,
            address: String,
        }

        impl Bus {
            fn start() -> Result<Self, Box<dyn StdError>> {
                let dir = tempfile::tempdir()?;
                let config = dir.path().join("bus.conf");
                fs::write(&config, BUS_CONFIG)?;
                let mut daemon = Command::new("dbus-daemon")
                    .arg(format!("--config-file={}", config.display()))
                    .args(["--nofork", "--print-address"])
                    .stdout(Stdio::piped())
                    .spawn()?;
                let mut address = String::new();
                let output = daemon
                    .stdout
                    .take()
                    .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
                BufReader::new(output).read_line(&mut address)?;
                Ok(Self {
                    daemon,
                    address: address.trim().to_owned(),
                })
            }

            fn connect(&self) -> Result<DBusConnection, Error> {
                fake::connect(&self.address)
            }

            /// A portal that knows `method` alone and answers it with `answer`, or never.
            fn portal(
                &self,
                method: &'static str,
                answer: Option<Variant>,
            ) -> Result<DBusConnection, Box<dyn StdError>> {
                let address = self.address.clone();
                let (ready, started) = mpsc::channel();
                thread::spawn(move || {
                    let context = MainContext::new();
                    context.with_thread_default(|| {
                        let _ = ready.send(fake::serve(&address, method, &[fake::COLOR_SCHEME], move |_| {
                            answer.clone()
                        }));
                        loop {
                            context.iteration(true);
                        }
                    })
                });
                Ok(started.recv_timeout(PATIENCE)??)
            }
        }

        impl Drop for Bus {
            fn drop(&mut self) {
                let _ = self.daemon.kill();
                let _ = self.daemon.wait();
            }
        }

        #[test]
        fn given_an_answer_however_wrapped_when_its_mode_is_read_then_glib_has_nothing_to_say() {
            let complaints = Arc::new(AtomicUsize::new(0));
            let counted = complaints.clone();
            let handler = log_set_handler(Some("GLib"), LogLevels::all(), false, false, move |_, _, message| {
                eprintln!("GLib: {message}");
                counted.fetch_add(1, Ordering::SeqCst);
            });
            let bare = PREFER_DARK.to_variant();
            for answer in [bare.clone(), bare.to_variant(), bare.to_variant().to_variant()] {
                assert_eq!(mode_of(&answer), SystemMode::Dark, "{answer}");
            }
            assert_eq!(mode_of(&"dark".to_variant().to_variant()), SystemMode::Unreadable);
            log_remove_handler(Some("GLib"), handler);
            assert_eq!(complaints.load(Ordering::SeqCst), 0);
        }

        #[test]
        fn given_a_portal_when_read_then_each_answer_is_its_mode() -> Outcome {
            for (answer, mode) in [
                (0_u32, SystemMode::NoPreference),
                (1, SystemMode::Dark),
                (2, SystemMode::Light),
                (7, SystemMode::NoPreference),
            ] {
                let bus = Bus::start()?;
                let _portal = bus.portal(READ, Some(answer.to_variant()))?;
                assert_eq!(read(&bus.connect()?, PATIENCE_MS), mode, "{answer}");
            }
            Ok(())
        }

        #[test]
        fn given_a_portal_from_before_version_2_when_read_then_its_wrapped_answer_is_the_mode() -> Outcome {
            let bus = Bus::start()?;
            let _portal = bus.portal(OLD_READ, Some(PREFER_DARK.to_variant().to_variant()))?;
            assert_eq!(read(&bus.connect()?, PATIENCE_MS), SystemMode::Dark);
            Ok(())
        }

        #[test]
        fn given_the_portals_button_placement_when_read_then_each_side_keeps_its_order() {
            let sides = (vec!["close"], vec!["minimize", "shade", "maximize"]).to_variant();
            let expected = Placement::of(["close"], ["minimize", "maximize"]);
            assert_eq!(placement_of(&sides), Some(expected.clone()));
            assert_eq!(placement_of(&sides.to_variant().to_variant()), Some(expected));
            assert_eq!(placement_of(&PREFER_DARK.to_variant()), None);
        }

        #[test]
        fn given_no_portal_or_a_silent_one_when_read_then_the_mode_is_unreadable() -> Outcome {
            let bus = Bus::start()?;
            assert_eq!(read(&bus.connect()?, PATIENCE_MS), SystemMode::Unreadable);
            let _portal = bus.portal(READ, None)?;
            assert_eq!(read(&bus.connect()?, SHORT_MS), SystemMode::Unreadable);
            Ok(())
        }

        #[test]
        fn given_the_setting_changes_when_watched_then_only_the_mode_is_told() -> Outcome {
            let bus = Bus::start()?;
            let portal = bus.portal(READ, Some(PREFER_LIGHT.to_variant()))?;
            let context = MainContext::new();
            let told = context.with_thread_default(|| -> Result<Vec<SystemMode>, Box<dyn StdError>> {
                let client = bus.connect()?;
                let seen = Rc::new(RefCell::new(Vec::new()));
                let into = seen.clone();
                watch(&client, KEY, move |value| into.borrow_mut().push(mode_of(value)));
                let deadline = Instant::now() + PATIENCE;
                while seen.borrow().is_empty() && Instant::now() < deadline {
                    for (key, value) in [("contrast", PREFER_LIGHT), (KEY, PREFER_DARK)] {
                        fake::announce(&portal, key, value)?;
                    }
                    thread::sleep(Duration::from_millis(20));
                    while context.iteration(false) {}
                }
                Ok(seen.take())
            })??;
            assert!(!told.is_empty(), "the change never arrived");
            assert!(told.iter().all(|mode| *mode == SystemMode::Dark), "{told:?}");
            Ok(())
        }

        /// Runs the portal's loop and the client's by turns, so the test says which comes first.
        fn turns(portal: &MainContext, client: &MainContext, done: impl Fn() -> bool) {
            let deadline = Instant::now() + PATIENCE;
            while !done() && Instant::now() < deadline {
                while portal.iteration(false) {}
                while client.iteration(false) {}
                thread::sleep(Duration::from_millis(5));
            }
        }

        #[test]
        fn given_a_change_told_before_the_first_answer_when_followed_then_the_older_answer_is_dropped() -> Outcome {
            let bus = Bus::start()?;
            let (there, here) = (MainContext::new(), MainContext::new());
            let portal = there.with_thread_default(|| {
                fake::serve(&bus.address, READ, &[fake::COLOR_SCHEME], |_| {
                    Some(PREFER_LIGHT.to_variant())
                })
            })??;
            let told = here.with_thread_default(|| -> Result<Vec<SystemMode>, Box<dyn StdError>> {
                let client = bus.connect()?;
                let seen = Rc::new(RefCell::new(Vec::new()));
                let into = seen.clone();
                follow(&client, KEY, move |value| into.borrow_mut().push(mode_of(value)));
                // Until the client's subscription is in place the change is lost, so wait for the bus's word on something else.
                client.call_sync(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "GetId",
                    None,
                    None::<&VariantTy>,
                    DBusCallFlags::NONE,
                    PATIENCE_MS,
                    Cancellable::NONE,
                )?;
                fake::announce(&portal, KEY, PREFER_DARK)?;
                let answered = Rc::new(Cell::new(false));
                let done = answered.clone();
                look_up(&client, KEY, move |_| done.set(true));
                turns(&there, &here, || answered.get());
                assert!(answered.get(), "the portal never answered");
                Ok(seen.take())
            })??;
            assert_eq!(told, [SystemMode::Dark]);
            Ok(())
        }

        #[test]
        fn given_no_change_when_followed_then_the_first_answer_is_told() -> Outcome {
            let bus = Bus::start()?;
            let _portal = bus.portal(READ, Some(PREFER_LIGHT.to_variant()))?;
            let here = MainContext::new();
            let told = here.with_thread_default(|| -> Result<Vec<SystemMode>, Box<dyn StdError>> {
                let client = bus.connect()?;
                let seen = Rc::new(RefCell::new(Vec::new()));
                let into = seen.clone();
                follow(&client, KEY, move |value| into.borrow_mut().push(mode_of(value)));
                turns(&here, &here, || !seen.borrow().is_empty());
                Ok(seen.take())
            })??;
            assert_eq!(told, [SystemMode::Light]);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_the_mode_already_known_when_read_again_then_nothing_is_painted_or_told() {
        for mode in SystemMode::ALL {
            assert_eq!(settle(mode, mode), None);
        }
    }

    #[test]
    fn given_a_change_while_running_when_read_then_it_is_taken_both_ways() {
        assert_eq!(settle(SystemMode::Light, SystemMode::Dark), Some(SystemMode::Dark));
        assert_eq!(settle(SystemMode::Dark, SystemMode::Light), Some(SystemMode::Light));
        assert_eq!(
            settle(SystemMode::Dark, SystemMode::NoPreference),
            Some(SystemMode::NoPreference)
        );
        assert_eq!(settle(SystemMode::Unreadable, SystemMode::Dark), Some(SystemMode::Dark));
    }

    #[test]
    fn given_a_mode_was_read_when_the_system_stops_answering_then_it_is_kept() {
        assert_eq!(settle(SystemMode::Dark, SystemMode::Unreadable), None);
        assert_eq!(settle(SystemMode::Light, SystemMode::Unreadable), None);
    }
}
