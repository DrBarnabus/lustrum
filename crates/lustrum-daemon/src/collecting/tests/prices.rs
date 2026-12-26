use std::collections::BTreeMap;

use lustrum_model::TokenRates;

use super::*;

const DAY: i64 = 24 * 60 * 60 * 1_000;
/// Has no bundled price.
const ALDER: &str = "claude-alder-9";

fn flat_price(model: &str, starts_at: i64, dollars: u64) -> Price {
    let rate = dollars * 1_000_000_000;
    Price {
        model: model.to_owned(),
        starts_at,
        rates: TokenRates {
            input: rate,
            output: rate,
            cache_read: Some(rate),
            cache_write_5m: Some(rate),
            cache_write_1h: Some(rate),
        },
        long_context: None,
        web_search_nanodollars: None,
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

fn store_in(folder: &TempDir) -> Store {
    Store::open(folder.path().join("data").join("lustrum.db")).unwrap()
}

#[test]
fn a_start_drops_the_downloaded_prices_that_the_bundled_ones_have_judged() {
    let bundled = PriceFile::bundled().unwrap();
    let price = bundled.prices.last().unwrap();
    let day_after = Timestamp::from_millisecond(bundled.compared_at + DAY).unwrap();
    let of_bundled_model = reply(1, "msg_bundled")
        .replace(ALDER, &price.model)
        .replace("2026-03-02", &day_after.strftime("%Y-%m-%d").to_string());
    let service = Service::start(new_folder("source = []"));
    service.write("home", MAIN, &(of_bundled_model + &reply(2, "msg_other")));
    service.configure(&service.entry("home", "home"));
    service.wait_for(MESSAGES, &"msg_bundled msg_other".to_owned());
    let costs: String = service.find(COSTS);
    let (cost, other_cost) = costs.split_once(' ').unwrap();
    assert_eq!(other_cost, "none");
    let folder = service.stop();

    let judged = flat_price(&price.model, bundled.compared_at, 1);
    let kept = flat_price(ALDER, bundled.compared_at - DAY, 1);
    let mut store = store_in(&folder);
    store
        .replace_prices(PriceOrigin::Downloaded, &[judged, kept.clone()])
        .unwrap();
    drop(store);
    let service = Service::start(folder);

    // At a dollar for a million tokens.
    service.wait_for(COSTS, &format!("{cost} 6930000"));
    let folder = service.stop();
    assert_eq!(store_in(&folder).prices(PriceOrigin::Downloaded).unwrap(), [kept]);
}
