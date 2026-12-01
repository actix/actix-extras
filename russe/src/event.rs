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
        match self {
            Event::Message(message) => encode_message_bytestring(message),
            Event::Comment(comment) => Ok(encode_comment_bytestring(&comment)),
            Event::Retry(retry) => Ok(encode_retry_string(retry).into()),
        }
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

const SWAR_LO: u64 = 0x0101_0101_0101_0101;
const SWAR_7F: u64 = 0x7F7F_7F7F_7F7F_7F7F;
const SWAR_HI: u64 = 0x8080_8080_8080_8080;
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

/// Counts extra bytes added by line prefixes and CRLF shortening, total line breaks, and whether
/// any CR is present.
fn multiline_stats(rest: &[u8], prefix_len: usize) -> (usize, usize, bool) {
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
        return (lf_count * prefix_len, lf_count, false);
    }

    let crlf_count = if lf_count > 0 {
        count_crlf_swar(rest)
    } else {
        0
    };
    let line_breaks = lf_count + cr_count - crlf_count;

    (line_breaks * prefix_len - crlf_count, line_breaks, true)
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

fn encode_retry_string(retry: Duration) -> String {
    let mut itoa_buf = itoa::Buffer::new();
    let digits = format_retry_millis(&mut itoa_buf, retry);
    let mut dst = String::with_capacity(9 + digits.len());

    dst.push_str("retry: ");
    dst.push_str(digits);
    dst.push_str("\n\n");

    dst
}

fn encode_retry_bytes(retry: Duration, dst: &mut BytesMut) {
    let mut itoa_buf = itoa::Buffer::new();
    let digits = format_retry_millis(&mut itoa_buf, retry);
    let mut buf = [0u8; 32];

    buf[..7].copy_from_slice(b"retry: ");

    let end = 7 + digits.len();
    buf[7..end].copy_from_slice(digits.as_bytes());
    buf[end] = b'\n';
    buf[end + 1] = b'\n';

    dst.extend_from_slice(&buf[..end + 2]);
}

fn encode_comment_bytestring(comment: &str) -> ByteString {
    let Some(first) = memchr::memchr2(b'\r', b'\n', comment.as_bytes()) else {
        let mut dst = String::with_capacity(comment.len() + 4);

        dst.push_str(": ");
        dst.push_str(comment);
        dst.push_str("\n\n");

        return dst.into();
    };

    encode_comment_bytestring_multiline(comment, first)
}

#[inline(never)]
fn encode_comment_bytestring_multiline(comment: &str, first: usize) -> ByteString {
    let bytes = comment.as_bytes();
    let (extra, line_breaks, has_cr) = multiline_stats(&bytes[first..], 2);
    let total_len = bytes.len() + 4 + extra;

    if line_breaks >= 8 && bytes.len() <= line_breaks.saturating_mul(128) {
        let mut out = vec![0u8; total_len];

        write_byte_lines_into::<2>(&mut out, b": ", bytes, first, has_cr);

        return ByteString::try_from(out)
            .expect("encoded comment from valid UTF-8 must be valid UTF-8");
    }

    let mut dst = String::with_capacity(total_len);

    write_string_lines(&mut dst, ": ", comment, first, has_cr);

    dst.into()
}

fn encode_comment_bytes(comment: &[u8], dst: &mut BytesMut) {
    let Some(first) = memchr::memchr2(b'\r', b'\n', comment) else {
        dst.reserve(comment.len() + 4);
        dst.extend_from_slice(b": ");
        dst.extend_from_slice(comment);
        dst.extend_from_slice(b"\n\n");

        return;
    };

    encode_comment_bytes_multiline(comment, first, dst);
}

#[inline(never)]
fn encode_comment_bytes_multiline(comment: &[u8], first: usize, dst: &mut BytesMut) {
    let (extra, _, has_cr) = multiline_stats(&comment[first..], 2);
    let total_len = comment.len() + 4 + extra;
    let old_len = dst.len();

    dst.resize(old_len + total_len, 0);
    write_byte_lines_into::<2>(&mut dst[old_len..], b": ", comment, first, has_cr);
}

