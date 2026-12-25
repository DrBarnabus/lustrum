use Shell::{Bash, PowerShell};

use super::{
    options::{self, Options, Wrapper},
    secret::looks_like_secret,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    PowerShell,
}

impl Shell {
    pub fn name(self) -> &'static str {
        match self {
            Bash => "Bash",
            PowerShell => "PowerShell",
        }
    }

    /// The first program that a command runs, with its subcommand if that is a known one. Only the shell's name if it
    /// isn't certain which program that is.
    pub fn describe(self, command: &str) -> String {
        let mut scanner = Scanner {
            shell: self,
            rest: command,
        };
        let Some(program) = scanner.program() else {
            return self.name().to_owned();
        };
        match scanner.subcommand(program) {
            Some(subcommand) => format!("{program} {subcommand}"),
            None => program.to_owned(),
        }
    }

    /// Whether the character has no other meaning than itself, or a pattern, inside a word without quotes.
    fn is_ordinary(self, character: char) -> bool {
        let marks = match self {
            Bash => "._+-/~:=,%*?@^{}[]!#",
            PowerShell => r"._+-/~:=*?\",
        };
        character.is_alphanumeric() || marks.contains(character)
    }

    fn ends_word(self, character: char) -> bool {
        let marks = match self {
            Bash => " \t\n;&|<>",
            PowerShell => " \t\r\n;&|",
        };
        marks.contains(character)
    }

    /// Whether the word starts something other than a program, such as a loop.
    fn is_reserved(self, word: &str) -> bool {
        match self {
            Bash => BASH_RESERVED.contains(&word),
            PowerShell => contains_ignoring_case(POWERSHELL_RESERVED, word),
        }
    }

    /// Whether the command only prepares the shell for the commands after it.
    fn is_preparation(self, name: &str) -> bool {
        match self {
            Bash => ["cd", "export", "pushd", "set"].contains(&name),
            PowerShell => {
                contains_ignoring_case(&["cd", "chdir", "Push-Location", "pushd", "Set-Location", "sl"], name)
            }
        }
    }
}

const BASH_RESERVED: &[&str] = &[
    "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if", "in", "select", "then",
    "until", "while",
];

const POWERSHELL_RESERVED: &[&str] = &[
    "begin",
    "break",
    "catch",
    "class",
    "clean",
    "configuration",
    "continue",
    "data",
    "define",
    "do",
    "dynamicparam",
    "else",
    "elseif",
    "end",
    "enum",
    "exit",
    "filter",
    "finally",
    "for",
    "foreach",
    "from",
    "function",
    "hidden",
    "if",
    "in",
    "param",
    "process",
    "return",
    "static",
    "switch",
    "throw",
    "trap",
    "try",
    "until",
    "using",
    "var",
    "while",
    "workflow",
];

fn contains_ignoring_case(names: &[&str], word: &str) -> bool {
    names.iter().any(|name| name.eq_ignore_ascii_case(word))
}

/// Reads a command from its start, and only as far as is needed. Its methods return `None` to give up, at the first
/// thing whose meaning isn't certain.
struct Scanner<'a> {
    shell: Shell,
    rest: &'a str,
}

