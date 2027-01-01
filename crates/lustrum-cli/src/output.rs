//! The three ways that a command can print what it has to say: tables with colour for a terminal, compact text
//! otherwise, and JSON.
//!
//! Text from the service can come from files, so it is printed without characters that could change what a terminal
//! shows around it, or that can't be seen.

use std::{
    fmt::Write as _,
    io::{self, ErrorKind, IsTerminal, Write},
    iter,
};

use lustrum_format::is_hidden;
use lustrum_model::FirstOf;
use serde::{Serialize, Serializer, ser::SerializeMap};
use unicode_width::UnicodeWidthStr;

use crate::{failure::Failure, format};
pub use lustrum_format::one_line;

/// Raised when a field of any object is renamed, removed or given another meaning.
const SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Terminal,
    Plain,
    Json,
}

impl Format {
    pub fn choose(json: bool) -> Self {
        if json {
            Self::Json
        } else if io::stdout().is_terminal() {
            Self::Terminal
        } else {
            Self::Plain
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Heading,
    Good,
    Warning,
    Bad,
}

#[derive(Debug)]
pub enum Block {
    Line(Tone, String),
    Table(Table),
}

#[derive(Debug)]
pub struct Table {
    pub title: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<(Tone, String)>>,
    /// How many rows there are besides these.
    pub omitted: u64,
    pub more: More,
}

/// How to see more of a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum More {
    ByLimit,
    /// The limit shows more, but the service doesn't list them all.
    ByLimitToMost,
    /// The service lists no more than these.
    NotByLimit,
}

impl More {
    /// Of a list that the service cuts.
    pub fn of_service_list(total: u64, is_cut_by_limit: bool) -> Self {
        match (is_cut_by_limit, total > MOST_LISTED as u64) {
            (false, _) => Self::NotByLimit,
            (true, false) => Self::ByLimit,
            (true, true) => Self::ByLimitToMost,
        }
    }

    pub fn hint(self) -> String {
        match self {
            Self::ByLimit => "--limit shows more".to_owned(),
            Self::ByLimitToMost => format!("--limit shows up to {MOST_LISTED}"),
            Self::NotByLimit => format!("the service lists at most {MOST_LISTED}"),
        }
    }
}

/// How many the service lists of what it cuts.
pub const MOST_LISTED: usize = FirstOf::<()>::MOST;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Column {
    name: &'static str,
    is_number: bool,
}

impl Column {
    pub const fn text(name: &'static str) -> Self {
        Self { name, is_number: false }
    }

    pub const fn number(name: &'static str) -> Self {
        Self { name, is_number: true }
    }
}

/// The rows of a list that are shown, and how many it has in all.
#[derive(Debug, Serialize)]
pub struct List<T> {
    pub total: u64,
    pub is_complete: bool,
    pub items: Vec<T>,
    /// Whether a higher limit would show more of them.
    #[serde(skip)]
    pub is_cut_by_limit: bool,
}

impl<T> List<T> {
    /// One that has nothing left out but what a limit did.
    pub fn new(total: u64, items: Vec<T>) -> Self {
        let is_cut_by_limit = total > items.len() as u64;
        Self::with_limit(total, items, is_cut_by_limit)
    }

    /// One that the service may have cut before `limit` does.
    pub fn first_of<L>(list: FirstOf<L>, limit: usize, convert: impl FnMut(L) -> T) -> Self {
        let is_cut_by_limit = list.first.len() > limit;
        let items = list.first.into_iter().take(limit).map(convert).collect();
        Self::with_limit(list.total, items, is_cut_by_limit)
    }

    fn with_limit(total: u64, items: Vec<T>, is_cut_by_limit: bool) -> Self {
        Self {
            total,
            is_complete: items.len() as u64 >= total,
            items,
            is_cut_by_limit,
        }
    }

