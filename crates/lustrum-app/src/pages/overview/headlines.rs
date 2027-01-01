//! The headline numbers in words, each against the period before.

use gpui_kit::SharedString;
use jiff::tz::TimeZone;
use lustrum_format::{count, counted, duration, exact_count, exact_duration, money_with_cents, percentage};
use lustrum_model::{Cost, DateRange, Direction, Overview, Period, PreviousPeriod, SessionColumn, Totals};

use crate::{
    filter_bar::range_words,
    timeline::clock,
    wording::{cost, exact_cost},
};

/// Decimals say nothing any more from 1,000 percent on, which this is rounded to.
const LARGE_PERCENTAGE: f64 = 999.95;
/// How [`cost`] and [`exact_cost`] begin if some of what was used has no price.
const AT_LEAST: &str = "≥ ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Headline {
    pub label: &'static str,
    pub value: String,
    pub change: Option<Change>,
    pub beside: String,
    pub below: String,
    pub exact: Exact,
    pub spoken: SharedString,
    pub order: (SessionColumn, Direction),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exact {
    pub now: SharedString,
    pub before: Vec<(SharedString, SharedString)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub way: Option<Way>,
    pub verdict: Verdict,
    pub words: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Neutral,
    Better,
    Worse,
}

/// Which way is plainly better.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    More,
    Less,
    Neither,
}

impl Change {
    fn new(way: Option<Way>, wanted: Wanted, words: impl Into<String>) -> Self {
        let verdict = match (way, wanted) {
            (None, _) | (_, Wanted::Neither) => Verdict::Neutral,
            (Some(Way::Up), Wanted::More) | (Some(Way::Down), Wanted::Less) => Verdict::Better,
            (Some(Way::Up), Wanted::Less) | (Some(Way::Down), Wanted::More) => Verdict::Worse,
        };
        Self {
            way,
            verdict,
            words: words.into(),
        }
    }

    fn link(&self) -> &'static str {
        if self.way.is_some() { "than" } else { "from" }
    }

    fn of_amounts(now: u64, before: u64, wanted: Wanted) -> Self {
        let (way, more_or_less) = match now.cmp(&before) {
            std::cmp::Ordering::Equal => return Self::new(None, wanted, "No change"),
            std::cmp::Ordering::Greater => (Way::Up, "more"),
            std::cmp::Ordering::Less => (Way::Down, "less"),
        };
        if before == 0 {
            return Self::new(Some(way), wanted, "More");
        }
        let share = now.abs_diff(before) as f64 / before as f64;
        let percent = if share * 100. >= LARGE_PERCENTAGE {
            format!("{}%", exact_count((share * 100.).round() as u64))
        } else {
            percentage(Some(share))
        };
        Self::new(Some(way), wanted, format!("{percent} {more_or_less}"))
    }

    /// `None` if what has no price could turn it round.
    fn of_costs(now: Cost, before: Cost) -> Option<Self> {
        let change = Self::of_amounts(now.nanodollars?, before.nanodollars?, Wanted::Less);
        let (is_all_of_now, is_all_of_before) = (now.unpriced_tokens == 0, before.unpriced_tokens == 0);
        let is_certain = match change.way {
            Some(Way::Up) => is_all_of_before,
            Some(Way::Down) => is_all_of_now,
            None => is_all_of_now && is_all_of_before,
        };
        is_certain.then_some(change)
    }

    /// Between two rates as they are shown, so that the difference is the one that a reader finds.
    fn of_rates(now: f64, before: f64, wanted: Wanted) -> Self {
        let difference = shown_tenths(now) - shown_tenths(before);
        let points = |tenths: i64| format!("{}.{} points", tenths / 10, tenths % 10);
        match difference {
            0 => Self::new(None, wanted, "No change"),
            1.. => Self::new(Some(Way::Up), wanted, format!("{} more", points(difference))),
            _ => Self::new(Some(Way::Down), wanted, format!("{} less", points(-difference))),
        }
    }
}

/// The percentage that [`percentage`] writes, in tenths.
fn shown_tenths(rate: f64) -> i64 {
    let tenths = (rate * 1000.).round() as i64;
    if rate < 1. { tenths.min(999) } else { tenths }
}

/// The period before, as every number is compared with it.
struct Before {
    totals: Totals,
    name: String,
    /// Its dates, and up to when the last one counts.
    dates: String,
}

