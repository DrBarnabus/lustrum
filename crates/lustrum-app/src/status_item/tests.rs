use std::time::Duration;

use gpui_kit::{EmptyView, Role, TestAppContext, size, test::TestQueryExt};
use lustrum_model::{
    ConfigurationProblem, ConfigurationProblemKind, ConfigurationWarning, ConfigurationWarningKind, FirstOf, Place,
};
use lustrum_protocol::{ClientError, Hello, PROTOCOL_VERSION};

use super::*;
use crate::{
    data::stand_in::{StandIn, healthy},
    test_app::App,
};

/// 2026-12-29, 11:20 in London.
const THIS_MORNING: i64 = 1_798_543_200_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

fn importing(files: u64) -> ServiceStatus {
    let mut status = healthy();
    status.sources[0].up_to_date_since = None;
    status.sources[0].remaining = Some(Remaining {
        files,
        bytes: files * 155_000,
    });
    status
}

fn unwell() -> ServiceStatus {
    let mut status = healthy();
    let mut wsl = healthy().sources.remove(0);
    wsl.name = "wsl".to_owned();
    wsl.state = Some(SourceState::Offline);
    wsl.up_to_date_since = None;
    status.sources.push(wsl);
    status.configuration.problem = Some(mistake(THIS_MORNING));
    status
}

fn mistake(since: i64) -> ConfigurationProblem {
    ConfigurationProblem {
        since,
        kind: ConfigurationProblemKind::Syntax,
        place: Some(Place { line: 14, column: 7 }),
        message: "config.toml can't be understood at line 14, column 7: extra `=`".to_owned(),
    }
}

async fn open_with(status: ServiceStatus, cx: &mut TestAppContext) -> App {
    let service = StandIn::default();
    service.set_status_quietly(status);
    App::open_with(service, cx).await
}

/// What the pop-up says, line by line, or nothing while it is closed.
fn said(app: &mut App) -> Vec<String> {
    app.names_of(Role::Group, |element| {
        let is_in_pop_up = element.path().contains(&"pop-up-content".into());
        is_in_pop_up && element.label() != Some("Status")
    })
}

#[gpui_kit::test]
async fn each_state_has_its_words(cx: &mut TestAppContext) {
    let mut app = open_with(healthy(), cx).await;
    assert_eq!(app.status().unwrap(), "Status: Up to date");

    for (status, name) in [
        (importing(2656), "Status: Importing, 2,656 files to go"),
        (importing(1), "Status: Importing, 1 file to go"),
        (importing(0), "Status: Importing, Looking for files"),
        (unwell(), "Status: 2 problems, wsl is out of reach"),
        (healthy(), "Status: Up to date"),
    ] {
        app.service.set_status(status);
        assert_eq!(app.status().unwrap(), name);
    }
}

#[gpui_kit::test]
async fn the_progress_of_an_import_is_followed(cx: &mut TestAppContext) {
    let mut app = open_with(importing(3), cx).await;
    app.service.set_status_quietly(importing(2));

    app.pass(Duration::from_secs(1));

    assert_eq!(app.status().unwrap(), "Status: Importing, 2 files to go");
}

#[gpui_kit::test]
async fn nothing_is_said_of_a_start_until_it_takes_a_while(cx: &mut TestAppContext) {
    let service = StandIn::default();
    service.be_slow_to_connect();
    let mut app = App::open_with(service, cx).await;
    assert_eq!(app.status(), None);

    app.pass(Duration::from_secs(1));
    assert_eq!(app.status().unwrap(), "Status: No service, Starting it");
    app.click("Status: No service, Starting it");
    assert_eq!(
        said(&mut app),
        ["Lustrum's service is being started. That takes a few seconds."]
    );

    app.service.let_connect();
    assert_eq!(app.status().unwrap(), "Status: Up to date");
}

#[gpui_kit::test]
async fn a_service_that_is_lost_is_only_missed_after_a_while(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.service.go_away();
    app.service.be_slow_to_connect();
    app.pass(Duration::from_millis(999));
    assert_eq!(app.status().unwrap(), "Status: Up to date");

    app.pass(Duration::from_millis(1));

    assert_eq!(app.status().unwrap(), "Status: No service, Starting it again");
}

