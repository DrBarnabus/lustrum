use std::collections::BTreeSet;

use clap::{Arg, ArgAction, Args, Command, CommandFactory};

use super::GUIDE;
use crate::{Arguments, filters::FilterArguments, skill::text::Edition};

/// What clap answers without being told to.
const OF_CLAP: [&str; 2] = ["--help", "--version"];

/// Options that mean the same in every command that has them, so showing each once is enough. The filters are too, in a
/// command that has all of them.
const ALIKE_EVERYWHERE: [&str; 2] = ["json", "limit"];

struct Code<'a> {
    text: &'a str,
    /// A line of a code block, or what a line or an item of a list starts with. Anything else only mentions things.
    is_entry: bool,
}

/// The code spans and the lines of the code blocks, without their comments.
fn code_of(guide: &str) -> Vec<Code<'_>> {
    let mut code = Vec::new();
    let mut is_in_block = false;
    for line in guide.lines() {
        if line.starts_with("```") {
            is_in_block = !is_in_block;
        } else if is_in_block {
            let text = line.split(" #").next().unwrap_or(line).trim_end();
            code.push(Code { text, is_entry: true });
        } else {
            let starts_with_code = line.strip_prefix("- ").unwrap_or(line).starts_with('`');
            let spans = line.split('`').skip(1).step_by(2).enumerate();
            code.extend(spans.map(|(index, text)| Code {
                text,
                is_entry: index == 0 && starts_with_code,
            }));
        }
    }
    code
}

fn has_option(command: &Command, option: &str) -> bool {
    command
        .get_arguments()
        .any(|argument| argument.get_long() == option.strip_prefix("--"))
        || command.get_subcommands().any(|command| has_option(command, option))
}

fn values_of(argument: &Arg) -> Vec<String> {
    if !argument.get_action().takes_values() {
        return Vec::new();
    }
    let values = argument.get_possible_values().into_iter();
    values.map(|value| value.get_name().to_owned()).collect()
}

/// What the guide shows of the program, and what it names that the program doesn't have. `a|b` stands for both.
#[derive(Default)]
struct Shown {
    commands: BTreeSet<String>,
    /// Each with the command that it follows.
    options: BTreeSet<(String, String)>,
    /// Arguments, and what an option is given if it only takes certain values, each with the command that it follows.
    values: BTreeSet<(String, String)>,
    unknown: BTreeSet<String>,
}

impl Shown {
    fn in_guide(program: &Command, guide: &str) -> Self {
        let mut shown = Self::default();
        for code in code_of(guide) {
            let mut words = code.text.split_whitespace().peekable();
            if words
                .next_if(|word| matches!(*word, "lustrum" | "lustrum.exe"))
                .is_some()
            {
                if words.peek().is_some() {
                    shown.invocation(program, &code, words);
                }
            } else {
                for option in words.filter(|word| word.starts_with("--")) {
                    if !OF_CLAP.contains(&option) && !has_option(program, option) {
                        shown.unknown.insert(code.text.to_owned());
                    }
                    shown.options.insert((String::new(), option.to_owned()));
                }
            }
        }
        shown
    }

