//! A service that isn't there, and what it answers.

mod efficiency;
#[path = "../../../lustrum-format/src/problems/healthy.rs"]
mod healthy;
mod overview;
mod running;
mod sessions;
mod tools;

use std::{
    env, future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use futures_lite::{StreamExt, stream};
use gpui_kit::App;
use healthy::{AT, healthy};
use jiff::{Timestamp, tz::TimeZone};
use lustrum_app::data::{Answering, Connector, Link, Outgoing, Surroundings, Told};
use lustrum_model::{
    ConfigurationProblem, ConfigurationProblemKind, Dimension, FilterOptions, FoundSession, LiveUpdate, Place, Project,
    ProjectKey, Remaining, Report, ReportRequest, ServiceStatus, SessionDetail, SessionKey, SourceState, UpdateStatus,
    WorktreeOption,
};
use lustrum_protocol::{Answer, ClientError, Fresh, Freshness, Hello, PROTOCOL_VERSION, Request, ServiceError};

const FRESHNESS: Freshness = Freshness {
    changed_at: Some(AT),
    is_importing: false,
};

/// 2026-12-29, 16:00 in London.
const NOW: i64 = 1_798_560_000_000;

/// What the arguments ask for.
pub fn surroundings(arguments: &[String], session: Option<SessionDetail>) -> Surroundings {
    let is_given = |name: &str| arguments.iter().any(|argument| argument == name);
    // A release build would otherwise find an installed copy.
    if is_given("own") && env::var_os("LUSTRUM_HOME").is_some_and(|home| !home.is_empty()) {
        return Surroundings {
            send_out: print,
            ..Surroundings::own()
        };
    }
    let connector: Connector = if is_given("away") {
        Arc::new(|| Box::pin(future::ready(Err(ServiceError::Failed { logs: "logs".into() }))))
    } else if is_given("updated") {
        Arc::new(|| Box::pin(future::ready(Err(of_a_newer_version()))))
    } else {
        let mut status = if is_given("importing") {
            importing()
        } else if is_given("unwell") {
            unwell()
        } else {
            well()
        };
        if is_given("update") {
            status.update = Some(UpdateStatus {
                version: Some("0.2.1".to_owned()),
                checked_at: Some(AT),
                problem: None,
            });
        }
        let session_count = if is_given("many") { 20_000 } else { 15 };
        let is_wide_wanted = is_given("wide");
        let is_empty = is_given("empty");
        let has_findings = !is_given("without-findings");
        let has_many_compactions = is_given("many-compactions");
        let running = running::update(is_given, NOW);
        let later = if is_given("goes-on") {
            Later::More(running::more(NOW))
        } else if is_given("ends") {
            Later::More(running::end_of_first(&running))
        } else if is_given("lost") {
            Later::Lost
        } else {
            Later::Nothing
        };
        let is_lost = Arc::new(AtomicBool::new(false));
        let session = session.map(Arc::new);
        Arc::new(move || {
            if is_lost.load(Ordering::Relaxed) {
                return Box::pin(future::ready(Err(ServiceError::Unreachable)));
            }
            let service = Arc::new(MadeUp {
                later: later.clone(),
                is_lost: is_lost.clone(),
                status: status.clone(),
                is_empty,
                has_findings,
                has_many_compactions,
                running: running.clone(),
                session_count,
                is_wide: is_wide_wanted,
                session: session.clone(),
            });
            Box::pin(future::ready(Ok(service as Arc<dyn Link>)))
        })
    };
    Surroundings {
        version: "0.2.0",
        connector,
        clock: Arc::new(|| {
            Timestamp::from_millisecond(NOW)
                .unwrap_or_default()
                .to_zoned_datetime(TimeZone::UTC)
        }),
        instant: Arc::new(|| Timestamp::from_millisecond(NOW).unwrap_or_default()),
        state_folder: Arc::new(|| None),
        send_out: print,
    }
}

/// Apart from what the driver answers on standard output.
fn print(outgoing: Outgoing<'_>, _: &App) {
    eprintln!("{outgoing:?}");
}

/// What becomes of the running sessions after a while.
#[derive(Clone)]
enum Later {
    Nothing,
    More(LiveUpdate),
    Lost,
}

const AFTER_A_WHILE: Duration = Duration::from_millis(1500);

struct MadeUp {
    later: Later,
    is_lost: Arc<AtomicBool>,
    status: ServiceStatus,
    is_empty: bool,
    has_findings: bool,
    has_many_compactions: bool,
    running: LiveUpdate,
    session_count: usize,
    is_wide: bool,
    /// What every session that is asked for holds, and what Efficiency is about.
    session: Option<Arc<SessionDetail>>,
}

impl Link for MadeUp {
    fn program_version(&self) -> String {
        self.status.program_version.clone()
    }

    fn ask(&self, request: Request, _: &str) -> Answering {
        let value = match (request, &self.session) {
            (Request::Status, _) => Answer::Status(Box::new(self.status.clone())),
            (Request::Overview(request), _) => Answer::Overview(Box::new(overview::overview(&request, self.is_empty))),
            (Request::Sessions(request), _) => {
                Answer::Sessions(sessions::page(&request, self.session_count, self.is_wide))
            }
            (Request::Session(request), Some(session)) => {
                let mut session = SessionDetail::clone(session);
                session.summary.session.id = request.id;
                Answer::Session(Box::new(session))
            }
            (
                Request::Report(ReportRequest {
                    filter,
                    by: Dimension::Tool,
                }),
                _,
            ) => Answer::Report(Report::Tools(tools::report(&filter, self.is_empty))),
            (Request::Tool(request), _) => Answer::Tool(Box::new(tools::tool(&request))),
            (Request::Efficiency(_), Some(session)) => Answer::Efficiency(if self.is_empty {
                efficiency::nothing()
            } else if self.has_many_compactions {
                efficiency::many_compactions(session)
            } else if self.has_findings {
                efficiency::efficiency(session)
            } else {
                efficiency::without_findings()
            }),
            (Request::Projects, _) => Answer::Projects(PROJECTS.map(project).to_vec()),
            (Request::FilterOptions, _) => Answer::FilterOptions(options()),
            (Request::FindSessions(request), _) => Answer::FoundSessions(sessions(&request.text)),
            _ => return Box::pin(future::pending()),
        };
        let freshness = FRESHNESS;
        Box::pin(future::ready(Ok(Fresh { freshness, value })))
    }

    fn changes(&self) -> Told<Freshness> {
        let first = stream::once(Ok(FRESHNESS));
        if !matches!(self.later, Later::Lost) {
            return Box::pin(first.chain(stream::pending()));
        }
        let is_lost = self.is_lost.clone();
        let end = after_a_while(move || {
            is_lost.store(true, Ordering::Relaxed);
            Err(ClientError::Disconnected)
        });
        Box::pin(first.chain(end))
    }

    fn live(&self) -> Told<LiveUpdate> {
        let first = stream::once(Ok(self.running.clone()));
        match self.later.clone() {
            Later::More(update) => Box::pin(first.chain(after_a_while(move || Ok(update)))),
            Later::Nothing | Later::Lost => Box::pin(first.chain(stream::pending())),
        }
    }
}

/// Comes once, and nothing after it.
fn after_a_while<T: Send + 'static>(message: impl FnOnce() -> T + Send + 'static) -> stream::Boxed<T> {
    let (sender, messages) = async_channel::bounded(1);
    thread::spawn(move || {
        thread::sleep(AFTER_A_WHILE);
        // Nobody may be there any more.
        let _ = sender.send_blocking(message());
    });
    Box::pin(Box::pin(messages).take(1).chain(stream::pending()))
}