#[gpui_kit::test]
async fn without_a_service_the_pop_up_helps(cx: &mut TestAppContext) {
    let service = StandIn::default();
    service.go_away();
    let mut app = App::open_with(service, cx).await;
    app.show_as_overview(|_| EmptyView);
    app.click("Status: No service, Starting it again");

    let trouble = said(&mut app);
    assert!(
        trouble[0].starts_with("Lustrum's service doesn't answer. Another lustrumd is running"),
        "{trouble:?}"
    );
    app.cx.update(|window, _| window.find_by_label("Open the log folder"));

    app.service.come_back();
    app.click("Try again");
    assert_eq!(app.status().unwrap(), "Status: Up to date");
    assert_eq!(said(&mut app), ["default: Up to date, /home/sam/.claude"]);
}

#[gpui_kit::test]
async fn the_pop_up_stays_open_until_the_first_status_comes(cx: &mut TestAppContext) {
    let service = StandIn::default();
    service.go_away();
    let mut app = App::open_with(service, cx).await;
    app.show_as_overview(|_| EmptyView);
    app.click("Status: No service, Starting it again");

    app.service.come_back();
    app.service.fall_silent_once_connected();
    app.click("Try again");

    let is_connected = app.data.connection.read_with(&app.cx, |connection, _| {
        connection.state() == ConnectionState::Connected
    });
    assert!(is_connected);
    assert_eq!(app.status().unwrap(), "Status: No service, Starting it again");
    assert_eq!(
        said(&mut app),
        ["Lustrum's service is being started. That takes a few seconds."]
    );
}

#[gpui_kit::test]
async fn a_service_that_keeps_stopping_leads_to_its_log(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.show_as_overview(|_| EmptyView);
    for pause in [100, 200, 400] {
        app.service.restart();
        app.pass(Duration::from_millis(pause));
    }

    app.click("Status: No service, Starting it again");

    assert_eq!(
        said(&mut app),
        ["Lustrum's service keeps stopping. It starts, but ends soon after. Its log may say why."]
    );
    assert!(app.has_button("Open the log folder"));
}

#[gpui_kit::test]
async fn another_version_says_what_to_do(cx: &mut TestAppContext) {
    let service = StandIn::default();
    service.refuse_to_connect(|| {
        let program_version = "9.9.9".to_owned();
        let protocol_version = PROTOCOL_VERSION + 1;
        ClientError::OtherVersion(Hello {
            protocol_version,
            program_version,
        })
        .into()
    });
    let mut app = App::open_with(service, cx).await;

    app.click("Status: No service, Another version");

    assert_eq!(
        said(&mut app),
        ["Lustrum has been updated. Close this window and open Lustrum again."]
    );
}

#[gpui_kit::test]
async fn the_pop_up_has_each_source_and_every_problem(cx: &mut TestAppContext) {
    let mut app = open_with(unwell(), cx).await;
    assert!(said(&mut app).is_empty());

    app.click("Status: 2 problems, wsl is out of reach");

    assert_eq!(
        said(&mut app),
        [
            "default: Up to date, /home/sam/.claude",
            "wsl: Out of reach, /home/sam/.claude",
            "wsl is out of reach. Check that its folder can be reached. Lustrum tries again every minute, and keeps \
             what it has read.",
            "config.toml has a mistake in line 14. At column 7: extra =. Since 11:20, the last version without one is in \
             use.",
        ]
    );

    let mut since_yesterday = healthy();
    since_yesterday.configuration.problem = Some(mistake(THIS_MORNING - DAY));
    app.service.set_status(since_yesterday);
    app.draw();
    let said = said(&mut app);
    assert!(said[1].contains("Since 11:20 on 28 Dec, the last"), "{said:?}");
}

#[gpui_kit::test]
async fn the_states_of_a_source_have_words(cx: &mut TestAppContext) {
    let mut app = open_with(healthy(), cx).await;
    app.click("Status: Up to date");
    let mut not_reached = importing(0);
    not_reached.sources[0].state = None;
    let mut again = healthy();
    again.sources[0].reindexing_since = Some(THIS_MORNING);

    for (status, state) in [
        (importing(2656), "Importing, 2,656 files (412 MB) to go"),
        (importing(0), "Looking for files"),
        (not_reached, "Not reached yet"),
        (again, "Reading it again"),
        (healthy(), "Up to date"),
    ] {
        app.service.set_status(status);
        app.draw();
        assert_eq!(said(&mut app), [format!("default: {state}, /home/sam/.claude")]);
    }
}

#[gpui_kit::test]
async fn what_nobody_can_change_is_no_problem(cx: &mut TestAppContext) {
    let mut status = healthy();
    status.prices.is_paused = true;
    status.sources[0].unrecognised_files = FirstOf::new(["notes.txt".to_owned()].into_iter());
    let meant = ConfigurationWarning {
        kind: ConfigurationWarningKind::HiddenPrices,
        place: None,
        message: "the price of pear hides another".to_owned(),
    };
    status.configuration.warnings = FirstOf::new(vec![meant; MOST_NAMED + 1].into_iter());

    let mut app = open_with(status, cx).await;

    assert_eq!(app.status().unwrap(), "Status: Up to date");
}