    pub fn omitted(&self) -> u64 {
        self.total.saturating_sub(self.items.len() as u64)
    }
}

pub fn say(message: &str) -> Result<(), Failure> {
    write_all(io::stdout(), &format!("{message}\n"))
}

pub fn warn(message: &str) {
    let _ = writeln!(io::stderr(), "warning: {}", one_line(message));
}

pub fn json(name: &str, value: &impl Serialize) -> Result<(), Failure> {
    say(&json_text(name, value))
}

/// Whoever closed the output doesn't want the rest, which is no failure.
fn write_all(mut output: impl Write, text: &str) -> Result<(), Failure> {
    match output.write_all(text.as_bytes()).and_then(|()| output.flush()) {
        Err(error) if error.kind() != ErrorKind::BrokenPipe => Err(Failure::unexpected(
            format!("the output can't be written: {error}"),
            "Make room for it, or send it elsewhere.",
        )),
        _ => Ok(()),
    }
}

pub fn json_text(name: &str, value: &impl Serialize) -> String {
    // Only a map with keys that aren't strings can fail, and no output has one.
    escaped(serde_json::to_string(&Versioned { name, value }).unwrap_or_default())
}

/// Writes what is hidden as escapes, which keeps the value. In compact JSON, such a character can only be in a string.
fn escaped(json: String) -> String {
    if !json.chars().any(is_hidden) {
        return json;
    }
    let mut text = String::with_capacity(json.len());
    for character in json.chars() {
        if is_hidden(character) {
            for unit in character.encode_utf16(&mut [0; 2]) {
                let _ = write!(text, "\\u{unit:04x}");
            }
        } else {
            text.push(character);
        }
    }
    text
}

struct Versioned<'a, T> {
    name: &'a str,
    value: &'a T,
}

impl<T: Serialize> Serialize for Versioned<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut object = serializer.serialize_map(Some(2))?;
        object.serialize_entry("schema_version", &SCHEMA_VERSION)?;
        object.serialize_entry(self.name, self.value)?;
        object.end()
    }
}

pub fn print(blocks: &[Block], format: Format) -> Result<(), Failure> {
    if format == Format::Terminal {
        // It leaves out the colour if the user has turned that off, and prepares an old Windows console for it.
        write_all(anstream::stdout(), &terminal_text(blocks))
    } else {
        write_all(io::stdout(), &plain_text(blocks))
    }
}

pub(crate) fn plain_text(blocks: &[Block]) -> String {
    let mut text = String::new();
    for block in blocks {
        match block {
            Block::Line(_, line) => {
                let _ = writeln!(text, "{}", one_line(line));
            }
            Block::Table(table) => {
                let _ = writeln!(text, "{}:", one_line(&table.title));
                let names: Vec<_> = table.columns.iter().map(|column| column.name).collect();
                let _ = writeln!(text, "{}", names.join("\t"));
                for row in &table.rows {
                    let cells: Vec<_> = row.iter().map(|(_, cell)| one_line(cell)).collect();
                    let _ = writeln!(text, "{}", cells.join("\t"));
                }
                write_omitted(&mut text, table);
            }
        }
    }
    text
}

fn terminal_text(blocks: &[Block]) -> String {
    let mut text = String::new();
    for block in blocks {
        match block {
            Block::Line(tone, line) => {
                let _ = writeln!(text, "{}", painted(*tone, &one_line(line)));
            }
            Block::Table(table) => {
                let _ = writeln!(text, "{}", painted(Tone::Heading, &one_line(&table.title)));
                write_aligned(&mut text, table);
                write_omitted(&mut text, table);
            }
        }
    }
    text
}

fn write_omitted(text: &mut String, table: &Table) {
    if table.omitted > 0 {
        let _ = writeln!(text, "{}", left_out(table.omitted, table.more));
    }
}

pub fn importing_warning() -> Block {
    Block::Line(
        Tone::Warning,
        "an import is under way, so numbers can be too low".to_owned(),
    )
}

/// The line that says how much of a list isn't shown.
pub fn left_out(omitted: u64, more: More) -> String {
    format!("({} more; {})", format::exact_count(omitted), more.hint())
}

fn painted(tone: Tone, text: &str) -> String {
    let style = match tone {
        Tone::Plain => return text.to_owned(),
        Tone::Heading => anstyle::Style::new().bold(),
        Tone::Good => anstyle::AnsiColor::Green.on_default(),
        Tone::Warning => anstyle::AnsiColor::Yellow.on_default(),
        Tone::Bad => anstyle::AnsiColor::Red.on_default(),
    };
    format!("{style}{text}{style:#}")
}

