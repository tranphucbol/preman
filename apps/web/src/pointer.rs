//! Whether a pointer event on a list's row came from the hand.
//!
//! The browser also reports a pointer at rest: a list that opens under it, or that a key scrolls,
//! gets a move and a leave nobody made, up to 100 ms late. Those must not take the highlight from
//! the row Enter is about to pick. WebKitGTK says `movementX` is 0 for real moves too, so only the
//! place tells the two apart.

use dioxus::prelude::*;

/// Whose the highlight of an open list is.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pointer {
    at: Option<(f64, f64)>,
    /// A key placed the highlight since the pointer last moved.
    pub keyed: bool,
}

impl Pointer {
    /// For a list the keyboard opens: the first event only says where the pointer rests.
    pub const RESTING: Self = Self { at: None, keyed: true };

    /// Whether an event at `point` came from the hand. Without a key every event counts, so the
    /// wheel still highlights the row it brings under the pointer.
    pub fn leads(self, point: (f64, f64)) -> bool {
        !self.keyed || self.at.is_some_and(|at| at != point)
    }

    fn moved(self, point: (f64, f64)) -> Self {
        Self {
            at: Some(point),
            keyed: !self.leads(point),
        }
    }
}

/// Notes where a row's `pointermove` was; `true` when the row may take the highlight.
pub fn hand_moved(mut pointer: Signal<Pointer>, event: &PointerEvent) -> bool {
    let point = event.client_coordinates().to_tuple();
    let before = *pointer.peek();
    pointer.set(before.moved(point));
    before.leads(point)
}

/// `true` when a row's `pointerleave` was the hand's, and the row gives the highlight up.
pub fn hand_left(pointer: Signal<Pointer>, event: &PointerEvent) -> bool {
    pointer.peek().leads(event.client_coordinates().to_tuple())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_rows_a_key_scrolled_under_a_resting_pointer_when_it_reports_then_the_highlight_stays() {
        let rest = (600.0, 369.0);
        let opened = Pointer::default();
        assert!(opened.leads(rest));

        let keyed = Pointer {
            keyed: true,
            ..opened.moved(rest)
        };
        assert!(!keyed.leads(rest));
        assert!(!keyed.moved(rest).leads(rest));

        let first_seen_after_a_key = Pointer::RESTING;
        assert!(!first_seen_after_a_key.leads(rest));
        assert!(!first_seen_after_a_key.moved(rest).leads(rest));
    }

    #[test]
    fn given_a_key_placed_the_highlight_when_the_pointer_moves_then_it_leads_again() {
        let keyed = Pointer {
            at: Some((600.0, 369.0)),
            keyed: true,
        };
        let point = (600.0, 370.0);
        assert!(keyed.leads(point));
        assert!(keyed.moved(point).leads(point));
    }
}
