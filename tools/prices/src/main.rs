//! Shows what is new in LiteLLM's price list, and where the bundled prices differ from it. A person decides what each change means and edits the bundled prices.

mod history;
mod list;
mod report;
#[cfg(test)]
mod tests;

use std::{error::Error, process::ExitCode};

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
    Ok(whats_new(LITELLM, &PriceFile::bundled()?)?)
}

fn whats_new(url: &str, bundled: &PriceFile) -> Result<String, HistoryError> {
    let history = History::fetch(url)?;
    let mut report = Report::new(bundled);
    history.visit(&bundled.litellm_commit, |version, text| report.add(version, text))?;
    Ok(report.finish(history.latest()))
}
