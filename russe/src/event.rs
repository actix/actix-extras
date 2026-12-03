use std::time::Duration;

use bytes::BytesMut;
use bytestring::ByteString;

use crate::{EncodeError, Message};

/// An SSE event.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Message event.
    Message(Message),

    /// Comment event.
    Comment(ByteString),

    /// Retry recommendation event.
    Retry(Duration),
}

impl Event {
    /// Encodes the event into a UTF-8 string, including the final blank line.
    ///
    /// # Errors
    ///
    /// Returns an error if the event cannot be encoded. See [`crate::Encoder`] for field
    /// requirements.
    ///
    /// # Examples
    ///
    /// ```
    /// use russe::Event;
    ///
    /// let encoded = Event::Comment("keep-alive".into()).into_bytestring()?;
    /// assert_eq!(encoded, ": keep-alive\n\n");
    /// # Ok::<_, russe::EncodeError>(())
    /// ```
    pub fn into_bytestring(self) -> Result<ByteString, EncodeError> {
        let encoded = match self {
            Event::Message(message) => encode_message_string(message)?,
            Event::Comment(comment) => encode_comment_string(&comment),
            Event::Retry(retry) => encode_retry_string(retry),
        };

        Ok(encoded.into())
    }

    pub(crate) fn encode_into(self, dst: &mut BytesMut) -> Result<(), EncodeError> {
        match self {
            Event::Message(message) => encode_message_bytes(message, dst)?,
            Event::Comment(comment) => encode_comment_bytes(comment.as_bytes(), dst),
            Event::Retry(retry) => encode_retry_bytes(retry, dst),
        }

        Ok(())
    }
}

/// Validates `id` and `event` fields before any output bytes are written.
#[inline]
fn validate_message(message: &Message) -> Result<(), EncodeError> {
    if let Some(id) = message.id.as_deref()
        && let Some(offset) = memchr::memchr3(b'\0', b'\r', b'\n', id.as_bytes())
    {
        return Err(EncodeError::invalid_field_value("id", id, offset));
    }

    if let Some(event) = message.event.as_deref()
        && let Some(offset) = memchr::memchr2(b'\r', b'\n', event.as_bytes())
    {
        return Err(EncodeError::invalid_field_value("event", event, offset));
    }

    Ok(())
}

// Start with 16 bytes for common retry values; larger values can grow the buffer.
const RETRY_CAPACITY: usize = 16;

fn encode_retry_string(retry: Duration) -> String {
    let mut buffer = itoa::Buffer::new();
    let digits = buffer.format(retry.as_millis());
    let mut dst = String::with_capacity(9 + digits.len());

    dst.push_str("retry: ");
    dst.push_str(digits);
    dst.push_str("\n\n");

    dst
}

fn encode_retry_bytes(retry: Duration, dst: &mut BytesMut) {
    let mut buffer = itoa::Buffer::new();

    dst.reserve(RETRY_CAPACITY);
    dst.extend_from_slice(b"retry: ");
    dst.extend_from_slice(buffer.format(retry.as_millis()).as_bytes());
    dst.extend_from_slice(b"\n\n");
}

fn encode_comment_string(comment: &str) -> String {
    let mut dst = String::with_capacity(comment.len() + 4);

    encode_string_lines(&mut dst, ": ", comment);

    dst
}

fn encode_comment_bytes(comment: &[u8], dst: &mut BytesMut) {
    dst.reserve(comment.len() + 4);
    encode_byte_lines(dst, b": ", comment);
}

fn encode_message_string(message: Message) -> Result<String, EncodeError> {
    validate_message(&message)?;

    let header_len = message.id.as_ref().map_or(0, |id| id.len() + 5)
        + message.event.as_ref().map_or(0, |event| event.len() + 8)
        + message.retry.map_or(0, |_| RETRY_CAPACITY);

    let base_capacity = header_len + message.data.len() + 8;

    // For data larger than 1 KiB, sample 128 bytes for short lines.
    // Round the reservation so added prefixes use power-of-two growth.
    let capacity = if message.data.len() > 1024
        && memchr::memchr2(b'\r', b'\n', &message.data.as_bytes()[..128]).is_some()
    {
        base_capacity
            .checked_next_power_of_two()
            .unwrap_or(base_capacity)
    } else {
        base_capacity
    };

    let mut dst = String::with_capacity(capacity);

    if let Some(id) = message.id.as_deref() {
        dst.push_str("id: ");
        dst.push_str(id);
        dst.push('\n');
    }

    if let Some(event) = message.event.as_deref() {
        dst.push_str("event: ");
        dst.push_str(event);
        dst.push('\n');
    }

    if let Some(retry) = message.retry {
        let mut buffer = itoa::Buffer::new();

        dst.push_str("retry: ");
        dst.push_str(buffer.format(retry.as_millis()));
        dst.push('\n');
    }

    encode_string_lines(&mut dst, "data: ", &message.data);

    Ok(dst)
}

