use std::{
    fmt,
    io::{Read, Write},
};

use serde::{Deserialize, Serialize};

use crate::{
    MAX_REQUEST_BYTES,
    frame::{self, Frame, FrameError},
};

/// From the first release on, it goes up with every change to the examples in `examples.jsonl`.
pub const PROTOCOL_VERSION: u32 = 3;

/// The first message in both directions.
///
/// Its shape never changes, and neither does that of [`Request::Stop`](crate::Request::Stop) and
/// [`ServiceMessage::Stopping`](crate::ServiceMessage::Stopping), so that every version can recognise and stop every
/// other. Nor does it ever change that a connection which was told of the stop only ends once the service has released
/// its locks. All other messages are only understood by the same protocol version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol_version: u32,
    pub program_version: String,
}

impl Hello {
    pub fn own() -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            program_version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }

    /// Says hello to the other side, and waits until it has done the same.
    pub fn exchange(mut stream: impl Read + Write) -> Result<Self, FrameError> {
        Frame::new(&Self::own())?.write(&mut stream)?;
        let body = frame::read_body(&mut stream, MAX_REQUEST_BYTES)?.ok_or(FrameError::Truncated)?;
        frame::parse(&body)
    }

    /// Whether the program is older than one of this version. `false` if that can't be told.
    #[cfg(feature = "connection")]
    pub(crate) fn is_older_than(&self, version: &str) -> bool {
        let parse = |version| semver::Version::parse(version).ok();
        parse(&self.program_version)
            .zip(parse(version))
            .is_some_and(|(own, other)| own.cmp_precedence(&other).is_lt())
    }

    pub fn is_compatible(&self) -> bool {
        self.protocol_version == PROTOCOL_VERSION
    }
}

impl fmt::Display for Hello {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "version {} with protocol {}",
            self.program_version, self.protocol_version
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientMessage, Request, ServiceMessage};

    fn frame_of(message: &impl Serialize) -> Vec<u8> {
        let mut bytes = Vec::new();
        Frame::new(message).unwrap().write(&mut bytes).unwrap();
        bytes
    }

    /// Every released version relies on these bytes. If this fails, change the code, never the test.
    #[test]
    fn what_every_version_understands_never_changes() {
        let hello = Hello {
            protocol_version: 7,
            program_version: "1.2.3".to_owned(),
        };
        let stop = ClientMessage {
            id: 1,
            slot: None,
            request: Request::Stop,
        };
        let stopping = ServiceMessage::Stopping { id: 1 };

        assert_eq!(
            frame_of(&hello),
            b"\x30\0\0\0{\"protocol_version\":7,\"program_version\":\"1.2.3\"}"
        );
        assert_eq!(frame_of(&stop), b"\x1F\0\0\0{\"id\":1,\"request\":\"admin.stop\"}");
        assert_eq!(frame_of(&stopping), b"\x15\0\0\0{\"stopping\":{\"id\":1}}");
    }

    #[test]
    fn what_a_later_version_adds_is_ignored() {
        let hello: Hello = frame::parse(br#"{"protocol_version":8,"new":[1],"program_version":"2.0.0"}"#).unwrap();
        let stop: ClientMessage = frame::parse(br#"{"id":4,"new":{},"request":"admin.stop"}"#).unwrap();
        let stopping: ServiceMessage = frame::parse(br#"{"stopping":{"id":4,"new":null}}"#).unwrap();

        assert_eq!(hello.protocol_version, 8);
        assert!(!hello.is_compatible());
        assert_eq!((stop.id, stop.request), (4, Request::Stop));
        assert_eq!(stopping, ServiceMessage::Stopping { id: 4 });
    }

    #[cfg(feature = "connection")]
    #[test]
    fn versions_are_compared_by_number() {
        let is_older = |own: &str, other: &str| {
            let hello = Hello {
                protocol_version: 1,
                program_version: own.to_owned(),
            };
            hello.is_older_than(other)
        };

        assert!(is_older("0.9.0", "0.10.0"));
        assert!(is_older("1.0.0-beta.1", "1.0.0"));
        assert!(is_older("0.1.1-preview.9+b5bcc5f", "0.1.1-preview.10+a097dc9"));
        assert!(!is_older("0.10.0", "0.9.0"));
        assert!(!is_older("0.9.0", "0.9.0"));
        assert!(!is_older("0.9.0+1", "0.9.0+2"));
        assert!(!is_older("nightly", "0.9.0"));
        assert!(!is_older("0.9.0", "nightly"));
    }
}
