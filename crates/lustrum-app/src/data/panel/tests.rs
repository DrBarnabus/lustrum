use std::time::Duration;

use gpui_kit::{Entity, TestAppContext};
use lustrum_model::{
    DateRange, Dimension, FilterOptions, FindSessionsRequest, Remaining, Report, ReportRequest, SessionKey,
    SessionRequest, StackBy, ToolReport, ToolTotals,
};
use lustrum_protocol::{Request, RequestError};

use super::*;
use crate::{
    data::{
        AskFilterOptions, AskOverview, AskProjects, AskStatus, Data, Dates,
        stand_in::{Asked, StandIn, as_of, healthy, pass},
    },
    navigation::Page,
};

const NOTHING: &str = "nothing";
const PLACE: Place = Place::Page(Page::Overview);

struct Shows<'a> {
    service: StandIn,
    data: Data,
    panel: Entity<Panel<ReportRequest>>,
    cx: &'a TestAppContext,
}

fn by_day(filter: &Filter) -> ReportRequest {
    ReportRequest {
        filter: filter.clone(),
        by: Dimension::Day,
    }
}

fn numbered(number: u64) -> Answer {
    let total = ToolTotals {
        calls: number,
        ..ToolTotals::of([])
    };
    Answer::Report(Report::Tools(ToolReport {
        period: None,
        total,
        rows: Vec::new(),
    }))
}

impl<'a> Shows<'a> {
    fn new(cx: &'a TestAppContext) -> Self {
        Self::with(StandIn::default(), cx)
    }

    fn with(service: StandIn, cx: &'a TestAppContext) -> Self {
        let data = cx.update(|cx| service.data(cx));
        let panel = cx.update(|cx| data.panel(PLACE, by_day, cx));
        cx.run_until_parked();
        Self {
            service,
            data,
            panel,
            cx,
        }
    }

    /// With an answer that is as of time 0.
    fn answered(cx: &'a TestAppContext) -> Self {
        let shows = Self::new(cx);
        shows.answer(1, 0);
        assert_eq!(shows.content(), "1");
        shows
    }

    fn content(&self) -> String {
        self.panel.read_with(self.cx, |panel, cx| match panel.content(cx) {
            Content::Nothing { is_slow: false } => NOTHING.to_owned(),
            Content::Nothing { is_slow: true } => "slow".to_owned(),
            Content::Failed(trouble) => format!("failed: {}", trouble.next_step),
            Content::Value {
                value,
                is_dimmed,
                trouble,
                ..
            } => {
                let Report::Tools(report) = &**value else {
                    panic!("{value:?}")
                };
                let dimmed = if is_dimmed { ", dimmed" } else { "" };
                let trouble = trouble.map(|trouble| format!(", {}", trouble.next_step));
                format!("{}{dimmed}{}", report.total.calls, trouble.unwrap_or_default())
            }
        })
    }

    fn settle(&self) {
        self.cx.run_until_parked();
    }

    #[track_caller]
    fn next(&self) -> Asked {
        self.settle();
        self.service.next()
    }

    #[track_caller]
    fn answer(&self, number: u64, changed_at: i64) {
        self.next().answer(numbered(number), as_of(changed_at));
        self.settle();
    }

    #[track_caller]
    fn refuse(&self, error: RequestError) {
        self.next().refuse(error);
        self.settle();
    }

    fn is_asked_nothing(&self) -> bool {
        self.settle();
        self.service.is_asked_nothing()
    }

    fn choose(&self, days: u16) {
        self.data.filter.update(&mut self.cx.to_async(), |filter, cx| {
            filter.change(|chosen| chosen.dates = Dates::LastDays(days), cx);
        });
        self.settle();
    }

    fn tell(&self, changed_at: i64) {
        self.service.tell(as_of(changed_at));
        self.settle();
    }

    fn show_window(&self, is_visible: bool) {
        self.data.shown.update(&mut self.cx.to_async(), |shown, cx| {
            shown.set_window_visible(is_visible, cx);
        });
        self.settle();
    }

