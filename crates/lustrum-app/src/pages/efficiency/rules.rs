use std::rc::Rc;

use gpui_kit::{App, IntoElement, ParentElement, Pixels, ScrollHandle, Styled, div, px};
use lustrum_format::{exact_count, exact_money, money};
use lustrum_model::{Efficiency, Rule, RuleFindings};

use super::EDGE;
use crate::ui::{ActiveColours, Column, Row, Table, TextStyles, Tone, said};

pub type Choose = Rc<dyn Fn(Option<Rule>, &mut App)>;

/// How they are listed. It never depends on the numbers, so that no rule moves.
pub const RULES: [Rule; 6] = [
    Rule::LowCacheHit,
    Rule::SlowTool,
    Rule::OversizedResult,
    Rule::RepeatedFailure,
    Rule::ContextPressure,
    Rule::RepeatedRead,
];

const PART_OF_COUNT: f32 = 0.142;
const PART_OF_SESSIONS: f32 = 0.145;
const PART_OF_AVOIDABLE: f32 = 0.357;

/// Marks a sum that leaves something out, which is said below the table.
const PARTIAL: &str = "*";
const SHOWN_WHOLE: &str = "Each finding is shown whole, with what is outside these dates or this filter.";

/// `None` stands for all of them.
pub fn name(rule: Option<Rule>) -> &'static str {
    match rule {
        None => "All",
        Some(Rule::LowCacheHit) => "Low cache hit rate",
        Some(Rule::SlowTool) => "Slow calls",
        Some(Rule::OversizedResult) => "Very large results",
        Some(Rule::RepeatedFailure) => "Failures in a row",
        Some(Rule::ContextPressure) => "Several compactions",
        Some(Rule::RepeatedRead) => "Repeated reads",
    }
}

pub fn of_rule(efficiency: &Efficiency, rule: Rule) -> Option<&RuleFindings> {
    efficiency.by_rule.iter().find(|of_rule| of_rule.rule == rule)
}

pub struct Totals {
    pub findings: u64,
    sessions: u64,
    pub cost: Cost,
}

impl Totals {
    pub fn of(efficiency: &Efficiency, rule: Option<Rule>) -> Self {
        let rules = efficiency.by_rule.iter();
        let chosen = rules.filter(|of_rule| rule.is_none_or(|rule| of_rule.rule == rule));
        let mut totals = Self {
            findings: 0,
            sessions: 0,
            cost: Cost::default(),
        };
        for of_rule in chosen {
            let findings = of_rule.findings.total;
            totals.findings += findings;
            totals.sessions += of_rule.sessions;
            if let Some(avoidable) = of_rule.avoidable {
                totals.cost.nanodollars = totals.cost.nanodollars.saturating_add(avoidable.nanodollars);
                totals.cost.priced += findings.saturating_sub(avoidable.unpriced_findings);
                totals.cost.unpriced += avoidable.unpriced_findings;
            }
        }
        if rule.is_none() {
            // One session can have findings of several rules.
            totals.sessions = efficiency.sessions_with_findings;
        }
        totals
    }
}

/// The most that could have been saved, over the findings of rules that can tell.
#[derive(Default)]
pub struct Cost {
    nanodollars: u64,
    priced: u64,
    unpriced: u64,
}

impl Cost {
    fn is_partial(&self) -> bool {
        self.priced > 0 && self.unpriced > 0
    }

    pub fn short(&self) -> String {
        let amount = money(self.nanodollars);
        match (self.priced, self.unpriced) {
            (0, 0) => String::new(),
            (0, _) => "No price".to_owned(),
            (_, 0) => format!("at most {amount}"),
            (_, _) => format!("at most {amount} {PARTIAL}"),
        }
    }

    fn missing(&self) -> Option<String> {
        (self.unpriced > 0).then(|| format!("{} without a price", exact_count(self.unpriced)))
    }

    pub fn exactly(&self) -> Option<String> {
        let priced = (self.priced > 0).then(|| format!("At most {}", exact_money(self.nanodollars)));
        match (priced, self.missing()) {
            (Some(priced), Some(missing)) => Some(format!("{priced}, {missing}")),
            (priced, missing) => priced.or(missing),
        }
    }
}

/// `width` is that of the rows without their edges.
pub fn table(
    efficiency: &Efficiency,
    chosen: Option<Rule>,
    width: Pixels,
    scroll: &ScrollHandle,
    choose: &Choose,
    cx: &App,
) -> impl IntoElement + use<> {
    let columns = [
        Column::text("Finding"),
        Column::number("Count", width * PART_OF_COUNT),
        Column::number("Sessions", width * PART_OF_SESSIONS),
        Column::number("Avoidable", width * PART_OF_AVOIDABLE),
    ];
    let rows: Vec<_> = [None]
        .into_iter()
        .chain(RULES.map(Some))
        .map(|rule| {
            let totals = Totals::of(efficiency, rule);
            let cost = &totals.cost;
            let tone = if totals.findings == 0 { Tone::Quiet } else { Tone::Plain };
            let cells = [
                name(rule).to_owned(),
                exact_count(totals.findings),
                exact_count(totals.sessions),
                cost.short(),
            ];
            let choose = choose.clone();
            let mut details = Vec::new();
            details.extend(rule.map(|rule| ("Rule", rule.description().to_owned())));
            details.extend(cost.exactly().map(|exact| ("Avoidable", exact)));
            let spoken = [cost.missing(), rule.map(|rule| rule.description().to_owned())];
            let row = Row::new(name(rule), cells.map(|text| (text, tone)))
                .selected(rule == chosen)
                .details(details)
                .on_click(move |_, _, cx| choose(rule, cx));
            spoken.into_iter().flatten().fold(row, Row::spoken)
        })
        .collect();
    let all = Totals::of(efficiency, None);
    let note = (all.findings > 0).then(|| match all.cost.missing().filter(|_| all.cost.is_partial()) {
        Some(missing) => format!("{PARTIAL} {missing}. {SHOWN_WHOLE}"),
        None => SHOWN_WHOLE.to_owned(),
    });
    div()
        .child(
            Table::new("rules", "Findings by rule", columns, scroll)
                .edge(EDGE)
                .rows(rows),
        )
        .children(note.map(|note| said(note).label().mt(px(8.)).text_color(cx.colours().quiet_text)))
}
