use gpui_kit::DevicePixels;
use proptest::{collection::vec, option, prelude::*, sample::select};

use super::*;
use crate::window::memory::{Memory, Seen};

const LAPTOP: (f32, f32, f32, f32) = (0.0, 0.0, 1920.0, 1080.0);
const LEFT: (f32, f32, f32, f32) = (-1920.0, 200.0, 1920.0, 1080.0);
const ABOVE: (f32, f32, f32, f32) = (300.0, -1440.0, 2560.0, 1440.0);

fn bounds((x, y, width, height): (f32, f32, f32, f32)) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

fn screen(id: u64, at: (f32, f32, f32, f32)) -> Screen {
    let bounds = bounds(at);
    Screen {
        id: DisplayId::new(id),
        uuid: Some(format!("screen {id}")),
        bounds,
        free: Bounds::new(bounds.origin, bounds.size - size(px(0.), px(48.))),
        scale: Some(1.0),
    }
}

/// The first one is the main one.
fn windows(all: &[Screen]) -> Screens {
    Screens {
        main: all.first().cloned(),
        all: all.to_vec(),
    }
}

/// Each screen begins at 0, wherever it is.
fn macos(all: &[Screen]) -> Screens {
    let all = all.iter().map(|screen| {
        let menu_bar = point(px(0.), px(25.));
        let bounds = Bounds::new(Point::default(), screen.bounds.size);
        let free = Bounds::new(menu_bar, screen.free.size);
        Screen {
            bounds,
            free,
            scale: None,
            ..screen.clone()
        }
    });
    let all = all.collect::<Vec<_>>();
    Screens {
        main: all.first().cloned(),
        all,
    }
}

fn three() -> [Screen; 3] {
    [screen(1, LAPTOP), screen(2, LEFT), screen(3, ABOVE)]
}

fn left(id: u64, x: f32, y: f32, width: f32, height: f32) -> Place {
    Place {
        spot: Spot {
            screen: Some(format!("screen {id}")),
            x,
            y,
            width,
            height,
        },
        is_maximised: false,
    }
}

fn windowed(at: (f32, f32, f32, f32), screen: Option<u64>) -> Opening {
    Opening {
        bounds: WindowBounds::Windowed(bounds(at)),
        screen: screen.map(DisplayId::new),
        scale: Some(1.0),
    }
}

#[test]
fn the_first_window_is_in_the_middle_of_the_main_screen_and_no_larger() {
    let screens = windows(&three());
    assert_eq!(screens.opening(None), windowed((280.0, 36.0, 1360.0, 960.0), None));
    let small = windows(&[screen(1, (0.0, 0.0, 1280.0, 720.0))]);
    assert_eq!(small.opening(None), windowed((0.0, 0.0, 1280.0, 672.0), None));
}

#[test]
fn it_opens_on_the_screen_where_it_was_left() {
    for (id, on_windows) in [
        (1, (100.0, 50.0, 1000.0, 700.0)),
        (2, (-1820.0, 250.0, 1000.0, 700.0)),
        (3, (400.0, -1390.0, 1000.0, 700.0)),
    ] {
        let left = left(id, 100.0, 50.0, 1000.0, 700.0);
        assert_eq!(windows(&three()).opening(Some(&left)), windowed(on_windows, Some(id)));
        assert_eq!(
            macos(&three()).opening(Some(&left)),
            Opening {
                scale: None,
                ..windowed((100.0, 50.0, 1000.0, 700.0), Some(id))
            }
        );
    }
}

#[test]
fn a_window_in_any_corner_stays_there_wherever_the_taskbar_is() {
    let whole = bounds(LEFT);
    for visible in [
        (-1920.0, 200.0, 1920.0, 1032.0),
        (-1920.0, 248.0, 1920.0, 1032.0),
        (-1872.0, 200.0, 1872.0, 1080.0),
        (-1920.0, 200.0, 1872.0, 1080.0),
    ] {
        for is_windows in [true, false] {
            let free = free_area(whole, bounds(visible), is_windows);
            let own = Screen {
                free,
                ..screen(2, LEFT)
            };
            let screens = windows(&[screen(1, LAPTOP), own.clone()]);
            let most = free.size - size(px(1000.), px(700.));
            for corner in [
                point(px(0.), px(0.)),
                point(most.width, px(0.)),
                point(px(0.), most.height),
                point(most.width, most.height),
            ] {
                let at = Bounds::new(free.origin + corner, size(px(1000.), px(700.)));
                let left = Place {
                    spot: Spot::new(at, Some(&own)),
                    is_maximised: false,
                };
                assert_eq!(
                    screens.opening(Some(&left)).bounds,
                    WindowBounds::Windowed(at),
                    "{visible:?}"
                );
            }
        }
    }
}

