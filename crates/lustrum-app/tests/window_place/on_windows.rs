#![allow(unsafe_code)]
#![allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

use std::{
    env,
    ffi::c_void,
    fs, future,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::Arc,
    time::Duration,
};

use gpui_kit::{QuitMode, Window};
use jiff::ZonedDateTime;
use libtest_mimic::{Arguments, Trial};
use lustrum_app::{
    data::{Data, Surroundings},
    log,
    window::{self, Reading},
};
use lustrum_protocol::ServiceError;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO},
        System::StationsAndDesktops::{CreateDesktopW, DESKTOP_CONTROL_FLAGS, SetThreadDesktop},
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{
                GetClientRect, GetWindowPlacement, GetWindowRect, HTTOP, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE,
                SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetWindowPos, ShowWindow, WINDOWPLACEMENT,
                WM_CLOSE, WM_NCLBUTTONDBLCLK,
            },
        },
    },
    core::{BOOL, HSTRING},
};

const ONE_START: &str = "--one-start";
const ALL_RIGHTS: u32 = 0x1000_0000;

/// This program is also the app whose window is looked at.
pub fn main() {
    let mut arguments = env::args().skip(1);
    if arguments.next().as_deref() == Some(ONE_START) {
        let folder = PathBuf::from(arguments.next().unwrap());
        return start_app(folder, serde_json::from_str(&arguments.next().unwrap()).unwrap());
    }
    let tests: [(_, fn()); 7] = [
        (
            "the_first_window_has_the_size_that_it_is_meant_to",
            the_first_window_has_the_size_that_it_is_meant_to,
        ),
        (
            "a_snapped_window_opens_where_it_was_snapped",
            a_snapped_window_opens_where_it_was_snapped,
        ),
        ("a_window_that_nobody_touches_stays", a_window_that_nobody_touches_stays),
        (
            "a_window_opens_where_the_last_one_was_moved",
            a_window_opens_where_the_last_one_was_moved,
        ),
        (
            "a_window_that_was_on_every_screen_opens_where_it_was",
            a_window_that_was_on_every_screen_opens_where_it_was,
        ),
        (
            "a_maximised_window_becomes_as_large_as_before",
            a_maximised_window_becomes_as_large_as_before,
        ),
        ("a_minimised_window_changes_nothing", a_minimised_window_changes_nothing),
    ];
    let trials = tests.map(|(name, test)| {
        Trial::test(name, move || {
            test();
            Ok(())
        })
    });
    libtest_mimic::run(&Arguments::from_args(), trials.into()).exit()
}

/// In pixels of the screen, without the taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Area {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