fn write_aligned(text: &mut String, table: &Table) {
    let header: Vec<_> = table
        .columns
        .iter()
        .map(|column| (Tone::Heading, column.name.into()))
        .collect();
    let rows = table
        .rows
        .iter()
        .map(|row| row.iter().map(|(tone, cell)| (*tone, one_line(cell))).collect());
    let rows: Vec<Vec<_>> = iter::once(header).chain(rows).collect();
    let widths: Vec<_> = (0..table.columns.len())
        .map(|at| {
            let cells = rows.iter().filter_map(|row| row.get(at));
            cells.map(|(_, cell)| cell.width()).max().unwrap_or(0)
        })
        .collect();
    for row in &rows {
        let mut line = String::new();
        for ((column, width), (tone, cell)) in table.columns.iter().zip(&widths).zip(row) {
            let padding = " ".repeat(width - cell.width());
            // Colour codes around nothing would keep the spaces before them from being trimmed.
            let cell = if cell.is_empty() {
                String::new()
            } else {
                painted(*tone, cell)
            };
            let (before, after) = if column.is_number {
                (padding.as_str(), "")
            } else {
                ("", padding.as_str())
            };
            line.extend([" ", before, &cell, after, " "]);
        }
        let _ = writeln!(text, "{}", line.trim_end());
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{
        ConfigurationProblemKind, ConfigurationWarningKind, Outcome, PriceCheckProblem, PriceOrigin, Rule, SourceMode,
        SourceState, StoringFailureReason, ToolKind, UnreadableError, UpdateCheckProblem, WaitingReason,
    };

    use super::*;

    fn blocks() -> Vec<Block> {
        vec![
            Block::Line(Tone::Bad, "something is wrong".to_owned()),
            Block::Table(Table {
                title: "files".to_owned(),
                columns: vec![Column::text("name"), Column::number("lines")],
                rows: vec![
                    vec![
                        (Tone::Plain, "orchard\u{1b}[2J\n".to_owned()),
                        (Tone::Plain, "7".to_owned()),
                    ],
                    vec![(Tone::Good, "shed".to_owned()), (Tone::Plain, "1204".to_owned())],
                ],
                omitted: 3,
                more: More::ByLimit,
            }),
        ]
    }

    #[test]
    fn plain_text_has_no_colour_alignment_or_control_characters() {
        assert_eq!(
            plain_text(&blocks()),
            "something is wrong\nfiles:\nname\tlines\norchard [2J \t7\nshed\t1204\n(3 more; --limit shows more)\n"
        );
    }

    #[test]
    fn a_terminal_gets_aligned_columns_with_colour() {
        let text = terminal_text(&blocks());

        assert!(text.contains("\u{1b}[31msomething is wrong"), "{text:?}");
        assert!(!text.contains("\u{1b}[2J"), "{text:?}");
        let without_colour = anstream::adapter::strip_str(&text).to_string();
        let lines: Vec<_> = without_colour.lines().collect();
        assert_eq!(
            lines,
            [
                "something is wrong",
                "files",
                " name          lines",
                " orchard [2J       7",
                " shed           1204",
                "(3 more; --limit shows more)",
            ]
        );
    }

    #[test]
    fn columns_are_as_wide_as_what_a_terminal_shows_in_them() {
        let row = |tone, name: &str, size: &str, note: &str| {
            vec![
                (tone, name.to_owned()),
                (Tone::Plain, size.to_owned()),
                (tone, note.to_owned()),
            ]
        };

        let text = terminal_text(&[Block::Table(Table {
            title: "trees".to_owned(),
            columns: vec![Column::text("name"), Column::number("size"), Column::text("note")],
            rows: vec![
                row(Tone::Plain, "\u{679c}\u{6a39}\u{5712}", "7", "ripe"),
                row(Tone::Good, "pe\u{301}pinie\u{300}re", "1204", ""),
                row(Tone::Bad, "", "", "\u{1f342} fallen"),
                row(Tone::Warning, "", "", ""),
                row(Tone::Heading, "plum", "36", "\u{9752}"),
            ],
            omitted: 0,
            more: More::ByLimit,
        })]);

        let without_colour = anstream::adapter::strip_str(&text).to_string();
        let lines: Vec<_> = without_colour.lines().collect();
        assert_eq!(
            lines,
            [
                "trees",
                " name       size  note",
                " \u{679c}\u{6a39}\u{5712}        7  ripe",
                " pe\u{301}pinie\u{300}re  1204",
                "                  \u{1f342} fallen",
                "",
                " plum         36  \u{9752}",
            ]
        );
    }

    struct Failing {
        on_write: Option<ErrorKind>,
        on_flush: Option<ErrorKind>,
    }

    impl Write for Failing {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.on_write.map_or(Ok(bytes.len()), |kind| Err(kind.into()))
        }

        fn flush(&mut self) -> io::Result<()> {
            self.on_flush.map_or(Ok(()), |kind| Err(kind.into()))
        }
    }

    #[test]
    fn only_a_closed_output_is_no_failure() {
        for (kind, is_failure) in [(ErrorKind::BrokenPipe, false), (ErrorKind::StorageFull, true)] {
            let on_write = Failing {
                on_write: Some(kind),
                on_flush: None,
            };
            let on_flush = Failing {
                on_write: None,
                on_flush: Some(kind),
            };
            assert_eq!(write_all(on_write, "text").is_err(), is_failure, "{kind:?}");
            assert_eq!(write_all(on_flush, "text").is_err(), is_failure, "{kind:?}");
        }
    }

    #[test]
    fn a_cell_is_painted_without_its_padding() {
        let text = terminal_text(&[Block::Table(Table {
            title: "table".to_owned(),
            columns: vec![Column::text("name"), Column::number("lines")],
            rows: vec![
                vec![(Tone::Good, "ok".to_owned()), (Tone::Bad, "7".to_owned())],
                vec![(Tone::Warning, "late".to_owned()), (Tone::Plain, "12".to_owned())],
            ],
            omitted: 0,
            more: More::ByLimit,
        })]);

        assert_eq!(
            text,
            "\u{1b}[1mtable\u{1b}[0m\n \u{1b}[1mname\u{1b}[0m  \u{1b}[1mlines\u{1b}[0m\n \u{1b}[32mok\u{1b}[0m        \u{1b}[31m7\u{1b}[0m\n \u{1b}[33mlate\u{1b}[0m     12\n"
        );
    }

    #[test]
    fn json_escapes_what_cannot_be_seen_and_keeps_its_value() {
        let value = "a\u{1b}b\u{7f}c\u{9b}d\u{202e}e\u{e0041}f\u{200d}\u{e9}";

        let text = json_text("thing", &value);

        assert_eq!(
            text,
            "{\"schema_version\":2,\"thing\":\"a\\u001bb\\u007fc\\u009bd\\u202ee\\udb40\\udc41f\u{200d}\u{e9}\"}"
        );
        let read: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(read.get("thing").unwrap(), value);
    }

    #[test]
    fn json_is_one_object_with_a_version() {
        assert_eq!(json_text("thing", &[1, 2]), r#"{"schema_version":2,"thing":[1,2]}"#);
    }

    #[test]
    fn the_names_that_json_takes_from_the_model_stay_as_they_are() {
        macro_rules! assert_names {
            ($($type:ident: $names:expr,)*) => {$(
                let names: Vec<_> = $type::ALL.iter().map(|value| value.name()).collect();
                assert_eq!(names, $names, stringify!($type));
            )*};
        }
        assert_names! {
            ConfigurationProblemKind: [
                "unreadable", "syntax", "wrong_type", "unknown_key", "invalid_source", "invalid_price", "other",
            ],
            ConfigurationWarningKind: ["unknown_key", "unknown_rates", "hidden_prices"],
            Outcome: ["succeeded", "failed", "denied"],
            PriceCheckProblem: [
                "unreachable", "not_secure", "refused", "timed_out", "not_a_list", "too_few_models", "interrupted",
                "not_stored", "other",
            ],
            PriceOrigin: ["bundled", "downloaded", "override"],
            Rule: [
                "repeated-failure", "oversized-result", "repeated-read", "low-cache-hit", "context-pressure",
                "slow-tool",
            ],
            SourceMode: ["auto", "watch", "poll"],
            SourceState: ["online", "offline"],
            StoringFailureReason: ["disk_full", "database_locked", "database_read_only", "disk_error", "other"],
            ToolKind: ["shell", "file_read", "file_edit", "search", "web", "mcp", "question", "subagent", "other"],
            UnreadableError: ["permission_denied", "busy", "timed_out", "other"],
            UpdateCheckProblem: ["unreachable", "not_secure", "refused", "timed_out", "invalid_answer", "other"],
            WaitingReason: ["names_no_source", "taking_up", "not_stored"],
        }
    }
}
