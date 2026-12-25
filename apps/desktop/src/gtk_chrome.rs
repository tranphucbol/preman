//! What GTK draws of the window on Linux, where the page's stylesheet does not reach: the shape of
//! its shadow, the context menus of text fields, and the title bar when the desktop's is wanted
//! (record 141). Painted in the preman theme's colours, or they keep the desktop's.
//!
//! The colours are a stylesheet of the app's own and not Tauri's `set_theme`, which only asks GTK
//! for the dark half of the desktop's theme. A desktop already on a dark theme (`Yaru-dark`, what
//! Ubuntu's dark mode picks) has no light half to give, and tao writes the desktop's answer over
//! the app's each time the desktop switches. An application stylesheet outranks every GTK theme,
//! so it holds through both.
//!
//! Where the window manager draws the title bar (X11, KDE), it is not GTK's and stays as the
//! desktop has it.

use appearance::islands::{WindowStyle, frame_colors};
use appearance::preferences::Preferences;

/// The GTK name of the app's window. Every rule starts with it, so a native file dialog keeps the
/// desktop's own look; a menu's popup is styled as a child of the window it opened from.
const WINDOW_NAME: &str = "preman";

/// The radius of the window's corners, which `shell.css` clips the page to.
const WINDOW_RADIUS: &str = "12px";
/// GTK's classes for a window that reaches an edge of the screen, and for one with no compositor.
const SQUARE: [&str; 8] = [
    "maximized",
    "fullscreen",
    "tiled",
    "tiled-top",
    "tiled-right",
    "tiled-bottom",
    "tiled-left",
    "solid-csd",
];

/// The GTK stylesheet for these preferences: the bar in the window's background, so it reads as
/// one with the page's own title bar, and the menus as the page's menus (`apps/web/src/menu.rs`).
fn stylesheet(preferences: &Preferences) -> String {
    let theme = preferences.theme();
    let color = |token: &str| theme.color(token).unwrap_or_default();
    let frame = preferences.window_background();
    let (panel, hover, line, edge) = (color("panel"), color("hover"), color("line"), color("line-strong"));
    let (ink, dim, faint) = (color("ink"), color("ink-dim"), color("ink-faint"));
    let raised = match preferences.window_style {
        WindowStyle::Islands => frame_colors(theme).frame_raised,
        WindowStyle::Classic => hover.to_owned(),
    };
    let window = format!("window#{WINDOW_NAME}");
    let square = |part: &str| SQUARE.map(|class| format!("{window}.{class} {part}")).join(", ");
    let (square_shadow, square_bar) = (square("decoration"), square("headerbar"));
    format!(
        "{window}.csd {{ background: transparent; }}\n\
         {window} decoration {{ border-radius: {WINDOW_RADIUS}; }}\n\
         {window} headerbar {{ border-radius: {WINDOW_RADIUS} {WINDOW_RADIUS} 0 0; }}\n\
         {square_shadow}, {square_bar} {{ border-radius: 0; }}\n\
         {window}.solid-csd decoration {{ background: {frame}; box-shadow: none; }}\n\
         {window} headerbar {{ background: {frame}; color: {ink}; border-color: {frame}; box-shadow: none; text-shadow: none; }}\n\
         {window} headerbar .title {{ color: {ink}; }}\n\
         {window}:backdrop headerbar .title {{ color: {dim}; }}\n\
         {window} headerbar button {{ background: transparent; color: {ink}; border-color: transparent; box-shadow: none; text-shadow: none; -gtk-icon-shadow: none; }}\n\
         {window} headerbar button:hover {{ background: {raised}; }}\n\
         {window} menu {{ background: {panel}; color: {ink}; border-color: {edge}; }}\n\
         {window} menuitem {{ color: {ink}; text-shadow: none; }}\n\
         {window} menuitem:hover {{ background: {hover}; color: {ink}; }}\n\
         {window} menuitem accelerator {{ color: {dim}; }}\n\
         {window} menuitem:disabled, {window} menuitem:disabled accelerator {{ color: {faint}; }}\n\
         {window} menu separator {{ background: {line}; }}\n"
    )
}