fn encode_message_bytes(message: Message, dst: &mut BytesMut) -> Result<(), EncodeError> {
    validate_message(&message)?;

    let header_len = message.id.as_ref().map_or(0, |id| id.len() + 5)
        + message.event.as_ref().map_or(0, |event| event.len() + 8)
        + message.retry.map_or(0, |_| RETRY_CAPACITY);

    let data = message.data.as_bytes();
    let base_capacity = header_len + data.len() + 8;

    // For data larger than 1 KiB, sample 128 bytes for short lines.
    // Round the reservation so added prefixes use power-of-two growth.
    let capacity = if data.len() > 1024
        && dst.capacity() - dst.len() < base_capacity
        && memchr::memchr2(b'\r', b'\n', &data[..128]).is_some()
    {
        base_capacity
            .checked_next_power_of_two()
            .unwrap_or(base_capacity)
    } else {
        base_capacity
    };

    dst.reserve(capacity);

    if let Some(id) = message.id.as_deref() {
        dst.extend_from_slice(b"id: ");
        dst.extend_from_slice(id.as_bytes());
        dst.extend_from_slice(b"\n");
    }

    if let Some(event) = message.event.as_deref() {
        dst.extend_from_slice(b"event: ");
        dst.extend_from_slice(event.as_bytes());
        dst.extend_from_slice(b"\n");
    }

    if let Some(retry) = message.retry {
        let mut buffer = itoa::Buffer::new();

        dst.extend_from_slice(b"retry: ");
        dst.extend_from_slice(buffer.format(retry.as_millis()).as_bytes());
        dst.extend_from_slice(b"\n");
    }

    encode_byte_lines(dst, b"data: ", data);

    Ok(())
}

/// Prefixes each line, preserves empty lines, converts CRLF and CR to LF, and ends with a blank
/// line.
fn encode_string_lines(dst: &mut String, prefix: &str, mut text: &str) {
    loop {
        dst.push_str(prefix);

        let Some(idx) = memchr::memchr2(b'\r', b'\n', text.as_bytes()) else {
            dst.push_str(text);
            dst.push_str("\n\n");

            break;
        };

        let line_ending = text.as_bytes()[idx];

        if line_ending == b'\n' {
            // Copy the line and its LF in one write.
            dst.push_str(&text[..=idx]);
        } else {
            dst.push_str(&text[..idx]);
            dst.push('\n');
        }

        text = &text[idx + 1..];

        if line_ending == b'\r' {
            text = text.strip_prefix('\n').unwrap_or(text);
        }
    }
}

