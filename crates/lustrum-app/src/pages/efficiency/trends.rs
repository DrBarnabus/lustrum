use std::{collections::HashMap, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, TestSupportExt, div, prelude::FluentBuilder, px,
};
use lustrum_format::{count, counted, exact_count, percentage, sentence};
use lustrum_model::{
    Compactions, Direction, Efficiency, EfficiencyRequest, NamedSession, SessionColumn, SessionCompaction, ThreadId,
    Timestamp,
};

use super::EfficiencyPage;
use crate::{
    charts::{
        Chart, Clicked, Compaction, CompactionsOverTime, Figure, InSession, LineOverTime, Share, TimeFrame,
        UnknownTimeZone, compactions_legend,
    },
    data::Slice,
    navigation::{Opening, ToolColumn, ToolsOpening},
    ui::{ActiveColours, HoverText, TextStyles, said, size},
};

const HEIGHT: Pixels = px(150.);
const HEIGHT_IF_NARROW: Pixels = px(140.);
const NUMBER_HEIGHT: Pixels = px(34.);
/// Puts the words beside a number on its line. The layout can't, because it takes the foot of a text that can be cut.
const BASELINE_BESIDE_NUMBER: Pixels = px(13.);
/// Below a chart, over the gap to what follows.
const ROOM_FOR_NOTE: Pixels = px(20.);
const GAP_AFTER_NOTE: Pixels = px(6.);

