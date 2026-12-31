use std::{cell::Cell, rc::Rc};

use gpui_kit::{TestAppContext, VisualTestContext};

use super::*;
use crate::data::stand_in::StandIn;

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
