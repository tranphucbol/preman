//! The appearance half of the stored preferences, as both front ends of the file read it.
//!
//! The field names are the Electron app's (`packages/desktop/src/preload/bridge.ts`), so the shell
//! and the page agree on one JSON shape and a preferences file written by either app reads in the
//! other. Unknown values resolve the way the TypeScript resolves them: a theme nobody bundles, a
//! density or a window style nobody knows fall back to the default rather than fail the launch.

use serde::{Deserialize, Serialize};

use crate::alerts::AlertPosition;
use crate::apply::{Appearance, DEFAULT_EDITOR_FONT_SIZE};
use crate::density::{DEFAULT_DENSITY, Density};
use crate::islands::{WindowStyle, window_background};
use crate::sql_mark::SqlMark;
use crate::system_mode::SystemMode;
use crate::theme::{Theme, Variant};
use crate::themes::{DEFAULT_THEME_ID, partner, theme, themes};

/// The Settings pane's bounds on the editor font size (`SettingsPane.tsx`).
pub const MIN_EDITOR_FONT_PX: f64 = 9.0;
pub const MAX_EDITOR_FONT_PX: f64 = 24.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    /// The one theme in use while the system is not followed. Following leaves it alone, so
    /// turning that off restores it, and an older preman paints it.
    pub theme_id: String,
    pub density: Density,
    pub window_style: WindowStyle,
    pub editor_font_size: f64,
    pub font_mono: Option<String>,
    pub font_sans: Option<String>,
    pub alert_position: AlertPosition,
    pub sql_mark: SqlMark,
    pub follow_system: bool,
    /// The theme for each side while the system is followed, null until it first is. Written as
    /// null and not left out, because the shell merges a save into the stored keys.
    pub light_theme_id: Option<String>,
    pub dark_theme_id: Option<String>,
    /// Linux and Windows: the title bar the system draws, above preman's own bar.
    pub system_title_bar: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Preferences {
            theme_id: DEFAULT_THEME_ID.to_owned(),
            density: DEFAULT_DENSITY,
            window_style: WindowStyle::Islands,
            editor_font_size: DEFAULT_EDITOR_FONT_SIZE,
            font_mono: None,
            font_sans: None,
            alert_position: AlertPosition::BottomRight,
            sql_mark: SqlMark::Label,
            follow_system: false,
            light_theme_id: None,
            dark_theme_id: None,
            system_title_bar: false,
        }
    }
}

impl Preferences {
    /// The bundled theme `theme_id` names, or the default one. While the system is followed this
    /// is not what is on screen: ask [`Preferences::painted`] first.
    pub fn theme(&self) -> &'static Theme {
        theme(&self.theme_id)
    }

    /// The theme for one side: the stored one, or for an id that is missing, unknown or of the
    /// other variant, the single theme or its partner.
    pub fn side_theme(&self, side: Variant) -> &'static Theme {
        let stored = match side {
            Variant::Light => &self.light_theme_id,
            Variant::Dark => &self.dark_theme_id,
        };
        let single = self.theme();
        themes()
            .find(|each| each.variant == side && Some(each.id.as_ref()) == stored.as_deref())
            .unwrap_or_else(|| {
                if single.variant == side {
                    single
                } else {
                    partner(single)
                }
            })
    }

    /// The side in use. A mode nobody can read keeps the single theme's, so turning following on
    /// there changes nothing.
    pub fn side(&self, mode: SystemMode) -> Variant {
        mode.side().unwrap_or(self.theme().variant)
    }

    /// These preferences with `theme_id` the theme to paint in this mode, which is what the
    /// window, its title bar and the page take their colours from. Never the ones to save.
    pub fn painted(&self, mode: SystemMode) -> Preferences {
        let mut painted = self.clone();
        if self.follow_system {
            painted.theme_id = self.side_theme(self.side(mode)).id.to_string();
        }
        painted
    }

    /// Turns following on or off. On fills both sides, so a later change to one leaves the other.
    pub fn follow(&mut self, on: bool) {
        if on {
            self.light_theme_id = Some(self.side_theme(Variant::Light).id.to_string());
            self.dark_theme_id = Some(self.side_theme(Variant::Dark).id.to_string());
        }
        self.follow_system = on;
    }

    /// Picks the single theme and forgets the pair, so following starts from this theme.
    pub fn pick_theme(&mut self, id: String) {
        self.theme_id = id;
        self.light_theme_id = None;
        self.dark_theme_id = None;
    }

    pub fn pick_side_theme(&mut self, side: Variant, id: String) {
        match side {
            Variant::Light => self.light_theme_id = Some(id),
            Variant::Dark => self.dark_theme_id = Some(id),
        }
    }

    pub fn appearance(&self) -> Appearance {
        Appearance {
            density: self.density,
            window_style: self.window_style,
            editor_font_size: self.editor_font_size,
            font_mono: self.font_mono.clone(),
            font_sans: self.font_sans.clone(),
        }
    }

    /// The colour behind the page: what the window paints before the first frame and behind an
    /// overscroll, where no stylesheet reaches.
    pub fn window_background(&self) -> String {
        window_background(self.theme(), self.window_style)
    }

    /// The height of the row the traffic lights are centred in.
    pub fn bar_height_px(&self) -> f64 {
        self.density.tokens().bar
    }
}