    fn go_to(&self, page: Page) {
        self.data.navigation.update(&mut self.cx.to_async(), |navigation, cx| {
            navigation.open_page(page, cx);
        });
        self.settle();
    }

    fn pass(&self, milliseconds: u64) {
        pass(Duration::from_millis(milliseconds), self.cx);
    }
}

fn days_of(asked: &Asked) -> i32 {
    let Request::Report(request) = &asked.request else {
        panic!("{:?}", asked.request)
    };
    days_in(&request.filter)
}

fn days_in(filter: &Filter) -> i32 {
    let dates = filter.dates;
    (dates.last.unwrap() - dates.first.unwrap()).get_days() + 1
}

#[gpui_kit::test]
fn a_panel_is_empty_until_the_first_answer(cx: &mut TestAppContext) {
    let shows = Shows::new(cx);
    assert_eq!(shows.content(), NOTHING);
    shows.pass(199);
    assert_eq!(shows.content(), NOTHING);
    shows.pass(1);
    assert_eq!(shows.content(), "slow");

    shows.answer(1, 0);

    assert_eq!(shows.content(), "1");
    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn another_filter_replaces_the_question_whose_answer_never_shows(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);

    shows.choose(7);
    let older = shows.next();
    shows.choose(1);
    let newer = shows.next();

    assert_eq!((days_of(&older), days_of(&newer)), (7, 1));
    assert_eq!(older.slot, newer.slot);
    assert!(!older.is_awaited());
    older.answer(numbered(7), as_of(0));
    shows.settle();
    assert_eq!(shows.content(), "1");
    newer.answer(numbered(2), as_of(0));
    shows.settle();
    assert_eq!(shows.content(), "2");
}

#[gpui_kit::test]
fn an_older_value_is_only_dimmed_if_the_new_one_takes_a_while(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);

    shows.choose(7);
    shows.pass(199);
    assert_eq!(shows.content(), "1");
    shows.pass(1);
    assert_eq!(shows.content(), "1, dimmed");
    shows.answer(2, 0);
    assert_eq!(shows.content(), "2");

    shows.choose(1);
    shows.pass(199);
    assert_eq!(shows.content(), "2");
}

#[gpui_kit::test]
fn an_older_value_comes_with_the_question_that_it_answers(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    let answered = || {
        shows.panel.read_with(shows.cx, |panel, cx| {
            let Content::Value { question, .. } = panel.content(cx) else {
                panic!("nothing to be seen")
            };
            (question.by, days_in(&question.filter))
        })
    };

    shows.choose(7);
    shows.panel.update(&mut shows.cx.to_async(), |panel, cx| {
        let by_model = |filter: &Filter| ReportRequest {
            by: Dimension::Model,
            ..by_day(filter)
        };
        panel.change_question(by_model, cx);
    });
    assert_eq!(shows.content(), "1");
    assert_eq!(answered(), (Dimension::Day, 30));

    // The first question about 7 days was replaced.
    shows.next();
    shows.answer(2, 0);
    assert_eq!(answered(), (Dimension::Model, 7));
}

#[gpui_kit::test]
fn a_filter_that_is_changed_back_needs_no_new_answer(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.choose(7);
    let unneeded = shows.next();

    shows.choose(30);

    assert!(!unneeded.is_awaited());
    assert!(shows.is_asked_nothing());
    shows.pass(1000);
    assert_eq!(shows.content(), "1");
}