fn encode_message_bytestring(message: Message) -> Result<ByteString, EncodeError> {
    validate_message(&message)?;

    let mut itoa_buf = itoa::Buffer::new();
    let retry_digits = message
        .retry
        .map(|retry| format_retry_millis(&mut itoa_buf, retry));

    let header_len = message.id.as_ref().map_or(0, |id| id.len() + 5)
        + message.event.as_ref().map_or(0, |event| event.len() + 8)
        + retry_digits.map_or(0, |digits| digits.len() + 8);

    let Some(first) = memchr::memchr2(b'\r', b'\n', message.data.as_bytes()) else {
        let mut dst = String::with_capacity(header_len + message.data.len() + 8);

        if header_len > 0 {
            write_headers_string(
                &mut dst,
                message.id.as_deref(),
                message.event.as_deref(),
                retry_digits,
            );
        }

        dst.push_str("data: ");
        dst.push_str(&message.data);
        dst.push_str("\n\n");

        return Ok(dst.into());
    };

    Ok(encode_message_bytestring_multiline(
        &message,
        retry_digits,
        header_len,
        first,
    ))
}

#[inline(never)]
fn encode_message_bytestring_multiline(
    message: &Message,
    retry_digits: Option<&str>,
    header_len: usize,
    first: usize,
) -> ByteString {
    let data = message.data.as_bytes();
    let (extra, line_breaks, has_cr) = multiline_stats(&data[first..], 6);
    let total_len = header_len + data.len() + 8 + extra;

    if line_breaks >= 8 && data.len() <= line_breaks.saturating_mul(128) {
        let mut out = vec![0u8; total_len];
        let pos = if header_len > 0 {
            write_headers_into_slice(
                &mut out,
                message.id.as_deref(),
                message.event.as_deref(),
                retry_digits,
            )
        } else {
            0
        };

        write_byte_lines_into::<6>(&mut out[pos..], b"data: ", data, first, has_cr);

        return ByteString::try_from(out)
            .expect("encoded message from valid UTF-8 must be valid UTF-8");
    }

    let mut dst = String::with_capacity(total_len);

    if header_len > 0 {
        write_headers_string(
            &mut dst,
            message.id.as_deref(),
            message.event.as_deref(),
            retry_digits,
        );
    }

    write_string_lines(&mut dst, "data: ", &message.data, first, has_cr);

    dst.into()
}

#[inline]
fn write_headers_string(
    dst: &mut String,
    id: Option<&str>,
    event: Option<&str>,
    retry_digits: Option<&str>,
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

    if let Some(digits) = retry_digits {
        dst.push_str("retry: ");
        dst.push_str(digits);
        dst.push('\n');
    }
}

