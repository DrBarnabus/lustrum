use jiff::Timestamp;
use lustrum_model::{DateRange, ReindexRequest};
use lustrum_protocol::{ClientError, RequestError};
use serde::Serialize;

use crate::{
    connection,
    dates::{self, DateArgument, LocalZone},
    failure::Failure,
    output::{self, Format, say},
};

#[derive(Debug, Serialize)]
struct Accepted {
    /// `None` for every source.
    source: Option<String>,
    /// `None` for no limit.
    since: Option<String>,
}

pub fn run(source: Option<String>, since: Option<DateArgument>, format: Format) -> Result<(), Failure> {
    let request = request(source.clone(), since, Timestamp::now(), || dates::local_zone().clone());
    let is_unknown_source = connection::ask(|client| match client.reindex(request.clone()) {
        Err(ClientError::Refused(RequestError::UnknownSource)) => Ok(true),
        answer => answer.map(|()| false),
    })?;
    if is_unknown_source {
        return Err(unknown_source(source.as_deref().unwrap_or_default()));
    }
    let since = request.dates.first.map(|date| date.to_string());
    if format == Format::Json {
        output::json("reindex", &Accepted { source, since })
    } else {
        say(&accepted_text(source.as_deref(), since.as_deref()))
    }
}

/// A time zone only matters, and is only looked for, if there is a date.
fn request(
    source: Option<String>,
    since: Option<DateArgument>,
    now: Timestamp,
    zone: impl FnOnce() -> LocalZone,
) -> ReindexRequest {
    let (first, time_zone) = match since.filter(|since| *since != DateArgument::All) {
        Some(since) => {
            let LocalZone { zone, name } = zone();
            (since.first_day(dates::today_in(&zone, now)), name)
        }
        None => (None, "UTC".to_owned()),
    };
    ReindexRequest {
        source,
        dates: DateRange { first, last: None },
        time_zone,
    }
}

fn accepted_text(source: Option<&str>, since: Option<&str>) -> String {
    let sources = source.map_or_else(
        || "all sources".to_owned(),
        |name| format!("source {}", output::one_line(name)),
    );
    let since = since.map(|date| format!(" since {date}")).unwrap_or_default();
    format!("Reading the files of {sources}{since} again. `lustrum status` shows when it has ended.")
}

fn unknown_source(name: &str) -> Failure {
    let message = format!("there is no source named {name}");
    match connection::ask(connection::status) {
        Ok(status) if status.sources.is_empty() => {
            Failure::not_found(message, "No source is configured. `lustrum status` shows the folders.")
        }
        Ok(status) => {
            let names: Vec<_> = status.sources.into_iter().map(|source| source.name).collect();
            Failure::not_found(message, format!("The sources are: {}", names.join(", ")))
        }
        Err(_) => Failure::not_found(message, "`lustrum status` lists the sources."),
    }
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;

    use super::*;

    #[test]
    fn a_date_is_local_to_the_zone_that_is_sent_with_it() {
        let zone = || LocalZone {
            zone: TimeZone::get("Pacific/Kiritimati").unwrap(),
            name: "Pacific/Kiritimati".to_owned(),
        };
        let now = "2026-01-01T10:00:00Z".parse().unwrap();

        let today = request(Some("home".to_owned()), Some("today".parse().unwrap()), now, zone);

        assert_eq!(today.source.as_deref(), Some("home"));
        assert_eq!(today.time_zone, "Pacific/Kiritimati");
        assert_eq!(today.dates.first, Some("2026-01-02".parse().unwrap()));
        assert_eq!(today.dates.last, None);
    }

    #[test]
    fn no_zone_is_looked_for_without_a_date() {
        for since in [None, Some(DateArgument::All)] {
            let request = request(None, since, Timestamp::UNIX_EPOCH, || panic!("a zone was looked for"));

            assert_eq!(
                (request.dates, request.time_zone.as_str()),
                (DateRange::default(), "UTC")
            );
        }
    }
}
