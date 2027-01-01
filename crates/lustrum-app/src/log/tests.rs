use std::sync::{Arc, Mutex};

use gpui_kit::TestAppContext;
use lustrum_model::TranscriptLocation;
use lustrum_protocol::{Answer, Request};

use super::*;
use crate::{
    data::stand_in::as_of,
    test_app::{App, TestWindow},
    timeline::made_up::afternoon_page,
};

const SECRET: &str = "Zebra";

#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Written {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl io::Write for Written {
    fn write(&mut self, text: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(text)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What is logged while the page of a session is used whose title and path have the secret in them.
async fn logged_at(level: LevelFilter, cx: &mut TestAppContext) -> String {
    let written = Written::default();
    let output = written.clone();
    let _logging = tracing::subscriber::set_default(logging(level, move || output.clone()));
    let mut session = afternoon_page();
    session.summary.title = Some(SECRET.to_owned());
    session.transcript = Some(TranscriptLocation {
        source: "default".to_owned(),
        path: format!("/nowhere/{SECRET}/session.jsonl"),
        expired: false,
    });

    let mut app = App::open(cx).await;
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_session(session.summary.session.clone(), cx);
    });
    app.draw();
    let asked = app.service.take(|request| matches!(request, Request::Session(_)));
    for asked in asked {
        asked.answer(Answer::Session(Box::new(session.clone())), as_of(0));
    }
    app.draw();
    app.click("Show transcript file");
    tracing::info!("the session was used");

    let text = written.text();
    assert!(text.contains("the session was used"), "{text}");
    text
}

#[gpui_kit::test]
async fn a_title_or_path_is_not_in_the_log_at_the_usual_level(cx: &mut TestAppContext) {
    let text = logged_at(LevelFilter::INFO, cx).await;
    assert!(!text.contains(SECRET), "{text}");
}

#[gpui_kit::test]
async fn a_path_is_in_the_log_at_debug_level(cx: &mut TestAppContext) {
    let text = logged_at(LevelFilter::DEBUG, cx).await;
    assert!(text.contains(SECRET), "{text}");
}

#[test]
fn other_crates_only_get_to_warn() {
    for (level, count) in [(LevelFilter::ERROR, 0), (LevelFilter::INFO, 1), (LevelFilter::TRACE, 1)] {
        let written = Written::default();
        let output = written.clone();
        tracing::subscriber::with_default(logging(level, move || output.clone()), || {
            tracing::info!(target: "gpui::window", "resized");
            tracing::warn!(target: "gpui::window", "too large");
        });
        assert_eq!(written.text().lines().count(), count, "{level}: {}", written.text());
    }
}

#[test]
fn a_place_begins_with_its_crate() {
    for (file, place) in [
        ("crates/lustrum-app/src/ui/text.rs", "crates/lustrum-app/src/ui/text.rs"),
        (r"crates\lustrum-app\src\lib.rs", r"crates\lustrum-app\src\lib.rs"),
        (
            r"C:\Users\sam\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\gpui-0.3.0\src\app.rs",
            r"gpui-0.3.0\src\app.rs",
        ),
        (
            "/home/sam/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-0.3.0/build.rs",
            "gpui-0.3.0/build.rs",
        ),
        (
            "/home/sam/.cargo/git/checkouts/pear-1a2b3c4d/9f8e7d6/src/lib.rs",
            "pear-1a2b3c4d/9f8e7d6/src/lib.rs",
        ),
        (
            "/home/sam/src/lustrum/target/debug/build/foo-1a2b/out/generated.rs",
            "generated.rs",
        ),
        (r"C:\Users\sam\src\lustrum\crates\lustrum-app\src\lib.rs", "lib.rs"),
    ] {
        assert_eq!(without_build_folder(file), place);
    }
}

#[test]
fn the_folder_of_the_user_is_not_named_however_it_is_spelt() {
    for (folder, text, shown) in [
        ("/home/sam", "in /home/sam/drivers", "in ~/drivers"),
        ("/home/sam/", "in /home/sam/drivers", "in ~/drivers"),
        (r"C:\Users\sam", r"in C:\Users/sam\drivers", r"in ~\drivers"),
        (r"\\server\homes\sam", r"in \\server\homes\sam\drivers", r"in ~\drivers"),
        (
            r"\\server\homes\sam",
            r#"in "\\\\server\\homes\\sam\\drivers""#,
            r#"in "~\\drivers""#,
        ),
        (r"\\server\sam$", r"in \\server\sam$\drivers", r"in ~\drivers"),
        ("/home/sam", "in /home/sam", "in ~"),
        ("/home/sam", "in '/home/sam': no", "in '~': no"),
        ("/home/sam", "in `/home/sam`. No", "in `~`. No"),
        ("/home/sam", "in /home/sam. No, /home/sam.", "in ~. No, ~."),
        ("/home/sam", "in /home/sam.old/drivers", "in /home/sam.old/drivers"),
        ("/home/sam", "in /home/samuel/drivers", "in /home/samuel/drivers"),
        ("/home/sam", "in /home/sam-old/drivers", "in /home/sam-old/drivers"),
        ("/home/s.m", "in /home/sam/drivers", "in /home/sam/drivers"),
    ] {
        assert_eq!(without_user_folder(text, Some(Path::new(folder))), shown);
    }
}

#[test]
fn the_case_of_the_users_folder_only_counts_where_it_tells_folders_apart() {
    let text = r"in c:\users\JÖRG\drivers";
    let shown = if cfg!(windows) { r"in ~\drivers" } else { text };
    assert_eq!(without_user_folder(text, Some(Path::new(r"C:\Users\Jörg"))), shown);
}

#[test]
fn a_user_folder_that_is_only_a_root_changes_nothing() {
    for root in ["", "/", r"C:\", "C:"] {
        for text in ["in /usr/lib/drivers", r"in C:\drivers"] {
            assert_eq!(without_user_folder(text, Some(Path::new(root))), text, "{root}");
        }
    }
}
