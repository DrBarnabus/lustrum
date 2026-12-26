//! When a thread was working, and whose work it was.

mod ranges;
mod strand;

pub use ranges::{clipped, length, lengths, united, united_by_key};
pub use strand::{LONGEST_GAP_MS, Strand, Stretch, has_run_throughout, owners};
