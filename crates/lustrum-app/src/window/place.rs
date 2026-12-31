#[cfg(test)]
mod tests;

use gpui_kit::{
    App, Bounds, DisplayId, Pixels, PlatformDisplay, Point, Size, WindowBounds, component::TITLE_BAR_HEIGHT, point, px,
    size,
};
use serde::{Deserialize, Serialize};

pub const FIRST_SIZE: Size<Pixels> = size(px(1360.), px(960.));
pub const LEAST_SIZE: Size<Pixels> = size(px(900.), px(520.));

/// How much of the title bar's width has to be on a screen, so that there is something to drag beside the buttons.
const LEAST_GRIP: Pixels = px(160.);
/// What is less than a pixel of the screen comes from calculating with fractions.
const TOLERANCE: Pixels = px(1.);
/// Neither Windows nor X11 can put a window any further away.
const FARTHEST: f32 = 32_768.0;
/// No graphics card draws a larger window.
const LARGEST: f32 = 16_384.0;

/// Where a window is while it is neither maximised nor in full screen, in logical pixels from the top left of its screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    /// `None` if the system doesn't tell.
    pub screen: Option<String>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Spot {
    pub fn new(bounds: Bounds<Pixels>, screen: Option<&Screen>) -> Self {
        let origin = bounds.origin - screen.map_or_else(Point::default, |screen| screen.bounds.origin);
        Self {
            screen: screen.and_then(|screen| screen.uuid.clone()),
            x: origin.x.into(),
            y: origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        }
    }

    pub fn is_possible(&self) -> bool {
        [self.x, self.y].iter().all(|place| place.abs() <= FARTHEST)
            && [self.width, self.height]
                .iter()
                .all(|&side| side > 0.0 && side <= LARGEST)
    }

    fn size(&self) -> Size<Pixels> {
        size(px(self.width), px(self.height))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    #[serde(flatten)]
    pub spot: Spot,
    pub is_maximised: bool,
}

#[derive(Debug, Clone)]
pub struct Screen {
    id: DisplayId,
    uuid: Option<String>,
    bounds: Bounds<Pixels>,
    /// What the taskbar, the Dock and the menu bar leave free, as places of windows are given.
    free: Bounds<Pixels>,
    /// Pixels of the screen for each logical one, if the screens lie beside each other in those, as only on Windows.
    pub scale: Option<f32>,
}

impl Screen {
    pub fn of(display: &dyn PlatformDisplay) -> Self {
        let bounds = display.bounds();
        Self {
            id: display.id(),
            uuid: display.uuid().ok().map(|uuid| uuid.to_string()),
            bounds,
            free: free_area(bounds, display.visible_bounds(), cfg!(windows)),
            #[cfg(windows)]
            scale: super::placement::scale_of(display.id()),
            #[cfg(not(windows))]
            scale: None,
        }
    }
}

/// Windows gives the place of a window as if the free area began at the corner of the screen, wherever the taskbar is.
fn free_area(screen: Bounds<Pixels>, visible: Bounds<Pixels>, is_windows: bool) -> Bounds<Pixels> {
    if is_windows {
        Bounds::new(screen.origin, visible.size)
    } else {
        visible
    }
}

#[derive(Debug, Clone)]
pub struct Screens {
    main: Option<Screen>,
    all: Vec<Screen>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opening {
    pub bounds: WindowBounds,
    /// `None` for the main one.
    pub screen: Option<DisplayId>,
    /// See [`Screen::scale`].
    pub scale: Option<f32>,
}

impl Screens {
    pub fn of(cx: &App) -> Self {
        Self {
            main: cx.primary_display().map(|display| Screen::of(&*display)),
            all: cx.displays().iter().map(|display| Screen::of(&**display)).collect(),
        }
    }

    /// Where the window was left, or else in the middle of the main screen and no larger than that.
    pub fn opening(&self, left: Option<&Place>) -> Opening {
        let size = left.map_or(FIRST_SIZE, |left| left.spot.size().max(&LEAST_SIZE));
        let there = left.and_then(|left| self.there(&left.spot, size));
        let (bounds, screen) = there.map_or_else(
            || (self.in_the_middle(size), None),
            |(bounds, screen)| (bounds, Some(screen)),
        );
        let bounds = if left.is_some_and(|left| left.is_maximised) {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        };
        Opening {
            bounds,
            screen: screen.map(|screen| screen.id),
            scale: screen.or(self.main.as_ref()).and_then(|screen| screen.scale),
        }
    }

    /// `None` if a person couldn't drag it from there, or if the screen is gone.
    fn there(&self, spot: &Spot, size: Size<Pixels>) -> Option<(Bounds<Pixels>, &Screen)> {
        let own = self
            .all
            .iter()
            .find(|screen| screen.uuid.is_some() && screen.uuid == spot.screen)?;
        let bounds = Bounds::new(own.bounds.origin + point(px(spot.x), px(spot.y)), size);
        let can_be_dragged = self
            .all
            .iter()
            .filter(|screen| screen.id == own.id || screen.scale.is_some())
            .any(|screen| has_title_bar(screen, bounds, own.scale));
        can_be_dragged.then_some((bounds, own))
    }

    fn in_the_middle(&self, size: Size<Pixels>) -> Bounds<Pixels> {
        match &self.main {
            Some(main) => Bounds::centered_at(main.free.center(), size.min(&main.free.size)),
            None => Bounds::new(Point::default(), size),
        }
    }
}

fn has_title_bar(screen: &Screen, window: Bounds<Pixels>, scale: Option<f32>) -> bool {
    let scale = scale.unwrap_or(1.);
    let title_bar = Bounds::new(window.origin, size(window.size.width, TITLE_BAR_HEIGHT));
    let on_screen = title_bar
        .scale(scale)
        .intersect(&screen.free.scale(screen.scale.unwrap_or(1.)))
        .size;
    on_screen.width >= LEAST_GRIP.scale(scale) && on_screen.height >= (TITLE_BAR_HEIGHT - TOLERANCE).scale(scale)
}
