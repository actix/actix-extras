use std::time::Duration;

use bytestring::ByteString;

/// An SSE data message.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Message data.
    pub data: ByteString,

    /// Name of event.
    pub event: Option<ByteString>,

    /// Recommended retry delay in milliseconds.
    pub retry: Option<Duration>,

    /// Event identifier.
    ///
    /// Used in Last-Event-ID header.
    ///
    /// See <https://github.com/whatwg/html/issues/7363>.
    pub id: Option<ByteString>,
}

/// SSE fields from a block that has no data field.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Metadata {
    /// Event identifier.
    pub id: Option<ByteString>,

    /// Event name.
    pub event: Option<ByteString>,

    /// Recommended retry delay.
    pub retry: Option<Duration>,
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Message {
        pub(crate) fn data(data: impl Into<ByteString>) -> Self {
            Self {
                data: data.into(),
                ..Default::default()
            }
        }
    }

    // simplifies some tests
    #[allow(clippy::derivable_impls)]
    impl Default for Message {
        fn default() -> Self {
            Self {
                retry: None,
                event: None,
                data: ByteString::new(),
                id: None,
            }
        }
    }
}