impl Before {
    fn new(previous: &PreviousPeriod, zone: &TimeZone) -> Self {
        let Period { first, last } = previous.period;
        let days = last.duration_since(first).as_hours() / 24 + 1;
        let name = match u64::try_from(days) {
            Ok(1) | Err(_) => "the day before".to_owned(),
            Ok(days) => format!("the {} before", counted(days, "day")),
        };
        let dates = range_words(DateRange {
            first: Some(first),
            last: Some(last),
        });
        let until = previous.stops_at.map(|at| clock(at, zone, "%H:%M"));
        let dates = match until {
            None => dates,
            Some(until) if first == last => format!("{dates}, up to {until}"),
            Some(until) => format!("{dates}, the last day up to {until}"),
        };
        Self {
            totals: previous.totals,
            name,
            dates,
        }
    }
}

pub fn headlines(overview: &Overview, zone: &TimeZone) -> [Headline; 5] {
    let before = overview.previous.as_ref().map(|previous| Before::new(previous, zone));
    let before = before.as_ref();
    let now = &overview.totals;
    let amount = |label, number: fn(&Totals) -> u64, write, exact, by| {
        amount(
            Amount {
                label,
                number,
                write,
                exact,
                by,
            },
            now,
            before,
        )
    };
    [
        total_cost(now.usage.cost, before),
        amount(
            "Tokens",
            |totals| totals.usage.tokens.total(),
            count,
            |tokens| format!("{} tokens", exact_count(tokens)),
            SessionColumn::Tokens,
        ),
        amount(
            "Active time",
            |totals| totals.active_ms,
            duration,
            exact_duration,
            SessionColumn::ActiveMs,
        ),
        amount(
            "Sessions",
            |totals| totals.sessions,
            exact_count,
            |sessions| counted(sessions, "session"),
            SessionColumn::StartedAt,
        ),
        cache_hit_rate(now, before),
    ]
}

struct Amount {
    label: &'static str,
    number: fn(&Totals) -> u64,
    write: fn(u64) -> String,
    exact: fn(u64) -> String,
    by: SessionColumn,
}

fn amount(amount: Amount, now: &Totals, before: Option<&Before>) -> Headline {
    let Amount {
        label,
        number,
        write,
        exact,
        by,
    } = amount;
    let value = number(now);
    let (change, below) = match before.map(|before| number(&before.totals)) {
        Some(earlier) => (
            Some(Change::of_amounts(value, earlier, Wanted::Neither)),
            format!("from {}", write(earlier)),
        ),
        None => (None, String::new()),
    };
    let headline = Headline {
        label,
        value: write(value),
        change,
        beside: String::new(),
        below,
        exact: exact_against(exact(value), before, |totals| exact(number(totals))),
        spoken: SharedString::default(),
        order: (by, Direction::Descending),
    };
    spoken(headline, None, before)
}

fn total_cost(now: Cost, before: Option<&Before>) -> Headline {
    let write = |spent| cost(spent, money_with_cents);
    let unpriced = count(now.unpriced_tokens);
    let (value, below) = match now.nanodollars {
        None => ("No price".to_owned(), format!("{unpriced} tokens have no known price")),
        Some(nanodollars) if now.unpriced_tokens > 0 => (
            money_with_cents(nanodollars),
            format!("Without {unpriced} tokens that have no known price"),
        ),
        Some(nanodollars) => (money_with_cents(nanodollars), String::new()),
    };
    let (change, beside) = match before {
        None => (None, "No earlier data to compare with".to_owned()),
        Some(before) => {
            let earlier = before.totals.usage.cost;
            let change = Change::of_costs(now, earlier);
            let beside = match &change {
                Some(change) => format!("{} {}, {}", change.link(), before.name, write(earlier)),
                None if earlier.nanodollars.is_none() => format!("No known price in {}", before.name),
                None => format!("{} in {}", write(earlier), before.name),
            };
            (change, beside)
        }
    };
    let headline = Headline {
        label: "Cost, API-equivalent US dollars",
        value,
        change,
        beside,
        below,
        exact: exact_against(exact_cost(now), before, |totals| exact_cost(totals.usage.cost)),
        spoken: SharedString::default(),
        order: (SessionColumn::Cost, Direction::Descending),
    };
    spoken(headline, Some(now), before)
}

