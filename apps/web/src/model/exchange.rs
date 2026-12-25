//! Where the response stands, below the request or beside it, and what the room it is given
//! allows (record 142). Widths are in CSS pixels, shares are of the request.

/// The least width of each pane beside the other: under it neither body can be read.
pub const PANE_MIN_PX: f64 = 360.0;
/// `Handle`'s plain line, which stands between the two.
pub const DIVIDER_PX: f64 = 1.0;
/// Under this width the response's section tabs no longer fit beside its actions and facts.
pub const HEADER_COMPACT_PX: f64 = 740.0;
/// Under this width a Kafka record's fixed columns leave its value no room.
pub const RECORDS_COMPACT_PX: f64 = 640.0;
/// The floors a drag stops at when the response is below, as shares of the height.
pub const REQUEST_MIN: f64 = 0.20;
pub const RESPONSE_MIN: f64 = 0.15;

/// What the request and its response share once the command column, at `command` of the
/// exchange, has taken its part.
pub fn room(exchange: f64, command: Option<f64>) -> f64 {
    command.map_or(exchange, |command| (exchange - DIVIDER_PX).max(0.0) * (1.0 - command))
}

/// Whether both panes get their least width beside each other. An exchange not measured yet has
/// no room.
pub fn fits(room: f64) -> bool {
    room >= 2.0f64.mul_add(PANE_MIN_PX, DIVIDER_PX)
}

/// Whether the response stands beside the request: chosen, and there is room.
pub fn shown_beside(chosen: bool, room: f64) -> bool {
    chosen && fits(room)
}

/// The least and the most of the request, for a drag to stop at and a stored share to keep to.
pub fn share_limits(beside: bool, room: f64) -> (f64, f64) {
    if !beside {
        return (REQUEST_MIN, 1.0 - RESPONSE_MIN);
    }
    let least = (PANE_MIN_PX / (room - DIVIDER_PX)).min(0.5);
    (least, 1.0 - least)
}

/// The request's share of the width as it is drawn. The stored one is left as the reader set it,
/// so a window made small and wide again shows it as it was.
pub fn drawn_width_share(share: f64, room: f64) -> f64 {
    let (least, most) = share_limits(true, room);
    share.clamp(least, most)
}

/// The response's width in either view.
pub fn response_width(beside: bool, share: f64, room: f64) -> f64 {
    if beside {
        (room - DIVIDER_PX) * (1.0 - share)
    } else {
        room
    }
}

/// Whether a response of this width draws its header short. One not measured yet does not.
pub fn header_compact(width: f64) -> bool {
    width > 0.0 && width < HEADER_COMPACT_PX
}

pub fn records_compact(width: f64) -> bool {
    width > 0.0 && width < RECORDS_COMPACT_PX
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEAST_ROOM: f64 = 721.0;

    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 0.001
    }

    #[test]
    fn given_one_pixel_too_few_when_beside_is_chosen_then_the_response_stays_below() {
        assert!(!shown_beside(true, LEAST_ROOM - 1.0));
        assert!(shown_beside(true, LEAST_ROOM));
    }

    #[test]
    fn given_room_when_beside_is_not_chosen_then_the_response_stays_below() {
        assert!(!shown_beside(false, 1600.0));
    }

    #[test]
    fn given_an_exchange_not_measured_when_beside_is_chosen_then_nothing_is_beside_or_compact() {
        assert!(!shown_beside(true, 0.0));
        assert!(!header_compact(0.0));
        assert!(!records_compact(0.0));
    }

    #[test]
    fn given_the_command_column_when_open_then_the_room_is_what_it_leaves() {
        assert!(close(room(926.0, None), 926.0));
        assert!(close(room(925.0, Some(1.0 / 3.0)), 616.0));
        assert!(close(room(0.0, Some(0.5)), 0.0));
    }

    #[test]
    fn given_the_least_room_when_beside_then_the_limits_meet_at_one_half() {
        let (least, most) = share_limits(true, LEAST_ROOM);
        assert!(close(least, 0.5) && close(most, 0.5));
        assert!(close(drawn_width_share(0.9, LEAST_ROOM), 0.5));
    }

    #[test]
    fn given_less_than_the_least_room_when_a_share_is_drawn_then_it_is_one_half() {
        // Worked out in every window, the response below included, and a clamp whose least passes
        // its most panics.
        for room in [LEAST_ROOM - 1.0, 600.0, PANE_MIN_PX, 2.0] {
            let (least, most) = share_limits(true, room);
            assert!(least <= most, "{room}");
            assert!(close(drawn_width_share(0.9, room), 0.5), "{room}");
        }
    }

    #[test]
    fn given_more_room_when_beside_then_each_pane_keeps_its_least_width() {
        let (least, most) = share_limits(true, 926.0);
        assert!(close(least, 0.389) && close(most, 0.611));
        assert!(close(response_width(true, most, 926.0), PANE_MIN_PX));
    }

    #[test]
    fn given_the_response_below_when_dragged_then_the_limits_are_shares_of_the_height() {
        let (least, most) = share_limits(false, 926.0);
        assert!(close(least, REQUEST_MIN) && close(most, 1.0 - RESPONSE_MIN));
    }

    #[test]
    fn given_the_response_below_when_measured_then_it_is_as_wide_as_the_room() {
        assert!(close(response_width(false, 0.3, 800.0), 800.0));
    }

    #[test]
    fn given_a_narrow_response_when_drawn_then_the_records_shorten_after_the_header() {
        assert!(!header_compact(HEADER_COMPACT_PX) && header_compact(HEADER_COMPACT_PX - 1.0));
        assert!(!records_compact(RECORDS_COMPACT_PX) && records_compact(RECORDS_COMPACT_PX - 1.0));
    }
}
