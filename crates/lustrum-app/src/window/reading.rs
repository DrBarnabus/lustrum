use std::{
    sync::{
        Arc,
        mpsc::{Receiver, sync_channel},
    },
    thread,
    time::Duration,
};

use super::{PLACE_FILE, place::Place};
use crate::data::{Keeper, StateFolder};

/// How long the window waits for the file, which can be on a drive that doesn't answer.
const LIMIT: Duration = Duration::from_secs(1);

/// The place of the last window, which is read while GPUI starts.
pub struct Reading {
    keeper: Arc<Keeper<Place>>,
    left: Receiver<Option<Place>>,
    limit: Duration,
}

impl Reading {
    pub fn begin(state_folder: StateFolder) -> Self {
        Self::with_limit(LIMIT, state_folder)
    }

    pub fn with_limit(limit: Duration, state_folder: StateFolder) -> Self {
        let keeper = Arc::new(Keeper::new(PLACE_FILE, state_folder));
        let (sender, left) = sync_channel(1);
        let reader = keeper.clone();
        let thread = thread::Builder::new().name("place of the window".to_owned());
        // Without a thread, the window opens as at the first start.
        let _ = thread.spawn(move || sender.send(reader.read()));
        Self { keeper, left, limit }
    }

    /// `None` if there is no place, if it can't be used or if it isn't known in time.
    pub(super) fn finish(self) -> (Arc<Keeper<Place>>, Option<Place>) {
        let left = self.left.recv_timeout(self.limit).ok().flatten();
        (self.keeper, left.filter(|left| left.spot.is_possible()))
    }
}