impl<'a> Scanner<'a> {
    fn program(&mut self) -> Option<&'a str> {
        loop {
            self.skip_blank_lines();
            let word = match self.shell {
                Bash => self.word_after_assignments()?,
                PowerShell if self.rest.starts_with('$') => {
                    self.skip_powershell_assignment()?;
                    ""
                }
                PowerShell => {
                    let is_called = self.skip("&");
                    self.word().filter(|word| !is_called || !word.is_empty())?
                }
            };
            if !word.is_empty() {
                let name = program_name(self.shell, word)?;
                if !self.shell.is_preparation(word) {
                    return self.after_wrappers(name);
                }
                self.skip_arguments()?;
            }
            self.next_statement()?;
        }
    }

    fn after_wrappers(&mut self, first: &'a str) -> Option<&'a str> {
        let mut program = first;
        if self.shell == Bash {
            while let Some(wrapper) = options::wrapper(program) {
                let word = self.word_after_wrapper(wrapper)?;
                program = program_name(self.shell, word)?;
                if self.shell.is_preparation(word) {
                    return None;
                }
            }
            self.skip_blanks();
            let is_function_definition = self.rest.starts_with('(');
            if is_function_definition {
                return None;
            }
        }
        Some(program)
    }

    fn word_after_wrapper(&mut self, wrapper: &Wrapper) -> Option<&'a str> {
        let word = self.word_after_options(&wrapper.options)?;
        if wrapper.takes_duration {
            return if is_duration(word) { self.word() } else { None };
        }
        if wrapper.takes_assignments && is_assignment(word) {
            return self.word_after_assignments();
        }
        Some(word)
    }

    fn subcommand(&mut self, program: &str) -> Option<&'a str> {
        let known = options::program(program)?;
        let mut word = self.word_after_options(&known.options)?;
        let names_toolchain = matches!(program, "cargo" | "rustup") && word.starts_with('+');
        if names_toolchain {
            word = self.word_after_options(&known.options)?;
        }
        known.has_subcommand(word).then_some(word)
    }

    fn word_after_options(&mut self, options: &Options) -> Option<&'a str> {
        loop {
            let word = self.word()?;
            if options.takes_next_word(word) {
                self.word()?;
            } else if !options.is_complete(word) {
                return Some(word);
            }
        }
    }

    fn word_after_assignments(&mut self) -> Option<&'a str> {
        loop {
            let word = self.word()?;
            if !is_assignment(word) {
                return Some(word);
            }
        }
    }

    /// Only of a string, a number or a variable, because anything else could run a program.
    fn skip_powershell_assignment(&mut self) -> Option<()> {
        self.skip_powershell_variable()?;
        self.skip_blanks();
        if !self.skip("=") {
            return None;
        }
        let value = self.word()?;
        let is_complete = match value.as_bytes() {
            [b'"' | b'\'', ..] => true,
            [b'$', name @ ..] => name.iter().copied().map(char::from).all(is_part_of_variable),
            number => !number.is_empty() && number.iter().all(u8::is_ascii_digit),
        };
        is_complete.then_some(())
    }

    fn skip_arguments(&mut self) -> Option<()> {
        loop {
            let word = self.word()?;
            if word.is_empty() {
                if !self.skip_output_redirection() {
                    return Some(());
                }
                let has_target = !self.word()?.is_empty();
                if !has_target {
                    return None;
                }
            }
            let may_continue_on_next_line = self.shell == PowerShell && word.starts_with('-') && word.ends_with(':');
            if may_continue_on_next_line {
                return None;
            }
        }
    }

    /// Leaves out input, because the text of a here-document would be taken for commands.
    fn skip_output_redirection(&mut self) -> bool {
        let operators: &[&str] = match self.shell {
            Bash => &["&>>", "&>", ">>", ">&", ">|", ">"],
            PowerShell => &[">>", ">&", ">"],
        };
        operators.iter().any(|operator| self.skip(operator))
    }

    /// Gives up unless the next statement runs in the same shell, straight after this one.
    fn next_statement(&mut self) -> Option<()> {
        (self.skip("&&") || self.skip(";") || self.skip_line_end()).then_some(())
    }

    fn skip_blank_lines(&mut self) {
        self.skip_blanks();
        while self.skip_line_end() {
            self.skip_blanks();
        }
    }

    fn skip_blanks(&mut self) {
        loop {
            self.rest = self.rest.trim_start_matches([' ', '\t']);
            if self.rest.starts_with('#') {
                let line_ends: &[char] = match self.shell {
                    Bash => &['\n'],
                    PowerShell => &['\r', '\n'],
                };
                self.rest = self
                    .rest
                    .trim_start_matches(|character| !line_ends.contains(&character));
            }
            let is_continued = match self.shell {
                Bash => self.skip("\\\n"),
                PowerShell => self.skip("`\n") || self.skip("`\r\n"),
            };
            if !is_continued {
                return;
            }
        }
    }

    fn skip_line_end(&mut self) -> bool {
        self.skip("\n") || (self.shell == PowerShell && self.skip("\r\n"))
    }

    fn skip(&mut self, text: &str) -> bool {
        let after = self.rest.strip_prefix(text);
        self.rest = after.unwrap_or(self.rest);
        after.is_some()
    }

    /// The next word as it is written, with any quotes. Empty at the end of a statement and before a redirection.
    fn word(&mut self) -> Option<&'a str> {
        self.skip_blanks();
        let start = self.rest;
        while let Some(character) = self.rest.chars().next() {
            let before = start.get(..start.len() - self.rest.len())?;
            match (self.shell, character) {
                _ if self.shell.ends_word(character) => break,
                (Bash, '\'' | '"') => self.skip_quoted()?,
                (Bash, '$') => self.skip_expansion()?,
                (Bash, '\\') => self.skip_escape()?,
                (PowerShell, '>') if is_stream(before) => break,
                (PowerShell, '\'' | '"') if before.is_empty() || before.starts_with(char::is_alphanumeric) => {
                    self.skip_quoted()?;
                    self.ends_word().then_some(())?;
                }
                (PowerShell, '$') => {
                    self.skip_powershell_variable()?;
                    (self.ends_word() || self.rest.starts_with(['/', '\\'])).then_some(())?;
                }
                _ if self.shell.is_ordinary(character) => {
                    self.next_character()?;
                }
                _ => return None,
            }
        }
        start.get(..start.len() - self.rest.len())
    }

    fn ends_word(&self) -> bool {
        (self.rest.chars().next()).is_none_or(|character| self.shell.ends_word(character))
    }

    /// Gives up at a colon that isn't between two names, because the name of a member may follow it on the next line.
    fn skip_powershell_variable(&mut self) -> Option<()> {
        let start = self.rest;
        self.skip_expansion()?;
        self.rest = self.rest.trim_start_matches(is_part_of_variable);
        let variable = start.get(..start.len() - self.rest.len())?;
        (!variable.contains("::") && !variable.ends_with(':')).then_some(())
    }

    fn skip_quoted(&mut self) -> Option<()> {
        let quote = self.next_character()?;
        let is_literal = quote == '\'';
        while let Some(character) = self.rest.chars().next() {
            match (self.shell, character) {
                _ if character == quote => {
                    self.next_character()?;
                    let is_doubled = self.shell == PowerShell && self.rest.starts_with(quote);
                    if !is_doubled {
                        return Some(());
                    }
                    self.next_character()?;
                }
                (_, '$') if !is_literal => self.skip_expansion()?,
                (Bash, '\\') | (PowerShell, '`') if !is_literal => self.skip_escape()?,
                (Bash, '`') if !is_literal => return None,
                (PowerShell, '\u{2018}'..='\u{201E}') => return None,
                _ if character.is_control() && !['\t', '\r', '\n'].contains(&character) => return None,
                _ => {
                    self.next_character()?;
                }
            }
        }
        None
    }

    fn skip_escape(&mut self) -> Option<()> {
        self.next_character()?;
        let escaped = self.next_character()?;
        let is_continuation = self.shell == Bash && escaped == '\n';
        (is_continuation || !escaped.is_control()).then_some(())
    }

    fn skip_expansion(&mut self) -> Option<()> {
        self.next_character()?;
        if self.skip("(") {
            let (command, after) = self.rest.split_once(')')?;
            self.rest = after;
            let is_verbatim = self.shell == PowerShell && command.contains("--%");
            return (!is_verbatim && ends_at_first_parenthesis(command)).then_some(());
        }
        if self.skip("{") {
            let (variable, after) = self.rest.split_once('}')?;
            self.rest = after;
            return variable.chars().all(is_part_of_variable).then_some(());
        }
        let next = self.next_character()?;
        (next == '?' || is_part_of_variable(next)).then_some(())
    }

    fn next_character(&mut self) -> Option<char> {
        let mut characters = self.rest.chars();
        let character = characters.next()?;
        self.rest = characters.as_str();
        Some(character)
    }
}

