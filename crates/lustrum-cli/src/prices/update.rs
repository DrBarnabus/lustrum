use std::{
    collections::BTreeSet,
    thread,
    time::{Duration, Instant},
};

use jiff::Timestamp;
use lustrum_model::{ListedPrice, PriceCheckProblem, PriceOrigin, PricesStatus};
use serde::Serialize;

use crate::{
    connection,
    failure::Failure,
    output::{self, Block, Format, Tone},
};

use super::{json::List, listed, tell};

const SOURCE: &str = "LiteLLM's price list from raw.githubusercontent.com";
/// The service gives up on a download after about a minute.
const GIVE_UP_AFTER: Duration = Duration::from_mins(3);
/// How many models a line of text names at most.
const NAMED_MODELS: usize = 10;
const TIME_BETWEEN_LOOKS: Duration = Duration::from_millis(200);

/// What `prices update --json` prints.
#[derive(Debug, Serialize)]
struct PriceUpdate {
    has_new_prices: bool,
    /// The models whose price in use or to come is another than before.
    /// `None` if there are new prices, but they can't be read.
    updated_models: Option<List<String>>,
    /// The models that kept what they had, because the listed price can't be right.
    skipped_models: List<String>,
    checked_at: Option<String>,
}

pub fn run(format: Format) -> Result<(), Failure> {
    let before = listed()?;
    let status = connection::ask(prices_status)?;
    let is_under_way = status.checking_since.is_some();
    if is_under_way {
        tell(&format!(
            "Waiting for the download of {SOURCE}, which is already under way."
        ));
    } else {
        tell(&format!("Downloading {SOURCE}, which uses the network."));
        connection::ask(|client| client.update_prices())?;
    }
    let ended = wait_for_end(&status, GIVE_UP_AFTER, || connection::ask(prices_status))?;
    if let Some(problem) = &ended.problem {
        return Err(Failure::unexpected(
            format!(
                "no newer prices could be got: {}. The prices from before stay in use",
                problem.message.trim_end_matches('.')
            ),
            next_step(problem.kind),
        ));
    }
    let has_new_prices = ended.changed_at != status.changed_at;
    let updated_models = if has_new_prices {
        match listed() {
            Ok(after) => Some(all_of(updated(&before, &after))),
            Err(_) => {
                output::warn("the update succeeded, but the prices can't be read again, so no model is named");
                None
            }
        }
    } else {
        Some(all_of(Vec::new()))
    };
    let update = PriceUpdate {
        has_new_prices,
        updated_models,
        skipped_models: List {
            total: ended.skipped_models.total,
            items: ended.skipped_models.first,
        },
        checked_at: ended
            .checked_at
            .and_then(|at| Timestamp::from_millisecond(at).ok())
            .map(|at| at.to_string()),
    };
    if format == Format::Json {
        output::json("price_update", &update)
    } else {
        output::print(&blocks(&update), format)
    }
}

fn prices_status(client: &lustrum_protocol::Client) -> Result<PricesStatus, lustrum_protocol::ClientError> {
    connection::status(client).map(|status| status.prices)
}

fn all_of(items: Vec<String>) -> List<String> {
    List {
        total: items.len() as u64,
        items,
    }
}

/// The service can end before it has looked, and the one that takes its place says nothing about it.
fn has_looked(before: &PricesStatus, now: &PricesStatus) -> bool {
    let failed_before_at = before.problem.as_ref().map(|problem| problem.at);
    now.checked_at != before.checked_at
        || now
            .problem
            .as_ref()
            .is_some_and(|problem| Some(problem.at) != failed_before_at)
}

fn wait_for_end(
    before: &PricesStatus,
    patience: Duration,
    mut look: impl FnMut() -> Result<PricesStatus, Failure>,
) -> Result<PricesStatus, Failure> {
    let started = Instant::now();
    loop {
        let status = look()?;
        if status.checking_since.is_none() {
            return if has_looked(before, &status) {
                Ok(status)
            } else {
                Err(Failure::unexpected(
                    "the service ended before it had looked for newer prices",
                    "Run `lustrum prices update` again.",
                ))
            };
        }
        if started.elapsed() >= patience {
            return Err(Failure::unexpected(
                format!("the download hasn't ended after {} minutes", patience.as_secs() / 60),
                "The service goes on with it. `lustrum status` shows how it goes.",
            ));
        }
        thread::sleep(TIME_BETWEEN_LOOKS);
    }
}

