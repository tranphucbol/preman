//! Which of the sidebar's sections show, and in what order (record 150). A name in the stored
//! layout that this version does not know is skipped, and a section the layout does not name is
//! put where the default has it and shown, so one added later appears for everybody.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Collections,
    Flows,
    Environments,
    Connections,
    Agents,
    Mock,
}

/// The default order, which is also the order the sections are declared in.
pub const SECTIONS: [Section; 6] = [
    Section::Collections,
    Section::Flows,
    Section::Environments,
    Section::Connections,
    Section::Agents,
    Section::Mock,
];

impl Section {
    /// The section's name in the stored layout and in the page's element ids.
    pub fn id(self) -> &'static str {
        match self {
            Section::Collections => "collections",
            Section::Flows => "flows",
            Section::Environments => "environments",
            Section::Connections => "connections",
            Section::Agents => "agents",
            Section::Mock => "mock",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Section::Collections => "Collections",
            Section::Flows => "Flows",
            Section::Environments => "Environments",
            Section::Connections => "Connections",
            Section::Agents => "Agents",
            Section::Mock => "Mocks",
        }
    }

    /// Search, the filter and every reveal happen inside Collections, so it always shows.
    pub fn hides(self) -> bool {
        self != Section::Collections
    }

    fn named(id: &str) -> Option<Self> {
        SECTIONS.into_iter().find(|section| section.id() == id)
    }
}

/// Every section in its order, hidden ones included: one shown again is where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrangement {
    order: Vec<Section>,
    hidden: Vec<Section>,
}

impl Default for Arrangement {
    fn default() -> Self {
        Self {
            order: SECTIONS.to_vec(),
            hidden: Vec::new(),
        }
    }
}

impl Arrangement {
    pub fn read(order: Option<&[String]>, hidden: Option<&[String]>) -> Self {
        let mut listed = named(order);
        for (at, section) in SECTIONS.into_iter().enumerate() {
            if listed.contains(&section) {
                continue;
            }
            let after = at
                .checked_sub(1)
                .and_then(|before| listed.iter().position(|one| *one == SECTIONS[before]))
                .map_or(0, |found| found + 1);
            listed.insert(after, section);
        }
        let mut arrangement = Self {
            order: listed,
            hidden: Vec::new(),
        };
        for section in named(hidden) {
            arrangement.set_hidden(section, true);
        }
        arrangement
    }

    /// The order and the hidden names to store, each only when it is not the default.
    pub fn stored(&self) -> (Option<Vec<String>>, Option<Vec<String>>) {
        let names = |sections: &[Section]| sections.iter().map(|section| section.id().to_owned()).collect();
        (
            (self.order != SECTIONS).then(|| names(&self.order)),
            (!self.hidden.is_empty()).then(|| names(&self.hidden)),
        )
    }

    pub fn order(&self) -> &[Section] {
        &self.order
    }

    pub fn shown(&self) -> impl Iterator<Item = Section> {
        self.order.iter().copied().filter(|section| !self.is_hidden(*section))
    }

