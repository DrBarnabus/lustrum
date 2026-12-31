use std::{
    cmp::Reverse,
    env,
    fs::{self, File},
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use lustrum_daemon::DataFolder;
use lustrum_query::{Replica, worker::Request};
use lustrum_store::ReadOnlyStore;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    error::Error,
    output::{milliseconds, print_table},
    requests::Question,
};

pub const MODE: &str = "profile";

const STATEMENTS_SHOWN: usize = 6;
const STATEMENTS_WITH_OPERATORS: usize = 2;
const OPERATORS_SHOWN: usize = 5;
const LONGEST_TEXT: usize = 70;
/// What DuckDB says about an operator that best tells it from others of its kind.
const DETAILS: [&str; 6] = ["Table", "Conditions", "Groups", "Expression", "Projections", "Order By"];

#[derive(Deserialize)]
struct Profile {
    query: Statement,
    #[serde(default)]
    operator: Vec<Operator>,
}

#[derive(Deserialize)]
struct Statement {
    sql: String,
    total_time: f64,
    #[serde(default)]
    cpu_time: f64,
}

#[derive(Deserialize)]
struct Operator {
    name: String,
    timing: f64,
    intermediate_rows: u64,
    #[serde(default)]
    extra_info: Value,
    #[serde(default)]
    children: Vec<Operator>,
}

impl Operator {
    fn detail(&self) -> String {
        let detail = DETAILS.iter().find_map(|&name| self.extra_info.get(name));
        match detail {
            Some(Value::String(text)) => shortened(text),
            Some(Value::Array(texts)) => {
                let texts: Vec<_> = texts.iter().filter_map(Value::as_str).collect();
                shortened(&texts.join(", "))
            }
            _ => String::new(),
        }
    }
}

/// Reads requests from standard input and answers them twice, the second time with profiles. DuckDB prints them on
/// standard error, so how long the second time took goes to standard output.
pub fn answer_with_profiles(folder: &DataFolder) -> Result<(), Error> {
    let requests: Vec<Request> = serde_json::from_reader(io::stdin())?;
    let mut store = ReadOnlyStore::open(folder.database())?;
    let mut replica = Replica::open(folder.copy(), &mut store)?.replica;
    answer_all(&mut replica, &mut store, &requests)?;
    replica.print_profiles()?;
    let started = Instant::now();
    answer_all(&mut replica, &mut store, &requests)?;
    serde_json::to_writer(io::stdout(), &started.elapsed())?;
    Ok(())
}

fn answer_all(replica: &mut Replica, store: &mut ReadOnlyStore, requests: &[Request]) -> Result<(), Error> {
    requests.iter().try_for_each(|request| answer(replica, store, request))
}

fn answer(replica: &mut Replica, store: &mut ReadOnlyStore, request: &Request) -> Result<(), Error> {
    let main_database = replica.catch_up(store)?;
    match request {
        Request::Overview(request) => drop(replica.overview(request)?),
        Request::Report(request) => drop(replica.report(request)?),
        Request::Sessions(request) => drop(replica.sessions(request)?),
        Request::Tool(request) => drop(replica.tool(request)?),
        Request::Efficiency(request) => drop(replica.efficiency(request, main_database)?),
        _ => return Err(Error::Unexpected("a request that only catches up can't be profiled")),
    }
    Ok(())
}

pub fn print(folder: &DataFolder, saved: &Path, question: &Question) -> Result<(), Error> {
    let mut process = Command::new(env::current_exe()?)
        .arg(MODE)
        .arg(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut input) = process.stdin.take() {
        input.write_all(&serde_json::to_vec(&question.requests)?)?;
    }
    let output = process.wait_with_output()?;
    if !output.status.success() {
        io::stderr().write_all(&output.stderr)?;
        return Err(Error::Unexpected("a request could not be profiled"));
    }
    let elapsed: Duration = serde_json::from_slice(&output.stdout)?;
    let profiles = serde_json::Deserializer::from_slice(&output.stderr)
        .into_iter()
        .collect::<Result<Vec<Value>, _>>()?;

    fs::create_dir_all(saved)?;
    let name = format!("{} {}.json", question.name, question.range)
        .replace(' ', "-")
        .replace('`', "");
    serde_json::to_writer_pretty(File::create(saved.join(name))?, &profiles)?;

    let mut profiles = profiles
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<Profile>, _>>()?;
    profiles.sort_by(|one, other| other.query.total_time.total_cmp(&one.query.total_time));
    summarise(question, elapsed, &profiles);
    Ok(())
}

fn summarise(question: &Question, elapsed: Duration, profiles: &[Profile]) {
    let in_duckdb: f64 = profiles.iter().map(|profile| profile.query.total_time).sum();
    println!("### {}, {}\n", question.name, question.range);
    println!(
        "{} ms, of which {} in {} statements of DuckDB.\n",
        milliseconds(elapsed),
        in_milliseconds(in_duckdb),
        profiles.len()
    );
    let statements = profiles.iter().take(STATEMENTS_SHOWN).map(|profile| {
        vec![
            shortened(&profile.query.sql),
            in_milliseconds(profile.query.total_time),
            format!("{:.0}%", 100.0 * profile.query.total_time / elapsed.as_secs_f64()),
            in_milliseconds(profile.query.cpu_time),
        ]
    });
    print_table(1, &["Statement", "ms", "Share", "ms of all threads"], statements);

    for profile in profiles.iter().take(STATEMENTS_WITH_OPERATORS) {
        println!("Slowest operators of `{}`:\n", shortened(&profile.query.sql));
        let mut operators = Vec::new();
        flatten(&profile.operator, &mut operators);
        operators.sort_by_key(|operator| Reverse(Duration::from_secs_f64(operator.timing)));
        let rows = operators.iter().take(OPERATORS_SHOWN).map(|operator| {
            vec![
                operator.name.clone(),
                operator.detail(),
                in_milliseconds(operator.timing),
                operator.intermediate_rows.to_string(),
            ]
        });
        print_table(2, &["Operator", "Of", "ms of all threads", "Rows"], rows);
    }
}

fn flatten<'a>(operators: &'a [Operator], all: &mut Vec<&'a Operator>) {
    for operator in operators {
        all.push(operator);
        flatten(&operator.children, all);
    }
}

fn in_milliseconds(seconds: f64) -> String {
    format!("{:.1}", seconds * 1_000.0)
}

/// On one line, and safe in a table.
fn shortened(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    let text = words.join(" ").replace('|', "\\|");
    if text.chars().count() <= LONGEST_TEXT {
        return text;
    }
    let start: String = text.chars().take(LONGEST_TEXT).collect();
    format!("{start}...")
}
