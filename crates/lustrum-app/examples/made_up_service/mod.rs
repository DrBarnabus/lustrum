//! A service that isn't there, and what it answers.

#[path = "../../../lustrum-format/src/problems/healthy.rs"]
mod healthy;
mod sessions;

use std::{env, future, sync::Arc};

use futures_lite::{StreamExt, stream};
use healthy::{AT, healthy};
use jiff::{Timestamp, tz::TimeZone};
use lustrum_app::data::{Answering, Connector, Link, Surroundings, Told};
use lustrum_model::{
    ConfigurationProblem, ConfigurationProblemKind, LiveUpdate, Place, Remaining, ServiceStatus, SessionDetail,
    SourceState,
};
use lustrum_protocol::{Answer, ClientError, Fresh, Freshness, Hello, PROTOCOL_VERSION, Request, ServiceError};

const FRESHNESS: Freshness = Freshness {
    changed_at: Some(AT),
    is_importing: false,
};

/// What the arguments ask for.
pub fn surroundings(arguments: &[String], session: Option<SessionDetail>) -> Surroundings {
    let is_given = |name: &str| arguments.iter().any(|argument| argument == name);
    // A release build would otherwise find an installed copy.
    if is_given("own") && env::var_os("LUSTRUM_HOME").is_some_and(|home| !home.is_empty()) {
        return Surroundings::own();
    }
    let connector: Connector = if is_given("away") {
        Arc::new(|| Box::pin(future::ready(Err(ServiceError::Failed { logs: "logs".into() }))))
    } else if is_given("updated") {
        Arc::new(|| Box::pin(future::ready(Err(of_a_newer_version()))))
    } else {
        let status = if is_given("importing") {
            importing()
        } else if is_given("unwell") {
            unwell()
        } else {
            well()
        };
        let session_count = if is_given("many") { 20_000 } else { 15 };
        let is_wide_wanted = is_given("wide");
        let session = session.map(Arc::new);
        Arc::new(move || {
            let service = Arc::new(MadeUp {
                status: status.clone(),
                session_count,
                is_wide: is_wide_wanted,
                session: session.clone(),
            });
            Box::pin(future::ready(Ok(service as Arc<dyn Link>)))
        })
    };
    Surroundings {
        connector,
        clock: Arc::new(|| {
            Timestamp::from_millisecond(AT)
                .unwrap_or_default()
                .to_zoned_datetime(TimeZone::UTC)
        }),
        instant: Arc::new(|| Timestamp::from_millisecond(AT).unwrap_or_default()),
        state_folder: Arc::new(|| None),
    }
}

struct MadeUp {
    status: ServiceStatus,
    session_count: usize,
    is_wide: bool,
    /// What every session that is asked for holds.
    session: Option<Arc<SessionDetail>>,
}

impl Link for MadeUp {
    fn program_version(&self) -> String {
        self.status.program_version.clone()
    }

    fn ask(&self, request: Request, _: &str) -> Answering {
        let value = match request {
            Request::Status => Answer::Status(Box::new(self.status.clone())),
            Request::Sessions(request) => Answer::Sessions(sessions::page(&request, self.session_count, self.is_wide)),
            Request::Session(request) => {
                let Some(session) = &self.session else {
                    return Box::pin(future::pending());
                };
                let mut session = SessionDetail::clone(session);
                session.summary.session.id = request.id;
                Answer::Session(Box::new(session))
            }
            _ => return Box::pin(future::pending()),
        };
        let freshness = FRESHNESS;
        Box::pin(future::ready(Ok(Fresh { freshness, value })))
    }

    fn changes(&self) -> Told<Freshness> {
        Box::pin(stream::once(Ok(FRESHNESS)).chain(stream::pending()))
    }

    fn live(&self) -> Told<LiveUpdate> {
        Box::pin(stream::once(Ok(LiveUpdate::default())).chain(stream::pending()))
    }
}

fn well() -> ServiceStatus {
    let mut status = healthy();
    for source in &mut status.sources {
        source.name = "windows".to_owned();
        source.path = r"C:\Users\you\.claude".to_owned();
    }
    status
}

fn importing() -> ServiceStatus {
    let mut status = well();
    for source in &mut status.sources {
        source.up_to_date_since = None;
        source.remaining = Some(Remaining {
            files: 2656,
            bytes: 412_000_000,
        });
    }
    status
}

fn unwell() -> ServiceStatus {
    let mut status = well();
    let mut wsl = status.sources.clone();
    for source in &mut wsl {
        source.name = "wsl".to_owned();
        source.path = r"\\wsl.localhost\Ubuntu\home\you\.claude".to_owned();
        source.state = Some(SourceState::Offline);
        source.up_to_date_since = None;
    }
    status.sources.extend(wsl);
    status.configuration.problem = Some(ConfigurationProblem {
        since: AT,
        kind: ConfigurationProblemKind::Syntax,
        place: Some(Place { line: 14, column: 7 }),
        message: "config.toml can't be understood at line 14, column 7: extra `=`, expected nothing".to_owned(),
    });
    status
}

fn of_a_newer_version() -> ServiceError {
    ClientError::OtherVersion(Hello {
        protocol_version: PROTOCOL_VERSION + 1,
        program_version: "9.9.9".to_owned(),
    })
    .into()
}
