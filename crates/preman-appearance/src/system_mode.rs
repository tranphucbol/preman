//! What the system says about light and dark, as the shell tells the page (record 140).

use crate::theme::Variant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SystemMode {
    Light,
    Dark,
    /// The system answered and states neither, which is how a Linux desktop reports its light look.
    NoPreference,
    /// Nothing answered, or not yet.
    #[default]
    Unreadable,
}

impl SystemMode {
    pub const ALL: [SystemMode; 4] = [
        SystemMode::Light,
        SystemMode::Dark,
        SystemMode::NoPreference,
        SystemMode::Unreadable,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            SystemMode::Light => "light",
            SystemMode::Dark => "dark",
            SystemMode::NoPreference => "no-preference",
            SystemMode::Unreadable => "unreadable",
        }
    }

    /// An unknown word is a mode this build cannot read.
    pub fn parse(name: &str) -> SystemMode {
        SystemMode::ALL
            .into_iter()
            .find(|mode| mode.as_str() == name)
            .unwrap_or_default()
    }

    /// The side the system asks for, or `None` when it could not be asked.
    pub const fn side(self) -> Option<Variant> {
        match self {
            SystemMode::Dark => Some(Variant::Dark),
            SystemMode::Light | SystemMode::NoPreference => Some(Variant::Light),
            SystemMode::Unreadable => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_every_mode_when_written_and_read_then_it_is_the_same_one() {
        for mode in SystemMode::ALL {
            assert_eq!(SystemMode::parse(mode.as_str()), mode);
        }
        assert_eq!(SystemMode::parse("sepia"), SystemMode::Unreadable);
    }

    #[test]
    fn given_no_preference_when_asked_for_a_side_then_light_and_an_unreadable_one_has_none() {
        assert_eq!(SystemMode::NoPreference.side(), Some(Variant::Light));
        assert_eq!(SystemMode::Dark.side(), Some(Variant::Dark));
        assert_eq!(SystemMode::Unreadable.side(), None);
    }
}
