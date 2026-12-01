use std::{fmt::Write, time::Duration};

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
        if let Event::Retry(retry) = self {
            let mut itoa_buf = itoa::Buffer::new();
            let digits = format_retry_millis(&mut itoa_buf, retry);
            let mut dst = String::with_capacity(9 + digits.len());

            dst.push_str("retry: ");
            dst.push_str(digits);
            dst.push_str("\n\n");

            return Ok(dst.into());
        }

        let mut dst = String::new();

        self.encode_into(&mut dst)?;

        Ok(dst.into())
    }

    pub(crate) fn encode_into(self, dst: &mut impl EncodeBuffer) -> Result<(), EncodeError> {
        match self {
            Event::Message(message) => {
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

                let mut itoa_buf = itoa::Buffer::new();
                let retry_digits = message
                    .retry
                    .map(|retry| format_retry_millis(&mut itoa_buf, retry));

                // Start with the known payload and field lengths.
                let capacity = message.data.len()
                    + 8
                    + message.id.as_ref().map_or(0, |id| id.len() + 5)
                    + message.event.as_ref().map_or(0, |event| event.len() + 8)
                    + retry_digits.map_or(0, |digits| digits.len() + 8);

                // For data larger than 1 KiB, sample 128 bytes for short lines.
                // Round the reservation so added prefixes use power-of-two growth.
                let capacity = if message.data.len() > 1024
                    && dst.spare_capacity() < capacity
                    && memchr::memchr2(b'\r', b'\n', &message.data.as_bytes()[..128]).is_some()
                {
                    capacity.checked_next_power_of_two().unwrap_or(capacity)
                } else {
                    capacity
                };

                dst.reserve(capacity);

                if let Some(id) = message.id {
                    let _ = dst.write_str("id: ");
                    let _ = dst.write_str(&id);
                    let _ = dst.write_char('\n');
                }

                if let Some(event) = message.event {
                    let _ = dst.write_str("event: ");
                    let _ = dst.write_str(&event);
                    let _ = dst.write_char('\n');
                }

                if let Some(digits) = retry_digits {
                    let _ = dst.write_str("retry: ");
                    let _ = dst.write_str(digits);
                    let _ = dst.write_char('\n');
                }

                encode_lines(dst, "data: ", &message.data);
                let _ = dst.write_char('\n');
            }

            Event::Comment(comment) => {
                dst.reserve(comment.len() + 4);

                encode_lines(dst, ": ", &comment);
                let _ = dst.write_char('\n');
            }

            Event::Retry(retry) => {
                dst.write_retry_event(retry);
            }
        }

        Ok(())
    }
}

pub(crate) trait EncodeBuffer: Write {
    fn reserve(&mut self, additional: usize);

    fn spare_capacity(&self) -> usize;

    fn write_lines(&mut self, prefix: &str, text: &str);

    fn write_retry_event(&mut self, retry: Duration);
}

impl EncodeBuffer for String {
    fn reserve(&mut self, additional: usize) {
        String::reserve(self, additional);
    }

    fn spare_capacity(&self) -> usize {
        self.capacity() - self.len()
    }

    fn write_lines(&mut self, prefix: &str, text: &str) {
        encode_string_lines(self, prefix, text);
    }

    fn write_retry_event(&mut self, retry: Duration) {
        let mut itoa_buf = itoa::Buffer::new();
        let digits = format_retry_millis(&mut itoa_buf, retry);

        self.reserve(9 + digits.len());
        self.push_str("retry: ");
        self.push_str(digits);
        self.push_str("\n\n");
    }
}

impl EncodeBuffer for BytesMut {
    fn reserve(&mut self, additional: usize) {
        BytesMut::reserve(self, additional);
    }

    fn spare_capacity(&self) -> usize {
        self.capacity() - self.len()
    }

    fn write_lines(&mut self, prefix: &str, text: &str) {
        encode_byte_lines(self, prefix.as_bytes(), text.as_bytes());
    }

    fn write_retry_event(&mut self, retry: Duration) {
        let mut itoa_buf = itoa::Buffer::new();
        let digits = format_retry_millis(&mut itoa_buf, retry);
        let mut buf = [0u8; 32];

        buf[..7].copy_from_slice(b"retry: ");

        let end = 7 + digits.len();
        buf[7..end].copy_from_slice(digits.as_bytes());
        buf[end] = b'\n';
        buf[end + 1] = b'\n';

        self.extend_from_slice(&buf[..end + 2]);
    }
}

/// Formats retry milliseconds into `buffer`, using `u64` on the fast path.
#[inline]
fn format_retry_millis(buffer: &mut itoa::Buffer, retry: Duration) -> &str {
    if let Some(millis) = retry
        .as_secs()
        .checked_mul(1_000)
        .and_then(|secs_ms| secs_ms.checked_add(u64::from(retry.subsec_millis())))
    {
        buffer.format(millis)
    } else {
        format_retry_millis_u128(buffer, retry)
    }
}

#[cold]
#[inline(never)]
fn format_retry_millis_u128(buffer: &mut itoa::Buffer, retry: Duration) -> &str {
    buffer.format(retry.as_millis())
}

fn encode_lines(dst: &mut impl EncodeBuffer, prefix: &str, text: &str) {
    dst.write_lines(prefix, text);
}

/// Prefixes each line, preserves empty lines, and converts CRLF and CR to LF.
fn encode_string_lines(dst: &mut String, prefix: &str, mut text: &str) {
    loop {
        dst.push_str(prefix);

        let Some(idx) = memchr::memchr2(b'\r', b'\n', text.as_bytes()) else {
            dst.push_str(text);
            dst.push('\n');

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

/// Prefixes each line, preserves empty lines, and converts CRLF and CR to LF.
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
    dst.extend_from_slice(b"\n");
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

    #[test]
    fn encodes_u64_retry_boundary() {
        let max_u64_ms = Duration::from_millis(u64::MAX);
        let over_u64_ms = max_u64_ms + Duration::from_millis(1);

        for (retry, expected) in [
            (max_u64_ms, "retry: 18446744073709551615\n\n"),
            (over_u64_ms, "retry: 18446744073709551616\n\n"),
        ] {
            let event = Event::Retry(retry);
            assert_eq!(event.clone().into_bytestring().unwrap(), expected);

            let mut dst = BytesMut::new();
            event.encode_into(&mut dst).unwrap();
            assert_eq!(dst.as_ref(), expected.as_bytes());
        }
    }
}
