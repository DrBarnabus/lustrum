#[cfg(test)]
mod tests;

use gpui_kit::{App, Window, WindowBounds};

use super::place::{Place, Screen, Spot};

/// What the system tells of a window that can be seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// `None` if the window is maximised or in full screen, and the system doesn't tell where it was before.
    pub spot: Option<Spot>,
    pub is_maximised: bool,
}

impl Seen {
    /// `None` for a window that is minimised or hidden.
    pub fn now(window: &Window, cx: &App) -> Option<Self> {
        #[cfg(windows)]
        if let Some(handle) = super::placement::Handle::of(window) {
            return handle.seen(window.is_fullscreen(), cx);
        }
        if !window.is_visible() {
            return None;
        }
        let told = window.window_bounds();
        let is_maximised = matches!(told, WindowBounds::Maximized(_));
        let fills_the_screen = is_maximised || window.is_fullscreen();
        // X11 then tells the size of the screen.
        let tells_spot = !fills_the_screen || told.get_bounds() != window.bounds();
        let screen = window.display(cx).map(|display| Screen::of(&*display));
        Some(Self {
            spot: tells_spot.then(|| Spot::new(told.get_bounds(), screen.as_ref())),
            is_maximised,
        })
    }
}

/// What to keep of a window's place.
///
/// Systems don't open a window exactly where they are asked to. As long as it is where it opened, what it was asked for
/// counts, or it would wander a little with every start.
#[derive(Debug, Default)]
pub struct Memory {
    asked_for: Option<Spot>,
    opened_at: Option<Spot>,
    is_open: bool,
    latest: Option<Place>,
    kept: Option<Place>,
}

impl Memory {
    pub fn new(left: Option<Place>) -> Self {
        Self {
            asked_for: left.as_ref().map(|left| left.spot.clone()),
            kept: left,
            ..Self::default()
        }
    }

    /// The first one has to be of a window that has opened, before anybody has moved it.
    pub fn look(&mut self, seen: Seen) {
        if !self.is_open {
            self.is_open = true;
            self.opened_at.clone_from(&seen.spot);
        }
        self.latest = self.spot_of(&seen).map(|spot| Place {
            spot,
            is_maximised: seen.is_maximised,
        });
    }

    /// `None` as long as nobody has chosen a place.
    fn spot_of(&self, seen: &Seen) -> Option<Spot> {
        let asked_for = || {
            let is_chosen = self.kept.is_some() || seen.is_maximised;
            let opened_at = self.opened_at.as_ref().filter(|_| is_chosen);
            self.asked_for.as_ref().or(opened_at).cloned()
        };
        match &seen.spot {
            Some(spot) if self.opened_at.as_ref() == Some(spot) => asked_for(),
            Some(spot) => Some(spot.clone()),
            None => self.kept.as_ref().map(|kept| kept.spot.clone()).or_else(asked_for),
        }
    }

    /// Returns what is new since the last time. Only for a window that has come to rest, because some systems tell its new
    /// size before they tell that it is maximised.
    pub fn rest(&mut self) -> Option<Place> {
        let latest = self.latest.take()?;
        let is_new = self.kept.as_ref() != Some(&latest);
        self.kept = Some(latest.clone());
        is_new.then_some(latest)
    }

    pub fn last(&self) -> Option<&Place> {
        self.latest.as_ref().or(self.kept.as_ref())
    }
}
