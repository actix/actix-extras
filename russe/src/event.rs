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

const SWAR_LO: u64 = 0x0101_0101_0101_0101;
const SWAR_7F: u64 = 0x7F7F_7F7F_7F7F_7F7F;
const SWAR_LF: u64 = SWAR_LO * (b'\n' as u64);
const SWAR_CR: u64 = SWAR_LO * (b'\r' as u64);

/// Returns a mask with bit 7 set in every byte lane of `w` equal to `needle`, with zero
/// inter-lane carry or borrow.
#[inline]
fn swar_eq_mask(w: u64, needle: u64) -> u64 {
    let x = w ^ needle;
    let lo = (x & SWAR_7F).wrapping_add(SWAR_7F);
    !(lo | x | SWAR_7F)
}

/// Counts extra bytes added by line prefixes and CRLF shortening, plus whether any CR is present.
fn multiline_stats(rest: &[u8], prefix_len: usize) -> (usize, bool) {
    let mut lf_count = 0usize;
    let mut cr_count = 0usize;

    let (chunks, remainder) = rest.as_chunks::<128>();

    for chunk in chunks {
        let mut lf = 0u8;
        let mut cr = 0u8;

        for &byte in chunk {
            lf += u8::from(byte == b'\n');
            cr += u8::from(byte == b'\r');
        }

        lf_count += usize::from(lf);
        cr_count += usize::from(cr);
    }

    for &byte in remainder {
        lf_count += usize::from(byte == b'\n');
        cr_count += usize::from(byte == b'\r');
    }

    if cr_count == 0 {
        return (lf_count * prefix_len, false);
    }

    let crlf_count = if lf_count > 0 {
        count_crlf_swar(rest)
    } else {
        0
    };
    let line_breaks = lf_count + cr_count - crlf_count;

    (line_breaks * prefix_len - crlf_count, true)
}

