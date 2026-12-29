use std::rc::Rc;

use gpui_kit::{App, Context, Entity, Task};
use lustrum_model::{Report, ReportRequest};
use lustrum_protocol::{Freshness, FromAnswer, Request};

use super::connection::Connection;

/// A report that is asked only when it is wanted, and kept for as long as the question and the data are the same.
/// Those who observe it hear when it arrives.
pub struct KeptReport {
    connection: Entity<Connection>,
    slot: &'static str,
    kept: Option<(ReportRequest, Option<Freshness>, Rc<Report>)>,
    asking: Task<()>,
}

impl KeptReport {
    pub(super) fn new(connection: Entity<Connection>, slot: &'static str) -> Self {
        Self {
            connection,
            slot,
            kept: None,
            asking: Task::ready(()),
        }
    }

    pub fn answer_to(&self, question: &ReportRequest, cx: &App) -> Option<Rc<Report>> {
        let freshness = self.connection.read(cx).freshness();
        let kept = self.kept.as_ref();
        kept.filter(|(asked, as_of, _)| asked == question && *as_of == freshness)
            .map(|(.., report)| report.clone())
    }

    /// However old the data that it was made from.
    pub fn latest_to(&self, question: &ReportRequest) -> Option<Rc<Report>> {
        let kept = self.kept.as_ref();
        kept.filter(|(asked, ..)| asked == question)
            .map(|(.., report)| report.clone())
    }

    /// Takes the place of what was asked before, if that hasn't been answered yet.
    pub fn ask(&mut self, question: ReportRequest, cx: &mut Context<Self>) {
        let connection = self.connection.read(cx);
        let Some(link) = connection.link() else {
            return;
        };
        let as_of = connection.freshness();
        let answering = link.ask(Request::Report(question.clone()), self.slot);
        self.asking = cx.spawn(async move |kept, cx| {
            let answer = answering.await.ok();
            let Some(report) = answer.and_then(|answer| Report::from_answer(answer.value)) else {
                return;
            };
            let _ = kept.update(cx, |kept, cx| {
                kept.kept = Some((question, as_of, Rc::new(report)));
                cx.notify();
            });
        });
    }
}