#[gpui_kit::test]
fn a_change_of_the_data_asks_again_and_keeps_the_value_as_it_is(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);

    shows.tell(5);
    let asked = shows.next();
    shows.pass(3000);
    assert_eq!(shows.content(), "1");
    asked.answer(numbered(2), as_of(5));

    shows.settle();
    assert_eq!(shows.content(), "2");
    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn news_of_only_the_status_asks_nothing(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);

    shows.tell(0);

    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn changes_during_a_slow_answer_lead_to_one_more_question_after_it(cx: &mut TestAppContext) {
    for changes in [1, 10] {
        let shows = Shows::answered(cx);
        shows.tell(1);
        let slow = shows.next();

        for change in 0..changes {
            shows.tell(2 + change);
        }
        assert!(slow.is_awaited() && shows.is_asked_nothing());
        slow.answer(numbered(2), as_of(1));
        shows.settle();

        assert_eq!(shows.content(), "2");
        shows.answer(3, 1 + changes);
        assert_eq!(shows.content(), "3");
        assert!(shows.is_asked_nothing());
    }
}

#[gpui_kit::test]
fn a_slow_answer_is_followed_by_a_rest_before_newer_data_is_asked_for(cx: &mut TestAppContext) {
    for (took, rest) in [(130, 520), (2_000, 8_000), (2_500, 10_000), (9_000, 10_000)] {
        let shows = Shows::answered(cx);
        shows.tell(1);
        let slow = shows.next();
        shows.pass(took);
        shows.tell(2);
        slow.answer(numbered(2), as_of(1));

        assert!(shows.is_asked_nothing());
        shows.pass(rest / 2);
        shows.tell(3);
        shows.pass(rest / 2 - 1);
        assert!(shows.is_asked_nothing(), "after {took} ms");
        assert_eq!(shows.content(), "2");
        shows.pass(1);
        shows.answer(3, 3);
        assert_eq!(shows.content(), "3");

        // This one was quick, so the next needs no rest.
        shows.tell(4);
        shows.answer(4, 4);
    }
}

#[gpui_kit::test]
fn a_rest_that_is_over_when_the_data_changes_delays_nothing(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.tell(1);
    let slow = shows.next();
    shows.pass(1_000);
    slow.answer(numbered(2), as_of(1));
    shows.pass(4_000);

    shows.tell(2);

    shows.answer(3, 2);
    assert_eq!(shows.content(), "3");
}