    fn invocation<'a>(&mut self, program: &Command, code: &Code, words: impl Iterator<Item = &'a str>) {
        let mut commands = vec![(String::new(), program)];
        // The option whose values the next word names.
        let mut expecting: Option<String> = None;
        for word in words {
            if let Some(option) = expecting.take() {
                self.values_given(&commands, code.text, &option, word);
            } else if word.starts_with('-') {
                let (option, value) = word
                    .split_once('=')
                    .map_or((word, None), |(option, value)| (option, Some(value)));
                if OF_CLAP.contains(&option) {
                    continue;
                }
                let arguments: Vec<_> = commands
                    .iter()
                    .map(|(_, command)| {
                        let long = option.strip_prefix("--");
                        command.get_arguments().find(|argument| argument.get_long() == long)
                    })
                    .collect();
                if arguments.contains(&None) {
                    self.unknown.insert(code.text.to_owned());
                    continue;
                }
                for (path, _) in &commands {
                    self.options.insert((path.clone(), option.to_owned()));
                }
                if arguments
                    .iter()
                    .flatten()
                    .any(|argument| !values_of(argument).is_empty())
                {
                    match value {
                        Some(value) => self.values_given(&commands, code.text, option, value),
                        None => expecting = Some(option.to_owned()),
                    }
                }
            } else if commands.iter().any(|(_, command)| command.has_subcommands()) {
                let mut next = Vec::new();
                for name in word.split('|') {
                    let found = commands.iter().find_map(|(path, command)| {
                        let command = command.find_subcommand(name)?;
                        Some((format!("{path} {name}").trim_start().to_owned(), command))
                    });
                    match found {
                        Some(found) => next.push(found),
                        None => {
                            self.unknown.insert(code.text.to_owned());
                        }
                    }
                }
                if next.is_empty() {
                    return;
                }
                commands = next;
            } else {
                for (path, _) in &commands {
                    let value = word.trim_matches(['[', ']', '<', '>', '"', '$']);
                    self.values.insert((path.clone(), value.to_owned()));
                }
            }
        }
        if code.is_entry {
            self.commands.extend(commands.into_iter().map(|(path, _)| path));
        }
        // Anything else is a whole command line, which must work as it is written.
        if !code.text.contains(['|', '[']) {
            let words = code.text.split_whitespace().map(|word| word.trim_matches('"'));
            if program.clone().try_get_matches_from(words).is_err() {
                self.unknown.insert(code.text.to_owned());
            }
        }
    }

    fn values_given(&mut self, commands: &[(String, &Command)], code: &str, option: &str, values: &str) {
        for (path, command) in commands {
            let long = option.strip_prefix("--");
            let argument = command.get_arguments().find(|argument| argument.get_long() == long);
            let possible = argument.map(values_of).unwrap_or_default();
            for value in values.split('|') {
                if !possible.iter().any(|possible| possible == value) {
                    self.unknown.insert(code.to_owned());
                }
                self.values.insert((path.clone(), format!("{option} {value}")));
            }
        }
    }

    fn lacks(&self, command: &Command, filters: &Command, path: &str, lacking: &mut Vec<String>) {
        if !command.has_subcommands() && !self.commands.contains(path) {
            lacking.push(format!("lustrum {path}"));
        }
        let has = |long: &str| {
            command
                .get_arguments()
                .any(|argument| argument.get_long() == Some(long))
        };
        let takes_filters = filters.get_arguments().filter_map(Arg::get_long).all(has);
        for argument in command.get_arguments() {
            if let Some(long) = argument.get_long() {
                let option = format!("--{long}");
                let is_alike = ALIKE_EVERYWHERE.contains(&long)
                    || takes_filters && filters.get_arguments().any(|filter| filter.get_long() == Some(long));
                let is_shown = if is_alike {
                    self.options.iter().any(|(_, shown)| *shown == option)
                } else {
                    self.options.contains(&(path.to_owned(), option.clone()))
                };
                if !is_shown {
                    lacking.push(format!("{option} of lustrum {path}"));
                }
                for value in values_of(argument) {
                    let given = format!("{option} {value}");
                    if !self.values.contains(&(path.to_owned(), given.clone())) {
                        lacking.push(format!("{given} of lustrum {path}"));
                    }
                }
            } else {
                let names = argument.get_value_names().unwrap_or_default();
                let name = names
                    .first()
                    .map_or_else(|| argument.get_id().as_str(), |name| name.as_str());
                if !self.values.contains(&(path.to_owned(), name.to_owned())) {
                    lacking.push(format!("{name} of lustrum {path}"));
                }
            }
        }
        for subcommand in command.get_subcommands() {
            let path = format!("{path} {}", subcommand.get_name());
            self.lacks(subcommand, filters, path.trim_start(), lacking);
        }
    }
}

/// What the guide leaves out, and what it names that doesn't exist.
fn drift(program: &Command, filters: &Command, guide: &str) -> (Vec<String>, Vec<String>) {
    let shown = Shown::in_guide(program, guide);
    let mut lacking = Vec::new();
    shown.lacks(program, filters, "", &mut lacking);
    (lacking, shown.unknown.into_iter().collect())
}

