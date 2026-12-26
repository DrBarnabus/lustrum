use std::io::{self, Read, Write};

use serde::{Serialize, de::DeserializeOwned};

pub const MAX_FRAME_BYTES: u32 = 16 * 1024 * 1024;

const LENGTH_BYTES: usize = size_of::<u32>();

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FrameError {
    #[error("a message is too large")]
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
        Self::within(MAX_FRAME_BYTES, message)
    }

    pub fn within(limit: u32, message: &impl Serialize) -> Result<Self, FrameError> {
        let body = serde_json::to_vec(message).map_err(|_| FrameError::Malformed)?;
        let length = u32::try_from(body.len())
            .ok()
            .filter(|length| *length <= limit)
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
    read_body(input, MAX_FRAME_BYTES)?.map(|body| parse(&body)).transpose()
}

/// Like [`read`], but leaves the message to [`parse`].
pub fn read_body(input: &mut impl Read, limit: u32) -> Result<Option<Vec<u8>>, FrameError> {
    let mut length = Vec::with_capacity(LENGTH_BYTES);
    input.take(LENGTH_BYTES as u64).read_to_end(&mut length)?;
    if length.is_empty() {
        return Ok(None);
    }
    let length = <[u8; LENGTH_BYTES]>::try_from(length).map_err(|_| FrameError::Truncated)?;
    let length = u32::from_le_bytes(length);
    if length > limit {
        return Err(FrameError::TooLarge);
    }
    let mut body = Vec::new();
    let received = input.take(length.into()).read_to_end(&mut body)?;
    if received as u64 != u64::from(length) {
        return Err(FrameError::Truncated);
    }
    Ok(Some(body))
}

pub fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, FrameError> {
    serde_json::from_slice(body).map_err(|_| FrameError::Malformed)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn messages_are_read_back_until_the_input_closes() {
        let mut output = Vec::new();
        for message in ["first", "", "third"] {
            Frame::new(&message).unwrap().write(&mut output).unwrap();
        }

        let mut input = output.as_slice();

        for message in ["first", "", "third"] {
            assert_eq!(read::<String>(&mut input).unwrap().unwrap(), message);
        }
        assert!(read::<String>(&mut input).unwrap().is_none());
    }

    #[test]
    fn a_message_follows_its_length_in_little_endian_bytes() {
        let mut output = Vec::new();

        Frame::new(&"x".repeat(298)).unwrap().write(&mut output).unwrap();

        assert_eq!(output[..6], *b"\x2C\x01\0\0\"x");
        assert_eq!(output.len(), 4 + 300);
    }

    #[test]
    fn a_message_cut_short_is_not_mistaken_for_a_closed_input() {
        let mut whole = Vec::new();
        Frame::new(&"message").unwrap().write(&mut whole).unwrap();

        for length in 1..whole.len() {
            let result = read::<String>(&mut &whole[..length]);
            assert!(matches!(result, Err(FrameError::Truncated)), "{length}");
        }
    }

    #[test]
    fn an_oversized_message_is_refused_before_it_is_read_or_sent() {
        let mut input = Cursor::new((MAX_FRAME_BYTES + 1).to_le_bytes().to_vec()).chain(io::repeat(b' '));
        assert!(matches!(read::<String>(&mut input), Err(FrameError::TooLarge)));

        let largest = "x".repeat(MAX_FRAME_BYTES as usize - 2);
        let mut output = Vec::new();
        Frame::new(&largest).unwrap().write(&mut output).unwrap();
        assert_eq!(read::<String>(&mut output.as_slice()).unwrap().unwrap(), largest);
        assert!(matches!(Frame::new(&(largest + "x")), Err(FrameError::TooLarge)));
    }

    #[test]
    fn a_lower_limit_can_be_set_for_both_directions() {
        let mut frame = Vec::new();
        Frame::within(6, &"four").unwrap().write(&mut frame).unwrap();

        assert_eq!(read_body(&mut frame.as_slice(), 6).unwrap().unwrap(), b"\"four\"");
        assert!(matches!(read_body(&mut frame.as_slice(), 5), Err(FrameError::TooLarge)));
        assert!(matches!(Frame::within(5, &"four"), Err(FrameError::TooLarge)));
    }

    #[test]
    fn a_malformed_message_is_not_quoted() {
        let mut input = b"\x08\0\0\0\"secret\"".as_slice();

        let error = read::<u64>(&mut input).unwrap_err();

        assert!(matches!(error, FrameError::Malformed));
        assert!(!format!("{error} {error:?}").contains("secret"));
    }
}