#[gpui_kit::test]
fn whatever_a_person_asks_for_ends_the_rest(cx: &mut TestAppContext) {
    let resting = || {
        let shows = Shows::answered(cx);
        shows.tell(1);
        let slow = shows.next();
        shows.pass(2_000);
        shows.tell(2);
        slow.answer(numbered(2), as_of(1));
        assert!(shows.is_asked_nothing());
        shows
    };

    let shows = resting();
    shows.choose(7);
    let other = shows.next();
    assert_eq!(days_of(&other), 7);
    shows.choose(30);
    assert_eq!(days_of(&shows.next()), 30);
    assert!(shows.is_asked_nothing());

    let shows = resting();
    shows.panel.update(&mut cx.to_async(), Panel::ask_again);
    shows.answer(3, 2);
    shows.pass(60_000);
    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn a_hidden_panel_does_not_ask_when_its_rest_is_over(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.tell(1);
    let slow = shows.next();
    shows.pass(2_000);
    shows.tell(2);
    slow.answer(numbered(2), as_of(1));
    shows.settle();
    shows.show_window(false);
    shows.pass(60_000);
    assert!(shows.is_asked_nothing());

    shows.show_window(true);

    shows.answer(3, 2);
    assert_eq!(shows.content(), "3");
}

#[gpui_kit::test]
fn a_slow_refusal_is_followed_by_a_rest_too(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.tell(1);
    let slow = shows.next();
    shows.pass(1_000);
    shows.tell(2);
    slow.refuse(RequestError::AnswerTooLarge);

    shows.pass(3_999);
    assert!(shows.is_asked_nothing());
    shows.pass(1);
    shows.answer(2, 2);
    assert_eq!(shows.content(), "2");
}

#[gpui_kit::test]
fn a_new_connection_ends_the_rest(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    let slow = |answer: fn(Asked)| {
        shows.tell(1);
        let slow = shows.next();
        shows.pass(2_000);
        shows.tell(2);
        answer(slow);
        assert!(shows.is_asked_nothing());
        shows.service.restart();
        shows.pass(100);
    };

    slow(|asked| asked.answer(numbered(2), as_of(1)));
    shows.answer(3, 2);
    assert_eq!(shows.content(), "3");
}

#[gpui_kit::test]
fn a_new_connection_ends_the_rest_after_a_refusal(cx: &mut TestAppContext) {
    let shows = Shows::new(cx);
    let slow = shows.next();
    shows.pass(2_000);
    slow.refuse(RequestError::AnswerTooLarge);
    assert!(shows.is_asked_nothing());

    shows.service.restart();
    shows.pass(100);

    shows.answer(1, 0);
    assert_eq!(shows.content(), "1");
}

#[gpui_kit::test]
fn a_change_that_the_answer_already_includes_asks_nothing(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.tell(1);
    let slow = shows.next();
    shows.tell(2);

    slow.answer(numbered(2), as_of(2));

    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn a_change_while_something_else_is_asked_still_counts_for_what_was_asked_before(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.choose(7);
    let unneeded = shows.next();

    shows.tell(1);
    shows.choose(30);

    assert!(!unneeded.is_awaited());
    let asked = shows.next();
    assert_eq!(days_of(&asked), 30);
    asked.answer(numbered(2), as_of(1));
    shows.settle();
    assert_eq!(shows.content(), "2");
    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn a_change_counts_for_what_was_asked_before_if_the_newer_question_fails(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.choose(7);
    let failing = shows.next();
    shows.tell(1);
    failing.refuse(RequestError::PeriodTooLong);
    shows.settle();
    // The data has changed since it was asked.
    shows.refuse(RequestError::PeriodTooLong);
    assert!(shows.is_asked_nothing());

    shows.choose(30);

    assert_eq!(days_of(&shows.next()), 30);
}

#[gpui_kit::test]
fn a_page_that_is_not_shown_asks_once_when_it_is(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.go_to(Page::Sessions);

    shows.tell(1);
    shows.choose(7);
    shows.tell(2);
    shows.pass(1000);
    assert!(shows.is_asked_nothing());

    shows.go_to(Page::Overview);
    assert_eq!(shows.content(), "1");
    let asked = shows.next();
    assert_eq!(days_of(&asked), 7);
    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn a_session_hides_the_page_that_it_was_opened_from(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    let session = SessionKey {
        agent_type: "claude-code".to_owned(),
        id: "a-session".to_owned(),
    };
    shows.data.navigation.update(&mut cx.to_async(), |navigation, cx| {
        navigation.open_session(session, cx);
    });

    shows.tell(1);

    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn a_minimised_window_asks_for_nothing_and_catches_up_once(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.show_window(false);

    for change in 1..=10 {
        shows.tell(change);
        shows.pass(500);
    }
    assert!(shows.is_asked_nothing());

    shows.show_window(true);
    shows.answer(2, 10);
    assert_eq!(shows.content(), "2");
    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn an_answer_that_is_under_way_when_the_window_is_minimised_still_counts(cx: &mut TestAppContext) {
    let shows = Shows::new(cx);
    let asked = shows.next();
    shows.show_window(false);
    asked.answer(numbered(1), as_of(0));
    shows.settle();

    shows.show_window(true);

    assert_eq!(shows.content(), "1");
    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn what_waits_when_the_connection_breaks_is_asked_again(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.choose(7);
    shows.next();

    shows.service.go_away();
    shows.settle();
    shows.service.come_back();
    shows.pass(100);

    let asked = shows.next();
    assert_eq!(days_of(&asked), 7);
    asked.answer(numbered(2), as_of(0));
    shows.settle();
    assert_eq!(shows.content(), "2");
}

#[gpui_kit::test]
fn a_new_connection_only_asks_again_if_the_data_is_different(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);

    shows.service.restart();
    shows.pass(100);
    assert!(shows.is_asked_nothing());

    shows.service.restart();
    shows.tell(1);
    shows.pass(200);
    shows.answer(2, 1);
    assert_eq!(shows.content(), "2");
}

#[gpui_kit::test]
fn another_program_is_asked_again_although_the_data_is_the_same(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);

    shows.service.upgrade();
    shows.service.restart();
    shows.pass(100);
    shows.answer(2, 0);
    assert_eq!(shows.content(), "2");

    shows.service.restart();
    shows.pass(200);
    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn without_a_service_an_older_value_stays_and_says_why_only_if_a_newer_one_is_wanted(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.service.go_away();
    shows.pass(1000);
    assert_eq!(shows.content(), "1");

    shows.choose(7);
    shows.pass(1000);
    let content = shows.content();
    assert!(
        content.starts_with("1, dimmed, Another lustrumd is running"),
        "{content}"
    );
}

#[gpui_kit::test]
fn without_a_service_and_a_value_the_trouble_takes_its_place(cx: &mut TestAppContext) {
    let service = StandIn::default();
    service.go_away();
    let shows = Shows::with(service, cx);

    let content = shows.content();

    assert!(content.starts_with("failed: Another lustrumd is running"), "{content}");
}

#[gpui_kit::test]
fn what_may_succeed_later_is_asked_again_and_only_named_after_a_while(cx: &mut TestAppContext) {
    let shows = Shows::new(cx);
    // Until 3.1 seconds have passed.
    for pause in [100, 200, 400, 800, 1600] {
        shows.refuse(RequestError::Preparing);
        shows.pass(pause - 1);
        assert!(shows.is_asked_nothing());
        shows.pass(1);
        assert!(!shows.content().starts_with("failed"));
    }
    shows.refuse(RequestError::Preparing);
    shows.pass(3200);
    shows.refuse(RequestError::Preparing);
    assert_eq!(
        shows.content(),
        "failed: What the answer needs is still being prepared. Lustrum keeps trying."
    );

    shows.pass(5000);
    shows.answer(1, 0);
    assert_eq!(shows.content(), "1");
}

#[gpui_kit::test]
fn what_would_fail_again_is_only_asked_again_for_a_reason(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.choose(7);
    let failure = "1, dimmed, The dates cover too many years.";

    shows.refuse(RequestError::PeriodTooLong);
    shows.pass(60_000);
    assert_eq!(shows.content(), failure);
    shows.tell(0);
    assert!(shows.is_asked_nothing());

    shows.tell(1);
    shows.refuse(RequestError::PeriodTooLong);
    assert_eq!(shows.content(), failure);
    shows.tell(1);
    assert!(shows.is_asked_nothing());

    shows.panel.update(&mut cx.to_async(), Panel::ask_again);
    shows.refuse(RequestError::PeriodTooLong);
    assert_eq!(shows.content(), failure);

    shows.choose(1);
    assert_eq!(shows.content(), "1, dimmed");
    shows.answer(2, 1);
    assert_eq!(shows.content(), "2");
}

#[gpui_kit::test]
fn an_answer_to_something_else_is_a_failure(cx: &mut TestAppContext) {
    let shows = Shows::new(cx);

    shows.next().answer(Answer::Projects(Vec::new()), as_of(0));
    shows.settle();

    assert_eq!(
        shows.content(),
        "failed: The service sent something that isn't an answer."
    );
}

#[gpui_kit::test]
fn a_page_can_ask_something_else(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    let change = |by| {
        shows.panel.update(&mut cx.to_async(), |panel, cx| {
            let question = move |filter: &Filter| ReportRequest {
                filter: filter.clone(),
                by,
            };
            panel.change_question(question, cx);
        });
    };

    change(Dimension::Day);
    assert!(shows.is_asked_nothing());

    change(Dimension::Model);
    shows.answer(2, 0);
    assert_eq!(shows.content(), "2");
}

#[gpui_kit::test]
fn a_held_panel_asks_nothing_before_it_has_its_next_question(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    shows.panel.update(&mut cx.to_async(), Panel::hold);

    shows.choose(7);
    shows.tell(1);
    shows.pass(1000);
    assert!(shows.is_asked_nothing());
    assert_eq!(shows.content(), "1, dimmed");

    shows
        .panel
        .update(&mut cx.to_async(), |panel, cx| panel.change_question(by_day, cx));
    shows.answer(2, 1);
    assert_eq!(shows.content(), "2");
    assert!(shows.is_asked_nothing());
}

#[gpui_kit::test]
fn names_are_only_asked_for_again_when_told(cx: &mut TestAppContext) {
    let shows = Shows::answered(cx);
    let names = cx.update(|cx| shows.data.panel(Place::Everywhere, |_| AskProjects, cx));
    let answer = || {
        let asked = shows.next();
        assert_eq!(asked.request, Request::Projects);
        asked.answer(Answer::Projects(Vec::new()), as_of(0));
        shows.settle();
    };
    answer();
    shows.go_to(Page::Sessions);

    shows.tell(1);
    shows.choose(7);
    assert!(shows.is_asked_nothing());

    names.update(&mut cx.to_async(), Panel::ask_again);
    answer();
    assert!(shows.is_asked_nothing());
}

#[test]
fn every_question_asks_for_what_its_answer_holds() {
    fn fits<Q: Question>(question: &Q, request: &Request, answer: Answer) {
        assert_eq!(question.request(Timestamp::UNIX_EPOCH), *request);
        assert!(Q::Answer::from_answer(answer).is_some());
    }

    let titles = FindSessionsRequest {
        text: "pear".to_owned(),
        limit: 5,
    };
    let session = SessionRequest {
        id: "a-session".to_owned(),
        agent_type: None,
        sync: false,
    };
    fits(
        &AskFilterOptions,
        &Request::FilterOptions,
        Answer::FilterOptions(FilterOptions::default()),
    );
    fits(
        &titles,
        &Request::FindSessions(titles.clone()),
        Answer::FoundSessions(Vec::new()),
    );
    fits(&AskProjects, &Request::Projects, Answer::Projects(Vec::new()));
    assert_eq!(
        session.request(Timestamp::UNIX_EPOCH),
        Request::Session(session.clone())
    );

    let overview = AskOverview {
        filter: Filter::new("UTC", DateRange::default()),
        stack_by: StackBy::Model,
    };
    let now = Timestamp::from_millisecond(7).unwrap();
    let Request::Overview(request) = overview.request(now) else {
        panic!("an overview is asked for")
    };
    assert_eq!(
        (request.now, request.filter, request.stack_by),
        (7, overview.filter, overview.stack_by)
    );
}

#[gpui_kit::test]
fn the_status_follows_an_import_that_nobody_tells_of(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let importing = |files| {
        let mut status = healthy();
        status.sources[0].up_to_date_since = None;
        status.sources[0].remaining = Some(Remaining { files, bytes: 10 });
        status
    };
    service.set_status_quietly(importing(3));
    let shows = Shows::with(service.clone(), cx);
    let left = |shows: &Shows| {
        shows.data.status.read_with(cx, |status, cx| {
            let Content::Value { value, .. } = status.content(cx) else {
                return None;
            };
            value.sources[0].remaining.map(|remaining| remaining.files)
        })
    };
    assert_eq!(left(&shows), Some(3));

    service.set_status_quietly(importing(2));
    shows.pass(999);
    assert_eq!(left(&shows), Some(3));
    shows.pass(1);
    assert_eq!(left(&shows), Some(2));

    shows.show_window(false);
    service.set_status_quietly(importing(1));
    shows.pass(5000);
    assert_eq!(left(&shows), Some(2));
    shows.show_window(true);
    assert_eq!(left(&shows), Some(1));

    service.set_status(healthy());
    shows.settle();
    assert_eq!(left(&shows), Some(0));
    assert_eq!(AskStatus::asks_again_after(&healthy()), None);
    assert_eq!(AskStatus::asks_again_after(&importing(0)), None);
}