#[test]
fn the_guide_has_every_command_and_option_and_no_other() {
    let filters = FilterArguments::augment_args(Command::new("filters"));

    let (lacking, unknown) = drift(&Arguments::command(), &filters, GUIDE);

    assert!(lacking.is_empty(), "the guide lacks {lacking:#?}");
    assert!(unknown.is_empty(), "the program doesn't take {unknown:#?}");
}

#[test]
fn every_edition_of_the_skill_names_these_commands_and_nothing_that_does_not_exist() {
    for edition in [Edition::Ordinary, Edition::InsideWsl] {
        let skill = edition.text();

        let shown = Shown::in_guide(&Arguments::command(), &skill);

        assert!(
            shown.unknown.is_empty(),
            "the program doesn't take {:#?}",
            shown.unknown
        );
        assert_eq!(
            shown.commands,
            ["guide", "report", "session"].map(str::to_owned).into(),
            "{skill}"
        );
    }
}

fn flag(name: &'static str) -> Arg {
    Arg::new(name).long(name).action(ArgAction::SetTrue)
}

fn program() -> Command {
    let by = Arg::new("by").long("by").value_parser(["leaf", "root"]);
    let days = Arg::new("days").long("days").value_parser(clap::value_parser!(u8));
    Command::new("lustrum")
        .subcommand(
            Command::new("shed")
                .arg(flag("json"))
                .arg(by)
                .arg(days)
                .arg(Arg::new("ID")),
        )
        .subcommand(
            Command::new("orchard")
                .subcommand_required(true)
                .subcommand(Command::new("pick").arg(flag("hard")))
                .subcommand(Command::new("prune").arg(flag("hard")))
                .subcommand(Command::new("count").arg(flag("near")).arg(flag("far"))),
        )
}

fn filters() -> Command {
    Command::new("filters").arg(flag("near")).arg(flag("far"))
}

const COMPLETE: &str = "- `lustrum shed [ID]` takes `--json`, `--near` and `--far`.\n```sh\n\
                        lustrum.exe orchard pick|prune --hard # both\nlustrum orchard count\n\
                        lustrum shed --by leaf|root\nlustrum shed --days 7\n```\n";

#[test]
fn whatever_the_guide_leaves_out_is_found() {
    assert_eq!(drift(&program(), &filters(), COMPLETE), (Vec::new(), Vec::new()));
    for (part, instead, lacking) in [
        ("[ID]", "", vec!["ID of lustrum shed"]),
        ("`--json`", "", vec!["--json of lustrum shed"]),
        ("`--far`", "", vec!["--far of lustrum orchard count"]),
        ("|root", "", vec!["--by root of lustrum shed"]),
        ("lustrum shed --days 7\n", "", vec!["--days of lustrum shed"]),
        ("lustrum orchard count\n", "", vec!["lustrum orchard count"]),
        (
            "lustrum orchard count\n",
            "```\nSee `lustrum orchard count`.\n```\n",
            vec!["lustrum orchard count"],
        ),
        (
            "pick|prune --hard",
            "pick|prune",
            vec!["--hard of lustrum orchard pick", "--hard of lustrum orchard prune"],
        ),
        (
            "pick|prune --hard",
            "pick|prune\nlustrum orchard prune --hard",
            vec!["--hard of lustrum orchard pick"],
        ),
    ] {
        let guide = COMPLETE.replace(part, instead);

        assert_eq!(drift(&program(), &filters(), &guide).0, lacking, "{guide}");
    }
}

#[test]
fn whatever_the_guide_names_that_does_not_exist_is_found() {
    for named in [
        "lustrum barn",
        "lustrum.exe orchard pick|graft",
        "lustrum orchard count --hard",
        "lustrum shed --hard",
        "lustrum shed --by twig",
        "lustrum shed --by=leaf|twig",
        "lustrum shed --days many",
        "lustrum orchard",
        "--soft",
    ] {
        let guide = format!("{COMPLETE}`{named}`\n");

        assert_eq!(drift(&program(), &filters(), &guide).1, [named], "{guide}");
    }
}
