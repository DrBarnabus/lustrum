use lustrum_guide::GUIDE;

use crate::{failure::Failure, output};

#[cfg(test)]
mod tests;

/// It needs no service, so it works where the service can't be reached.
pub fn run() -> Result<(), Failure> {
    output::say(GUIDE.trim_end())
}
