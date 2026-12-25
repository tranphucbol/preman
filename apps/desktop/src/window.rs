//! The one window, and what the page finds on `window` before its first script runs.

use appearance::apply::preference_declarations;
use appearance::color::rgb;
use appearance::preferences::Preferences;
use appearance::system_mode::SystemMode;
use protocol::session::Layout;
use protocol::window::Frame;
use serde::Serialize;
use tauri::window::Color;
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

#[cfg(target_os = "linux")]
use crate::linux_window;
use crate::store::WindowBounds;

pub const MAIN_LABEL: &str = "main";
pub const TITLE: &str = "preman";
/// `main.ts`'s floor; the first-launch size is the store's default bounds.
const MIN_WIDTH: f64 = 900.0;
const MIN_HEIGHT: f64 = 560.0;
/// The content size the app tests pin, as `test/app/harness.ts` does for Electron, so a layout
/// assertion never depends on the screen it runs on: the first-launch size of a throwaway profile.
#[cfg(feature = "e2e")]
const E2E_SIZE: (f64, f64) = (1200.0, 800.0);
/// The frontend half of the WebDriver plugin (`tests/e2e/vite.plugin.config.ts` writes it). Only an
/// `e2e` build has it, so the page itself never imports test code.
#[cfg(feature = "e2e")]
const E2E_PLUGIN_SCRIPT: &str = include_str!("../e2e/generated/wdio-plugin.js");
/// Writes down every canvas the page is painted on, from before its first script, so a spec can say
/// that a wrong theme was never on it.
#[cfg(feature = "e2e")]
const E2E_CANVASES_SCRIPT: &str = include_str!("../e2e/canvases.js");
/// How far the traffic lights sit from the window's left edge, and how tall they are: the bar is
/// what centres them vertically.
#[cfg(any(target_os = "macos", test))]
pub const TRAFFIC_LIGHT_INSET_PX: f64 = 12.0;
#[cfg(any(target_os = "macos", test))]
pub const TRAFFIC_LIGHT_HEIGHT_PX: f64 = 12.0;
/// The room the traffic lights take at the start of the title bar; constant across densities.
pub const TITLE_BAR_GUTTER_PX: f64 = 76.0;
const OPAQUE: u8 = 255;

/// The `window.__PREMAN_BOOT__` the page reads (`apps/web/src/bridge.rs`'s `Boot`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Boot<'a> {
    preferences: &'a Preferences,
    system_mode: SystemMode,
    title_bar_gutter: f64,
    layout: &'a Layout,
    /// The bar the page draws around its own controls, on Linux alone.
    frame: Option<Frame>,
}

/// Where the traffic lights go for a bar of this height: `main.ts`'s `trafficLightPosition`.
#[cfg(any(target_os = "macos", test))]
pub fn traffic_light_position(bar_height_px: f64) -> (f64, f64) {
    (
        TRAFFIC_LIGHT_INSET_PX,
        ((bar_height_px - TRAFFIC_LIGHT_HEIGHT_PX) / 2.0).round(),
    )
}

pub fn background(preferences: &Preferences) -> Color {
    let colour = rgb(&preferences.window_background());
    // Channels out of `rgb` are whole numbers in 0..=255 by construction.
    Color(colour.r as u8, colour.g as u8, colour.b as u8, OPAQUE)
}

fn gutter() -> f64 {
    if cfg!(target_os = "macos") {
        TITLE_BAR_GUTTER_PX
    } else {
        0.0
    }
}

/// Runs before any script of the page: the stored preferences for the page to start from, and
/// every custom property already written, so the first frame the webview paints is the chosen
/// theme rather than `app.css`'s literals corrected once the wasm has loaded. ADR-022's synchronous
/// preload read, in the shape a webview offers it.
pub fn boot_script(
    preferences: &Preferences,
    system_mode: SystemMode,
    layout: &Layout,
    frame: Option<Frame>,
) -> String {
    let painted = preferences.painted(system_mode);
    let boot = Boot {
        preferences,
        system_mode,
        title_bar_gutter: gutter(),
        layout,
        frame,
    };
    let declarations: Vec<(String, Option<String>)> = preference_declarations(painted.theme(), &painted.appearance())
        .into_iter()
        .map(|declaration| (declaration.name, declaration.value))
        .collect();
    let boot = serde_json::to_string(&boot).unwrap_or_else(|_| "{}".to_owned());
    let declarations = serde_json::to_string(&declarations).unwrap_or_else(|_| "[]".to_owned());
    format!(
        "window.__PREMAN_BOOT__ = {boot};\n\
         (function () {{\n\
           var apply = function () {{\n\
             var style = document.documentElement.style;\n\
             {declarations}.forEach(function (d) {{ d[1] === null ? style.removeProperty(d[0]) : style.setProperty(d[0], d[1]); }});\n\
           }};\n\
           if (document.documentElement) apply(); else document.addEventListener('readystatechange', apply, {{ once: true }});\n\
           var report = function (message) {{\n\
             var tauri = window.__TAURI__;\n\
             if (tauri) tauri.core.invoke('page_error', {{ message: String(message) }});\n\
           }};\n\
           window.addEventListener('error', function (e) {{ report(e.message + ' at ' + e.filename + ':' + e.lineno); }});\n\
           window.addEventListener('unhandledrejection', function (e) {{ report(e.reason && e.reason.stack || e.reason); }});\n\
           var error = console.error;\n\
           console.error = function () {{ report(Array.prototype.join.call(arguments, ' ')); error.apply(console, arguments); }};\n\
         }})();\n"
    )
}

