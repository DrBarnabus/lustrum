use super::*;

fn spot(x: f32, width: f32) -> Spot {
    Spot {
        screen: Some("a screen".to_owned()),
        x,
        y: 20.0,
        width,
        height: 700.0,
    }
}

fn place(x: f32, width: f32) -> Place {
    Place {
        spot: spot(x, width),
        is_maximised: false,
    }
}

fn maximised(x: f32, width: f32) -> Place {
    Place {
        is_maximised: true,
        ..place(x, width)
    }
}

fn seen(place: Place) -> Seen {
    Seen {
        spot: Some(place.spot),
        is_maximised: place.is_maximised,
    }
}

#[test]
fn a_first_window_that_nobody_touches_leaves_nothing() {
    let mut memory = Memory::new(None);
    memory.look(seen(place(10.0, 1000.0)));
    assert_eq!(memory.rest(), None);
    assert_eq!(memory.last(), None);

    memory.look(seen(maximised(10.0, 1000.0)));
    assert_eq!(memory.rest(), Some(maximised(10.0, 1000.0)));
}

#[test]
fn a_window_that_is_moved_back_to_where_it_opened_is_kept_there() {
    for (left, back) in [
        (None, place(12.0, 1000.0)),
        (Some(place(10.0, 1000.0)), place(10.0, 1000.0)),
    ] {
        let mut memory = Memory::new(left);
        memory.look(seen(place(12.0, 1000.0)));
        memory.rest();
        memory.look(seen(place(300.0, 1000.0)));
        assert_eq!(memory.rest(), Some(place(300.0, 1000.0)));

        memory.look(seen(place(12.0, 1000.0)));
        assert_eq!(memory.rest(), Some(back));
    }
}

#[test]
fn the_same_place_on_another_screen_is_a_move() {
    let mut memory = Memory::new(Some(place(10.0, 1000.0)));
    memory.look(seen(place(10.0, 1000.0)));
    let mut there = place(10.0, 1000.0);
    there.spot.screen = Some("another screen".to_owned());

    memory.look(seen(there.clone()));

    assert_eq!(memory.rest(), Some(there));
}

/// X11 tells the new size first, and never the one from before.
#[test]
fn what_is_told_while_a_window_is_being_maximised_does_not_count() {
    let mut memory = Memory::new(None);
    memory.look(seen(place(10.0, 1000.0)));
    memory.look(seen(place(50.0, 1100.0)));
    assert_eq!(memory.rest(), Some(place(50.0, 1100.0)));

    memory.look(seen(place(0.0, 1920.0)));
    memory.look(Seen {
        spot: None,
        is_maximised: true,
    });

    assert_eq!(memory.rest(), Some(maximised(50.0, 1100.0)));
}

#[test]
fn a_window_that_opens_maximised_keeps_the_size_from_before() {
    let mut memory = Memory::new(Some(maximised(10.0, 1000.0)));
    let unknown = Seen {
        spot: None,
        is_maximised: true,
    };
    memory.look(unknown);
    assert_eq!(memory.rest(), None);
    assert_eq!(memory.last(), Some(&maximised(10.0, 1000.0)));

    memory.look(seen(place(10.0, 1000.0)));
    assert_eq!(memory.rest(), Some(place(10.0, 1000.0)));
}

#[test]
fn a_move_that_has_not_come_to_rest_counts_at_the_end() {
    let mut memory = Memory::new(Some(place(10.0, 1000.0)));
    memory.look(seen(place(10.0, 1000.0)));
    memory.rest();
    memory.look(seen(place(50.0, 1000.0)));
    assert_eq!(memory.last(), Some(&place(50.0, 1000.0)));
}
