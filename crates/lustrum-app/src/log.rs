//! The app's own log, on standard error and in a file for each day in the state folder.

mod files;
#[cfg(test)]
mod tests;

use std::{
    cell::Cell,
    env, fmt, io, panic,
    path::{Path, PathBuf},
    thread,
};

use lustrum_format::one_line;
use regex::{Regex, RegexBuilder};
use tracing::{Event, Subscriber, field};
use tracing_log::NormalizeEvent;
use tracing_subscriber::{
    Layer,
    filter::{LevelFilter, Targets},
    fmt::{
        FmtContext, FormatEvent, FormatFields, MakeWriter,
        format::{Format, Writer},
        time::{FormatTime, SystemTime},
        writer::MakeWriterExt,
    },
    layer::SubscriberExt,
    registry::{self, LookupSpan},
    util::SubscriberInitExt,
};

use crate::data::own_state_folder;
use files::Files;

const LEVEL: &str = "LUSTRUM_LOG";
/// What the names of all of Lustrum's crates begin with.
const OWN: &str = "lustrum";

static FILES: Files = Files::new();

thread_local! {
    static QUOTES_PANICS: Cell<bool> = const { Cell::new(false) };
}

/// Starts the log. Its lines wait in memory until [`open`] is called.
///
/// Only the place of a panic is logged, because its message can quote what was being shown. The exception is
/// [`quoting_panics_until_called`].
pub fn set_up() {
    let level = env::var(LEVEL).ok().and_then(|level| level.parse().ok());
    let output = io::stderr.and(|| &FILES);
    logging(level.unwrap_or(LevelFilter::INFO), output).init();
    panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(|place| {
            let file = without_build_folder(place.file());
            format!("{file}:{}:{}", place.line(), place.column())
        });
        let message = panic.payload_as_str().filter(|_| QUOTES_PANICS.get());
        let reason = message.map(|message| without_user_folder(message, env::home_dir().as_deref()));
        let reason = reason.map(field::display);
        tracing::error!(place, thread = thread::current().name(), reason, "lustrum-app panicked");
        open();
    }));
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "started");
}

/// Until `begin` is called, the message of a panic of this thread is logged too. GPUI panics if it can't start, and says
/// why, such as a missing graphics driver.
///
/// Nothing of a session may be loaded on this thread before `begin`.
pub fn quoting_panics_until_called<T>(begin: impl FnOnce(&mut T)) -> impl FnOnce(&mut T) {
    let quoting = Quoting::start();
    move |argument: &mut T| {
        drop(quoting);
        begin(argument);
    }
}

struct Quoting;

impl Quoting {
    fn start() -> Self {
        QUOTES_PANICS.set(true);
        Self
    }
}

impl Drop for Quoting {
    fn drop(&mut self) {
        QUOTES_PANICS.set(false);
    }
}

/// On one line, and with `~` for this folder, whose name can be that of a person.
pub fn without_user_folder(text: &str, user_folder: Option<&Path>) -> String {
    let folder = user_folder.and_then(any_spelling_of);
    let text = match &folder {
        Some(folder) => folder.replace_all(text, "~$end"),
        None => text.into(),
    };
    one_line(&text).into_owned()
}

/// Also finds the path where it is quoted, with its backslashes doubled, but not at the start of a longer name. `None` for
/// only separators or a drive, which are part of every path and name nobody.
fn any_spelling_of(folder: &Path) -> Option<Regex> {
    let separators = ['/', '\\'];
    let folder = folder.to_str()?.trim_end_matches(separators);
    let is_drive = folder.len() == 2 && folder.ends_with(':');
    if folder.is_empty() || is_drive {
        return None;
    }
    let names: Vec<_> = folder.split(separators).map(regex::escape).collect();
    let names = names.join(r"(?:\\\\|\\|/)");
    RegexBuilder::new(&format!(r"{names}(?<end>[^\w.-]|\.\W|\.?$)"))
        .case_insensitive(cfg!(windows))
        .build()
        .ok()
}

/// Writes the lines that have waited, and from now on each one at once. This can take a while, so it isn't for the UI
/// thread unless the app is about to end.
pub fn open() {
    FILES.open(log_folder);
}

fn log_folder() -> Option<PathBuf> {
    Some(own_state_folder()?.join("logs"))
}

fn logging<W>(level: LevelFilter, output: W) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let lines = Lines {
        quotes_others: level >= LevelFilter::DEBUG,
        whole: Format::default(),
    };
    let levels = Targets::new()
        .with_target(OWN, level)
        .with_default(level.min(LevelFilter::WARN));
    let layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .event_format(lines)
        .with_writer(output)
        // They are reported on standard error, with a panic if it can't be written to.
        .log_internal_errors(false);
    registry::Registry::default().with(layer.with_filter(levels))
}

/// GPUI and other crates can quote a text or a path that they were given, so what they say is only logged at debug level.
/// Otherwise, a line has the place in their code where it comes from.
struct Lines {
    quotes_others: bool,
    whole: Format,
}

impl<S, N> FormatEvent<S, N> for Lines
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(&self, context: &FmtContext<'_, S, N>, mut line: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        let of_log_crate = event.normalized_metadata();
        let metadata = of_log_crate.as_ref().unwrap_or_else(|| event.metadata());
        if self.quotes_others || metadata.target().starts_with(OWN) {
            return self.whole.format_event(context, line, event);
        }
        SystemTime.format_time(&mut line)?;
        let file = metadata.file().map_or("an unknown place", without_build_folder);
        write!(line, " {:>5} a message from {file}", metadata.level())?;
        if let Some(number) = metadata.line() {
            write!(line, ":{number}")?;
        }
        writeln!(line)
    }
}

/// The place of a file without the folder that it was built in, which can have the name of a person in it. A file of a
/// dependency still says of which one and which version.
fn without_build_folder(file: &str) -> &str {
    let slashed = file.replace('\\', "/");
    let is_absolute = slashed.starts_with('/') || slashed.get(1..3) == Some(":/");
    if !is_absolute {
        return file;
    }
    let in_registry = || {
        let (_, in_index) = slashed.rsplit_once("/registry/src/")?;
        in_index.split_once('/').map(|(_, kept)| kept)
    };
    let in_checkouts = || slashed.rsplit_once("/git/checkouts/").map(|(_, kept)| kept);
    let name = || slashed.rsplit_once('/').map(|(_, name)| name);
    let kept = in_registry().or_else(in_checkouts).or_else(name).unwrap_or_default();
    file.get(file.len() - kept.len()..).unwrap_or_default()
}