fn cache_hit_rate(now: &Totals, before: Option<&Before>) -> Headline {
    let rate = now.usage.tokens.cache_hit_rate();
    let earlier = before.map(|before| before.totals.usage.tokens.cache_hit_rate());
    let change = rate.zip(earlier.flatten());
    let below = match (rate, earlier) {
        (None, _) => "No input".to_owned(),
        (Some(_), None) => String::new(),
        (Some(_), Some(None)) => "No input before".to_owned(),
        (Some(_), Some(earlier)) => format!("from {}", percentage(earlier)),
    };
    let read = |totals: &Totals| {
        let tokens = &totals.usage.tokens;
        format!(
            "{} of {} input tokens",
            exact_count(tokens.cache_read),
            exact_count(tokens.context())
        )
    };
    let headline = Headline {
        label: "Cache hit rate",
        value: percentage(rate),
        change: change.map(|(now, before)| Change::of_rates(now, before, Wanted::More)),
        beside: String::new(),
        below,
        exact: exact_against(read(now), before, read),
        spoken: SharedString::default(),
        order: (SessionColumn::CacheHitRate, Direction::Ascending),
    };
    spoken(headline, None, before)
}

fn exact_against(now: String, before: Option<&Before>, write: impl Fn(&Totals) -> String) -> Exact {
    let earlier = before.map(|before| (before.dates.clone().into(), write(&before.totals).into()));
    Exact {
        now: now.into(),
        before: earlier.into_iter().collect(),
    }
}