fn session(title: &str) -> SessionKey {
    SessionKey {
        agent_type: "claude-code".to_owned(),
        id: title.to_owned(),
    }
}

const PROJECTS: [&str; 6] = [
    "tidewater",
    "lantern-api",
    "harbour-docs",
    "copperline",
    "fieldnotes",
    "orrery",
];

pub fn chosen_projects() -> Vec<Option<ProjectKey>> {
    let key = |name| {
        let Project { root_path, host, .. } = project(name);
        Some(ProjectKey { root_path, host })
    };
    ["tidewater", "lantern-api", "harbour-docs"].map(key).to_vec()
}

fn project(name: &str) -> Project {
    Project {
        root_path: format!(r"C:\work\{name}"),
        host: None,
        display_name: name.to_owned(),
    }
}

fn options() -> FilterOptions {
    let models = [
        "claude-fable-5-2",
        "claude-haiku-5-5",
        "claude-opus-5-6",
        "claude-sonnet-5-6",
    ];
    let branches = (1..=6000).map(|number| format!("feature/{number:04}"));
    FilterOptions {
        models: models.map(str::to_owned).to_vec(),
        branches: std::iter::once("main".to_owned()).chain(branches).collect(),
        worktrees: vec![WorktreeOption {
            path: r"C:\work\tidewater\.worktrees\batch-import".to_owned(),
            host: None,
        }],
    }
}

fn sessions(text: &str) -> Vec<FoundSession> {
    let day = 24 * 60 * 60 * 1000;
    let titles = [
        "Preview the tide chart",
        "Move the tide tables to the new importer",
        "Fix pairing on slow networks",
        "Translate the handbook",
    ];
    let found = titles
        .into_iter()
        .zip([0, 7, 8, 12])
        .map(|(title, days_ago)| FoundSession {
            session: session(title),
            title: Some(title.to_owned()),
            project: Some(project("tidewater")),
            started_at: None,
            ended_at: Some(AT - days_ago * day),
        });
    let text = text.to_lowercase();
    found
        .filter(|found| {
            found
                .title
                .as_ref()
                .is_some_and(|title| title.to_lowercase().contains(&text))
        })
        .collect()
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