/// The window where it was last closed (`createWindow`): the stored size, and the stored place
/// when there is one.
pub fn create<R: Runtime>(
    app: &AppHandle<R>,
    preferences: &Preferences,
    system_mode: SystemMode,
    layout: &Layout,
    bounds: WindowBounds,
) -> tauri::Result<WebviewWindow<R>> {
    let painted = preferences.painted(system_mode);
    let (width, height, frame) = (bounds.width, bounds.height, None);
    #[cfg(target_os = "linux")]
    let system_title_bar = linux_window::wants_system_title_bar(preferences.system_title_bar);
    #[cfg(target_os = "linux")]
    let ((width, height), frame) = (
        linux_window::opening_size(bounds.x.zip(bounds.y), (width, height), (MIN_WIDTH, MIN_HEIGHT)),
        frame.or_else(|| Some(linux_window::first_frame(system_title_bar))),
    );
    let builder = WebviewWindowBuilder::new(app, MAIN_LABEL, WebviewUrl::default())
        .title(TITLE)
        .inner_size(width, height)
        // Shown once the page has painted (`page_ready`), as Electron's `ready-to-show`.
        .visible(false)
        .initialization_script(boot_script(preferences, system_mode, layout, frame));
    #[cfg(not(target_os = "linux"))]
    let builder = builder
        .min_inner_size(MIN_WIDTH, MIN_HEIGHT)
        .background_color(background(&painted));
    // The page rounds the corners, and what is outside them has to show through.
    #[cfg(target_os = "linux")]
    let builder = builder.transparent(true);
    let builder = match (bounds.x, bounds.y) {
        (Some(x), Some(y)) => builder.position(x, y),
        _ => builder,
    };
    #[cfg(feature = "e2e")]
    let builder = match bounds.x {
        None => builder.inner_size(E2E_SIZE.0, E2E_SIZE.1),
        Some(_) => builder,
    }
    .initialization_script(E2E_CANVASES_SCRIPT)
    .initialization_script(E2E_PLUGIN_SCRIPT);
    // No `traffic_light_position`: tao would re-apply that first value on every redraw and undo a
    // live move, so `traffic_lights` places the buttons instead (ADR-029).
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);
    let window = builder.build()?;
    #[cfg(target_os = "macos")]
    crate::traffic_lights::attach(&window, traffic_light_position(painted.bar_height_px()))?;
    #[cfg(target_os = "linux")]
    {
        linux_window::attach(
            &window,
            system_title_bar,
            (MIN_WIDTH, MIN_HEIGHT),
            crate::on_menu,
            crate::page_answers,
        )?;
        if let Some(place) = bounds.x.zip(bounds.y) {
            linux_window::put(&window, place)?;
        }
        crate::gtk_chrome::paint(&window, &painted)?;
    }
    Ok(window)
}

/// `getBounds()` in logical points, what the store keeps: the frame's place, and the inner size
/// that `create` and `set_size` take. On macOS the overlay title bar makes the two sizes one; on
/// Linux both have the shadow in them, and storing either grew the window on every launch, so
/// they are GTK's own there, and the last the user chose while the desktop decides them.
pub fn bounds<R: Runtime>(window: &WebviewWindow<R>) -> Option<WindowBounds> {
    #[cfg(target_os = "linux")]
    return linux_window::bounds(window);
    #[cfg(not(target_os = "linux"))]
    {
        let scale = window.scale_factor().ok()?;
        let position = window.outer_position().ok()?.to_logical::<f64>(scale);
        let size = window.inner_size().ok()?.to_logical::<f64>(scale);
        Some(WindowBounds {
            x: Some(position.x.round()),
            y: Some(position.y.round()),
            width: size.width.round(),
            height: size.height.round(),
        })
    }
}

/// Repaints what the page's stylesheet does not reach after a preference or the system's mode
/// changed, from the painted preferences and not the stored ones: the background,
/// on macOS the window buttons, which centre in a bar whose height is the density's, and on Linux
/// the title bar and the menus GTK draws, and whose title bar it is.
pub fn apply_chrome<R: Runtime>(app: &AppHandle<R>, preferences: &Preferences) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(MAIN_LABEL) {
        #[cfg(not(target_os = "linux"))]
        window.set_background_color(Some(background(preferences)))?;
        #[cfg(target_os = "macos")]
        crate::traffic_lights::place(&window, traffic_light_position(preferences.bar_height_px()))?;
        #[cfg(target_os = "linux")]
        {
            crate::gtk_chrome::paint(&window, preferences)?;
            linux_window::set_system_title_bar(
                &window,
                linux_window::wants_system_title_bar(preferences.system_title_bar),
            )?;
        }
    }
    Ok(())
}

