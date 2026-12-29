use std::ops::Range;

use lustrum_model::Timestamp;

pub const SHORTEST_MS: f64 = 1000.0;

/// Always within the session, and never shorter than [`SHORTEST_MS`].
#[derive(Debug, Clone, PartialEq)]
pub struct Zoom {
    whole: Range<f64>,
    shown: Range<f64>,
}

impl Zoom {
    pub fn new(session: &Range<Timestamp>) -> Self {
        let whole = whole(session);
        Self {
            shown: whole.clone(),
            whole,
        }
    }

    /// With `follows_the_end`, a part that reaches the end moves along as the session grows.
    pub fn set_session(&mut self, session: &Range<Timestamp>, follows_the_end: bool) {
        let was_whole = self.is_whole();
        let was_at_end = self.shown.end >= self.whole.end;
        let grown_by = whole(session).end - self.whole.end;
        self.whole = whole(session);
        if was_whole {
            self.fit();
        } else if follows_the_end && was_at_end {
            self.show(self.shown.start + grown_by..self.shown.end + grown_by);
        } else {
            self.show(self.shown.clone());
        }
    }

    pub fn shown(&self) -> &Range<f64> {
        &self.shown
    }

    pub fn is_whole(&self) -> bool {
        self.shown == self.whole
    }

    pub fn is_closest(&self) -> bool {
        self.length() <= SHORTEST_MS
    }

    pub fn fit(&mut self) {
        self.shown = self.whole.clone();
    }

    pub fn zoom(&mut self, factor: f64, anchor: f64) {
        let anchor = anchor.clamp(0.0, 1.0);
        let fixed = self.shown.start + anchor * self.length();
        let length = (self.length() / factor).clamp(SHORTEST_MS, length(&self.whole));
        let start = fixed - anchor * length;
        self.show(start..start + length);
    }

    pub fn hold(&mut self, at: f64, share: f64) {
        let start = at - share * self.length();
        self.show(start..start + self.length());
    }

    pub fn pan(&mut self, share: f64) {
        let by = share * self.length();
        self.show(self.shown.start + by..self.shown.end + by);
    }

    pub fn shares(&self) -> Range<f64> {
        let share = |at: f64| (at - self.whole.start) / length(&self.whole);
        share(self.shown.start)..share(self.shown.end)
    }

    pub fn set_start(&mut self, share: f64) {
        let latest = self.shown.end - SHORTEST_MS;
        self.shown.start = self.at_share(share).min(latest).max(self.whole.start);
    }

    pub fn set_end(&mut self, share: f64) {
        let earliest = self.shown.start + SHORTEST_MS;
        self.shown.end = self.at_share(share).max(earliest).min(self.whole.end);
    }

    pub fn centre_on(&mut self, share: f64) {
        let half = self.length() / 2.0;
        let middle = self.at_share(share);
        self.show(middle - half..middle + half);
    }

    pub fn reveal(&mut self, range: &Range<Timestamp>) {
        let room = self.length() / 20.0;
        let (start, end) = (range.start as f64, range.end as f64);
        let is_shown = start >= self.shown.start && end <= self.shown.end;
        let fills_it = start <= self.shown.start && end >= self.shown.end;
        if is_shown || fills_it {
            return;
        }
        let latest_start = start - room;
        let earliest_start = (end + room - self.length()).min(latest_start);
        let start = self.shown.start.clamp(earliest_start, latest_start);
        self.show(start..start + self.length());
    }

    pub fn focus_on(&mut self, range: &Range<Timestamp>) {
        const SMALLEST_SHARE: f64 = 0.02;
        const SHORTEST_SURROUNDINGS_MS: f64 = 60_000.0;
        const ROOM: f64 = 1.2;
        let (start, end) = (range.start as f64, range.end as f64);
        let closest = ((end - start) / SMALLEST_SHARE).max(SHORTEST_SURROUNDINGS_MS);
        let length = self.length().min(closest).max((end - start) * ROOM);
        let middle = f64::midpoint(start, end);
        self.show(middle - length / 2.0..middle + length / 2.0);
    }

    fn at_share(&self, share: f64) -> f64 {
        self.whole.start + share.clamp(0.0, 1.0) * length(&self.whole)
    }

    fn length(&self) -> f64 {
        length(&self.shown)
    }