    pub fn is_hidden(&self, section: Section) -> bool {
        self.hidden.contains(&section)
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn position(&self, section: Section) -> usize {
        self.order.iter().position(|one| *one == section).unwrap_or_default()
    }

    /// Puts `section` at place `at`, counted without it; past the end is the end.
    pub fn move_to(&mut self, section: Section, at: usize) {
        self.order.retain(|one| *one != section);
        self.order.insert(at.min(self.order.len()), section);
    }

    pub fn set_hidden(&mut self, section: Section, hidden: bool) {
        self.hidden.retain(|one| *one != section);
        if hidden && section.hides() {
            self.hidden.push(section);
        }
    }

    /// The place a section let go in `gap` takes, or `None` when that is where it already is.
    pub fn landing(&self, section: Section, gap: usize) -> Option<usize> {
        let from = self.position(section);
        let at = if gap > from { gap - 1 } else { gap };
        (at != from).then_some(at)
    }
}

/// The sections `names` lists, each once and without the names nobody knows.
fn named(names: Option<&[String]>) -> Vec<Section> {
    let mut sections = Vec::with_capacity(SECTIONS.len());
    for section in names.unwrap_or_default().iter().filter_map(|name| Section::named(name)) {
        if !sections.contains(&section) {
            sections.push(section);
        }
    }
    sections
}

/// The gap between rows nearest to the pointer at `y`: 0 is above the first row. `top` is where the
/// first row starts on screen, so a scrolled list needs nothing more.
pub fn drop_at(y: f64, top: f64, row: f64) -> usize {
    if row <= 0.0 {
        return 0;
    }
    let gap = ((y - top) / row).round().clamp(0.0, SECTIONS.len() as f64);
    gap as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: f64 = 500.0;
    const ROW: f64 = 28.0;

    fn names(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn ids(sections: impl IntoIterator<Item = Section>) -> Vec<&'static str> {
        sections.into_iter().map(Section::id).collect()
    }

    #[test]
    fn given_nothing_stored_when_read_then_every_section_shows_in_the_default_order() {
        let read = Arrangement::read(None, None);
        assert!(read.is_default());
        assert_eq!(
            ids(read.shown()),
            ["collections", "flows", "environments", "connections", "agents", "mock"]
        );
    }

    #[test]
    fn given_an_unknown_name_when_read_then_it_is_skipped() {
        let order = names(&[
            "later",
            "mock",
            "collections",
            "flows",
            "environments",
            "connections",
            "agents",
        ]);
        let read = Arrangement::read(Some(&order), Some(&names(&["later", "agents"])));
        assert_eq!(
            ids(read.shown()),
            ["mock", "collections", "flows", "environments", "connections"]
        );
    }

    #[test]
    fn given_a_name_twice_when_read_then_the_first_counts() {
        let order = names(&[
            "mock",
            "collections",
            "mock",
            "flows",
            "environments",
            "connections",
            "agents",
        ]);
        let read = Arrangement::read(Some(&order), Some(&names(&["flows", "flows"])));
        assert_eq!(
            ids(read.order().iter().copied()),
            ["mock", "collections", "flows", "environments", "connections", "agents"]
        );
        assert_eq!(read.stored().1, Some(names(&["flows"])));
    }

    #[test]
    fn given_a_missing_section_when_read_then_it_follows_its_default_predecessor_and_shows() {
        let order = names(&["environments", "collections", "flows"]);
        let read = Arrangement::read(Some(&order), None);
        assert_eq!(
            ids(read.shown()),
            ["environments", "connections", "agents", "mock", "collections", "flows"]
        );
    }

    #[test]
    fn given_an_empty_order_when_read_then_it_is_the_default() {
        assert!(Arrangement::read(Some(&[]), Some(&[])).is_default());
        assert!(Arrangement::read(Some(&names(&["", "Flows"])), Some(&names(&["\u{0}"]))).is_default());
    }

    #[test]
    fn given_collections_in_the_hidden_list_when_read_then_it_still_shows() {
        let read = Arrangement::read(None, Some(&names(&["collections", "mock"])));
        assert!(!read.is_hidden(Section::Collections) && read.is_hidden(Section::Mock));
        assert_eq!(read.stored().1, Some(names(&["mock"])));
    }

    #[test]
    fn given_the_default_when_stored_then_neither_key_is_written() {
        assert_eq!(Arrangement::default().stored(), (None, None));
        let mut arrangement = Arrangement::default();
        arrangement.set_hidden(Section::Flows, true);
        assert_eq!(arrangement.stored(), (None, Some(names(&["flows"]))));
    }

    #[test]
    fn given_an_arrangement_when_stored_and_read_then_it_is_the_same() {
        let mut arrangement = Arrangement::default();
        arrangement.move_to(Section::Collections, SECTIONS.len());
        arrangement.set_hidden(Section::Agents, true);
        let (order, hidden) = arrangement.stored();
        assert_eq!(Arrangement::read(order.as_deref(), hidden.as_deref()), arrangement);
    }

    #[test]
    fn given_a_hidden_section_when_shown_again_then_it_is_where_it_was() {
        let mut arrangement = Arrangement::default();
        arrangement.set_hidden(Section::Environments, true);
        assert_eq!(
            ids(arrangement.shown()),
            ["collections", "flows", "connections", "agents", "mock"]
        );
        arrangement.set_hidden(Section::Environments, false);
        assert!(arrangement.is_default());
    }

    #[test]
    fn given_a_section_moved_down_when_placed_then_the_others_keep_their_order() {
        let mut arrangement = Arrangement::default();
        arrangement.move_to(Section::Flows, 4);
        assert_eq!(
            ids(arrangement.order().iter().copied()),
            ["collections", "environments", "connections", "agents", "flows", "mock"]
        );
    }

    #[test]
    fn given_the_gap_on_either_side_of_a_section_when_dropped_then_it_stays() {
        let arrangement = Arrangement::default();
        assert_eq!(arrangement.landing(Section::Environments, 2), None);
        assert_eq!(arrangement.landing(Section::Environments, 3), None);
        assert_eq!(arrangement.landing(Section::Environments, 4), Some(3));
        assert_eq!(arrangement.landing(Section::Environments, 0), Some(0));
    }

    #[test]
    fn given_a_pointer_past_either_end_when_dropped_then_the_section_is_first_or_last() {
        assert_eq!(drop_at(TOP - 300.0, TOP, ROW), 0);
        assert_eq!(drop_at(TOP + 900.0, TOP, ROW), SECTIONS.len());
        assert_eq!(drop_at(TOP + ROW * 1.4, TOP, ROW), 1);
        assert_eq!(drop_at(TOP + ROW * 1.6, TOP, ROW), 2);
        assert_eq!(drop_at(TOP, TOP, 0.0), 0);
    }
}
