//! The three ways that a command can print what it has to say: tables with colour for a terminal, compact text
//! otherwise, and JSON.
//!
//! Text from the service can come from files, so it is printed without characters that could change what a terminal
//! shows around it, or that can't be seen.

use std::{
    borrow::Cow,
    fmt::Write as _,
    io::{self, ErrorKind, IsTerminal, Write},
};

use comfy_table::{Attribute, Cell, CellAlignment, Color, Table as ComfyTable, presets::NOTHING};
use serde::{Serialize, Serializer, ser::SerializeMap};

use crate::failure::Failure;

/// Raised when a field of any object is renamed, removed or given another meaning.
const SCHEMA_VERSION: u32 = 1;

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
    /// Whether a higher limit would show some of them.
    pub limit_shows_more: bool,
}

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
    pub items: Vec<T>,
    /// Whether a higher limit would show more of them.
    #[serde(skip)]
    pub is_cut_by_limit: bool,
}

impl<T> List<T> {
    /// One that has nothing left out but what a limit did.
    pub fn new(total: u64, items: Vec<T>) -> Self {
        let is_cut_by_limit = total > items.len() as u64;
        Self {
            total,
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

fn is_hidden(character: char) -> bool {
    character.is_control() || is_unseen(character)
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

/// On one line, and without anything that is left out of printed text.
pub fn one_line(text: &str) -> Cow<'_, str> {
    if !text.chars().any(is_hidden) {
        return text.into();
    }
    let clean = text.chars().filter_map(|character| match character {
        '\u{2028}' | '\u{2029}' => Some(' '),
        _ if character.is_control() => Some(' '),
        _ if is_unseen(character) => None,
        _ => Some(character),
    });
    clean.collect::<String>().into()
}

/// Line separators, and formatting that changes the direction of text or has no width. The two joiners aren't counted,
/// because words of some scripts and many emoji need them.
fn is_unseen(character: char) -> bool {
    matches!(
        character,
        '\u{ad}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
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
                for line in aligned(table).lines() {
                    let _ = writeln!(text, "{}", line.trim_end());
                }
                write_omitted(&mut text, table);
            }
        }
    }
    text
}

fn write_omitted(text: &mut String, table: &Table) {
    if table.omitted > 0 {
        let _ = writeln!(text, "{}", left_out(table.omitted, table.limit_shows_more));
    }
}

pub fn importing_warning() -> Block {
    Block::Line(
        Tone::Warning,
        "an import is under way, so numbers can be too low".to_owned(),
    )
}

/// The line that says how much of a list isn't shown.
pub fn left_out(omitted: u64, limit_shows_more: bool) -> String {
    let hint = if limit_shows_more { "; --limit shows more" } else { "" };
    format!("({omitted} more{hint})")
}

fn colours_of(tone: Tone) -> Option<(anstyle::AnsiColor, Color)> {
    match tone {
        Tone::Plain | Tone::Heading => None,
        Tone::Good => Some((anstyle::AnsiColor::Green, Color::DarkGreen)),
        Tone::Warning => Some((anstyle::AnsiColor::Yellow, Color::DarkYellow)),
        Tone::Bad => Some((anstyle::AnsiColor::Red, Color::DarkRed)),
    }
}

fn painted(tone: Tone, text: &str) -> String {
    let style = match colours_of(tone) {
        Some((colour, _)) => colour.on_default(),
        None if tone == Tone::Heading => anstyle::Style::new().bold(),
        None => return text.to_owned(),
    };
    format!("{style}{text}{style:#}")
}

fn aligned(table: &Table) -> String {
    let mut aligned = ComfyTable::new();
    aligned.load_style(NOTHING).enforce_styling().style_text_only();
    aligned.set_header(
        table
            .columns
            .iter()
            .map(|column| Cell::new(column.name).add_attribute(Attribute::Bold)),
    );
    for row in &table.rows {
        aligned.add_row(row.iter().map(|(tone, text)| {
            let cell = Cell::new(one_line(text));
            match colours_of(*tone) {
                Some((_, colour)) => cell.fg(colour),
                None if *tone == Tone::Heading => cell.add_attribute(Attribute::Bold),
                None => cell,
            }
        }));
    }
    for (column, shown) in table.columns.iter().zip(aligned.column_iter_mut()) {
        if column.is_number {
            shown.set_cell_alignment(CellAlignment::Right);
        }
    }
    aligned.to_string()
}

#[cfg(test)]
mod tests {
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
                limit_shows_more: true,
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
    fn what_changes_direction_or_has_no_width_is_removed() {
        assert_eq!(one_line("a\u{202e}b\u{2066}c\u{200b}d\u{feff}e\u{e0041}f"), "abcdef");
        assert_eq!(one_line("\u{1f3f4}\u{e0067}\u{e0062}\u{e007f}"), "\u{1f3f4}");
    }

    #[test]
    fn what_ends_a_line_or_controls_the_terminal_becomes_a_space() {
        assert_eq!(one_line("a\nb\u{1b}c\u{2028}d\u{2029}e"), "a b c d e");
    }

    #[test]
    fn text_of_any_script_and_emoji_stay_as_they_are() {
        for text in [
            "Stra\u{df}e, \u{5e9}\u{5dc}\u{5d5}\u{5dd}, \u{645}\u{6cc}\u{200c}\u{62e}",
            "e\u{301} \u{4f60}\u{597d}",
            "\u{1f469}\u{200d}\u{1f4bb} \u{2764}\u{fe0f}",
        ] {
            assert_eq!(one_line(text), text);
        }
    }

    #[test]
    fn a_tone_has_one_colour_in_lines_and_in_tables() {
        for (tone, number) in [(Tone::Good, 2), (Tone::Warning, 3), (Tone::Bad, 1)] {
            let text = terminal_text(&[
                Block::Line(tone, "line".to_owned()),
                Block::Table(Table {
                    title: "table".to_owned(),
                    columns: vec![Column::text("name")],
                    rows: vec![vec![(tone, "cell".to_owned())]],
                    omitted: 0,
                    limit_shows_more: false,
                }),
            ]);

            assert!(text.contains(&format!("\u{1b}[3{number}mline")), "{text:?}");
            assert!(text.contains(&format!("\u{1b}[38;5;{number}mcell")), "{text:?}");
        }
    }

    #[test]
    fn json_escapes_what_cannot_be_seen_and_keeps_its_value() {
        let value = "a\u{1b}b\u{7f}c\u{9b}d\u{202e}e\u{e0041}f\u{200d}\u{e9}";

        let text = json_text("thing", &value);

        assert_eq!(
            text,
            "{\"schema_version\":1,\"thing\":\"a\\u001bb\\u007fc\\u009bd\\u202ee\\udb40\\udc41f\u{200d}\u{e9}\"}"
        );
        let read: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(read.get("thing").unwrap(), value);
    }

    #[test]
    fn json_is_one_object_with_a_version() {
        assert_eq!(json_text("thing", &[1, 2]), r#"{"schema_version":1,"thing":[1,2]}"#);
    }
}
