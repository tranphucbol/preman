//! Settings' views (record 096): which ones there are, how the side list groups them, where the
//! arrow keys move, how the theme lists are ordered, and what is said about the system's mode.

use appearance::preferences::Preferences;
use appearance::system_mode::SystemMode;
use appearance::theme::{Theme, Variant};
use appearance::themes::{partner, themes};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsView {
    Appearance,
    Protos,
    Mcp,
    History,
    Flows,
    Updates,
    CommandLine,
    Diagnostics,
    Resources,
}

/// The side list, top to bottom: what this machine prefers, what the open workspace keeps, and
/// what the app says about itself. MCP and History sit with the preferences: a group of one item
/// is a heading over a single link, which is what the workspace's group is.
pub const GROUPS: [(&str, &[SettingsView]); 3] = [
    (
        "Preferences",
        &[
            SettingsView::Appearance,
            SettingsView::Protos,
            SettingsView::Mcp,
            SettingsView::History,
        ],
    ),
    ("This workspace", &[SettingsView::Flows]),
    (
        "This app",
        &[
            SettingsView::Updates,
            SettingsView::CommandLine,
            SettingsView::Diagnostics,
            SettingsView::Resources,
        ],
    ),
];

/// Every view in the side list's order, for the arrow keys.
pub const ORDER: [SettingsView; 9] = [
    SettingsView::Appearance,
    SettingsView::Protos,
    SettingsView::Mcp,
    SettingsView::History,
    SettingsView::Flows,
    SettingsView::Updates,
    SettingsView::CommandLine,
    SettingsView::Diagnostics,
    SettingsView::Resources,
];

impl SettingsView {
    pub fn id(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Protos => "protos",
            Self::Mcp => "mcp",
            Self::History => "history",
            Self::Flows => "flows",
            Self::Updates => "updates",
            Self::CommandLine => "cli",
            Self::Diagnostics => "diagnostics",
            Self::Resources => "resources",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Protos => "Protos",
            Self::Mcp => "MCP",
            Self::History => "History",
            Self::Flows => "Flows",
            Self::Updates => "Updates",
            Self::CommandLine => "Command line",
            Self::Diagnostics => "Diagnostics",
            Self::Resources => "Resources",
        }
    }

    /// The view's heading: the side list's word is short, the heading says what is in it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Mcp => "MCP server",
            other => other.label(),
        }
    }

    /// The line under the heading, where the view has something to say that its rows do not.
    pub fn summary(self) -> Option<&'static str> {
        match self {
            Self::Appearance => Some("Changes apply at once."),
            Self::Protos => Some("Where a declared proto path is found on this machine."),
            Self::Mcp => Some("Lets agents on this machine list, read and run requests."),
            Self::History => Some("Every request preman sends, with its response. Kept on this computer only."),
            Self::Resources => Some("Sampled once a second while this view is open."),
            Self::CommandLine => Some("The preman command, from this app and updated with it."),
            // Flows names its workspace, which a constant cannot: see `flows_summary`.
            Self::Updates | Self::Diagnostics | Self::Flows => None,
        }
    }

    /// The view `delta` steps away in the side list, wrapping at both ends as a tab list does.
    pub fn step(self, delta: isize) -> Self {
        let count = ORDER.len() as isize;
        let at = ORDER.iter().position(|view| *view == self).unwrap_or(0) as isize;
        ORDER[(at + delta).rem_euclid(count) as usize]
    }
}

/// The line under Flows' heading: whose settings these are and where they are kept, since they
/// travel with the workspace rather than stay on this machine.
pub fn flows_summary(workspace: Option<&str>) -> String {
    match workspace {
        Some(name) => format!("For {name}. Saved in .postman/preman.yaml, which the CLI also reads."),
        None => "Open a workspace to set its flow defaults.".to_owned(),
    }
}

/// The theme list's order: every dark theme, then every light one, each in shipped order, and
/// where the light ones start, which is where the list draws its one separator.
pub fn dark_then_light<T>(themes: impl IntoIterator<Item = T>, variant: impl Fn(&T) -> Variant) -> (Vec<T>, usize) {
    let (mut ordered, light): (Vec<T>, Vec<T>) = themes.into_iter().partition(|theme| variant(theme) == Variant::Dark);
    let first_light = ordered.len();
    ordered.extend(light);
    (ordered, first_light)
}

/// "Dark" or "Light" for a theme whose name does not already say it. Several families ship
/// both under one name ("Aura" twice), and "preman Dark Dark" would say it twice.
pub fn variant_note(name: &str, variant: Variant) -> Option<&'static str> {
    let word = match variant {
        Variant::Dark => "Dark",
        Variant::Light => "Light",
    };
    (!name.to_lowercase().contains(&word.to_lowercase())).then_some(word)
}

pub fn side_label(side: Variant) -> &'static str {
    match side {
        Variant::Light => "Light",
        Variant::Dark => "Dark",
    }
}

/// What a theme written by hand here names as its source.
const OWN_SOURCE: &str = "preman";

/// One side's list: the theme that belongs with the other side's, which is the likely pick, then
/// preman's own and the rest by name. The word is what the first row says of itself.
pub fn partner_first(preferences: &Preferences, side: Variant) -> (Vec<&'static Theme>, &'static str) {
    let (other, note) = match side {
        Variant::Light => (Variant::Dark, "Matches dark"),
        Variant::Dark => (Variant::Light, "Matches light"),
    };
    let first = partner(preferences.side_theme(other)).id.as_ref();
    let mut listed: Vec<&'static Theme> = themes().filter(|theme| theme.variant == side).collect();
    listed.sort_by_key(|theme| (theme.id != first, theme.source != OWN_SOURCE, theme.name.to_lowercase()));
    (listed, note)
}