    fn show(&mut self, range: Range<f64>) {
        let longest = length(&self.whole);
        let length = length(&range).clamp(SHORTEST_MS, longest);
        if length >= longest {
            self.fit();
            return;
        }
        let latest = self.whole.end - length;
        self.shown = if range.start >= latest {
            latest..self.whole.end
        } else {
            let start = range.start.max(self.whole.start);
            start..start + length
        };
    }
}

fn whole(session: &Range<Timestamp>) -> Range<f64> {
    let (start, end) = (session.start as f64, session.end as f64);
    start..end.max(start + SHORTEST_MS)
}

fn length(range: &Range<f64>) -> f64 {
    range.end - range.start
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scale {
    shown: Range<f64>,
    pixels_per_ms: f64,
    width: i32,
}

const MARGIN: f64 = 100.0;

impl Scale {
    pub fn new(shown: &Range<f64>, width: i32) -> Self {
        let width = width.max(1);
        Self {
            shown: shown.clone(),
            pixels_per_ms: f64::from(width) / length(shown).max(f64::MIN_POSITIVE),
            width,
        }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    /// What is far outside is put only a little outside.
    pub fn position(&self, at: Timestamp) -> f64 {
        self.position_of(at as f64)
    }

    pub fn position_of(&self, at: f64) -> f64 {
        ((at - self.shown.start) * self.pixels_per_ms).clamp(-MARGIN, f64::from(self.width) + MARGIN)
    }

    /// The very end of what is shown is still on the last pixel, because sessions end with something that happened.
    pub fn pixel(&self, at: Timestamp) -> i32 {
        if at as f64 == self.shown.end {
            return self.width - 1;
        }
        self.position(at).floor() as i32
    }

    pub fn pixel_after(&self, at: Timestamp) -> i32 {
        self.position(at).ceil() as i32
    }

    pub fn time(&self, position: f64) -> f64 {
        self.shown.start + position / self.pixels_per_ms
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const MINUTE: Timestamp = 60_000;
    const HOUR: Timestamp = 60 * MINUTE;

    #[derive(Debug, Clone)]
    enum Step {
        Zoom(f64, f64),
        Pan(f64),
        Start(f64),
        End(f64),
        Centre(f64),
        Reveal(Range<Timestamp>),
        FocusOn(Range<Timestamp>),
        Grow(Timestamp),
    }

    fn moment() -> impl Strategy<Value = Range<Timestamp>> {
        (0..10 * HOUR, 0..HOUR).prop_map(|(start, length)| start..start + length)
    }

    fn step() -> impl Strategy<Value = Step> {
        let share = -0.5..1.5;
        prop_oneof![
            (0.001..1000.0, share.clone()).prop_map(|(factor, anchor)| Step::Zoom(factor, anchor)),
            (-5.0..5.0).prop_map(Step::Pan),
            share.clone().prop_map(Step::Start),
            share.clone().prop_map(Step::End),
            share.prop_map(Step::Centre),
            moment().prop_map(Step::Reveal),
            moment().prop_map(Step::FocusOn),
            (0..HOUR).prop_map(Step::Grow),
        ]
    }

    proptest! {
        #[test]
        fn whatever_is_done_it_stays_within_the_session_and_far_enough_away(
            length in 0..10 * HOUR,
            steps in prop::collection::vec(step(), 1..40),
        ) {
            let mut session = 0..length;
            let mut zoom = Zoom::new(&session);
            for step in steps {
                match step {
                    Step::Zoom(factor, anchor) => zoom.zoom(factor, anchor),
                    Step::Pan(share) => zoom.pan(share),
                    Step::Start(share) => zoom.set_start(share),
                    Step::End(share) => zoom.set_end(share),
                    Step::Centre(share) => zoom.centre_on(share),
                    Step::Reveal(range) => zoom.reveal(&range),
                    Step::FocusOn(range) => zoom.focus_on(&range),
                    Step::Grow(by) => {
                        session.end += by;
                        zoom.set_session(&session, false);
                    }
                }
                let whole = whole(&session);
                let shown = zoom.shown();
                prop_assert!(shown.start >= whole.start && shown.end <= whole.end, "{shown:?} in {whole:?}");
                prop_assert!(shown.end - shown.start >= SHORTEST_MS - 1e-3, "{shown:?}");
            }
        }

        #[test]
        fn the_moment_under_the_pointer_stays_there(
            closer in 1.0..50.0,
            pan in -20.0..20.0,
            factor in 0.02..50.0,
            anchor in 0.0..1.0,
        ) {
            let mut zoom = Zoom::new(&(0..10 * HOUR));
            zoom.zoom(closer, 0.5);
            zoom.pan(pan);
            let at = |zoom: &Zoom| zoom.shown.start + anchor * zoom.length();
            let before = at(&zoom);
            zoom.zoom(factor, anchor);
            let shown = zoom.shown.clone();
            let is_at_an_end = shown.start == zoom.whole.start || shown.end == zoom.whole.end;
            prop_assert!(is_at_an_end || (at(&zoom) - before).abs() < 1.0);
            if shown.start > zoom.whole.start {
                prop_assert!(at(&zoom) <= before + 1.0);
            }
            if shown.end < zoom.whole.end {
                prop_assert!(at(&zoom) >= before - 1.0);
            }
        }

        #[test]
        fn zooming_at_the_end_keeps_the_end_in_sight(factors in prop::collection::vec(1.01..5.0, 1..12)) {
            let mut zoom = Zoom::new(&(1_797_948_000_000..1_797_948_000_007 + 10 * HOUR));
            for factor in factors {
                zoom.zoom(factor, 1.0);
            }
            prop_assert_eq!(zoom.shown.end, zoom.whole.end);
        }

        #[test]
        fn a_moment_is_held_where_it_is_put(at in 0..10 * HOUR, share in 0.0..1.0, factor in 1.0..1000.0) {
            let mut zoom = Zoom::new(&(0..10 * HOUR));
            zoom.zoom(factor, 0.5);
            let length = zoom.length();
            zoom.hold(at as f64, share);
            prop_assert!((zoom.length() - length).abs() < 1e-3);
            let is_at_an_end = zoom.shown.start == 0.0 || zoom.shown.end == zoom.whole.end;
            let held = zoom.shown.start + share * length;
            prop_assert!(is_at_an_end || (held - at as f64).abs() < 1.0);
        }

        #[test]
        fn a_position_leads_back_to_its_time(at in 0..HOUR, width in 1..4000) {
            let scale = Scale::new(&(0.0..HOUR as f64), width);
            prop_assert!((scale.time(scale.position(at)) - at as f64).abs() < 0.01);
        }

        #[test]
        fn what_is_revealed_is_shown(range in moment(), factor in 1.0..100.0, anchor in 0.0..1.0) {
            let mut zoom = Zoom::new(&(0..11 * HOUR));
            zoom.zoom(factor, anchor);
            let before = zoom.clone();
            zoom.reveal(&range);
            let (start, end) = (range.start as f64, range.end as f64);
            prop_assert!(start <= zoom.shown.end && end >= zoom.shown.start);
            if end - start < 0.9 * zoom.length() {
                prop_assert!(start >= zoom.shown.start - 1e-3 && end <= zoom.shown.end + 1e-3);
            }
            prop_assert!((zoom.length() - before.length()).abs() < 1e-3);
        }
    }

    #[test]
    fn a_session_without_length_still_has_a_width() {
        let zoom = Zoom::new(&(5..5));
        assert_eq!(*zoom.shown(), 5.0..5.0 + SHORTEST_MS);
        assert!(zoom.is_whole() && zoom.is_closest());
    }

    #[test]
    fn the_end_of_what_is_shown_is_on_the_last_pixel() {
        let mut zoom = Zoom::new(&(0..10 * HOUR));
        zoom.zoom(7.0, 0.3);
        zoom.pan(100.0);
        let scale = Scale::new(zoom.shown(), 300);
        assert_eq!(scale.pixel(10 * HOUR), 299);
        assert_eq!(scale.pixel_after(10 * HOUR), 300);
        assert!(scale.pixel(10 * HOUR + MINUTE) >= 300);
    }

    #[test]
    fn a_growing_session_moves_only_what_was_whole() {
        let mut whole = Zoom::new(&(0..HOUR));
        let mut part = whole.clone();
        part.zoom(2.0, 0.0);
        let shown = part.shown().clone();
        for zoom in [&mut whole, &mut part] {
            zoom.set_session(&(0..2 * HOUR), false);
        }
        assert!(whole.is_whole());
        assert_eq!(*part.shown(), shown);
    }

    #[test]
    fn a_short_call_is_brought_closer_and_a_long_one_fits() {
        let mut zoom = Zoom::new(&(0..10 * HOUR));
        zoom.focus_on(&(HOUR..HOUR + 100));
        assert_eq!(zoom.length(), 60_000.0);

        zoom.focus_on(&(HOUR..3 * HOUR));
        let shown = zoom.shown();
        assert!(shown.start < HOUR as f64 && shown.end > 3.0 * HOUR as f64);
    }
}