/// The window of a page that has not painted in time, hangs or crashed: the desktop's title bar, for
/// the page's own bar is not there to close or move it with, over the colour nothing covers.
#[cfg(target_os = "linux")]
pub fn stand_in<R: Runtime>(window: &WebviewWindow<R>, preferences: &Preferences) -> tauri::Result<()> {
    linux_window::fill(window, Some(background(preferences)))?;
    linux_window::stand_in(true);
    linux_window::set_system_title_bar(window, true)
}

/// The page is there after all.
#[cfg(target_os = "linux")]
pub fn stand_down<R: Runtime>(window: &WebviewWindow<R>, preferences: &Preferences) -> tauri::Result<()> {
    linux_window::fill(window, None)?;
    linux_window::stand_in(false);
    apply_chrome(window.app_handle(), preferences)
}

pub fn toggle_maximised<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    if window.is_maximized()? {
        window.unmaximize()
    } else {
        window.maximize()
    }
}

/// What a double click on the title bar does: System Settings' "Double-click a window's title
/// bar to", which Electron reads for a `hiddenInset` window's drag region and so does this.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoubleClick {
    Zoom,
    Minimise,
    Nothing,
}

/// `AppleActionOnDoubleClick` as Electron maps it: `Minimize` and `None` are the two that are not
/// a zoom; `Maximize`, `Fill`, a missing key and anything newer all zoom.
#[cfg(any(target_os = "macos", test))]
pub fn double_click_action(setting: Option<&str>) -> DoubleClick {
    match setting {
        Some("Minimize") => DoubleClick::Minimise,
        Some("None") => DoubleClick::Nothing,
        _ => DoubleClick::Zoom,
    }
}

#[cfg(target_os = "macos")]
fn double_click_setting() -> Option<String> {
    use objc2_foundation::{NSString, NSUserDefaults};
    let key = NSString::from_str("AppleActionOnDoubleClick");
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&key)
        .map(|value| value.to_string())
}

/// A double click on the title bar, done the way the system says: on macOS with AppKit's own
/// zoom and miniaturize, on Linux as the desktop's setting says, on Windows as the maximise toggle
/// the window's own button is.
pub fn title_bar_double_click<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    {
        match double_click_action(double_click_setting().as_deref()) {
            DoubleClick::Zoom => crate::traffic_lights::perform(window, false),
            DoubleClick::Minimise => crate::traffic_lights::perform(window, true),
            DoubleClick::Nothing => Ok(()),
        }
    }
    #[cfg(target_os = "linux")]
    {
        linux_window::double_click(window)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        toggle_maximised(window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use appearance::density::Density;

    #[test]
    fn given_the_double_click_setting_when_mapped_then_only_minimize_and_none_are_not_a_zoom() {
        assert_eq!(double_click_action(Some("Minimize")), DoubleClick::Minimise);
        assert_eq!(double_click_action(Some("None")), DoubleClick::Nothing);
        assert_eq!(double_click_action(Some("Maximize")), DoubleClick::Zoom);
        assert_eq!(double_click_action(Some("Fill")), DoubleClick::Zoom);
        assert_eq!(double_click_action(None), DoubleClick::Zoom);
    }

    #[test]
    fn traffic_lights_centre_in_each_bar() {
        assert_eq!(traffic_light_position(Density::Default.tokens().bar), (12.0, 14.0));
        assert_eq!(traffic_light_position(Density::Compact.tokens().bar), (12.0, 12.0));
        assert_eq!(traffic_light_position(Density::Comfortable.tokens().bar), (12.0, 16.0));
    }

    #[test]
    fn boot_script_carries_preferences_and_every_token() {
        let script = boot_script(&Preferences::default(), SystemMode::Dark, &Layout::default(), None);
        assert!(script.starts_with("window.__PREMAN_BOOT__ = {\"preferences\":{\"themeId\":\"preman-dark\""));
        assert!(script.contains(r##"["--color-canvas","#0e1016"]"##));
        assert!(script.contains(r##"["--color-frame","#20232c"]"##));
        assert!(script.contains(r#"["--font-user-mono",null]"#));
        assert_eq!(background(&Preferences::default()), Color(0x20, 0x23, 0x2c, OPAQUE));
    }

    #[test]
    fn given_following_when_the_window_starts_in_light_then_the_stored_theme_stays_and_the_light_one_is_painted() {
        let mut preferences = Preferences::default();
        preferences.follow(true);
        let script = boot_script(&preferences, SystemMode::Light, &Layout::default(), None);
        assert!(script.contains(r#""themeId":"preman-dark""#));
        assert!(script.contains(r#""systemMode":"light""#));
        assert!(script.contains(r#"["color-scheme","light"]"#));
        let dark = boot_script(&preferences, SystemMode::Dark, &Layout::default(), None);
        assert!(dark.contains(r#"["color-scheme","dark"]"#));
    }
}
