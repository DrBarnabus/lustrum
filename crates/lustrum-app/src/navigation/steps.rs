use std::collections::VecDeque;

use gpui_kit::{SharedString, WeakFocusHandle};
use lustrum_model::SessionKey;

use super::{Opening, Page, SessionsOrder, ToolsView};
use crate::data::Chosen;

pub const MOST_STEPS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Back,
    Forward,
}

/// What the window shows, and how it was asked for.
#[derive(Debug, Clone)]
pub struct Step {
    /// That of the session, if there is one, is the page that it was opened from.
    pub page: Page,
    pub session: Option<OpenSession>,
    /// Only of the page of sessions.
    pub sessions: Option<SessionsOrder>,
    /// Only of the page of tools.
    pub tools: Option<ToolsView>,
    /// `None` if it wasn't known yet.
    pub filter: Option<Chosen>,
}

#[derive(Debug, Clone)]
pub struct OpenSession {
    pub key: SessionKey,
    pub opening: Option<Opening>,
    /// `None` until the session has been answered.
    pub title: Option<SharedString>,
    /// What had the focus on the page that the session was opened from.
    pub opened_from: Option<WeakFocusHandle>,
}

impl Step {
    pub fn shows_the_same_as(&self, other: &Self) -> bool {
        let session = |step: &Self| {
            let session = step.session.as_ref();
            session.map(|session| (session.key.clone(), session.opening.clone()))
        };
        let has_same_filter = match (&self.filter, &other.filter) {
            (Some(filter), Some(other)) => filter.means_the_same_as(other),
            (filter, other) => filter.is_none() && other.is_none(),
        };
        has_same_filter
            && self.page == other.page
            && session(self) == session(other)
            && self.sessions == other.sessions
            && self.tools == other.tools
    }
}

/// Those around the present step, of which the last in each list is the nearest.
#[derive(Default)]
pub struct Steps {
    behind: VecDeque<Step>,
    ahead: Vec<Step>,
}

impl Steps {
    pub fn nearest(&self, way: Way) -> Option<&Step> {
        match way {
            Way::Back => self.behind.back(),
            Way::Forward => self.ahead.last(),
        }
    }

    #[cfg(test)]
    pub fn count(&self, way: Way) -> usize {
        match way {
            Way::Back => self.behind.len(),
            Way::Forward => self.ahead.len(),
        }
    }

    /// A new step takes the place of those ahead.
    pub fn leave(&mut self, present: Step) {
        self.ahead.clear();
        self.behind.push_back(present);
        // The new one counts as well.
        if self.behind.len() >= MOST_STEPS {
            self.behind.pop_front();
        }
    }

    pub fn take(&mut self, way: Way, present: impl FnOnce() -> Step) -> Option<Step> {
        match way {
            Way::Back => {
                let step = self.behind.pop_back()?;
                self.ahead.push(present());
                Some(step)
            }
            Way::Forward => {
                let step = self.ahead.pop()?;
                self.behind.push_back(present());
                Some(step)
            }
        }
    }
}