/// The charts outlast an answer, so that whatever has the focus or the pointer in them stays.
pub struct Trends {
    hit_rate: Entity<Chart<LineOverTime>>,
    compactions: Entity<Chart<CompactionsOverTime>>,
    failure_rate: Entity<Chart<LineOverTime>>,
    headlines: [Headline; 3],
    /// Why there are more compactions than dots.
    note: Option<Note>,
    _subscriptions: [Subscription; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Headline {
    title: &'static str,
    number: String,
    beside: String,
    exact: Vec<(SharedString, SharedString)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Note {
    short: String,
    whole: String,
}

struct Figures {
    hit_rate: LineOverTime,
    compactions: CompactionsOverTime,
    failure_rate: LineOverTime,
}

impl Figures {
    /// `now` is when the answer came.
    fn new(question: &EfficiencyRequest, value: &Efficiency, now: Timestamp) -> Result<Self, UnknownTimeZone> {
        let frame = TimeFrame {
            filter: question.filter.clone(),
            period: value.period,
            bucket_size: value.bucket_size,
            now,
        };
        let starts = value.buckets.iter().map(|bucket| bucket.starts_at);
        Ok(Self {
            hit_rate: LineOverTime::cache_hit_rate(&frame, starts.clone().zip(from_cache(value)))?,
            compactions: CompactionsOverTime::new(&frame, starts.clone(), value.compactions.total, compactions(value))?,
            failure_rate: LineOverTime::failure_rate(&frame, starts.zip(failed(value)))?,
        })
    }

    fn headlines(&self, value: &Efficiency) -> [Headline; 3] {
        [
            Headline::of_hit_rate(sum(from_cache(value)), self.hit_rate.date_of_named()),
            Headline::of_compactions(&value.compactions),
            Headline::of_failures(sum(failed(value)), self.failure_rate.date_of_named()),
        ]
    }
}

fn from_cache(value: &Efficiency) -> impl Iterator<Item = Share> {
    value.buckets.iter().map(|bucket| Share {
        part: bucket.tokens.cache_read,
        whole: bucket.tokens.context(),
    })
}

fn failed(value: &Efficiency) -> impl Iterator<Item = Share> {
    value.buckets.iter().map(|bucket| Share {
        part: bucket.failed_tool_calls,
        whole: bucket.succeeded_tool_calls + bucket.failed_tool_calls,
    })
}

fn sum(shares: impl Iterator<Item = Share>) -> Share {
    shares.fold(Share::default(), |sum, share| Share {
        part: sum.part.saturating_add(share.part),
        whole: sum.whole.saturating_add(share.whole),
    })
}

fn rate(share: Share) -> String {
    percentage((share.whole > 0).then(|| share.part as f64 / share.whole as f64))
}

fn compactions(value: &Efficiency) -> Vec<Compaction> {
    let sessions = value.sessions.iter().map(|named| (&named.session, named));
    let sessions: HashMap<_, _> = sessions.collect();
    let latest = value.compactions.latest.iter();
    latest
        .map(|compaction| {
            let named = sessions.get(&compaction.session).copied();
            Compaction {
                session: compaction.session.clone(),
                session_title: named.and_then(|named| named.title.clone()),
                thread: compaction.thread.clone(),
                subagent_type: named.and_then(|named| type_of(compaction, named)),
                id: compaction.id.clone(),
                occurred_at: compaction.occurred_at,
                tokens_before: compaction.tokens_before,
                tokens_after: compaction.tokens_after,
                triggered_by: compaction.triggered_by.clone(),
            }
        })
        .collect()
}

fn type_of(compaction: &SessionCompaction, named: &NamedSession) -> Option<String> {
    let ThreadId::Subagent(id) = &compaction.thread else {
        return None;
    };
    let subagent = named.subagents.iter().find(|subagent| subagent.id == *id)?;
    subagent.subagent_type.clone()
}

impl Headline {
    fn of_hit_rate(tokens: Share, date_of_lowest: Option<String>) -> Self {
        Self {
            title: "Cache hit rate",
            number: rate(tokens),
            beside: if tokens.whole == 0 {
                "No context tokens".to_owned()
            } else {
                date_of_lowest.clone().unwrap_or_default()
            },
            exact: exact(
                (tokens.whole > 0).then(|| {
                    let (part, whole) = (exact_count(tokens.part), exact_count(tokens.whole));
                    ("From the cache", format!("{part} of {whole} context tokens"))
                }),
                date_of_lowest,
            ),
        }
    }

    fn of_compactions(compactions: &Compactions) -> Self {
        let median = compactions.median_tokens_before;
        Self {
            title: "Compactions, by context size",
            number: exact_count(compactions.total),
            beside: median.map_or_else(String::new, |median| format!("median {}", count(median))),
            exact: exact(
                median.map(|median| ("Median size", format!("{} tokens", exact_count(median)))),
                None,
            ),
        }
    }

    fn of_failures(calls: Share, date_of_highest: Option<String>) -> Self {
        let of_all = format!("{} of {}", exact_count(calls.part), exact_count(calls.whole));
        Self {
            title: "Tool calls that failed",
            number: rate(calls),
            beside: if calls.whole == 0 {
                "No finished calls".to_owned()
            } else {
                of_all
            },
            exact: exact(
                (calls.whole > 0).then(|| {
                    let whole = counted(calls.whole, "finished call");
                    ("Failed", format!("{} of {whole}", exact_count(calls.part)))
                }),
                date_of_highest,
            ),
        }
    }

    fn spoken(&self) -> String {
        let is_new = |value: &SharedString| self.beside.is_empty() || *value != sentence(&self.beside);
        let exact = self.exact.iter().filter(|(_, value)| is_new(value));
        let exact = exact.map(|(label, value)| format!(". {label}: {value}"));
        let beside = if self.beside.is_empty() {
            String::new()
        } else {
            format!(", {}", self.beside)
        };
        format!("{}: {}{beside}{}", self.title, self.number, exact.collect::<String>())
    }
}

fn exact(whole: Option<(&'static str, String)>, date_of_named: Option<String>) -> Vec<(SharedString, SharedString)> {
    let date = date_of_named.map(|date| ("In the chart", sentence(&date)));
    let values = whole.into_iter().chain(date);
    values.map(|(label, value)| (label.into(), value.into())).collect()
}

impl Note {
    fn of(compactions: &Compactions) -> Option<Self> {
        let listed = compactions.latest.len() as u64;
        let sizes = compactions.latest.iter().map(|compaction| compaction.tokens_before);
        let without_size = sizes.filter(Option::is_none).count() as u64;
        let (latest, unknown) = (exact_count(listed), exact_count(without_size));
        let (have, no_dot) = if without_size == 1 {
            ("has", "has no dot")
        } else {
            ("have", "have no dot")
        };
        let (short, whole) = match (compactions.total > listed, without_size) {
            (false, 0) => return None,
            (true, 0) => (
                format!("Only the latest {latest} have a dot"),
                format!("Only the latest {latest} compactions have a dot."),
            ),
            (false, _) => (
                format!("{unknown} without a known size {no_dot}"),
                format!("The size of {unknown} isn't known, so {unknown} {no_dot}."),
            ),
            (true, _) => (
                format!("Latest {latest} only, {unknown} without a size"),
                format!(
                    "Only the latest {latest} compactions have a dot, and {unknown} of them {have} none, because the \
                     size isn't known."
                ),
            ),
        };
        Some(Self { short, whole })
    }
}

impl Trends {
    /// Renews the charts of an earlier answer if there are any.
    pub fn renewed(
        earlier: Option<Self>,
        question: &Rc<EfficiencyRequest>,
        value: &Efficiency,
        now: Timestamp,
        cx: &mut Context<EfficiencyPage>,
    ) -> Result<Self, UnknownTimeZone> {
        let figures = Figures::new(question, value, now)?;
        let headlines = figures.headlines(value);
        let note = Note::of(&value.compactions);
        let Figures {
            hit_rate,
            compactions,
            failure_rate,
        } = figures;
        if let Some(earlier) = earlier {
            earlier.hit_rate.update(cx, |chart, cx| chart.set_figure(hit_rate, cx));
            earlier
                .compactions
                .update(cx, |chart, cx| chart.set_figure(compactions, cx));
            earlier
                .failure_rate
                .update(cx, |chart, cx| chart.set_figure(failure_rate, cx));
            return Ok(Self {
                headlines,
                note,
                ..earlier
            });
        }
        let hit_rate = cx.new(|cx| Chart::new(hit_rate, cx));
        let compactions = cx.new(|cx| Chart::new(compactions, cx));
        let failure_rate = cx.new(|cx| Chart::new(failure_rate, cx));
        Ok(Self {
            _subscriptions: [
                cx.subscribe(&hit_rate, |page, _, Clicked(slice), cx| {
                    page.open_sessions_of(slice, cx);
                }),
                cx.subscribe(&compactions, |page, _, Clicked(compaction), cx| {
                    page.open_compaction(compaction, cx);
                }),
                cx.subscribe(&failure_rate, |page, _, Clicked(slice), cx| {
                    page.open_tools_of(slice, cx)
                }),
            ],
            hit_rate,
            compactions,
            failure_rate,
            headlines,
            note,
        })
    }

    pub fn view(&self, is_wide: bool, cx: &App) -> impl IntoElement + use<> {
        let [of_hit_rate, of_compactions, of_failures] = &self.headlines;
        let legend = (is_wide && of_compactions.number != "0").then(|| compactions_legend(cx).into_any_element());
        let quiet = cx.colours().quiet_text;
        let note = self.note.clone().map(|note| {
            div()
                .id("note-on-compactions")
                .absolute()
                .bottom(-ROOM_FOR_NOTE)
                .left_0()
                // Over most of the gap to the next column, which has nothing there.
                .right(GAP_AFTER_NOTE - size::COLUMN_GAP)
                .label()
                .text_color(quiet)
                .hover_text(note.whole)
                .child(said(note.short).truncate())
        });
        let trends = [
            trend(of_hit_rate, None, chart(&self.hit_rate, is_wide), cx),
            trend(
                of_compactions,
                legend,
                chart(&self.compactions, is_wide).children(note),
                cx,
            ),
            trend(of_failures, None, chart(&self.failure_rate, is_wide), cx),
        ];
        div()
            .id("trends")
            .test_support()
            .role(Role::Group)
            .aria_label("Trends")
            .flex()
            .flex_none()
            .gap(size::COLUMN_GAP)
            .children(trends)
    }
}

fn chart<F: Figure>(chart: &Entity<Chart<F>>, is_wide: bool) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .h(if is_wide { HEIGHT } else { HEIGHT_IF_NARROW })
        .child(chart.clone())
}

fn trend(headline: &Headline, legend: Option<AnyElement>, chart: Div, cx: &App) -> impl IntoElement + use<> {
    let quiet = cx.colours().quiet_text;
    let words = div()
        .id(headline.title)
        .test_support()
        .role(Role::Group)
        .aria_label(headline.spoken())
        .child(div().label().text_color(quiet).truncate().child(headline.title))
        .child(
            div()
                .flex()
                .h(NUMBER_HEIGHT)
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .headline()
                        .line_height(NUMBER_HEIGHT)
                        .tabular_figures()
                        .child(headline.number.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_start()
                        .min_w_0()
                        .mt(BASELINE_BESIDE_NUMBER)
                        .gap(px(10.))
                        .label()
                        .text_color(quiet)
                        .child(div().min_w_0().truncate().child(headline.beside.clone()))
                        .children(legend),
                ),
        )
        .when(!headline.exact.is_empty(), |words| {
            words.hover_details(headline.title.into(), headline.exact.clone())
        });
    div().flex_1().min_w_0().child(words).child(chart)
}

impl EfficiencyPage {
    /// The chart can still be that of an older filter. The one of now holds as well.
    fn open_sessions_of(&self, slice: &Slice, cx: &mut Context<Self>) {
        if self.data.filter.update(cx, |filter, cx| filter.narrow(slice, cx)) {
            self.data.navigation.update(cx, |navigation, cx| {
                navigation.open_sessions_by(SessionColumn::CacheHitRate, Direction::Ascending, cx);
            });
        }
    }

    fn open_tools_of(&self, slice: &Slice, cx: &mut Context<Self>) {
        if self.data.filter.update(cx, |filter, cx| filter.narrow(slice, cx)) {
            let opening = ToolsOpening::SortedBy {
                column: ToolColumn::FailureRate,
                direction: Direction::Descending,
            };
            self.data
                .navigation
                .update(cx, |navigation, cx| navigation.open_tools(opening, cx));
        }
    }

    fn open_compaction(&self, compaction: &InSession, cx: &mut Context<Self>) {
        let InSession { session, at } = compaction.clone();
        self.data.navigation.update(cx, |navigation, cx| {
            navigation.open_session_at(session, Opening::At(at), cx);
        });
    }
}