fn encode_message_bytes(message: Message, dst: &mut BytesMut) -> Result<(), EncodeError> {
    validate_message(&message)?;

    let mut itoa_buf = itoa::Buffer::new();
    let retry_digits = message
        .retry
        .map(|retry| format_retry_millis(&mut itoa_buf, retry));

    let header_len = message.id.as_ref().map_or(0, |id| id.len() + 5)
        + message.event.as_ref().map_or(0, |event| event.len() + 8)
        + retry_digits.map_or(0, |digits| digits.len() + 8);

    let data = message.data.as_bytes();

    let Some(first) = memchr::memchr2(b'\r', b'\n', data) else {
        dst.reserve(header_len + data.len() + 8);

        if header_len > 0 {
            write_headers_bytes_coalesced(
                dst,
                message.id.as_deref(),
                message.event.as_deref(),
                retry_digits,
            );
            dst.extend_from_slice(b"\ndata: ");
        } else {
            dst.extend_from_slice(b"data: ");
        }

        dst.extend_from_slice(data);
        dst.extend_from_slice(b"\n\n");

        return Ok(());
    };

    encode_message_bytes_multiline(&message, retry_digits, header_len, first, dst);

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

/// Writes present message headers without a trailing LF so the caller can append the separator.
fn write_headers_bytes_coalesced(
    dst: &mut BytesMut,
    id: Option<&str>,
    event: Option<&str>,
    retry_digits: Option<&str>,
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

    if let Some(digits) = retry_digits {
        dst.extend_from_slice(if wrote { b"\nretry: " } else { b"retry: " });
        dst.extend_from_slice(digits.as_bytes());
    }
}

#[inline(never)]
fn encode_message_bytes_multiline(
    message: &Message,
    retry_digits: Option<&str>,
    header_len: usize,
    first: usize,
    dst: &mut BytesMut,
) {
    let data = message.data.as_bytes();
    let (extra, _, has_cr) = multiline_stats(&data[first..], 6);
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

    write_byte_lines_into::<6>(&mut out[pos..], b"data: ", data, first, has_cr);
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

/// Prefixes each line of a multiline string, preserves empty lines, converts CRLF/CR to LF, and
/// appends the trailing blank line.
#[inline]
fn write_string_lines(
    dst: &mut String,
    prefix: &str,
    mut text: &str,
    mut idx: usize,
    has_cr: bool,
) {
    if !has_cr {
        loop {
            let (line, rest) = text.split_at(idx + 1);
            dst.push_str(prefix);
            dst.push_str(line);
            text = rest;

            let Some(next) = memchr::memchr(b'\n', text.as_bytes()) else {
                break;
            };

            idx = next;
        }
    } else {
        loop {
            dst.push_str(prefix);

            let line_ending = text.as_bytes()[idx];

            if line_ending == b'\n' {
                let (line, rest) = text.split_at(idx + 1);
                dst.push_str(line);
                text = rest;
            } else {
                let (line, rest) = text.split_at(idx);
                dst.push_str(line);
                dst.push('\n');
                text = if rest.as_bytes().get(1) == Some(&b'\n') {
                    &rest[2..]
                } else {
                    &rest[1..]
                };
            }

            let Some(next) = memchr::memchr2(b'\r', b'\n', text.as_bytes()) else {
                break;
            };

            idx = next;
        }
    }

    dst.push_str(prefix);
    dst.push_str(text);
    dst.push_str("\n\n");
}

/// Finds the first `b'\r'` or `b'\n'` in `bytes`, checking up to 16 bytes inline with SWAR
/// before falling back to `memchr2`.
#[inline]
fn find_eol_fast(bytes: &[u8]) -> Option<usize> {
    if bytes.len() >= 8 {
        let w = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let x_lf = w ^ SWAR_LF;
        let x_cr = w ^ SWAR_CR;
        let hits =
            ((x_lf.wrapping_sub(SWAR_LO) & !x_lf) | (x_cr.wrapping_sub(SWAR_LO) & !x_cr)) & SWAR_HI;

        if hits != 0 {
            return Some((hits.trailing_zeros() >> 3) as usize);
        }

        if bytes.len() >= 16 {
            let w = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
            let x_lf = w ^ SWAR_LF;
            let x_cr = w ^ SWAR_CR;
            let hits = ((x_lf.wrapping_sub(SWAR_LO) & !x_lf)
                | (x_cr.wrapping_sub(SWAR_LO) & !x_cr))
                & SWAR_HI;

            if hits != 0 {
                return Some(8 + (hits.trailing_zeros() >> 3) as usize);
            }

            return memchr::memchr2(b'\r', b'\n', &bytes[16..]).map(|idx| 16 + idx);
        }

        return bytes[8..]
            .iter()
            .position(|&byte| byte == b'\r' || byte == b'\n')
            .map(|idx| 8 + idx);
    }

    bytes
        .iter()
        .position(|&byte| byte == b'\r' || byte == b'\n')
}

/// Prefixes each line of a multiline byte slice, preserves empty lines, converts CRLF/CR to LF,
/// and appends the trailing blank line.
#[inline]
fn write_byte_lines_into<const P: usize>(
    out: &mut [u8],
    prefix: &[u8; P],
    bytes: &[u8],
    first: usize,
    has_cr: bool,
) {
    if !has_cr {
        write_byte_lines_lf(out, prefix, bytes, first);
    } else {
        write_byte_lines_cr(out, prefix, bytes, first);
    }
}

#[inline]
fn write_byte_lines_lf<const P: usize>(
    out: &mut [u8],
    prefix: &[u8; P],
    bytes: &[u8],
    first: usize,
) {
    let mut start = 0;
    let mut idx = first;
    let mut pos = 0;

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

    let tail = &bytes[start..];
    out[pos..pos + P].copy_from_slice(prefix);
    pos += P;
    copy_bytes_fast(&mut out[pos..pos + tail.len()], tail);
    pos += tail.len();
    out[pos..pos + 2].copy_from_slice(b"\n\n");
}

#[inline(never)]
fn write_byte_lines_cr<const P: usize>(
    out: &mut [u8],
    prefix: &[u8; P],
    bytes: &[u8],
    first: usize,
) {
    let mut start = 0;
    let mut idx = first;
    let mut pos = 0;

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

        let Some(next) = find_eol_fast(&bytes[start..]) else {
            break;
        };

        idx = start + next;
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

    #[test]
    fn encodes_crlf_and_swar_boundary_cases() {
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
