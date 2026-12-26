//! Shows what is new in LiteLLM's price list, and where the bundled prices differ from it. A person decides what each change means and edits the bundled prices.

mod history;
mod report;
#[cfg(test)]
mod tests;

use std::{error::Error, process::ExitCode};

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use lustrum_prices::PriceFile;

use history::{History, HistoryError};
use report::Report;

const LITELLM: &str = "https://github.com/BerriAI/litellm.git";

fn main() -> ExitCode {
    match run() {
        Ok(report) => {
            print!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<String, Box<dyn Error>> {
    let today = Timestamp::now().to_zoned_datetime(TimeZone::UTC).date();
    Ok(whats_new(LITELLM, &PriceFile::bundled()?, today)?)
}

fn whats_new(url: &str, bundled: &PriceFile, today: Date) -> Result<String, HistoryError> {
    let history = History::fetch(url)?;
    let mut report = Report::new(bundled);
    history.visit(&bundled.litellm_commit, |version, text| report.add(version, text))?;
    Ok(report.finish(history.latest(), today))
}
