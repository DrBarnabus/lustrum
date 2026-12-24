use std::io::{self, Read, Write};

use serde::{Serialize, de::DeserializeOwned};

pub const MAX_FRAME_BYTES: u32 = 16 * 1024 * 1024;

const LENGTH_BYTES: usize = size_of::<u32>();

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FrameError {
    #[error("a message is larger than {MAX_FRAME_BYTES} bytes")]
    TooLarge,
    #[error("a message was cut short")]
    Truncated,
    // Says no more than this, because the parser's own message can quote what it read.
    #[error("a message isn't in the expected form")]
    Malformed,
    #[error("a message could not be read or written")]
    Io(#[from] io::Error),
}

/// A message after its length, as four little-endian bytes.
#[derive(Debug, Clone)]
pub struct Frame(Vec<u8>);

impl Frame {
    pub fn new(message: &impl Serialize) -> Result<Self, FrameError> {
        let body = serde_json::to_vec(message).map_err(|_| FrameError::Malformed)?;
        let length = u32::try_from(body.len())
            .ok()
            .filter(|length| *length <= MAX_FRAME_BYTES)
            .ok_or(FrameError::TooLarge)?;
        Ok(Self([length.to_le_bytes().as_slice(), &body].concat()))
    }

    pub fn write(&self, output: &mut impl Write) -> io::Result<()> {
        output.write_all(&self.0)?;
        output.flush()
    }
}

/// Waits for the next message, or returns `None` if the input closes first.
pub fn read<T: DeserializeOwned>(input: &mut impl Read) -> Result<Option<T>, FrameError> {
    let mut length = Vec::with_capacity(LENGTH_BYTES);
    input.take(LENGTH_BYTES as u64).read_to_end(&mut length)?;
    if length.is_empty() {
        return Ok(None);
    }
    let length = <[u8; LENGTH_BYTES]>::try_from(length).map_err(|_| FrameError::Truncated)?;
    let length = u32::from_le_bytes(length);
    if length > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge);
    }
    let mut body = Vec::new();
    let received = input.take(length.into()).read_to_end(&mut body)?;
    if received as u64 != u64::from(length) {
        return Err(FrameError::Truncated);
    }
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|_| FrameError::Malformed)
}