/// Paints the window's bars and menus for these preferences, now and through any later change of
/// the desktop's theme. Run again after a preference changed, it replaces what it painted before.
#[cfg(target_os = "linux")]
pub fn paint<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>, preferences: &Preferences) -> tauri::Result<()> {
    use gtk::prelude::{CssProviderExt, GtkWindowExt, WidgetExt};

    thread_local! {
        /// The one stylesheet, reloaded in place: a second one would leave the first applied.
        static PROVIDER: gtk::CssProvider = gtk::CssProvider::new();
    }
    let css = stylesheet(preferences);
    let target = window.clone();
    // GTK belongs to the main thread.
    window.run_on_main_thread(move || {
        let Ok(window) = target.gtk_window() else {
            return;
        };
        window.set_widget_name(WINDOW_NAME);
        PROVIDER.with(|provider| {
            if let Err(error) = provider.load_from_data(css.as_bytes()) {
                eprintln!("preman: GTK refused the window's colours: {error}");
            }
            if let Some(screen) = GtkWindowExt::screen(&window) {
                // Adding a provider the screen already has only moves it.
                gtk::StyleContext::add_provider_for_screen(&screen, provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            }
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use appearance::color::{contrast, rgb, target};
    use appearance::themes::themes;

    fn preferences(theme_id: &str, window_style: WindowStyle) -> Preferences {
        Preferences {
            theme_id: theme_id.to_owned(),
            window_style,
            ..Preferences::default()
        }
    }

    /// The value `property` has in the first rule that sets it and whose selectors end with
    /// `selector`.
    fn value(css: &str, selector: &str, property: &str) -> String {
        css.lines()
            .find_map(|rule| {
                let (selectors, body) = rule.split_once(" { ")?;
                selectors.split(", ").find(|one| one.ends_with(selector))?;
                body.split("; ")
                    .find_map(|one| one.strip_prefix(property)?.strip_prefix(": "))
            })
            .unwrap_or_else(|| panic!("{selector} sets no {property}"))
            .to_owned()
    }

    #[test]
    fn given_any_theme_when_the_bars_are_painted_then_their_text_is_readable() {
        for theme in themes() {
            for style in WindowStyle::ALL {
                let css = stylesheet(&preferences(&theme.id, style));
                let reads = |text: &str, surface: &str, floor: f64| {
                    let held = contrast(
                        rgb(&value(&css, text, "color")),
                        rgb(&value(&css, surface, "background")),
                    );
                    assert!(
                        held >= floor,
                        "{} {}: {text} on {surface} is {held:.2}",
                        theme.id,
                        style.as_str()
                    );
                };
                reads("headerbar", "headerbar", target::INK);
                reads("headerbar button", "headerbar", target::INK);
                reads("headerbar button", "headerbar button:hover", target::INK);
                reads("preman headerbar .title", "headerbar", target::INK);
                reads("preman:backdrop headerbar .title", "headerbar", target::INK_DIM);
                reads("menuitem", "menu", target::INK);
                reads("preman menuitem:hover", "preman menuitem:hover", target::INK);
                reads("menuitem accelerator", "menu", target::INK_DIM);
                reads("menuitem:disabled", "menu", target::INK_FAINT);
                reads("menuitem:disabled accelerator", "menu", target::INK_FAINT);
            }
        }
    }

    /// A token the theme does not have is an empty string, which `rgb` would read as black.
    #[test]
    fn given_any_theme_when_the_bars_are_painted_then_no_declaration_is_empty() {
        for theme in themes() {
            for style in WindowStyle::ALL {
                for rule in stylesheet(&preferences(&theme.id, style)).lines() {
                    let (_, body) = rule.split_once(" { ").expect("a rule on each line");
                    for declaration in body.trim_end_matches('}').split_terminator("; ") {
                        let (_, value) = declaration.split_once(':').expect("a property and its value");
                        assert!(!value.trim().is_empty(), "{} {}: {rule}", theme.id, style.as_str());
                    }
                }
            }
        }
    }

    #[test]
    fn given_a_window_style_when_the_bars_are_painted_then_they_have_the_windows_background() {
        for style in WindowStyle::ALL {
            let preferences = preferences("preman-dark", style);
            let css = stylesheet(&preferences);
            assert_eq!(value(&css, "headerbar", "background"), preferences.window_background());
            // The border GTK draws in place of a shadow where nothing composites.
            assert_eq!(
                value(&css, "solid-csd decoration", "background"),
                preferences.window_background()
            );
        }
    }

    #[test]
    fn given_the_stylesheet_when_read_then_the_page_is_clipped_to_the_same_radius() {
        let page = include_str!("../../web/island/shell.css");
        assert!(
            page.contains(&format!("round {WINDOW_RADIUS}")),
            "shell.css clips to another radius"
        );
        let css = stylesheet(&Preferences::default());
        assert_eq!(value(&css, "preman decoration", "border-radius"), WINDOW_RADIUS);
        assert_eq!(value(&css, "maximized decoration", "border-radius"), "0");
    }

    #[test]
    fn given_the_stylesheet_when_read_then_every_rule_stays_inside_the_apps_window() {
        for rule in stylesheet(&Preferences::default()).lines() {
            let (selectors, _) = rule.split_once(" { ").expect("a rule on each line");
            for selector in selectors.split(", ") {
                assert!(selector.starts_with("window#preman"), "{selector}");
            }
        }
    }
}