fn count_crlf_swar(rest: &[u8]) -> usize {
    let mut crlf_count = 0usize;
    let mut prev_cr = 0u64;

    let (blocks, remainder) = rest.as_chunks::<256>();

    for block in blocks {
        let mut crlf_acc = 0u64;
        let (words, _) = block.as_chunks::<8>();

        for &word in words {
            let w = u64::from_le_bytes(word);
            let lf_hits = swar_eq_mask(w, SWAR_LF);
            let cr_hits = swar_eq_mask(w, SWAR_CR);
            let crlf_hits = ((cr_hits << 8) | prev_cr) & lf_hits;

            crlf_acc += crlf_hits >> 7;
            prev_cr = cr_hits >> 56;
        }

        crlf_count += (crlf_acc.wrapping_mul(SWAR_LO) >> 56) as usize;
    }

    let (words, tail) = remainder.as_chunks::<8>();
    let mut crlf_acc = 0u64;

    for &word in words {
        let w = u64::from_le_bytes(word);
        let lf_hits = swar_eq_mask(w, SWAR_LF);
        let cr_hits = swar_eq_mask(w, SWAR_CR);
        let crlf_hits = ((cr_hits << 8) | prev_cr) & lf_hits;

        crlf_acc += crlf_hits >> 7;
        prev_cr = cr_hits >> 56;
    }

    crlf_count += (crlf_acc.wrapping_mul(SWAR_LO) >> 56) as usize;

    let mut prev_was_cr = prev_cr != 0;

    for &byte in tail {
        crlf_count += usize::from(prev_was_cr && byte == b'\n');
        prev_was_cr = byte == b'\r';
    }

    crlf_count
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

#[cold]
#[inline(never)]
fn write_retry_header_string(dst: &mut String, retry: Duration) {
    let mut buffer = itoa::Buffer::new();

    dst.push_str("retry: ");
    dst.push_str(buffer.format(retry.as_millis()));
    dst.push('\n');
}

#[cold]
#[inline(never)]
fn write_retry_header_bytes(dst: &mut BytesMut, retry: Duration, wrote: bool) {
    let mut buffer = itoa::Buffer::new();

    dst.extend_from_slice(if wrote { b"\nretry: " } else { b"retry: " });
    dst.extend_from_slice(buffer.format(retry.as_millis()).as_bytes());
}

fn encode_comment_string(comment: &str) -> String {
    let Some(first_line_ending_idx) = memchr::memchr2(b'\r', b'\n', comment.as_bytes()) else {
        let mut dst = String::with_capacity(comment.len() + 4);

        dst.push_str(": ");
        dst.push_str(comment);
        dst.push_str("\n\n");

        return dst;
    };

    encode_comment_string_multiline(comment, first_line_ending_idx)
}

#[inline(never)]
fn encode_comment_string_multiline(comment: &str, first_line_ending_idx: usize) -> String {
    let mut dst = String::with_capacity(comment.len() + 4);

    encode_string_lines(&mut dst, ": ", comment, first_line_ending_idx);

    dst
}

fn encode_comment_bytes(comment: &[u8], dst: &mut BytesMut) {
    let Some(first_line_ending_idx) = memchr::memchr2(b'\r', b'\n', comment) else {
        dst.reserve(comment.len() + 4);
        dst.extend_from_slice(b": ");
        dst.extend_from_slice(comment);
        dst.extend_from_slice(b"\n\n");

        return;
    };

    encode_comment_bytes_multiline(comment, first_line_ending_idx, dst);
}

#[inline(never)]
fn encode_comment_bytes_multiline(
    comment: &[u8],
    first_line_ending_idx: usize,
    dst: &mut BytesMut,
) {
    let (extra, has_cr) = multiline_stats(&comment[first_line_ending_idx..], 2);
    let total_len = comment.len() + 4 + extra;
    let old_len = dst.len();

    dst.resize(old_len + total_len, 0);
    write_byte_lines_into::<2>(
        &mut dst[old_len..],
        b": ",
        comment,
        first_line_ending_idx,
        has_cr,
    );
}

fn encode_message_string(message: Message) -> Result<String, EncodeError> {
    validate_message(&message)?;

    let header_len = message.id.as_ref().map_or(0, |id| id.len() + 5)
        + message.event.as_ref().map_or(0, |event| event.len() + 8)
        + message.retry.map_or(0, |_| RETRY_CAPACITY);

    let base_capacity = header_len + message.data.len() + 8;

    let Some(first_line_ending_idx) = memchr::memchr2(b'\r', b'\n', message.data.as_bytes()) else {
        let mut dst = String::with_capacity(base_capacity);

        if header_len > 0 {
            write_headers_string(
                &mut dst,
                message.id.as_deref(),
                message.event.as_deref(),
                message.retry,
            );
        }

        dst.push_str("data: ");
        dst.push_str(&message.data);
        dst.push_str("\n\n");

        return Ok(dst);
    };

    Ok(encode_message_string_multiline(
        &message,
        header_len,
        base_capacity,
        first_line_ending_idx,
    ))
}

#[inline(never)]
fn encode_message_string_multiline(
    message: &Message,
    header_len: usize,
    base_capacity: usize,
    first_line_ending_idx: usize,
) -> String {
    let capacity = if message.data.len() > 1024 && first_line_ending_idx < 128 {
        base_capacity
            .checked_next_power_of_two()
            .unwrap_or(base_capacity)
    } else {
        base_capacity
    };

    let mut dst = String::with_capacity(capacity);

    if header_len > 0 {
        write_headers_string(
            &mut dst,
            message.id.as_deref(),
            message.event.as_deref(),
            message.retry,
        );
    }

    encode_string_lines(&mut dst, "data: ", &message.data, first_line_ending_idx);

    dst
}

#[inline]
fn write_headers_string(
    dst: &mut String,
    id: Option<&str>,
    event: Option<&str>,
    retry: Option<Duration>,
) {
    if let Some(id) = id {
        dst.push_str("id: ");
        dst.push_str(id);
        dst.push('\n');
    }

    if let Some(event) = event {
        dst.push_str("event: ");
        dst.push_str(event);
        dst.push('\n');
    }

    if let Some(retry) = retry {
        write_retry_header_string(dst, retry);
    }
}

fn encode_message_bytes(message: Message, dst: &mut BytesMut) -> Result<(), EncodeError> {
    validate_message(&message)?;

    let header_len = message.id.as_ref().map_or(0, |id| id.len() + 5)
        + message.event.as_ref().map_or(0, |event| event.len() + 8)
        + message.retry.map_or(0, |_| RETRY_CAPACITY);

    let data = message.data.as_bytes();
    let base_capacity = header_len + data.len() + 8;

    let Some(first_line_ending_idx) = memchr::memchr2(b'\r', b'\n', data) else {
        dst.reserve(base_capacity);

        if header_len > 0 {
            write_headers_bytes_coalesced(
                dst,
                message.id.as_deref(),
                message.event.as_deref(),
                message.retry,
            );
            dst.extend_from_slice(b"\ndata: ");
        } else {
            dst.extend_from_slice(b"data: ");
        }

        dst.extend_from_slice(data);
        dst.extend_from_slice(b"\n\n");

        return Ok(());
    };

    encode_message_bytes_multiline(&message, first_line_ending_idx, dst);

    Ok(())
}

#[inline]
fn write_headers_into_slice(
    out: &mut [u8],
    id: Option<&str>,
    event: Option<&str>,
    retry_digits: Option<&str>,
) -> usize {
    let mut pos = 0;

    if let Some(id) = id {
        let bytes = id.as_bytes();
        out[pos..pos + 4].copy_from_slice(b"id: ");
        pos += 4;
        copy_bytes_fast(&mut out[pos..pos + bytes.len()], bytes);
        pos += bytes.len();
        out[pos] = b'\n';
        pos += 1;
    }

    if let Some(event) = event {
        let bytes = event.as_bytes();
        out[pos..pos + 7].copy_from_slice(b"event: ");
        pos += 7;
        copy_bytes_fast(&mut out[pos..pos + bytes.len()], bytes);
        pos += bytes.len();
        out[pos] = b'\n';
        pos += 1;
    }

    if let Some(digits) = retry_digits {
        let bytes = digits.as_bytes();
        out[pos..pos + 7].copy_from_slice(b"retry: ");
        pos += 7;
        copy_bytes_fast(&mut out[pos..pos + bytes.len()], bytes);
        pos += bytes.len();
        out[pos] = b'\n';
        pos += 1;
    }

    pos
}

#[inline(never)]
fn encode_message_bytes_multiline(
    message: &Message,
    first_line_ending_idx: usize,
    dst: &mut BytesMut,
) {
    let mut itoa_buf = itoa::Buffer::new();
    let retry_digits = message
        .retry
        .map(|retry| itoa_buf.format(retry.as_millis()));

    let header_len = message.id.as_ref().map_or(0, |id| id.len() + 5)
        + message.event.as_ref().map_or(0, |event| event.len() + 8)
        + retry_digits.map_or(0, |digits| digits.len() + 8);

    let data = message.data.as_bytes();
    let (extra, has_cr) = multiline_stats(&data[first_line_ending_idx..], 6);
    let total_len = header_len + data.len() + 8 + extra;
    let old_len = dst.len();

    dst.resize(old_len + total_len, 0);

    let out = &mut dst[old_len..];
    let pos = if header_len > 0 {
        write_headers_into_slice(
            out,
            message.id.as_deref(),
            message.event.as_deref(),
            retry_digits,
        )
    } else {
        0
    };

    write_byte_lines_into::<6>(
        &mut out[pos..],
        b"data: ",
        data,
        first_line_ending_idx,
        has_cr,
    );
}

/// Writes present message headers without a trailing LF so the caller can append the separator.
#[inline]
fn write_headers_bytes_coalesced(
    dst: &mut BytesMut,
    id: Option<&str>,
    event: Option<&str>,
    retry: Option<Duration>,
) {
    let mut wrote = false;

    if let Some(id) = id {
        dst.extend_from_slice(b"id: ");
        dst.extend_from_slice(id.as_bytes());
        wrote = true;
    }

    if let Some(event) = event {
        dst.extend_from_slice(if wrote { b"\nevent: " } else { b"event: " });
        dst.extend_from_slice(event.as_bytes());
        wrote = true;
    }

    if let Some(retry) = retry {
        write_retry_header_bytes(dst, retry, wrote);
    }
}

/// Prefixes each line, preserves empty lines, converts CRLF and CR to LF, and ends with a blank
/// line.
fn encode_string_lines(
    dst: &mut String,
    prefix: &str,
    mut text: &str,
    first_line_ending_idx: usize,
) {
    let mut idx = first_line_ending_idx;

    loop {
        dst.push_str(prefix);

        let line_ending = text.as_bytes()[idx];

        if line_ending == b'\n' {
            // Copy the line and its LF in one write.
            dst.push_str(&text[..=idx]);
            text = &text[idx + 1..];
        } else {
            dst.push_str(&text[..idx]);
            dst.push('\n');
            text = &text[idx + 1..];
            text = text.strip_prefix('\n').unwrap_or(text);
        }

        let Some(next) = memchr::memchr2(b'\r', b'\n', text.as_bytes()) else {
            break;
        };

        idx = next;
    }

    dst.push_str(prefix);
    dst.push_str(text);
    dst.push_str("\n\n");
}

/// Copies `src` into `dst` (which must have the same length), using inline overlapping register
/// copies for short slices to avoid `memcpy` call overhead.
#[inline]
fn copy_bytes_fast(dst: &mut [u8], src: &[u8]) {
    let len = src.len();

    if len <= 16 {
        if len >= 8 {
            dst[..8].copy_from_slice(&src[..8]);
            dst[len - 8..len].copy_from_slice(&src[len - 8..len]);
        } else if len >= 4 {
            dst[..4].copy_from_slice(&src[..4]);
            dst[len - 4..len].copy_from_slice(&src[len - 4..len]);
        } else if len > 0 {
            dst[0] = src[0];
            dst[len / 2] = src[len / 2];
            dst[len - 1] = src[len - 1];
        }
    } else if len <= 32 {
        dst[..16].copy_from_slice(&src[..16]);
        dst[len - 16..len].copy_from_slice(&src[len - 16..len]);
    } else {
        dst.copy_from_slice(src);
    }
}

/// Prefixes each line of a multiline byte slice, preserves empty lines, converts CRLF/CR to LF,
/// and appends the trailing blank line.
fn write_byte_lines_into<const P: usize>(
    out: &mut [u8],
    prefix: &[u8; P],
    bytes: &[u8],
    first_line_ending_idx: usize,
    has_cr: bool,
) {
    let mut start = 0;
    let mut idx = first_line_ending_idx;
    let mut pos = 0;

    if !has_cr {
        loop {
            let line = &bytes[start..=idx];

            out[pos..pos + P].copy_from_slice(prefix);
            pos += P;
            copy_bytes_fast(&mut out[pos..pos + line.len()], line);
            pos += line.len();

            start = idx + 1;

            let Some(next) = memchr::memchr(b'\n', &bytes[start..]) else {
                break;
            };

            idx = start + next;
        }
    } else {
        loop {
            let line = &bytes[start..idx];

            out[pos..pos + P].copy_from_slice(prefix);
            pos += P;
            copy_bytes_fast(&mut out[pos..pos + line.len()], line);
            pos += line.len();
            out[pos] = b'\n';
            pos += 1;

            let is_crlf = bytes[idx] == b'\r' && bytes.get(idx + 1) == Some(&b'\n');
            start = idx + 1 + usize::from(is_crlf);

            let Some(next) = memchr::memchr2(b'\r', b'\n', &bytes[start..]) else {
                break;
            };

            idx = start + next;
        }
    }

    let tail = &bytes[start..];
    out[pos..pos + P].copy_from_slice(prefix);
    pos += P;
    copy_bytes_fast(&mut out[pos..pos + tail.len()], tail);
    pos += tail.len();
    out[pos..pos + 2].copy_from_slice(b"\n\n");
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
    fn encodes_crlf_boundary_cases() {
        for cr_pos in [0, 6, 7, 8, 15, 16, 127, 128, 255, 256, 263] {
            let mut data = "a".repeat(cr_pos);
            data.push_str("\r\n\x0b");
            data.push_str(&"b\r\n".repeat(12));
            data.push('\r');

            let expected_data = data.replace("\r\n", "\n").replace('\r', "\n");
            let expected = format!(
                "{}\n",
                expected_data
                    .split('\n')
                    .map(|line| format!("data: {line}\n"))
                    .collect::<String>()
            );

            let event = Event::Message(Message::data(data.clone()));

            assert_eq!(
                event.clone().into_bytestring().unwrap(),
                expected,
                "cr_pos={cr_pos}",
            );

            let mut dst = BytesMut::new();
            event.encode_into(&mut dst).unwrap();
            assert_eq!(dst.as_ref(), expected.as_bytes(), "cr_pos={cr_pos}");

            let expected_comment = expected.replace("data: ", ": ");
            let comment = Event::Comment(data.into());

            assert_eq!(
                comment.clone().into_bytestring().unwrap(),
                expected_comment,
                "comment cr_pos={cr_pos}",
            );

            let mut dst = BytesMut::new();
            comment.encode_into(&mut dst).unwrap();
            assert_eq!(
                dst.as_ref(),
                expected_comment.as_bytes(),
                "comment cr_pos={cr_pos}",
            );
        }
    }

    #[test]
    fn encodes_bare_cr_only_multiline_data() {
        let bare_cr = "line1\rline2\r".repeat(16);
        let expected = format!("{}data: \n\n", "data: line1\ndata: line2\n".repeat(16));
        let event = Event::Message(Message::data(bare_cr));

        assert_eq!(event.clone().into_bytestring().unwrap(), expected);

        let mut dst = BytesMut::new();
        event.encode_into(&mut dst).unwrap();
        assert_eq!(dst.as_ref(), expected.as_bytes());
    }
}
