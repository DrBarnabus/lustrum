mod agents;
mod connection;
mod dates;
mod failure;
mod filters;
mod finding;
mod findings;
mod format;
mod guide;
mod output;
mod paths;
mod prices;
mod project;
mod reindex;
mod report;
mod selection;
mod service;
mod session;
mod skill;
mod spent;
mod status;
mod tool;
mod tool_calls;

use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

use crate::{
    dates::DateArgument, filters::FilterArguments, output::Format, prices::PricesCommand, report::By,
    service::ServiceCommand, skill::SkillCommand, tool::ToolArguments,
};

const DEFAULT_LIMIT: u32 = 10;

/// Shows where the time, tokens and money of Claude Code sessions went.
#[derive(Parser)]
#[command(name = "lustrum", version)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show what the service is doing, and what is wrong.
    #[command(mut_arg("limit", |limit| limit.help("How many rows of each list to show. 100 is the most")))]
    Status {
        #[command(flatten)]
        output: OutputArguments,
        #[command(flatten)]
        list: ListArguments,
    },
    /// Show what one session cost, what it did and what was inefficient in it.
    #[command(mut_arg("limit", |limit| limit.help("How many threads, including the main one, and findings to show. 100 findings is the most")))]
    Session {
        /// The session's ID. Without one, the session that this runs in.
        #[arg(value_name = "ID")]
        id: Option<String>,
        #[command(flatten)]
        output: OutputArguments,
        #[command(flatten)]
        list: ListArguments,
    },
    /// List what was inefficient in the sessions of a period, or in one session.
    #[command(mut_arg("limit", |limit| limit.help("How many findings to show. 100 is the most")))]
    Findings {
        /// Only this session, whenever it was. The filters can't be given with it.
        #[arg(long, value_name = "ID", conflicts_with = "FilterArguments")]
        session: Option<String>,
        #[command(flatten)]
        filters: FilterArguments,
        #[command(flatten)]
        output: OutputArguments,
        #[command(flatten)]
        list: ListArguments,
    },
    /// Add up usage by day, project, branch, model, tool, skill, subagent or session.
    Report {
        /// What each row is.
        #[arg(long, value_enum)]
        by: By,
        #[command(flatten)]
        filters: FilterArguments,
        #[command(flatten)]
        output: OutputArguments,
        #[command(flatten)]
        list: ListArguments,
    },
    /// Show the times, descriptors and slowest calls of one tool.
    #[command(mut_arg("limit", |limit| limit.help("How many descriptors and calls to show. 100 of each is the most")))]
    Tool {
        #[command(flatten)]
        tool: ToolArguments,
        #[command(flatten)]
        filters: FilterArguments,
        #[command(flatten)]
        output: OutputArguments,
        #[command(flatten)]
        list: ListArguments,
    },
    /// Have the files that are still there read again from the start.
    Reindex {
        /// Only the source of this name.
        #[arg(long, value_name = "NAME")]
        source: Option<String>,
        /// Only files with anything that may have happened since then: today, 7d, 30d, all or YYYY-MM-DD.
        #[arg(long, value_name = "DATE")]
        since: Option<DateArgument>,
        #[command(flatten)]
        output: OutputArguments,
    },
    /// Show what models cost, or download newer prices.
    #[command(subcommand)]
    Prices(PricesCommand),
    /// Print the guide for agents.
    Guide,
    /// Print, install or remove the skill, which tells agents when to use Lustrum.
    #[command(subcommand)]
    Skill(SkillCommand),
    /// Control the background service, which collects the data.
    #[command(subcommand)]
    Service(ServiceCommand),
}

#[derive(Args)]
struct OutputArguments {
    /// Print one JSON object.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct ListArguments {
    /// How many rows of each list to show.
    #[arg(long, value_name = "ROWS", default_value_t = DEFAULT_LIMIT, value_parser = clap::value_parser!(u32).range(1..))]
    limit: u32,
}

fn main() -> ExitCode {
    let done = match Arguments::parse().command {
        Command::Status { output, list } => status::run(Format::choose(output.json), list.limit),
        Command::Session { id, output, list } => session::run(id, Format::choose(output.json), list.limit),
        Command::Findings {
            session,
            filters,
            output,
            list,
        } => findings::run(session, &filters, Format::choose(output.json), list.limit),
        Command::Report {
            by,
            filters,
            output,
            list,
        } => report::run(by, &filters, Format::choose(output.json), list.limit),
        Command::Tool {
            tool,
            filters,
            output,
            list,
        } => tool::run(tool, &filters, Format::choose(output.json), list.limit),
        Command::Reindex { source, since, output } => reindex::run(source, since, Format::choose(output.json)),
        Command::Prices(command) => prices::run(command),
        Command::Guide => guide::run(),
        Command::Skill(command) => skill::run(command),
        Command::Service(command) => service::run(&command),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => failure.report(),
    }
}
