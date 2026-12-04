use std::time::Duration;

use bytestring::ByteString;

/// Message event fields (data and metadata).
///
/// Messages typically contain the data field but are allowed to be metadata-only. Metadata
/// fields, since they are single-line fields, override ones which arrived earlier.
///
/// Sample message events on the wire:
///
/// # Format Samples
///
/// Data only:
///
/// ```plain
/// data: {"hello": "world"}
/// ```
///
/// Multi-line data + metadata event:
///
/// ```plain
/// id: 123
/// event: update-dom
/// data: <div>
/// data:   Hello, World!
/// data: </div>
/// ```
///
/// Metadata only (note that IDs are not necessarily numeric):
///
/// ```plain
/// id: b17a9a6f-f347-48ea-a4ae-4d42ca53bba3
/// retry: 8000
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Message data.
    pub data: Option<ByteString>,

    /// Event identifier.
    ///
    /// Used in Last-Event-ID header.
    pub id: Option<ByteString>,

    /// Name of event.
    pub event: Option<ByteString>,

    /// Recommended retry delay.
    ///
    /// Represented in milliseconds on the wire.
    pub retry: Option<Duration>,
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
