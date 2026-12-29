use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use crate::error::Error;

/// Ends a run from another thread. The run then stops `lustrumd` and removes its temporary folder as it always does.
#[derive(Clone, Default)]
pub struct Interruption(Arc<AtomicBool>);

impl Interruption {
    pub fn by_signal() -> Result<Self, Error> {
        let interruption = Self::default();
        let interrupted = interruption.clone();
        ctrlc::set_handler(move || interrupted.interrupt())?;
        Ok(interruption)
    }

    pub fn interrupt(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.0.load(Ordering::Relaxed) {
            return Err(Error::Interrupted);
        }
        Ok(())
    }
}