impl From<RECT> for Area {
    fn from(rect: RECT) -> Self {
        Self {
            left: rect.left,
            top: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum Step {
    Put(Area),
    Maximise,
    Minimise,
    Restore,
    Wait,
    /// As high as the screen, as after a double click on the upper edge.
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Found {
    window: Area,
    content: (i32, i32),
    /// Where the window is when it isn't maximised.
    normal: Area,
    show: u32,
}

const MAXIMISED: u32 = 3;

fn start(folder: &Path, steps: &[Step]) -> Vec<Found> {
    let output = Command::new(env::current_exe().unwrap())
        .arg(ONE_START)
        .arg(folder)
        .arg(serde_json::to_string(steps).unwrap())
        .output()
        .unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{said}");
    let found = said.lines().map(|line| serde_json::from_str(line).unwrap());
    found.collect()
}

/// Says where the window is once it has opened, and after each step. Then it closes the window.
fn start_app(folder: PathBuf, steps: Vec<Step>) {
    let name = HSTRING::from(format!("lustrum-test-{}", process::id()));
    // SAFETY: this thread has no window yet, and the desktop goes with the process.
    unsafe {
        let desktop = CreateDesktopW(&name, None, None, DESKTOP_CONTROL_FLAGS(0), ALL_RIGHTS, None).unwrap();
        SetThreadDesktop(desktop).unwrap();
    }
    log::set_up();
    let surroundings = Surroundings {
        version: "0.2.0",
        connector: Arc::new(|| Box::pin(future::ready(Err(ServiceError::Unreachable)))),
        clock: Arc::new(ZonedDateTime::now),
        instant: Arc::new(jiff::Timestamp::now),
        state_folder: Arc::new(move || Some(folder.clone())),
        send_out: |_, _| {},
    };
    let app = gpui_kit::application().with_quit_mode(QuitMode::LastWindowClosed);
    app.run(move |cx| {
        lustrum_app::init(cx);
        let reading = Reading::with_limit(Duration::from_secs(60), surroundings.state_folder.clone());
        let data = Data::new(surroundings, cx);
        let opening = window::open_where_left(reading, data, || {}, cx);
        cx.spawn(async move |cx| {
            let (window, _) = opening.await.unwrap();
            let window = window.update(cx, |_, window, _| handle_of(window)).unwrap();
            let pause = |millis| cx.background_executor().timer(Duration::from_millis(millis));
            pause(800).await;
            say(window);
            for step in steps {
                take(step, window);
                pause(if matches!(step, Step::Wait) { 800 } else { 100 }).await;
                say(window);
            }
            // SAFETY: the window belongs to this thread.
            unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
        })
        .detach();
    });
}

fn handle_of(window: &Window) -> HWND {
    match HasWindowHandle::window_handle(window).unwrap().as_raw() {
        RawWindowHandle::Win32(handle) => HWND(handle.hwnd.get() as *mut c_void),
        other => unreachable!("{other:?}"),
    }
}

fn take(step: Step, window: HWND) {
    // SAFETY: the window belongs to this thread.
    unsafe {
        match step {
            // The first time, a screen with another scale resizes it.
            Step::Put(to) => {
                for _ in 0..2 {
                    let how = SWP_NOACTIVATE | SWP_NOZORDER;
                    SetWindowPos(window, None, to.left, to.top, to.width, to.height, how).unwrap();
                }
            }
            Step::Maximise => _ = ShowWindow(window, SW_MAXIMIZE),
            Step::Minimise => _ = ShowWindow(window, SW_MINIMIZE),
            Step::Restore => _ = ShowWindow(window, SW_RESTORE),
            Step::Wait => {}
            Step::Stretch => {
                _ = SendMessageW(
                    window,
                    WM_NCLBUTTONDBLCLK,
                    Some(WPARAM(HTTOP as usize)),
                    Some(LPARAM(0)),
                )
            }
        }
    }
}

fn say(window: HWND) {
    let (mut whole, mut content) = (RECT::default(), RECT::default());
    let mut placement = WINDOWPLACEMENT {
        length: u32::try_from(size_of::<WINDOWPLACEMENT>()).unwrap(),
        ..WINDOWPLACEMENT::default()
    };
    // SAFETY: the window belongs to this thread, and everything that is passed outlives the calls.
    unsafe {
        GetWindowRect(window, &raw mut whole).unwrap();
        GetClientRect(window, &raw mut content).unwrap();
        GetWindowPlacement(window, &raw mut placement).unwrap();
    }
    let found = Found {
        window: whole.into(),
        content: (content.right, content.bottom),
        normal: placement.rcNormalPosition.into(),
        show: placement.showCmd,
    };
    println!("{}", serde_json::to_string(&found).unwrap());
}

/// What the taskbar leaves free of each screen, and its scale.
fn screens() -> Vec<(Area, f64)> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, all: LPARAM) -> BOOL {
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap(),
            ..MONITORINFO::default()
        };
        let (mut dpi, mut same) = (0, 0);
        // SAFETY: `screens` passes its list, which outlives the call, as do the others.
        unsafe {
            GetMonitorInfoW(monitor, &raw mut info).unwrap();
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut same).unwrap();
            let all = &mut *(all.0 as *mut Vec<(Area, f64)>);
            all.push((info.rcWork.into(), f64::from(dpi) / 96.0));
        }
        true.into()
    }
    let mut all = Vec::new();
    // SAFETY: `add` only runs during the call.
    unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut all as isize)) }.unwrap();
    all
}

/// A window whose title bar touches the top of the screen.
fn at_the_top_of((screen, scale): (Area, f64)) -> Area {
    let pixels = |logical: f64| (logical * scale).round() as i32;
    Area {
        left: screen.left + 101,
        top: screen.top,
        width: pixels(1000.0) + 1,
        height: pixels(700.0) + 1,
    }
}