/// Whether nothing in a substituted command can hide a parenthesis: a quote, a comment, a pattern or a `case`.
fn ends_at_first_parenthesis(command: &str) -> bool {
    let is_simple = |character: char| character.is_ascii_alphanumeric() || " ._+-/~:=,@%$|&>;".contains(character);
    command.chars().all(is_simple)
        && !command
            .split(|character: char| !character.is_alphanumeric())
            .any(|word| word == "case")
}

/// Whether a redirection may follow the word at once. After any other word, its sign is part of the word.
fn is_stream(word: &str) -> bool {
    matches!(word, "" | "1" | "2" | "3" | "4" | "5" | "6" | "*")
}

fn is_part_of_variable(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | ':')
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(variable, _)| {
        let variable = variable.strip_suffix('+').unwrap_or(variable);
        let is_name = |character: char| character.is_ascii_alphanumeric() || character == '_';
        variable.starts_with(|first: char| is_name(first) && !first.is_ascii_digit()) && variable.chars().all(is_name)
    })
}

fn is_duration(word: &str) -> bool {
    let number = word.strip_suffix(['s', 'm', 'h', 'd']).unwrap_or(word);
    number.starts_with(|first: char| first.is_ascii_digit())
        && number
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
}

/// The name without its folder, if the word can only be a program.
fn program_name(shell: Shell, word: &str) -> Option<&str> {
    let separators: &[char] = match shell {
        Bash => &['/'],
        PowerShell => &['/', '\\'],
    };
    let path = match word.as_bytes() {
        [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic() => word.get(2..)?,
        [b'0'..=b'9', ..] if shell == PowerShell => return None,
        _ => word,
    };
    let is_plain =
        |character: char| character.is_alphanumeric() || "._+-~".contains(character) || separators.contains(&character);
    let looks_like_option = path.starts_with(['-', '+']);
    if looks_like_option || !path.chars().all(is_plain) {
        return None;
    }
    let name = path.rsplit(separators).next()?;
    let name = name.strip_suffix(".exe").unwrap_or(name);
    (is_plausible_name(name) && !shell.is_reserved(name)).then_some(name)
}

fn is_plausible_name(word: &str) -> bool {
    let has_known_characters = word
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'));
    let has_known_ends = word.starts_with(|first: char| first.is_ascii_alphanumeric())
        && word.ends_with(|last: char| last.is_ascii_alphanumeric() || last == '+')
        && word.contains(|character: char| character.is_ascii_alphabetic());
    word.len() <= 32 && has_known_characters && has_known_ends && !looks_like_secret(word)
}

#[cfg(test)]
mod tests;
