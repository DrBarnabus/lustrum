use std::{
    cell::Cell,
    fs,
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::channel,
    },
    time::Duration,
};

use gpui_kit::{DisplayId, TestAppContext, VisualTestContext, WindowVisibility, px, size};
use serde_json::{Value, json};

use super::{
    place::{FIRST_SIZE, Place},
    *,
};
use crate::data::{Dates, Keeper, StateFolder, Surroundings, stand_in::StandIn};

#[gpui_kit::test]
async fn reports_the_first_frame_once_and_only_after_it(cx: &mut TestAppContext) {
    cx.update(crate::init);
    let reports = Rc::new(Cell::new(0));
    let on_first_frame = {
        let reports = reports.clone();
        move || reports.set(reports.get() + 1)
    };
    let (window, _) = cx
        .update(|cx| open(options(cx), StandIn::default().data(cx), on_first_frame, cx))
        .await
        .expect("the window opens");
    let mut cx = VisualTestContext::from_window(window, cx);
    assert_eq!(reports.get(), 0);

    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        assert_eq!(reports.get(), 0);
    });
    cx.run_until_parked();
    assert_eq!(reports.get(), 1);

    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    assert_eq!(reports.get(), 1);
}

#[test]
fn the_reason_why_no_window_opens_is_whole_and_does_not_name_the_user() {
    #[derive(Debug, thiserror::Error)]
    #[error("no graphics driver\nin {0}")]
    struct Cause(&'static str);

    #[derive(Debug, thiserror::Error)]
    #[error("creating the renderer")]
    struct Failure(#[source] Cause);

    for (folder, place, shown) in [
        ("/home/sam", "/home/sam/drivers", "~/drivers"),
        (r"C:\Users\sam", r"C:\Users\sam\drivers", r"~\drivers"),
        (r"C:\Users\sam", r#""C:\\Users\\sam\\drivers""#, r#""~\\drivers""#),
        (r"C:\Users\sam", "C:/Users/sam/drivers", "~/drivers"),
    ] {
        let error = OpenError::new(&Failure(Cause(place)), Some(Path::new(folder)));

        let expected = format!("could not open the window: creating the renderer: no graphics driver in {shown}");
        assert_eq!(error.to_string(), expected);
    }
}

const LONG_ENOUGH: Duration = Duration::from_secs(2);

/// A window that remembers its place in this folder.
async fn start(folder: &Path, cx: &mut TestAppContext) -> VisualTestContext {
    cx.update(crate::init);
    open_another(folder, cx).await
}

async fn open_another(folder: &Path, cx: &mut TestAppContext) -> VisualTestContext {
    // Other tests can keep the computer busy.
    open_after(Reading::with_limit(Duration::from_secs(60), in_folder(folder)), cx).await
}

async fn open_after(reading: Reading, cx: &mut TestAppContext) -> VisualTestContext {
    let (window, _) = cx
        .update(|cx| open_where_left(reading, StandIn::default().data(cx), || {}, cx))
        .await
        .expect("the window opens");
    let mut cx = VisualTestContext::from_window(window, cx);
    pass(LONG_ENOUGH, &mut cx);
    cx
}

fn in_folder(folder: &Path) -> StateFolder {
    let folder = folder.to_owned();
    Arc::new(move || Some(folder.clone()))
}

fn pass(time: Duration, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(time);
    cx.run_until_parked();
}

fn kept(folder: &Path) -> Option<Place> {
    Keeper::new(PLACE_FILE, in_folder(folder)).read()
}

fn kept_size(folder: &Path) -> Option<(f32, f32)> {
    kept(folder).map(|place| (place.spot.width, place.spot.height))
}

fn names_in(folder: &Path) -> Vec<String> {
    let files = fs::read_dir(folder).unwrap();
    files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[gpui_kit::test]
async fn a_window_opens_with_the_size_that_the_last_one_had(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let first = start(folder.path(), cx).await;
    assert!(names_in(folder.path()).is_empty());
    first.simulate_resize(size(px(1000.), px(700.)));
    pass(LONG_ENOUGH, &mut first.clone());

    let mut next = open_another(folder.path(), cx).await;

    let opened = next.update(|window, _| window.window_bounds().get_bounds());
    let first_place = first.clone().update(|window, _| window.window_bounds().get_bounds());
    assert_eq!(opened, first_place);
    assert_eq!(opened.size, size(px(1000.), px(700.)));
    assert_eq!(names_in(folder.path()), [PLACE_FILE.name]);
}

#[gpui_kit::test]
async fn a_place_is_written_once_it_has_come_to_rest(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut cx = start(folder.path(), cx).await;
    for step in 0..100_u8 {
        cx.simulate_resize(size(px(1000. + f32::from(step)), px(700.)));
        pass(Duration::from_millis(100), &mut cx);
        assert!(names_in(folder.path()).is_empty(), "{step}");
    }
    pass(LONG_ENOUGH, &mut cx);
    assert_eq!(kept_size(folder.path()), Some((1099.0, 700.0)));
}

#[gpui_kit::test]
async fn a_change_just_before_the_end_is_kept(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let window = start(folder.path(), cx).await;
    window.simulate_resize(size(px(1000.), px(700.)));
    assert_eq!(kept(folder.path()), None);

    cx.quit();

    assert_eq!(kept_size(folder.path()), Some((1000.0, 700.0)));
}

#[gpui_kit::test]
async fn a_change_just_before_the_window_closes_is_kept(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(folder.path(), cx).await;
    window.simulate_resize(size(px(1000.), px(700.)));
    window.update(|window, _| window.remove_window());
    window.run_until_parked();
    assert!(cx.windows().is_empty());

    cx.quit();

    assert_eq!(kept_size(folder.path()), Some((1000.0, 700.0)));
}

#[gpui_kit::test]
async fn the_last_of_two_apps_to_close_wins(one: &mut TestAppContext, other: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let first = start(folder.path(), one).await;
    let second = start(folder.path(), other).await;
    second.simulate_resize(size(px(1100.), px(700.)));
    pass(LONG_ENOUGH, &mut second.clone());
    first.simulate_resize(size(px(1000.), px(700.)));
    pass(LONG_ENOUGH, &mut first.clone());
    assert_eq!(kept_size(folder.path()), Some((1000.0, 700.0)));

    one.quit();
    other.quit();

    assert_eq!(kept_size(folder.path()), Some((1100.0, 700.0)));
}

#[gpui_kit::test]
async fn a_minimised_window_changes_nothing(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(folder.path(), cx).await;
    window.simulate_visibility_change(WindowVisibility::Hidden);
    window.simulate_resize(size(px(1000.), px(700.)));
    pass(LONG_ENOUGH, &mut window);
    assert_eq!(kept(folder.path()), None);

    window.simulate_visibility_change(WindowVisibility::Visible);
    pass(LONG_ENOUGH, &mut window);
    assert_eq!(kept_size(folder.path()), Some((1000.0, 700.0)));
}

#[gpui_kit::test]
async fn a_full_screen_comes_back_as_the_window_from_before(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(folder.path(), cx).await;
    window.simulate_resize(size(px(1000.), px(700.)));
    pass(LONG_ENOUGH, &mut window);

    window.update(|window, _| window.toggle_fullscreen());
    window.simulate_resize(size(px(1920.), px(1080.)));
    pass(LONG_ENOUGH, &mut window);
    cx.quit();

    assert_eq!(kept_size(folder.path()), Some((1000.0, 700.0)));
    assert!(!kept(folder.path()).unwrap().is_maximised);
}

#[gpui_kit::test]
async fn the_screen_is_kept_too(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(folder.path(), cx).await;
    window.simulate_resize(size(px(1000.), px(700.)));
    pass(LONG_ENOUGH, &mut window);
    let left = kept(folder.path()).expect("it was resized");
    let (screen, uuid) = cx.update(|cx| {
        let screen = cx.primary_display().unwrap();
        (screen.id(), screen.uuid().unwrap())
    });
    assert_eq!(left.spot.screen, Some(uuid.to_string()));
    let screen_for_next =
        |cx: &mut TestAppContext| cx.update(|cx| options_for(&Screens::of(cx).opening(Some(&left)), cx).display_id);

    cx.simulate_display_added(DisplayId::new(7), None);
    assert_eq!(screen_for_next(cx), Some(screen));
    cx.simulate_display_removed(screen);
    assert_eq!(screen_for_next(cx), None);
}

#[gpui_kit::test]
async fn a_file_that_cannot_be_used_means_the_first_size(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let mut window = start(folder.path(), cx).await;
    window.simulate_resize(size(px(1000.), px(700.)));
    pass(LONG_ENOUGH, &mut window);
    let file = folder.path().join(PLACE_FILE.name);
    let good = fs::read_to_string(&file).unwrap();
    let changed = |name: &str, value: Value| {
        let mut file: Value = serde_json::from_str(&good).unwrap();
        *file.get_mut(name).expect("the file has it") = value;
        file.to_string()
    };

    for (text, expected) in [
        (good.clone(), size(px(1000.), px(700.))),
        (String::new(), FIRST_SIZE),
        (good[..good.len() / 2].to_owned(), FIRST_SIZE),
        ("{}".to_owned(), FIRST_SIZE),
        ("[]".to_owned(), FIRST_SIZE),
        (changed("version", json!(0)), FIRST_SIZE),
        (changed("version", json!(2)), FIRST_SIZE),
        (changed("width", json!("1000")), FIRST_SIZE),
        (changed("width", json!(null)), FIRST_SIZE),
        (changed("width", json!(-1000)), FIRST_SIZE),
        (changed("width", json!(1e300)), FIRST_SIZE),
        (changed("y", json!(-1e300)), FIRST_SIZE),
    ] {
        fs::write(&file, &text).unwrap();
        let mut window = open_another(folder.path(), cx).await;
        let opened = window.update(|window, _| window.window_bounds().get_bounds().size);
        assert_eq!(opened, expected, "{text}");
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
}

#[gpui_kit::test]
async fn a_folder_that_is_not_there_is_not_created(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let missing = folder.path().join("missing");
    let window = start(&missing, cx).await;
    window.simulate_resize(size(px(1000.), px(700.)));
    cx.quit();
    assert!(!missing.exists());
}

#[gpui_kit::test]
async fn impossible_numbers_are_not_kept_again(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join(PLACE_FILE.name);
    let impossible = r#"{"version":1,"screen":null,"x":0.0,"y":0.0,"width":1e30,"height":700.0,"is_maximised":true}"#;
    fs::write(&file, impossible).unwrap();
    let window = start(folder.path(), cx).await;
    window.simulate_resize(size(px(1000.), px(700.)));
    cx.quit();
    assert_eq!(kept_size(folder.path()), Some((1000.0, 700.0)));
}

#[gpui_kit::test]
async fn a_drive_that_does_not_answer_holds_no_window_up(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let place = r#"{"version":1,"screen":null,"x":0.0,"y":0.0,"width":1000.0,"height":700.0,"is_maximised":false}"#;
    let file = folder.path().join(PLACE_FILE.name);
    fs::write(&file, place).unwrap();
    let (answer, answers) = channel::<()>();
    let (answers, path) = (Mutex::new(answers), folder.path().to_owned());
    let state_folder: StateFolder = Arc::new(move || {
        let _ = answers.lock().unwrap().recv();
        Some(path.clone())
    });
    cx.update(crate::init);

    let mut window = open_after(Reading::with_limit(Duration::from_millis(10), state_folder), cx).await;

    let opened = window.update(|window, _| window.window_bounds().get_bounds().size);
    assert_eq!(opened, FIRST_SIZE);
    drop(answer);
    cx.quit();
    assert_eq!(fs::read_to_string(&file).unwrap(), place);
}

/// Each write waits for the other one to begin, and gives up before the limit of both is over.
#[gpui_kit::test]
async fn the_filter_and_the_place_are_written_at_once_at_the_end(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let is_ending = Arc::new(AtomicBool::new(false));
    let state_folder: StateFolder = {
        let (is_ending, path) = (is_ending.clone(), folder.path().to_owned());
        let (begun, both) = (Mutex::new(0), Condvar::new());
        Arc::new(move || {
            if !is_ending.load(Relaxed) {
                return Some(path.clone());
            }
            let mut begun = begun.lock().unwrap();
            *begun += 1;
            both.notify_all();
            let (begun, _) = both
                .wait_timeout_while(begun, Duration::from_secs(1), |begun| *begun < 2)
                .unwrap();
            (*begun >= 2).then(|| path.clone())
        })
    };
    cx.update(crate::init);
    let surroundings = Surroundings {
        state_folder: state_folder.clone(),
        ..StandIn::default().surroundings()
    };
    let data = cx.update(|cx| Data::new(surroundings, cx));
    let filter = data.filter.clone();
    let reading = Reading::with_limit(Duration::from_secs(60), state_folder);
    let (window, _) = cx
        .update(|cx| open_where_left(reading, data, || {}, cx))
        .await
        .expect("the window opens");
    let mut window = VisualTestContext::from_window(window, cx);
    pass(LONG_ENOUGH, &mut window);

    is_ending.store(true, Relaxed);
    window.simulate_resize(size(px(1000.), px(700.)));
    filter.update(&mut cx.to_async(), |filter, cx| {
        filter.change(|chosen| chosen.dates = Dates::AllTime, cx);
    });
    cx.quit();

    let mut names = names_in(folder.path());
    names.sort();
    assert_eq!(names, ["app-filter.json", PLACE_FILE.name]);
}