fn a_snapped_window_opens_where_it_was_snapped() {
    for screen in screens() {
        let folder = tempfile::tempdir().unwrap();
        let there = Area {
            top: screen.0.top + 150,
            ..at_the_top_of(screen)
        };
        let left = start(folder.path(), &[Step::Put(there), Step::Stretch]);
        let snapped = left.last().unwrap();
        assert_eq!(snapped.normal, there);
        // Not every system does, such as GitHub's Windows Server.
        if snapped.window == there {
            eprintln!("this system doesn't snap windows");
            return;
        }
        for _ in 0..3 {
            let found = start(folder.path(), &[]);
            assert_eq!(found[0].window, snapped.window);
        }
    }
}

fn in_pixels((width, height): (f64, f64), scale: f64) -> (i32, i32) {
    ((width * scale).round() as i32, (height * scale).round() as i32)
}

fn the_first_window_has_the_size_that_it_is_meant_to() {
    let folder = tempfile::tempdir().unwrap();
    let found = start(folder.path(), &[])[0];
    let middle = (
        found.window.left + found.window.width / 2,
        found.window.top + found.window.height / 2,
    );
    let is_around = |screen: &Area| {
        (screen.left..screen.left + screen.width).contains(&middle.0)
            && (screen.top..screen.top + screen.height).contains(&middle.1)
    };
    let screens = screens();
    let (screen, scale) = screens.iter().find(|(screen, _)| is_around(screen)).unwrap();
    let (width, height) = in_pixels((1360.0, 960.0), *scale);
    assert_eq!(found.content, (width.min(screen.width), height.min(screen.height)));
}

fn a_window_that_nobody_touches_stays() {
    for screen in screens() {
        let folder = tempfile::tempdir().unwrap();
        let there = at_the_top_of(screen);
        start(folder.path(), &[Step::Put(there)]);
        let file = || fs::read_to_string(folder.path().join("app-window.json")).unwrap();
        let first = file();
        let kept: Value = serde_json::from_str(&first).unwrap();
        let [width, height] = ["width", "height"].map(|side| kept[side].as_f64().unwrap());
        for _ in 0..4 {
            let found = start(folder.path(), &[]);
            assert_eq!(found[0].window, there);
            assert_eq!(found[0].content, in_pixels((width, height), screen.1));
            assert_eq!(file(), first);
        }
    }
}

fn a_window_opens_where_the_last_one_was_moved() {
    for screen in screens() {
        let folder = tempfile::tempdir().unwrap();
        let mut there = at_the_top_of(screen);
        start(folder.path(), &[Step::Put(there)]);
        for step in 1..4 {
            let moved = Area {
                left: there.left + 7 * step,
                top: there.top + 3 * step,
                width: there.width + 5 * step,
                height: there.height - step,
            };
            let found = start(folder.path(), &[Step::Put(moved)]);
            assert_eq!(found[0].window, there);
            assert_eq!(found[1].window, moved);
            there = moved;
        }
    }
}

fn a_window_that_was_on_every_screen_opens_where_it_was() {
    let folder = tempfile::tempdir().unwrap();
    let screens = screens();
    let over_all = screens.iter().chain(screens.first());
    let steps = over_all
        .map(|screen| Step::Put(at_the_top_of(*screen)))
        .collect::<Vec<_>>();
    let left = start(folder.path(), &steps);
    let opened = start(folder.path(), &[]);
    assert_eq!(opened.first(), left.last());
}

fn a_maximised_window_becomes_as_large_as_before() {
    for screen in screens() {
        let folder = tempfile::tempdir().unwrap();
        let there = at_the_top_of(screen);
        let left = start(folder.path(), &[Step::Put(there), Step::Wait, Step::Maximise]);
        for _ in 0..2 {
            let found = start(folder.path(), &[]);
            assert_eq!(found.first(), left.last());
            assert_eq!(found[0].show, MAXIMISED);
        }
        let found = start(folder.path(), &[Step::Restore]);
        assert_eq!(found[1], left[1]);
    }
}

fn a_minimised_window_changes_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let there = at_the_top_of(screens()[0]);
    let left = start(folder.path(), &[Step::Put(there), Step::Maximise, Step::Wait]);
    start(folder.path(), &[Step::Minimise]);
    let found = start(folder.path(), &[Step::Minimise, Step::Wait]);
    assert_eq!(found.first(), left.last());
    let found = start(folder.path(), &[]);
    assert_eq!(found.first(), left.last());
}