#[gpui_kit::test]
async fn the_keyboard_opens_the_pop_up_and_gets_back(cx: &mut TestAppContext) {
    let mut app = open_with(unwell(), cx).await;
    let button = "Status: 2 problems, wsl is out of reach";
    for key in ["enter", "space"] {
        while app.focused().as_deref() != Some(button) {
            app.press("tab");
        }
        assert!(app.shows_focus());

        app.press(key);
        assert_eq!(said(&mut app).len(), 4);
        app.press("tab");
        assert_eq!(app.focused().as_deref(), Some("Open config.toml"));

        app.press("escape");
        assert!(said(&mut app).is_empty());
        assert_eq!(app.focused().as_deref(), Some(button));
        app.press_with_main_modifier("1");
    }
}

#[gpui_kit::test]
async fn every_pop_up_ends_with_the_version_and_a_way_to_report_a_problem(cx: &mut TestAppContext) {
    let mut app = open_with(unwell(), cx).await;
    app.click("Status: 2 problems, wsl is out of reach");
    let version = concat!("Lustrum ", env!("CARGO_PKG_VERSION"));
    let ends = |app: &mut App| {
        let versions = app.names_of(Role::Label, |label| label.path().contains(&"version".into()));
        assert_eq!(versions, [version]);
        app.cx.update(|window, _| {
            let mut entries = window.find_all_by_role(Role::Group);
            entries.retain(|entry| entry.label() != Some("Status") && entry.path().contains(&"pop-up-content".into()));
            let report = window.find_by_label("Report a problem").bounds();
            assert!(!entries.is_empty());
            for entry in entries {
                assert!(entry.bounds().bottom() <= report.top());
            }
        });
    };
    ends(&mut app);

    app.tab_to("Report a problem");
    assert_eq!(app.cx.opened_url(), None);
    app.press("enter");
    let address = app.cx.opened_url().unwrap();
    assert_eq!(
        address,
        problem_report::address(env!("CARGO_PKG_VERSION"), &problem_report::this_system())
    );

    app.service.go_away();
    app.pass(Duration::from_secs(5));
    ends(&mut app);
}

#[gpui_kit::test]
async fn tab_brings_every_button_of_a_long_pop_up_into_view(cx: &mut TestAppContext) {
    let mut status = unwell();
    for name in ["laptop", "server", "archive"] {
        let mut source = healthy().sources.remove(0);
        source.name = name.to_owned();
        status.sources.push(source);
    }
    let mut app = open_with(status, cx).await;
    for scale in [1., 1.25, 1.5] {
        app.cx.simulate_scale_factor_change(scale);
        app.cx.simulate_resize(size(px(900.), px(520.)));
        app.draw();
        app.click("Status: 2 problems, wsl is out of reach");

        for name in ["Open config.toml", "Report a problem"] {
            app.tab_to(name);
            app.draw();
            app.cx.update(|window, _| {
                let button = window.find_by_label(name).bounds();
                // Positions are rounded, so what ends together can differ a little.
                let seen = window.find_by_label("Status").bounds().dilate(px(0.1));
                assert!(
                    seen.top() <= button.top() && button.bottom() <= seen.bottom(),
                    "{name} at {scale}: {button:?} in {seen:?}"
                );
            });
        }
        app.press("escape");
    }
}

#[gpui_kit::test]
async fn escape_closes_the_pop_up_before_it_leaves_a_session(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_session();
    app.click("Status: Up to date");

    app.press("escape");
    assert!(said(&mut app).is_empty());
    assert_eq!(app.shown_page(), "Session");

    app.press("escape");
    assert_eq!(app.shown_page(), "Overview");
}

#[gpui_kit::test]
async fn a_click_elsewhere_closes_the_pop_up(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.click("Status: Up to date");
    assert_eq!(said(&mut app).len(), 1);

    app.click("Sessions");

    assert!(said(&mut app).is_empty());
}

#[gpui_kit::test]
async fn the_configuration_can_be_opened_from_its_problem(cx: &mut TestAppContext) {
    let mut app = open_with(unwell(), cx).await;
    app.click("Status: 2 problems, wsl is out of reach");

    app.click("Open config.toml");

    let opened = app.cx.opened_path().unwrap();
    assert_eq!(opened, Path::new("/home/sam/.config/lustrum").join("config.toml"));
}