/// The mode the system is in, and what preman does when the system does not say.
pub fn mode_note(mode: SystemMode, side: Variant) -> &'static str {
    match (mode, side) {
        (SystemMode::Dark, _) => "Your system is in dark mode.",
        (SystemMode::Light, _) => "Your system is in light mode.",
        (SystemMode::NoPreference, _) => "Your system states no preference, so preman uses the light theme.",
        (SystemMode::Unreadable, Variant::Dark) => "preman can't read your system's mode, so it uses the dark theme.",
        (SystemMode::Unreadable, Variant::Light) => "preman can't read your system's mode, so it uses the light theme.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn following(theme_id: &str) -> Preferences {
        let mut preferences = Preferences {
            theme_id: theme_id.to_owned(),
            ..Preferences::default()
        };
        preferences.follow(true);
        preferences
    }

    #[test]
    fn given_a_dark_theme_when_the_light_list_is_drawn_then_its_partner_leads_and_all_are_light() {
        let (listed, note) = partner_first(&following("nord-dark"), Variant::Light);
        assert_eq!(listed[0].id, "nord-light");
        assert_eq!(note, "Matches dark");
        assert_eq!(
            listed.len(),
            themes().filter(|theme| theme.variant == Variant::Light).count()
        );
        assert!(listed.iter().all(|theme| theme.variant == Variant::Light));
        assert_eq!(listed[1].id, "preman-light");
        let rest: Vec<String> = listed[2..].iter().map(|theme| theme.name.to_lowercase()).collect();
        assert!(rest.is_sorted());
    }

    #[test]
    fn given_the_dark_list_when_drawn_then_premans_own_follows_the_partner() {
        let (listed, note) = partner_first(&following("nord-dark"), Variant::Dark);
        assert_eq!([&*listed[0].id, &*listed[1].id], ["nord-dark", "preman-dark"]);
        assert_eq!(note, "Matches light");
    }

    #[test]
    fn given_each_mode_when_noted_then_a_mode_the_system_does_not_state_names_the_theme_used() {
        assert_eq!(
            mode_note(SystemMode::Dark, Variant::Dark),
            "Your system is in dark mode."
        );
        assert_eq!(
            mode_note(SystemMode::Light, Variant::Light),
            "Your system is in light mode."
        );
        assert!(mode_note(SystemMode::NoPreference, Variant::Light).ends_with("uses the light theme."));
        assert!(mode_note(SystemMode::Unreadable, Variant::Dark).ends_with("uses the dark theme."));
        assert!(mode_note(SystemMode::Unreadable, Variant::Light).ends_with("uses the light theme."));
    }

    #[test]
    fn given_a_name_that_says_its_variant_when_noted_then_nothing_is_added() {
        assert_eq!(variant_note("preman Dark", Variant::Dark), None);
        assert_eq!(variant_note("Solarized light", Variant::Light), None);
    }

    #[test]
    fn given_a_family_name_when_noted_then_the_variant_is_added() {
        assert_eq!(variant_note("Aura", Variant::Dark), Some("Dark"));
        assert_eq!(variant_note("Aura", Variant::Light), Some("Light"));
    }

    #[test]
    fn given_the_groups_when_flattened_then_they_are_the_arrow_key_order() {
        let flattened: Vec<SettingsView> = GROUPS.iter().flat_map(|(_, views)| views.iter().copied()).collect();
        assert_eq!(flattened, ORDER.to_vec());
    }

    #[test]
    fn given_the_last_view_when_stepped_down_then_it_wraps_to_the_first() {
        assert_eq!(SettingsView::Resources.step(1), SettingsView::Appearance);
        assert_eq!(SettingsView::Appearance.step(-1), SettingsView::Resources);
        assert_eq!(SettingsView::History.step(1), SettingsView::Flows);
        assert_eq!(SettingsView::Flows.step(1), SettingsView::Updates);
        assert_eq!(SettingsView::Updates.step(1), SettingsView::CommandLine);
    }

    #[test]
    fn given_mixed_themes_when_ordered_then_the_dark_ones_come_first_and_the_split_is_where_light_starts() {
        let themes = [
            ("Solarized Light", Variant::Light),
            ("Nord", Variant::Dark),
            ("Aura", Variant::Light),
            ("Aura", Variant::Dark),
        ];
        let (ordered, first_light) = dark_then_light(themes, |(_, variant)| *variant);
        assert_eq!(
            ordered,
            vec![
                ("Nord", Variant::Dark),
                ("Aura", Variant::Dark),
                ("Solarized Light", Variant::Light),
                ("Aura", Variant::Light),
            ]
        );
        assert_eq!(first_light, 2);
    }

    #[test]
    fn given_every_view_when_titled_then_each_has_an_id_and_any_summary_is_a_sentence() {
        for view in ORDER {
            assert!(!view.id().is_empty());
            assert!(view.summary().is_none_or(|summary| summary.ends_with('.')));
        }
    }

    #[test]
    fn given_an_open_workspace_when_flows_is_summed_up_then_it_names_the_workspace_and_its_file() {
        assert_eq!(
            flows_summary(Some("refund-core")),
            "For refund-core. Saved in .postman/preman.yaml, which the CLI also reads."
        );
        assert!(flows_summary(None).ends_with('.'));
    }
}
