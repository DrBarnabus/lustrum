use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lustrum_model::Remaining;

/// How much a look still has to read and hand over. It can be asked for from any thread while the look goes on.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<Mutex<Option<Remaining>>>);

impl Progress {
    /// `None` unless a look has listed what there is to read, and is still going on.
    pub fn remaining(&self) -> Option<Remaining> {
        *self.lock()
    }

    pub(super) fn set(&self, remaining: Option<Remaining>) {
        *self.lock() = remaining;
    }

    pub(super) fn subtract(&self, done: Remaining) {
        if let Some(remaining) = self.lock().as_mut() {
            remaining.files = remaining.files.saturating_sub(done.files);
            remaining.bytes = remaining.bytes.saturating_sub(done.bytes);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Remaining>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
