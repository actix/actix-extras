use std::time::Duration;

use bytestring::ByteString;

/// The fields of an SSE message. A message can contain metadata alone.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Message data. A block without a data field has `None`. An empty data field has `Some("")`.
    pub data: Option<ByteString>,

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

#[cfg(test)]
mod tests {
    use super::*;

    impl Message {
        pub(crate) fn data(data: impl Into<ByteString>) -> Self {
            Self {
                data: Some(data.into()),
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
                data: None,
                id: None,
            }
        }
    }
}