pub fn clamp_editor_font_size(px: f64) -> f64 {
    px.clamp(MIN_EDITOR_FONT_PX, MAX_EDITOR_FONT_PX)
}

impl Serialize for Density {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Density {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Density::parse(&String::deserialize(deserializer)?))
    }
}

impl Serialize for WindowStyle {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for WindowStyle {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(WindowStyle::parse(&String::deserialize(deserializer)?))
    }
}

impl Serialize for AlertPosition {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for AlertPosition {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(AlertPosition::parse(&String::deserialize(deserializer)?))
    }
}

impl Serialize for SqlMark {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SqlMark {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(SqlMark::parse(&String::deserialize(deserializer)?))
    }
}

impl Serialize for SystemMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SystemMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(SystemMode::parse(&String::deserialize(deserializer)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn using(theme_id: &str) -> Preferences {
        Preferences {
            theme_id: theme_id.to_owned(),
            ..Preferences::default()
        }
    }

    fn following(theme_id: &str) -> Preferences {
        let mut preferences = using(theme_id);
        preferences.follow(true);
        preferences
    }

    #[test]
    fn given_following_when_the_system_switches_both_ways_then_each_side_paints_its_own_theme() {
        let preferences = following("nord-dark");
        assert_eq!(preferences.painted(SystemMode::Light).theme_id, "nord-light");
        assert_eq!(preferences.painted(SystemMode::Dark).theme_id, "nord-dark");
        assert_eq!(preferences.painted(SystemMode::Light).theme_id, "nord-light");
        assert_eq!(preferences.theme_id, "nord-dark");
    }

    #[test]
    fn given_following_off_when_the_system_switches_then_the_single_theme_stays() {
        for mode in SystemMode::ALL {
            assert_eq!(using("nord-dark").painted(mode), using("nord-dark"));
        }
    }

    #[test]
    fn given_no_preference_when_following_then_light_and_an_unreadable_mode_keeps_the_theme_in_use() {
        assert_eq!(
            following("nord-dark").painted(SystemMode::NoPreference).theme_id,
            "nord-light"
        );
        for id in ["nord-dark", "nord-light"] {
            assert_eq!(following(id).painted(SystemMode::Unreadable).theme_id, id);
        }
    }

    #[test]
    fn given_following_turned_off_when_on_again_then_the_single_theme_was_exact_and_the_pair_is_back() {
        let mut preferences = following("nord-dark");
        preferences.pick_side_theme(Variant::Light, "ayu-light".to_owned());
        preferences.follow(false);
        assert_eq!(preferences.painted(SystemMode::Light).theme_id, "nord-dark");
        preferences.follow(true);
        assert_eq!(preferences.painted(SystemMode::Light).theme_id, "ayu-light");
        assert_eq!(preferences.painted(SystemMode::Dark).theme_id, "nord-dark");
    }

    #[test]
    fn given_a_single_theme_picked_while_off_when_following_then_the_pair_starts_from_it() {
        let mut preferences = following("nord-dark");
        preferences.follow(false);
        preferences.pick_theme("gruvbox-light".to_owned());
        preferences.follow(true);
        assert_eq!(preferences.side_theme(Variant::Light).id, "gruvbox-light");
        assert_eq!(preferences.side_theme(Variant::Dark).id, "gruvbox-dark");
    }

    #[test]
    fn given_a_side_with_an_unknown_id_or_the_wrong_variant_when_painted_then_the_partner() {
        for stored in ["gone", "ayu-dark"] {
            let mut preferences = following("nord-dark");
            preferences.light_theme_id = Some(stored.to_owned());
            assert_eq!(preferences.painted(SystemMode::Light).theme_id, "nord-light");
        }
    }

    #[test]
    fn given_a_file_from_before_following_when_read_then_it_is_off_with_no_pair() {
        let stored = r#"{"themeId":"nord-light","density":"default","windowStyle":"islands","editorFontSize":12.0,"fontMono":null,"fontSans":null,"alertPosition":"bottom-right","sqlMark":"label"}"#;
        let read: Preferences = serde_json::from_str(stored).unwrap_or_default();
        assert_eq!(read, using("nord-light"));
        assert_eq!(read.painted(SystemMode::Dark).theme_id, "nord-light");
    }

    #[test]
    fn given_electron_file_when_read_then_fields_and_unknowns_resolve() {
        let stored = r##"{"themeId":"nord-light","density":"compact","windowStyle":"classic","editorFontSize":14,
            "fontMono":"Iosevka","fontSans":null,"background":"#000","barHeightPx":36,"autoCheckUpdates":false}"##;
        let read: Preferences = serde_json::from_str(stored).unwrap_or_default();
        assert_eq!(read.theme_id, "nord-light");
        assert_eq!(read.density, Density::Compact);
        assert_eq!(read.window_style, WindowStyle::Classic);
        assert_eq!(read.font_mono.as_deref(), Some("Iosevka"));
        let odd: Preferences =
            serde_json::from_str(r#"{"themeId":"gone","density":"huge","windowStyle":"x"}"#).unwrap_or_default();
        assert_eq!(odd.theme().id, DEFAULT_THEME_ID);
        assert_eq!(odd.density, DEFAULT_DENSITY);
        assert_eq!(odd.window_style, WindowStyle::Islands);
        assert_eq!(odd.editor_font_size, DEFAULT_EDITOR_FONT_SIZE);
        assert_eq!(odd.alert_position, AlertPosition::BottomRight);
    }

    #[test]
    fn given_a_stored_alert_position_when_read_then_it_holds_and_an_unknown_one_is_bottom_right() {
        let top: Preferences = serde_json::from_str(r#"{"alertPosition":"top-right"}"#).unwrap_or_default();
        assert_eq!(top.alert_position, AlertPosition::TopRight);
        let odd: Preferences = serde_json::from_str(r#"{"alertPosition":"centre"}"#).unwrap_or_default();
        assert_eq!(odd.alert_position, AlertPosition::BottomRight);
    }

    #[test]
    fn given_a_stored_sql_mark_when_read_then_logo_holds_and_an_unknown_one_is_the_label() {
        let logo: Preferences = serde_json::from_str(r#"{"sqlMark":"logo"}"#).unwrap_or_default();
        assert_eq!(logo.sql_mark, SqlMark::Logo);
        let odd: Preferences = serde_json::from_str(r#"{"sqlMark":"emoji"}"#).unwrap_or_default();
        assert_eq!(odd.sql_mark, SqlMark::Label);
    }

    #[test]
    fn given_defaults_when_serialised_then_electron_shape() {
        let json = serde_json::to_string(&Preferences::default()).unwrap_or_default();
        assert_eq!(
            json,
            r#"{"themeId":"preman-dark","density":"default","windowStyle":"islands","editorFontSize":12.0,"fontMono":null,"fontSans":null,"alertPosition":"bottom-right","sqlMark":"label","followSystem":false,"lightThemeId":null,"darkThemeId":null,"systemTitleBar":false}"#
        );
        assert_eq!(Preferences::default().window_background(), "#20232c");
        assert_eq!(Preferences::default().bar_height_px(), 40.0);
        assert_eq!(clamp_editor_font_size(30.0), MAX_EDITOR_FONT_PX);
    }
}
