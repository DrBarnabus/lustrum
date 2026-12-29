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
