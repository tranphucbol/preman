//! The 43 bundled themes: preman's own, written by hand, then the 42 converted from the vendored
//! palettes by `generate-themes` (port of `scripts/generate-themes.ts`). Never edit `generated.rs`.

mod generated;
mod preman_dark;

use crate::theme::{Theme, Variant};

pub use generated::GENERATED;
pub use preman_dark::PREMAN_DARK;

pub const DEFAULT_THEME_ID: &str = "preman-dark";

/// The light theme that stands beside preman Dark, which has no light version of its own: the
/// shipped one whose accent and verb colours are nearest to it (record 140).
const PREMAN_DARK_PARTNER: &str = "tokyonight-light";

const DARK_WORD: &str = "-dark";
const LIGHT_WORD: &str = "-light";

pub fn preman_dark() -> &'static Theme {
    &PREMAN_DARK
}

/// Every bundled theme, preman-dark first because it is the default.
pub fn themes() -> impl Iterator<Item = &'static Theme> {
    std::iter::once(&PREMAN_DARK).chain(GENERATED.iter())
}

/// The theme with this id, or the default when a stored id names a theme that no longer ships.
pub fn theme(id: &str) -> &'static Theme {
    themes().find(|t| t.id == id).unwrap_or(&PREMAN_DARK)
}

/// The theme of the other variant that belongs with this one: the other half of its family, whose
/// id differs in that word only.
pub fn partner(of: &Theme) -> &'static Theme {
    if of.id == DEFAULT_THEME_ID {
        return theme(PREMAN_DARK_PARTNER);
    }
    match of.variant {
        Variant::Dark => theme(&of.id.replace(DARK_WORD, LIGHT_WORD)),
        Variant::Light => theme(&of.id.replace(LIGHT_WORD, DARK_WORD)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_every_theme_when_paired_then_its_partner_is_of_the_other_variant_and_only_preman_dark_borrows_one() {
        for each in themes() {
            let other = partner(each);
            assert_ne!(other.variant, each.variant, "{}", each.id);
            assert_eq!(partner(other).id == each.id, each.id != DEFAULT_THEME_ID, "{}", each.id);
        }
        assert_eq!(partner(theme("vitesse-dark-dark")).id, "vitesse-light-light");
    }

    #[test]
    fn given_the_bundle_when_counted_then_forty_three_unique_ids() {
        let ids: Vec<&str> = themes().map(|t| t.id.as_ref()).collect();
        assert_eq!(ids.len(), 43);
        assert_eq!(ids[0], DEFAULT_THEME_ID);
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 43);
    }

    #[test]
    fn given_an_unknown_id_when_looked_up_then_the_default() {
        assert_eq!(theme("gone").id, DEFAULT_THEME_ID);
        assert_eq!(theme("nord-light").id, "nord-light");
    }
}