/// Puts the headline into sentences, as a screen reader says it.
fn spoken(headline: Headline, spent: Option<Cost>, before: Option<&Before>) -> Headline {
    let Headline {
        label,
        value,
        change,
        beside,
        below,
        exact,
        ..
    } = &headline;
    let is_cost = spent.is_some();
    let amount = spent.map_or_else(|| value.clone(), |spent| cost(spent, money_with_cents));
    let exactly = match exact.now.strip_prefix(AT_LEAST) {
        Some(amount) => format!("Exactly {amount}"),
        None if is_cost && exact.now.contains(' ') => exact.now.to_string(),
        None if exact.now.split(' ').next() == Some(value) => String::new(),
        None => format!("Exactly {}", exact.now),
    };
    let comparison = match (change, before) {
        (Some(change), Some(before)) if !is_cost => {
            format!("{} {} {}, {below}", change.words, change.link(), before.name)
        }
        (Some(change), _) => format!("{} {beside}", change.words),
        (None, _) if is_cost => beside.clone(),
        (None, _) => below.clone(),
    };
    let sentences = [
        format!("{label}: {}", amount.replace(AT_LEAST, "at least ")),
        exactly,
        comparison.replace(AT_LEAST, "at least "),
        before.map_or_else(String::new, |before| format!("Compared with {}", before.dates)),
    ];
    let sentences = sentences.into_iter().filter(|sentence| !sentence.is_empty());
    Headline {
        spoken: sentences.collect::<Vec<_>>().join(". ").into(),
        ..headline
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use lustrum_model::{Tokens, Usage};

    use super::*;
    use crate::charts::testing::overview;

    const NOON: i64 = 1_798_545_600_000;

    fn totals(nanodollars: Option<u64>, unpriced_tokens: u64, tokens: Tokens, sessions: u64) -> Totals {
        let cost = Cost {
            nanodollars,
            unpriced_tokens,
        };
        Totals {
            usage: Usage { cost, tokens },
            sessions,
            active_ms: sessions * 3_600_000,
        }
    }

    fn tokens(input: u64, cache_read: u64) -> Tokens {
        Tokens {
            input,
            cache_read,
            ..Tokens::default()
        }
    }

    fn of(now: Totals, before: Option<Totals>, stops_at: Option<i64>) -> [Headline; 5] {
        let previous = before.map(|totals| PreviousPeriod {
            period: Period {
                first: date(2026, 10, 31),
                last: date(2026, 11, 29),
            },
            stops_at,
            totals,
        });
        let overview = Overview {
            totals: now,
            previous,
            ..overview()
        };
        headlines(&overview, &TimeZone::UTC)
    }

    fn lines(headline: &Headline) -> [String; 3] {
        let change = headline.change.as_ref().map(|change| {
            let arrow = match change.way {
                Some(Way::Up) => "↑ ",
                Some(Way::Down) => "↓ ",
                None => "",
            };
            format!("{arrow}{} ", change.words)
        });
        let first = format!("{}{}", change.unwrap_or_default(), headline.beside);
        [
            headline.value.clone(),
            first.trim_end().to_owned(),
            headline.below.clone(),
        ]
    }

    #[test]
    fn each_number_is_compared_with_the_period_before() {
        let now = totals(Some(1_330_931_204_000), 3_100_000, tokens(47, 953), 318);
        let before = totals(Some(1_075_860_000_000), 0, tokens(52, 948), 287);
        let numbers = of(now, Some(before), None);
        assert_eq!(
            lines(&numbers[0]),
            [
                "$1,330.93",
                "↑ 23.7% more than the 30 days before, $1,075.86",
                "Without 3.1M tokens that have no known price"
            ]
        );
        assert_eq!(lines(&numbers[1]), ["1K", "No change", "from 1K"]);
        assert_eq!(lines(&numbers[2]), ["318h 0m", "↑ 10.8% more", "from 287h 0m"]);
        assert_eq!(lines(&numbers[3]), ["318", "↑ 10.8% more", "from 287"]);
        assert_eq!(lines(&numbers[4]), ["95.3%", "↑ 0.5 points more", "from 94.8%"]);
    }

    #[test]
    fn only_a_cost_and_a_cache_hit_rate_get_better_or_worse() {
        let cheap = totals(Some(1), 0, tokens(1, 9), 1);
        let dear = totals(Some(2), 0, tokens(1, 1), 2);
        let verdicts = |now, before| {
            of(now, Some(before), None).map(|headline| headline.change.map(|change| change.verdict).unwrap())
        };
        use Verdict::{Better, Neutral, Worse};
        assert_eq!(verdicts(cheap, dear), [Better, Neutral, Neutral, Neutral, Better]);
        assert_eq!(verdicts(dear, cheap), [Worse, Neutral, Neutral, Neutral, Worse]);
        assert_eq!(verdicts(dear, dear), [Neutral; 5]);
    }

    #[test]
    fn what_is_not_known_is_said_in_words() {
        let priced = totals(Some(5_000_000_000), 0, tokens(1, 1), 1);
        let unpriced = totals(None, 12_000, tokens(1, 1), 1);
        let first = |now, before| lines(&of(now, before, None)[0]);
        assert_eq!(first(priced, None), ["$5.00", "No earlier data to compare with", ""]);
        assert_eq!(
            first(unpriced, Some(priced)),
            [
                "No price",
                "$5.00 in the 30 days before",
                "12K tokens have no known price"
            ]
        );
        assert_eq!(
            first(priced, Some(unpriced)),
            ["$5.00", "No known price in the 30 days before", ""]
        );
        let tiny = totals(Some(1_000_000), 7, tokens(1, 1), 1);
        assert_eq!(
            of(tiny, None, None)[0].spoken,
            "Cost, API-equivalent US dollars: at least $0.00. Exactly $0.001, without 7 tokens that have no price. No \
             earlier data to compare with"
        );
        let without_input = totals(Some(0), 0, tokens(0, 0), 1);
        assert_eq!(lines(&of(without_input, None, None)[4]), ["-", "", "No input"]);
        assert_eq!(
            lines(&of(priced, Some(without_input), None)[4]),
            ["50.0%", "", "No input before"]
        );
        for number in &of(priced, None, None)[1..] {
            assert_eq!((&number.change, number.below.as_str()), (&None, ""));
        }
    }

    #[test]
    fn a_cost_only_changes_if_no_missing_price_can_turn_it_round() {
        const DATES: &str = "Compared with 31 Oct to 29 Nov 2026";
        let compared = |(now, is_all_of_now): (u64, bool), (before, is_all_of_before): (u64, bool)| {
            let of_cost = |dollars: u64, is_all: bool| {
                let unpriced = if is_all { 0 } else { 28_000_000 };
                totals(Some(dollars * 1_000_000_000), unpriced, tokens(1, 1), 1)
            };
            let [cost, ..] = of(
                of_cost(now, is_all_of_now),
                Some(of_cost(before, is_all_of_before)),
                None,
            );
            let [_, shown, _] = lines(&cost);
            let heard = shown.trim_start_matches(['↑', '↓', ' ']).replace("≥ ", "at least ");
            assert!(
                cost.spoken.ends_with(&format!(". {heard}. {DATES}")),
                "{shown}: {}",
                cost.spoken
            );
            (shown, cost.change.map(|change| change.verdict))
        };
        let (all, part) = (true, false);
        let certain = |text: &str, verdict| (text.to_owned(), Some(verdict));
        let uncertain = |text: &str| (text.to_owned(), None);

        let less = "↓ 50.0% less than the 30 days before, $100.00";
        assert_eq!(compared((50, all), (100, all)), certain(less, Verdict::Better));
        let less = "↓ 50.0% less than the 30 days before, ≥ $100.00";
        assert_eq!(compared((50, all), (100, part)), certain(less, Verdict::Better));
        let before = uncertain("$100.00 in the 30 days before");
        assert_eq!(compared((50, part), (100, all)), before);
        assert_eq!(compared((100, part), (100, all)), before);
        let before = uncertain("≥ $100.00 in the 30 days before");
        assert_eq!(compared((50, part), (100, part)), before);
        assert_eq!(compared((100, all), (100, part)), before);

        let more = "↑ 100.0% more than the 30 days before, $50.00";
        assert_eq!(compared((100, all), (50, all)), certain(more, Verdict::Worse));
        assert_eq!(compared((100, part), (50, all)), certain(more, Verdict::Worse));
        let before = uncertain("≥ $50.00 in the 30 days before");
        assert_eq!(compared((100, all), (50, part)), before);
        assert_eq!(compared((100, part), (50, part)), before);
    }

    #[test]
    fn a_change_from_nothing_has_no_percentage_and_a_large_one_no_decimals() {
        let words = |now, before| Change::of_amounts(now, before, Wanted::Neither).words;
        assert_eq!(words(7, 0), "More");
        assert_eq!(words(0, 0), "No change");
        assert_eq!(words(0, 7), "100.0% less");
        assert_eq!(words(100_001, 100_000), "<0.1% more");
        assert_eq!(words(1_099, 100), "999.0% more");
        assert_eq!(words(109_994, 10_000), "999.9% more");
        assert_eq!(words(109_996, 10_000), "1,000% more");
        assert_eq!(words(12_440, 100), "12,340% more");
    }

    #[test]
    fn rates_differ_by_what_a_reader_sees() {
        let words = |now, before| Change::of_rates(now, before, Wanted::More).words;
        assert_eq!(words(0.9534, 0.9476), "0.5 points more");
        assert_eq!(words(0.9534, 0.9526), "No change");
        assert_eq!(words(0.5, 0.625), "12.5 points less");
        assert_eq!(words(0.999_99, 1.), "0.1 points less");
    }

    #[test]
    fn a_screen_reader_hears_the_exact_number_and_what_it_is_compared_with() {
        let now = totals(Some(1_330_931_204_000), 3_100_000, tokens(4_700, 95_300), 318);
        let before = totals(Some(1_075_860_000_000), 0, tokens(5_200, 94_800), 287);
        let numbers = of(now, Some(before), Some(NOON - 30 * 86_400_000));
        assert_eq!(
            numbers[0].spoken,
            "Cost, API-equivalent US dollars: at least $1,330.93. Exactly $1,330.931204, without 3,100,000 tokens \
             that have no price. 23.7% more than the 30 days before, $1,075.86. Compared with 31 Oct to 29 Nov 2026, \
             the last day up to 12:00"
        );
        assert_eq!(
            numbers[3].spoken,
            "Sessions: 318. 10.8% more than the 30 days before, from 287. Compared with 31 Oct to 29 Nov 2026, the \
             last day up to 12:00"
        );
        let unpriced = totals(None, 12_000, tokens(1, 1), 1);
        assert_eq!(
            of(unpriced, None, None)[0].spoken,
            "Cost, API-equivalent US dollars: No price. 12,000 tokens have no price. No earlier data to compare with"
        );
        let without_input = totals(Some(0), 0, tokens(0, 0), 1);
        assert_eq!(
            of(now, Some(without_input), None)[4].spoken,
            "Cache hit rate: 95.3%. Exactly 95,300 of 100,000 input tokens. No input before. Compared with 31 Oct to \
             29 Nov 2026"
        );
        assert_eq!(
            numbers[4].exact.before,
            [(
                "31 Oct to 29 Nov 2026, the last day up to 12:00".into(),
                "94,800 of 100,000 input tokens".into()
            )]
        );
    }
}
