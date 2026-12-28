//! The system's time zone, in which times and dates are local.

use std::sync::OnceLock;

use jiff::tz::TimeZone;

use crate::output;

/// `None` if the zone has no name.
fn named(zone: TimeZone) -> Option<TimeZone> {
    let has_name = !zone.is_unknown() && zone.iana_name().is_some();
    has_name.then_some(zone)
}

/// The system's time zone, or UTC with a warning, given once, if its name can't be told.
pub fn local_zone() -> &'static TimeZone {
    static ZONE: OnceLock<TimeZone> = OnceLock::new();
    ZONE.get_or_init(|| {
        named(TimeZone::system()).unwrap_or_else(|| {
            output::warn(
                "the name of the system's time zone can't be told, so dates and times are in UTC. Set TZ to a name such \
                 as Europe/London.",
            );
            TimeZone::UTC
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_zone_with_a_name_can_be_used() {
        let rules = TimeZone::posix("GMT0BST,M3.5.0/1,M10.5.0").unwrap();

        assert!(named(TimeZone::get("Europe/London").unwrap()).is_some());
        assert!(named(rules).is_none());
        assert!(named(TimeZone::unknown()).is_none());
    }
}
