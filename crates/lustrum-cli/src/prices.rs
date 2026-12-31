mod json;
mod update;

use std::{
    cell::Cell,
    io::{self, Write},
    time::{Duration, Instant},
};

use clap::Subcommand;
use jiff::{Timestamp, tz::TimeZone};
use lustrum_model::{ListedPrice, PricesRequest};
use lustrum_protocol::{ClientError, RequestError};

use crate::{
    ListArguments, OutputArguments, connection,
    failure::Failure,
    output::{self, Block, Column, Format, List, More, Table, Tone},
};
use json::{Price, Prices};

/// A service that has only just started refuses to list prices until it has stored them, which takes seconds if the
/// database is large.
const PREPARING_PATIENCE: Duration = Duration::from_secs(60);
const QUIET: Duration = Duration::from_secs(1);
const LONG_CONTEXT_MARK: &str = " *";

#[derive(Subcommand)]
pub enum PricesCommand {
    /// Show the price of each model now, and the prices that are known to start later.
    List {
        #[command(flatten)]
        output: OutputArguments,
        #[command(flatten)]
        list: ListArguments,
    },
    /// Download LiteLLM's public price list, to look for newer prices. This uses the network.
    Update {
        #[command(flatten)]
        output: OutputArguments,
    },
}

pub fn run(command: PricesCommand) -> Result<(), Failure> {
    match command {
        PricesCommand::List { output, list } => {
            let prices = Prices::new(listed()?, list.limit as usize);
            let format = Format::choose(output.json);
            if format == Format::Json {
                output::json("prices", &prices)
            } else {
                output::print(&blocks(&prices, Timestamp::now()), format)
            }
        }
        PricesCommand::Update { output } => update::run(Format::choose(output.json)),
    }
}

fn tell(message: &str) {
    let _ = writeln!(io::stderr(), "{}", output::one_line(message));
}

fn patience_for(error: &ClientError) -> Duration {
    if matches!(error, ClientError::Refused(RequestError::Preparing)) {
        PREPARING_PATIENCE
    } else {
        connection::PATIENCE
    }
}

fn listed() -> Result<Vec<ListedPrice>, Failure> {
    let first_refused = Cell::new(None);
    let has_told = Cell::new(false);
    connection::ask_for(patience_for, |client| {
        let request = PricesRequest {
            now: Timestamp::now().as_millisecond(),
        };
        let answer = client.prices(request, None)?.wait();
        if matches!(answer, Err(ClientError::Refused(RequestError::Preparing))) {
            let since = first_refused.get().unwrap_or_else(Instant::now);
            first_refused.set(Some(since));
            if since.elapsed() > QUIET && !has_told.replace(true) {
                tell("Waiting for the service, which has just started and is still storing its prices.");
            }
        }
        Ok(answer?.value)
    })
}

fn blocks(prices: &Prices, now: Timestamp) -> Vec<Block> {
    if prices.in_use.total == 0 && prices.later.total == 0 {
        return vec![Block::Line(Tone::Plain, "no prices are known".to_owned())];
    }
    let mut blocks = vec![table("prices in use, in dollars per million tokens", &prices.in_use)];
    let is_still_to_come = |price: &Price| {
        let starts_at = price.starts_at.as_deref().and_then(|at| at.parse::<Timestamp>().ok());
        starts_at.is_some_and(|at| at > now)
    };
    if prices.in_use.items.iter().any(is_still_to_come) {
        blocks.push(Block::Line(
            Tone::Plain,
            "a price in use from a day still to come is the model's first, which calls made before that day take too"
                .to_owned(),
        ));
    }
    if prices.later.total == 0 {
        blocks.push(Block::Line(
            Tone::Plain,
            "no prices are known to start later".to_owned(),
        ));
    } else {
        blocks.push(table(
            "prices that start later, in dollars per million tokens",
            &prices.later,
        ));
    }
    let mut shown = prices.in_use.items.iter().chain(&prices.later.items);
    let footnote = if shown.any(|price| price.long_context.is_some()) {
        "* costs more with a long context. --json also gives those rates, web searches, and multipliers for speed \
         and region"
    } else {
        "--json also gives web searches, long contexts, and multipliers for speed and region"
    };
    blocks.push(Block::Line(Tone::Plain, footnote.to_owned()));
    blocks
}

fn table(title: &str, prices: &List<Price>) -> Block {
    let rows = prices.items.iter().map(|price| {
        let mark = price.long_context.as_ref().map_or("", |_| LONG_CONTEXT_MARK);
        [
            format!("{}{mark}", price.model),
            dollars(Some(price.rates.input)),
            dollars(Some(price.rates.output)),
            dollars(price.rates.cache_read),
            dollars(price.rates.cache_write_5m),
            dollars(price.rates.cache_write_1h),
            first_day(price.starts_at.as_deref()),
            price.origin.to_owned(),
        ]
        .map(|cell| (Tone::Plain, cell))
        .into()
    });
    Block::Table(Table {
        title: title.to_owned(),
        columns: vec![
            Column::text("model"),
            Column::number("input"),
            Column::number("output"),
            Column::number("cache read"),
            Column::number("cache write 5m"),
            Column::number("cache write 1h"),
            Column::text("from (UTC)"),
            Column::text("origin"),
        ],
        rows: rows.collect(),
        omitted: prices.omitted(),
        more: More::ByLimit,
    })
}

/// With at least the cents, and every further digit that there is.
fn dollars(rate: Option<json::Rate>) -> String {
    const NANODOLLARS: u64 = 1_000_000_000;
    let Some(json::Rate(nanodollars)) = rate else {
        return "unknown".to_owned();
    };
    let fraction = format!("{:09}", nanodollars % NANODOLLARS);
    let digits = fraction.trim_end_matches('0').len().max(2);
    format!("${}.{:.digits$}", nanodollars / NANODOLLARS, fraction)
}

/// The day in UTC, because that is when a price starts.
fn first_day(starts_at: Option<&str>) -> String {
    starts_at.map_or_else(
        || "all dates".to_owned(),
        |at| {
            at.parse::<Timestamp>().map_or_else(
                |_| "unknown".to_owned(),
                |at| TimeZone::UTC.to_datetime(at).date().to_string(),
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_service_that_is_still_storing_its_prices_is_waited_for_longer() {
        assert_eq!(
            patience_for(&ClientError::Refused(RequestError::Preparing)),
            PREPARING_PATIENCE
        );
        for error in [RequestError::DatabaseFailed, RequestError::Stopping] {
            assert_eq!(patience_for(&ClientError::Refused(error)), connection::PATIENCE);
        }
    }

    #[test]
    fn a_rate_has_its_cents_and_every_further_digit() {
        for (nanodollars, written) in [
            (0, "$0.00"),
            (5_000_000_000, "$5.00"),
            (500_000_000, "$0.50"),
            (1_375_000_000, "$1.375"),
            (80_000_000, "$0.08"),
            (1, "$0.000000001"),
            (1_234_000_000_000, "$1234.00"),
        ] {
            assert_eq!(dollars(Some(json::Rate(nanodollars))), written);
        }
        assert_eq!(dollars(None), "unknown");
    }
}
