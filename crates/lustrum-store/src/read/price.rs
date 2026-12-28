use lustrum_model::{ListedPrice, Timestamp};

use super::Snapshot;
use crate::{ReadError, write::price};

impl Snapshot<'_> {
    /// Every model's price for a call made at that moment, and each one that takes over from it later, by model and
    /// start. Withdrawn prices are left out.
    pub fn prices(&self, now: Timestamp) -> Result<Vec<ListedPrice>, ReadError> {
        price::in_use_and_later(&self.transaction, now)
    }
}