#[test]
fn windows_begins_to_count_beside_the_taskbar() {
    let below_a_taskbar = bounds((-1920.0, 248.0, 1920.0, 1032.0));
    let free = |is_windows| free_area(bounds(LEFT), below_a_taskbar, is_windows);
    assert_eq!(free(true), bounds((-1920.0, 200.0, 1920.0, 1032.0)));
    assert_eq!(free(false), below_a_taskbar);
}

#[test]
fn without_its_screen_it_opens_in_the_middle_of_the_main_one_and_no_larger() {
    let laptop = [screen(1, LAPTOP)];
    for screens in [windows(&laptop), macos(&laptop)] {
        let center = screens.main.as_ref().unwrap().free.center();
        for (kept, opened) in [
            (size(px(1000.), px(700.)), size(px(1000.), px(700.))),
            (size(px(2500.), px(1300.)), size(px(1920.), px(1032.))),
        ] {
            let left = left(2, 10.0, 10.0, kept.width.into(), kept.height.into());
            let expected = Opening {
                bounds: WindowBounds::Windowed(Bounds::centered_at(center, opened)),
                screen: None,
                scale: screens.main.as_ref().unwrap().scale,
            };
            assert_eq!(screens.opening(Some(&left)), expected);
        }
    }
}

#[test]
fn a_window_that_nobody_could_drag_opens_in_the_middle() {
    let middle = |width, height| windowed(((1920.0 - width) / 2.0, (1032.0 - height) / 2.0, width, height), None);
    let screens = windows(&[screen(1, LAPTOP)]);
    for (x, y, stays) in [
        (1760.0, 100.0, true),
        (1761.0, 100.0, false),
        (-840.0, 100.0, true),
        (-841.0, 100.0, false),
        (100.0, 998.0, true),
        (100.0, 1000.0, false),
        (100.0, 0.0, true),
        (100.0, -2.0, false),
        (5000.0, 100.0, false),
        (100.0, -5000.0, false),
    ] {
        let opening = screens.opening(Some(&left(1, x, y, 1000.0, 700.0)));
        let expected = if stays {
            windowed((x, y, 1000.0, 700.0), Some(1))
        } else {
            middle(1000.0, 700.0)
        };
        assert_eq!(opening, expected, "{x}, {y}");
    }
}

#[test]
fn on_windows_the_title_bar_may_be_on_the_screen_beside_it() {
    let screens = windows(&three());
    let title_bar_is_above = left(1, 500.0, -300.0, 1000.0, 900.0);
    let opening = screens.opening(Some(&title_bar_is_above));
    assert_eq!(opening, windowed((500.0, -300.0, 1000.0, 900.0), Some(1)));

    let without_the_one_above = windows(&[screen(1, LAPTOP)]);
    let opening = without_the_one_above.opening(Some(&title_bar_is_above));
    assert_eq!(opening, windowed((460.0, 66.0, 1000.0, 900.0), None));
}

#[test]
fn what_lies_beside_a_window_is_told_by_the_pixels_of_the_screens() {
    let main = Screen {
        scale: Some(2.0),
        ..screen(1, LAPTOP)
    };
    let above = screen(2, (0.0, -1080.0, 1920.0, 1080.0));
    let screens = windows(&[main, above]);
    for (x, stays) in [(100.0, true), (800.0, true), (801.0, false), (1000.0, false)] {
        let opening = screens.opening(Some(&left(1, x, -300.0, 1000.0, 900.0)));
        assert_eq!(opening.screen.is_some(), stays, "{x}");
        assert_eq!(opening.scale, Some(2.0));
    }
}

#[test]
fn a_screen_with_another_scale_keeps_the_size() {
    let left = left(2, 100.0, 50.0, 1000.0, 700.0);
    let rescaled = windows(&[screen(1, LAPTOP), screen(2, (-1280.0, 133.0, 1280.0, 720.0))]);
    let opening = rescaled.opening(Some(&left));
    assert_eq!(opening, windowed((-1180.0, 183.0, 1000.0, 700.0), Some(2)));
}

#[test]
fn a_maximised_window_keeps_the_size_that_it_had_before() {
    let screens = windows(&three());
    let maximised = |id| Place {
        is_maximised: true,
        ..left(id, 100.0, 50.0, 1000.0, 700.0)
    };
    let there = bounds((-1820.0, 250.0, 1000.0, 700.0));
    let opening = screens.opening(Some(&maximised(2)));
    assert_eq!(opening.bounds, WindowBounds::Maximized(there));
    assert_eq!(opening.screen, Some(DisplayId::new(2)));

    let middle = bounds((460.0, 166.0, 1000.0, 700.0));
    let opening = screens.opening(Some(&maximised(9)));
    assert_eq!(opening.bounds, WindowBounds::Maximized(middle));
}