/// Prefixes each line, preserves empty lines, converts CRLF and CR to LF, and ends with a blank
/// line.
fn encode_byte_lines(dst: &mut BytesMut, prefix: &[u8], bytes: &[u8]) {
    let mut start = 0;

    for idx in memchr::memchr2_iter(b'\r', b'\n', bytes) {
        if idx < start {
            continue;
        }

        dst.extend_from_slice(prefix);

        let line_ending = bytes[idx];

        if line_ending == b'\n' {
            // Copy the line and its LF in one write.
            dst.extend_from_slice(&bytes[start..=idx]);
        } else {
            dst.extend_from_slice(&bytes[start..idx]);
            dst.extend_from_slice(b"\n");
        }

        start = idx + 1;

        if line_ending == b'\r' && bytes.get(start) == Some(&b'\n') {
            start += 1;
        }
    }

    dst.extend_from_slice(prefix);
    dst.extend_from_slice(&bytes[start..]);
    dst.extend_from_slice(b"\n\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_events_into_bytestring() {
        let cases = [
            (
                Event::Message(Message {
                    data: "café\r\n世界".into(),
                    event: Some("update".into()),
                    id: Some("42".into()),
                    retry: None,
                }),
                "id: 42\nevent: update\ndata: café\ndata: 世界\n\n",
            ),
            (Event::Comment("keep-alive".into()), ": keep-alive\n\n"),
            (Event::Retry(Duration::from_millis(1500)), "retry: 1500\n\n"),
        ];

        for (event, expected) in cases {
            assert_eq!(event.into_bytestring().unwrap(), expected);
        }
    }

    #[test]
    fn preserves_empty_lines_and_utf8_with_each_line_ending() {
        for (text, expected) in [
            ("", "data: \n\n"),
            ("\r\n", "data: \ndata: \n\n"),
            ("\r\r\n\n", "data: \ndata: \ndata: \ndata: \n\n"),
            (
                "é\r\n世界\r🦀\n",
                "data: é\ndata: 世界\ndata: 🦀\ndata: \n\n",
            ),
            ("é\0世界", "data: é\0世界\n\n"),
        ] {
            let event = Event::Message(Message::data(text));

            assert_eq!(
                event.into_bytestring().unwrap(),
                expected,
                "input: {text:?}"
            );

            let event = Event::Comment(text.into());

            assert_eq!(
                event.into_bytestring().unwrap(),
                expected.replace("data: ", ": "),
                "input: {text:?}",
            );
        }
    }

    #[test]
    fn encodes_maximum_retry_in_messages_and_retry_events() {
        for event in [
            Event::Retry(Duration::MAX),
            Event::Message(Message {
                retry: Some(Duration::MAX),
                ..Message::data("")
            }),
        ] {
            let expected = match event {
                Event::Retry(_) => "retry: 18446744073709551615999\n\n",
                _ => "retry: 18446744073709551615999\ndata: \n\n",
            };

            assert_eq!(event.into_bytestring().unwrap(), expected);
        }
    }

    #[test]
    fn encodes_retries_across_the_initial_capacity() {
        for millis in [9_999_999, 10_000_000] {
            let retry = Duration::from_millis(millis);

            assert_eq!(
                Event::Retry(retry).into_bytestring().unwrap(),
                format!("retry: {millis}\n\n"),
            );

            let event = Event::Message(Message {
                retry: Some(retry),
                ..Message::data("")
            });

            assert_eq!(
                event.into_bytestring().unwrap(),
                format!("retry: {millis}\ndata: \n\n"),
            );
        }
    }

    #[test]
    fn encodes_multiline_data_with_uneven_line_lengths() {
        let short_lines = "\n".repeat(128);
        let long_line = "é世界".repeat(256);
        let data = format!("{short_lines}{long_line}\r\n");
        let expected = format!("{}data: {long_line}\ndata: \n\n", "data: \n".repeat(128),);
        let event = Event::Message(Message::data(data));

        assert_eq!(event.clone().into_bytestring().unwrap(), expected);

        let mut dst = BytesMut::from("previous event\n\n");

        event.encode_into(&mut dst).unwrap();

        assert_eq!(
            dst.as_ref(),
            format!("previous event\n\n{expected}").as_bytes()
        );
    }

    #[test]
    fn rejects_invalid_message_fields() {
        for (id, event) in [(Some("bad\0id"), None), (None, Some("bad\nevent"))] {
            let message = Message {
                data: "hello".into(),
                event: event.map(Into::into),
                id: id.map(Into::into),
                retry: None,
            };

            assert!(matches!(
                Event::Message(message).into_bytestring(),
                Err(crate::EncodeError::InvalidFieldValue { .. })
            ));
        }
    }

    #[test]
    fn invalid_field_errors_report_details() {
        for (id, event, expected) in [
            (Some("bad\0id"), None, "Invalid SSE id: '\\0' at byte 3"),
            (
                None,
                Some("bad\nevent"),
                "Invalid SSE event: '\\n' at byte 3",
            ),
            (Some("é\rid"), None, "Invalid SSE id: '\\r' at byte 2"),
            (Some("é\r\0id"), None, "Invalid SSE id: '\\r' at byte 2"),
            (Some("é\0\rid"), None, "Invalid SSE id: '\\0' at byte 2"),
            (
                Some("bad\r\nid"),
                Some("bad\nevent"),
                "Invalid SSE id: '\\r' at byte 3",
            ),
            (
                None,
                Some("\"bad\\name\n"),
                "Invalid SSE event: '\\n' at byte 9",
            ),
        ] {
            let message = Message {
                data: "hello".into(),
                event: event.map(Into::into),
                id: id.map(Into::into),
                retry: None,
            };

            let err = Event::Message(message).into_bytestring().unwrap_err();

            assert_eq!(err.to_string(), expected);
        }
    }

    #[test]
    fn invalid_field_errors_report_byte_offsets() {
        for (id, expected_offset) in [
            (format!("{}\n{}", "a".repeat(100), "z".repeat(100)), 100),
            (format!("{}\n{}", "é".repeat(100), "世".repeat(100)), 200),
            (
                format!("{}\n{}", "\\".repeat(100), "\u{1}".repeat(100)),
                100,
            ),
            (format!("\n{}", "世".repeat(100)), 0),
            (format!("{}\n", "é".repeat(100)), 200),
        ] {
            let message = Message {
                data: "hello".into(),
                event: None,
                id: Some(id.into()),
                retry: None,
            };

            let err = Event::Message(message).into_bytestring().unwrap_err();
            let EncodeError::InvalidFieldValue {
                field,
                character,
                offset,
            } = &err
            else {
                panic!("Unexpected error: {err:?}");
            };

            assert_eq!((*field, *character, *offset), ("id", '\n', expected_offset));
        }
    }
}
