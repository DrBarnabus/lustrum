//! The sessions that are running, in the order and the words that every place has for them.

mod board;
mod words;

pub use board::{Board, Running, State};
#[cfg(test)]
pub use board::{Call, testing};
pub use words::{call, state, title};