fn next_step(problem: PriceCheckProblem) -> &'static str {
    match problem {
        PriceCheckProblem::Unreachable => "Check the network, and HTTPS_PROXY if you go through a proxy.",
        PriceCheckProblem::NotSecure => "Check that the system trusts the certificate of your proxy, if you have one.",
        PriceCheckProblem::Refused | PriceCheckProblem::TimedOut | PriceCheckProblem::Interrupted => "Try again later.",
        PriceCheckProblem::NotAList | PriceCheckProblem::TooFewModels => {
            "Try again later. If it stays so, a newer Lustrum may be needed."
        }
        PriceCheckProblem::NotStored | PriceCheckProblem::Other => {
            "Try again. The logs, beside the database, say more."
        }
    }
}

fn updated(before: &[ListedPrice], after: &[ListedPrice]) -> Vec<String> {
    let is_in = |prices: &[ListedPrice], sought: &ListedPrice| {
        prices
            .iter()
            .any(|listed| listed.origin == sought.origin && listed.price == sought.price)
    };
    let new = after.iter().filter(|listed| !is_in(before, listed));
    let gone = before.iter().filter(|listed| !is_in(after, listed));
    // An override can be edited meanwhile, which is no news from the download.
    let downloaded = new
        .chain(gone)
        .filter(|listed| listed.origin == PriceOrigin::Downloaded);
    let models: BTreeSet<_> = downloaded.map(|listed| listed.price.model.clone()).collect();
    models.into_iter().collect()
}

fn blocks(update: &PriceUpdate) -> Vec<Block> {
    let found = match &update.updated_models {
        None => "the update succeeded, and newer prices were stored. `lustrum prices list` shows the prices".to_owned(),
        Some(updated) if updated.total > 0 => format!(
            "new prices for {}: {}. `lustrum prices list` shows them",
            models(updated.total),
            names(updated)
        ),
        Some(_) if update.has_new_prices => {
            "newer prices were stored, but none of them is in use or starts later".to_owned()
        }
        Some(_) => "no newer prices were found".to_owned(),
    };
    let mut blocks = vec![Block::Line(Tone::Good, found)];
    let skipped = &update.skipped_models;
    if skipped.total > 0 {
        let it = if skipped.total == 1 { "it" } else { "they" };
        blocks.push(Block::Line(
            Tone::Warning,
            format!(
                "the listed price of {} can't be right, so {it} kept what {it} had: {}",
                models(skipped.total),
                names(skipped)
            ),
        ));
    }
    blocks
}

fn names(list: &List<String>) -> String {
    let named: Vec<_> = list.items.iter().take(NAMED_MODELS).map(String::as_str).collect();
    let more = match list.total.saturating_sub(named.len() as u64) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    format!("{}{more}", named.join(", "))
}

fn models(count: u64) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} model{plural}")
}

#[cfg(test)]
mod tests {
    use lustrum_model::{FirstOf, PricesProblem};

    use super::*;

    fn checking(since: Option<i64>) -> PricesStatus {
        PricesStatus {
            auto_update: false,
            is_paused: false,
            checking_since: since,
            checked_at: None,
            changed_at: None,
            problem: None,
            skipped_models: FirstOf::new(Vec::new().into_iter()),
        }
    }

    fn looked(checked_at: Option<i64>, failed_at: Option<i64>) -> PricesStatus {
        PricesStatus {
            checked_at,
            problem: failed_at.map(|at| PricesProblem {
                at,
                kind: PriceCheckProblem::TimedOut,
                message: "made up".to_owned(),
            }),
            ..checking(None)
        }
    }

    #[test]
    fn only_a_success_or_a_failure_of_its_own_ends_a_check() {
        for (before, now, ends) in [
            (looked(None, None), looked(Some(2), None), true),
            (looked(Some(1), Some(1)), looked(Some(2), None), true),
            (looked(Some(1), None), looked(Some(1), Some(2)), true),
            (looked(Some(1), Some(1)), looked(Some(1), Some(2)), true),
            (looked(None, None), looked(None, None), false),
            (looked(Some(1), Some(1)), looked(Some(1), Some(1)), false),
            (looked(Some(1), Some(1)), looked(Some(1), None), false),
        ] {
            assert_eq!(has_looked(&before, &now), ends, "{before:?} {now:?}");
        }
    }

    #[test]
    fn a_download_is_waited_for_until_it_ends() {
        let mut looks = 0;

        let ended = wait_for_end(&checking(None), Duration::from_mins(3), || {
            looks += 1;
            Ok(if looks < 3 {
                checking(Some(1))
            } else {
                looked(Some(2), None)
            })
        });

        assert_eq!(ended.map(|status| status.checked_at).ok(), Some(Some(2)));
        assert_eq!(looks, 3);
    }

    #[test]
    fn waiting_for_a_download_ends() {
        let ended = wait_for_end(&checking(None), Duration::ZERO, || Ok(checking(Some(1))));

        assert!(ended.is_err());
    }
}
