use std::rc::Rc;

use gpui_kit::SharedString;
use jiff::{civil::Date, tz::TimeZone};
use lustrum_format::{counted, exact_count, money, one_line};
use lustrum_model::{Efficiency, Filter, Finding, NamedSession, Rule, ThreadId, ToolKind};

use super::rules::{self, Totals};
use crate::{
    filter_bar::{STILL_IMPORTED, range_words},
    findings::{self, AboutSession, DAY, DAY_AND_YEAR},
    timeline::{clock, type_name},
    ui::{Amount, Link},
    wording::UNTITLED,
};

pub struct Listed {
    /// Stays the same while its numbers change.
    pub id: SharedString,
    pub finding: Rc<Finding>,
    title: SharedString,
    session: SharedString,
    place: Option<SharedString>,
    pub detail: SharedString,
    amount: Option<Amount>,
    details: Vec<(SharedString, SharedString)>,
    spoken: SharedString,
}

impl Listed {
    pub fn link(&self, open: impl Fn(&Finding, &mut gpui_kit::App) + 'static) -> Link {
        let finding = self.finding.clone();
        Link::new(
            self.id.clone(),
            self.title.clone(),
            self.detail.clone(),
            self.spoken.clone(),
            move |_, _, cx| open(&finding, cx),
        )
        .about(self.session.clone())
        .place(self.place.clone())
        .amount(self.amount.clone())
        .details(self.details.clone())
    }
}

/// The findings of a rule that the answer lists, or of all of them. `today` tells which year goes without saying.
pub fn listed(efficiency: &Efficiency, rule: Option<Rule>, zone: &TimeZone, today: Option<Date>) -> Vec<Listed> {
    let findings: Vec<&Finding> = match rule {
        None => efficiency.findings().first,
        Some(rule) => {
            rules::of_rule(efficiency, rule).map_or_else(Vec::new, |of_rule| of_rule.findings.first.iter().collect())
        }
    };
    findings
        .into_iter()
        .map(|finding| {
            let named = efficiency
                .sessions
                .iter()
                .find(|named| named.session == finding.session);
            let about = About {
                efficiency,
                named,
                today,
            };
            one(finding, &about, zone)
        })
        .collect()
}

fn one(finding: &Finding, about: &About<'_>, zone: &TimeZone) -> Listed {
    let rule = finding.evidence.rule();
    let words = findings::words(finding, about, zone);
    let detail = match &words.when {
        Some(when) => format!("{when}. {}", words.detail),
        None => words.detail,
    };
    let place_and_detail = match &words.place {
        Some(place) => format!("{place}, {detail}"),
        None => detail.clone(),
    };
    let title = about.named.and_then(|named| named.title.as_deref());
    let session = title.map_or_else(|| UNTITLED.to_owned(), |title| one_line(title).into_owned());
    let project = about.named.and_then(|named| named.project.as_ref());
    let project = project.map(|project| one_line(&project.display_name).into_owned());
    let details = [
        ("Session", Some(session.clone())),
        ("Project", project),
        ("Where", Some(place_and_detail)),
        ("File", words.path.clone()),
        ("Rule", Some(rule.description().to_owned())),
    ];
    let details = details
        .into_iter()
        .filter_map(|(label, value)| Some((label.into(), value?.into())))
        .collect();
    let amount = match finding.avoidable_nanodollars {
        Some(cost) => Some(Amount {
            before: "at most ".into(),
            number: money(cost).into(),
        }),
        None if rule.has_cost() => Some(Amount {
            before: "No price".into(),
            number: SharedString::default(),
        }),
        None => None,
    };
    let spoken = match words.path {
        Some(path) => format!("{path}. {}", rule.description()),
        None => rule.description().to_owned(),
    };
    Listed {
        id: findings::identity(finding).into(),
        finding: Rc::new(finding.clone()),
        title: words.title.into(),
        session: session.into(),
        place: words.place.map(SharedString::from),
        detail: detail.into(),
        amount,
        details,
        spoken: spoken.into(),
    }
}

/// What the answer knows of the session that a finding is about.
struct About<'a> {
    efficiency: &'a Efficiency,
    named: Option<&'a NamedSession>,
    today: Option<Date>,
}

impl AboutSession for About<'_> {
    fn kind_of(&self, tool: &str) -> Option<ToolKind> {
        let known = self.efficiency.tools.iter().find(|known| known.name == tool)?;
        Some(known.kind)
    }

    fn name_of(&self, thread: &ThreadId) -> Option<String> {
        let ThreadId::Subagent(id) = thread else {
            return Some("Main thread".to_owned());
        };
        let subagent = self.named?.subagents.iter().find(|subagent| subagent.id == *id)?;
        Some(type_name(subagent.subagent_type.as_deref()).into_owned())
    }

    fn day_pattern(&self, finding: &Finding, zone: &TimeZone) -> Option<&'static str> {
        let this_year = self.today.map(|today| today.year().to_string());
        let is_this_year = |at| Some(clock(at, zone, "%Y")) == this_year;
        let goes_without_saying = is_this_year(finding.first_at) && is_this_year(finding.last_at);
        Some(if goes_without_saying { DAY } else { DAY_AND_YEAR })
    }
}

/// How the findings of a rule are ordered, which is by what [`Finding::compare`] compares.
pub fn order_words(rule: Option<Rule>) -> &'static str {
    match rule {
        None => "The highest avoidable cost first, then the most calls or messages",
        Some(Rule::LowCacheHit) => "The highest avoidable cost first, then the most messages",
        Some(Rule::SlowTool) => "The most calls first",
        Some(Rule::OversizedResult) => "The most results first",
        Some(Rule::RepeatedFailure) => "The most failures first",
        Some(Rule::ContextPressure) => "The most compactions first",
        Some(Rule::RepeatedRead) => "The most reads first",
    }
}

pub fn how_many(total: u64) -> String {
    counted(total, "finding")
}

pub fn more_than_listed(total: u64, listed: usize) -> Option<String> {
    let listed = listed as u64;
    (total > listed).then(|| {
        format!(
            "The first {} of {}. Narrow the dates or the filter for the rest.",
            exact_count(listed),
            exact_count(total)
        )
    })
}

/// A title and a sentence for a rule without findings, or for all of them.
pub fn none_words(efficiency: &Efficiency, rule: Option<Rule>, asked: &Filter, is_importing: bool) -> (String, String) {
    let what = if rule.is_some() {
        "No such findings"
    } else {
        "No findings"
    };
    if is_importing {
        return (format!("{what} so far"), STILL_IMPORTED.to_owned());
    }
    let title = match (asked.dates.first, asked.dates.last) {
        (Some(first), Some(last)) if first == last => format!("{what} on {}", range_words(asked.dates)),
        (Some(first), Some(last)) => {
            let days = first.duration_until(last).as_hours() / 24 + 1;
            format!("{what} in these {} days", exact_count(days.unsigned_abs()))
        }
        _ => what.to_owned(),
    };
    let of_others = Totals::of(efficiency, None).findings;
    let text = if of_others > 0 {
        format!("The other rules have {}.", exact_count(of_others))
    } else {
        "Six fixed rules found nothing inefficient.".to_owned()
    };
    (title, text)
}