#[test]
fn impossible_numbers_are_told_from_unusual_ones() {
    for (x, y, width, height, is_possible) in [
        (100.0, 50.0, 1000.0, 700.0, true),
        (-7000.0, -3000.0, 11_520.0, 2160.0, true),
        (100.0, 50.0, 0.0, 700.0, false),
        (100.0, 50.0, 1000.0, -700.0, false),
        (100.0, 50.0, 1e9, 700.0, false),
        (100.0, 50.0, f32::INFINITY, 700.0, false),
        (1e9, 50.0, 1000.0, 700.0, false),
        (100.0, f32::NEG_INFINITY, 1000.0, 700.0, false),
        (f32::NAN, 50.0, 1000.0, 700.0, false),
        (100.0, 50.0, 1000.0, f32::NAN, false),
    ] {
        let spot = left(1, x, y, width, height).spot;
        assert_eq!(spot.is_possible(), is_possible, "{spot:?}");
    }
}

#[test]
fn no_window_opens_smaller_than_a_person_can_make_it() {
    let tiny = windows(&three()).opening(Some(&left(1, 100.0, 50.0, 1.0, 1.0)));
    assert_eq!(tiny, windowed((100.0, 50.0, 900.0, 520.0), Some(1)));
}

/// As on Wayland.
#[test]
fn without_a_main_screen_only_the_size_comes_back() {
    let screens = Screens {
        main: None,
        all: vec![Screen {
            uuid: None,
            scale: None,
            ..screen(1, LAPTOP)
        }],
    };
    let unknown = Place {
        spot: Spot {
            screen: None,
            ..left(1, 300.0, 200.0, 1000.0, 700.0).spot
        },
        is_maximised: false,
    };
    let opening = screens.opening(Some(&unknown));
    let expected = Opening {
        scale: None,
        ..windowed((0.0, 0.0, 1000.0, 700.0), None)
    };
    assert_eq!(opening, expected);
}

/// Where a window opens that is asked for a place.
#[derive(Debug, Clone, Copy)]
enum System {
    Exact,
    /// GPUI adds 2 pixels of the screen.
    X11,
}

type InPixels = Bounds<DevicePixels>;

impl System {
    fn open(self, at: Bounds<Pixels>, scale: f32) -> InPixels {
        self.shift(at.to_device_pixels(scale))
    }

    fn shift(self, mut window: InPixels) -> InPixels {
        if let Self::X11 = self {
            window.origin.x += 2.into();
        }
        window
    }
}

fn in_pixels(x: i32, y: i32, width: i32, height: i32) -> InPixels {
    Bounds::new(point(x.into(), y.into()), size(width.into(), height.into()))
}

prop_compose! {
    fn moves()(x in -20..20_i32, y in 0..20_i32, width in -20..20_i32, height in -20..20_i32) -> InPixels {
        in_pixels(x, y, width, height)
    }
}

proptest! {
    #[test]
    fn a_window_opens_where_the_last_one_was_left_and_wanders_no_further(
        scale in select(vec![1.0_f32, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0]),
        system in select(vec![System::Exact, System::X11]),
        is_maximised: bool,
        x in 400..900_i32,
        y in 40..300_i32,
        starts in vec(option::of(moves()), 10),
    ) {
        let whole = in_pixels(-3840, 523, 3840, 2160).to_pixels(scale);
        let own = Screen { bounds: whole, free: whole, scale: Some(scale), ..screen(2, LEFT) };
        let screens = windows(&[screen(1, LAPTOP), own.clone()]);
        let place = |window: InPixels| Place { spot: Spot::new(window.to_pixels(scale), Some(&own)), is_maximised };
        let mut left = in_pixels(x - 3840, y + 523, 2900, 1800);
        let mut file = serde_json::to_string(&place(left)).unwrap();

        for moved in starts {
            let kept = serde_json::from_str::<Place>(&file).unwrap();
            let opening = screens.opening(Some(&kept));
            prop_assert_eq!(opening.screen, Some(own.id));
            let window = system.open(opening.bounds.get_bounds(), scale);
            prop_assert_eq!(window, system.shift(left));

            let mut memory = Memory::new(Some(kept));
            let mut look = |window| {
                let place = place(window);
                memory.look(Seen { spot: Some(place.spot), is_maximised });
                memory.rest()
            };
            prop_assert_eq!(look(window), None);
            if let Some(by) = moved.filter(|by| *by != in_pixels(0, 0, 0, 0)) {
                left = Bounds::new(window.origin + by.origin, window.size + by.size);
                prop_assert_eq!(look(left), Some(place(left)));
            }
            let before = file;
            file = serde_json::to_string(memory.last().unwrap()).unwrap();
            prop_assert_eq!(moved.is_none(), file == before);
        }
    }
}
