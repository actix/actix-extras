use std::time::Duration;

use bytes::BytesMut;
use bytestring::ByteString;
use fearless_simd::{Level, Simd, dispatch, prelude::*, u8x16, u8x64};

use crate::{EncodeError, Message};

/// An SSE event, either a message or a comment.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Message event.
    ///
    /// Messages typically contain the data field but are allowed to be metadata-only. Metadata
    /// fields, since they are single-line fields, override ones which arrived earlier.
    ///
    /// Sample message events on the wire:
    ///
    /// ```plain
    /// data: {"hello": "world"}
    ///
    /// id: 123
    /// event: update-dom
    /// data: <div>Hello, World!</div>
    ///
    /// id: b17a9a6f-f347-48ea-a4ae-4d42ca53bba3
    /// retry: 8000
    /// ```
    Message(Message),

    /// Comment event.
    ///
    /// Sample comment events on the wire:
    ///
    /// ```plain
    /// : keep-alive
    ///
    /// : This is a
    /// : multi-line comment.
    /// ```
    Comment(ByteString),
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
    #[inline]
    pub fn into_bytestring(self) -> Result<ByteString, EncodeError> {
        let encoded = match self {
            Event::Message(message) => encode_message_string(message)?,
            Event::Comment(comment) => encode_comment_string(&comment),
        };

        Ok(encoded.into())
    }

    #[inline]
    pub(crate) fn encode_into(self, dst: &mut BytesMut) -> Result<(), EncodeError> {
        match self {
            Event::Message(message) => encode_message_bytes(message, dst)?,
            Event::Comment(comment) => encode_comment_bytes(comment.as_bytes(), dst),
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

/// Counts the bytes needed for line prefixes and reports whether any line ends with CR or CRLF.
fn multiline_stats(rest: &[u8], prefix_len: usize) -> (usize, bool) {
    dispatch!(Level::new(), simd => multiline_stats_simd(simd, rest, prefix_len))
}

#[inline(always)]
fn multiline_stats_simd<S: Simd>(simd: S, rest: &[u8], prefix_len: usize) -> (usize, bool) {
    let (lf_count, cr_count) = count_lf_cr_simd(simd, rest);

    if cr_count == 0 {
        return (lf_count * prefix_len, false);
    }

    let crlf_count = if lf_count > 0 {
        count_crlf_simd(simd, rest)
    } else {
        0
    };

    let line_breaks = lf_count + cr_count - crlf_count;

    (line_breaks * prefix_len, true)
}

#[inline(always)]
fn count_lf_cr_simd<S: Simd>(simd: S, rest: &[u8]) -> (usize, usize) {
    let lf_needle = u8x64::splat(simd, b'\n');
    let cr_needle = u8x64::splat(simd, b'\r');

    let mut lf_count = 0usize;
    let mut cr_count = 0usize;

    let (chunks, remainder) = rest.as_chunks::<64>();

    // Accumulate at most 255 chunks per lane so each u8 lane stays within 0..=255.
    for block in chunks.chunks(255) {
        let mut lf_acc = u8x64::splat(simd, 0);
        let mut cr_acc = u8x64::splat(simd, 0);

        for chunk in block {
            let v = u8x64::from_slice(simd, chunk);

            // True mask lanes hold -1 (0xFF), so wrapping subtraction increments each hit by 1.
            lf_acc -= v.simd_eq(lf_needle).to_vector().cast_unsigned();
            cr_acc -= v.simd_eq(cr_needle).to_vector().cast_unsigned();
        }

        lf_count += usize::from(lf_acc.pairwise_widening_add().reduce_sum());
        cr_count += usize::from(cr_acc.pairwise_widening_add().reduce_sum());
    }

    let (tail_chunks, tail_rem) = remainder.as_chunks::<16>();

    if !tail_chunks.is_empty() {
        let lf_n = u8x16::splat(simd, b'\n');
        let cr_n = u8x16::splat(simd, b'\r');
        let mut lf_acc = u8x16::splat(simd, 0);
        let mut cr_acc = u8x16::splat(simd, 0);

        for chunk in tail_chunks {
            let v = u8x16::from_slice(simd, chunk);

            lf_acc -= v.simd_eq(lf_n).to_vector().cast_unsigned();
            cr_acc -= v.simd_eq(cr_n).to_vector().cast_unsigned();
        }

        lf_count += usize::from(lf_acc.pairwise_widening_add().reduce_sum());
        cr_count += usize::from(cr_acc.pairwise_widening_add().reduce_sum());
    }

    for &byte in tail_rem {
        lf_count += usize::from(byte == b'\n');
        cr_count += usize::from(byte == b'\r');
    }

    (lf_count, cr_count)
}

#[inline(always)]
fn count_crlf_simd<S: Simd>(simd: S, rest: &[u8]) -> usize {
    if rest.len() < 2 {
        return 0;
    }

    let lf_needle = u8x64::splat(simd, b'\n');
    let cr_needle = u8x64::splat(simd, b'\r');

    let (a_chunks, a_rem) = rest[..rest.len() - 1].as_chunks::<64>();
    let (b_chunks, b_rem) = rest[1..].as_chunks::<64>();

    let mut crlf_count = 0usize;

    for (a_block, b_block) in a_chunks.chunks(255).zip(b_chunks.chunks(255)) {
        let mut crlf_acc = u8x64::splat(simd, 0);

        for (ac, bc) in a_block.iter().zip(b_block) {
            let cur = u8x64::from_slice(simd, ac);
            let next = u8x64::from_slice(simd, bc);
            let crlf = cur.simd_eq(cr_needle) & next.simd_eq(lf_needle);

            crlf_acc -= crlf.to_vector().cast_unsigned();
        }

        crlf_count += usize::from(crlf_acc.pairwise_widening_add().reduce_sum());
    }

    let (ta_chunks, ta_rem) = a_rem.as_chunks::<16>();
    let (tb_chunks, tb_rem) = b_rem.as_chunks::<16>();

    if !ta_chunks.is_empty() {
        let lf_n = u8x16::splat(simd, b'\n');
        let cr_n = u8x16::splat(simd, b'\r');
        let mut crlf_acc = u8x16::splat(simd, 0);

        for (ac, bc) in ta_chunks.iter().zip(tb_chunks) {
            let cur = u8x16::from_slice(simd, ac);
            let next = u8x16::from_slice(simd, bc);
            let crlf = cur.simd_eq(cr_n) & next.simd_eq(lf_n);

            crlf_acc -= crlf.to_vector().cast_unsigned();
        }

        crlf_count += usize::from(crlf_acc.pairwise_widening_add().reduce_sum());
    }

    for (&a, &b) in ta_rem.iter().zip(tb_rem) {
        crlf_count += usize::from(a == b'\r' && b == b'\n');
    }

    crlf_count
}

// Start with 16 bytes for common retry values; larger values can grow the buffer.
const RETRY_CAPACITY: usize = 16;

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
    let first_end = line_ending_end(comment.as_bytes(), first_line_ending_idx);
    let capacity = multiline_string_capacity(comment.len() + 4, comment.len(), first_end, 2);
    let mut dst = String::with_capacity(capacity);

    encode_string_lines::<false>(&mut dst, comment, first_end);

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

#[cold]
#[inline(never)]
fn encode_message_string_no_data(message: &Message, header_len: usize) -> String {
    if message.id.is_none() && message.event.is_none() {
        let Some(retry) = message.retry else {
            return String::from("\n\n");
        };

        let mut buffer = itoa::Buffer::new();
        let digits = buffer.format(retry.as_millis());
        let mut dst = String::with_capacity(9 + digits.len());
        dst.push_str("retry: ");
        dst.push_str(digits);
        dst.push_str("\n\n");
        return dst;
    }

    let mut dst = String::with_capacity(header_len + 1);

    write_headers_string(
        &mut dst,
        message.id.as_deref(),
        message.event.as_deref(),
        message.retry,
    );
    dst.push('\n');

    dst
}

fn encode_message_string(message: Message) -> Result<String, EncodeError> {
    validate_message(&message)?;

    let header_len = message.id.as_ref().map_or(0, |id| id.len() + 5)
        + message.event.as_ref().map_or(0, |event| event.len() + 8)
        + message.retry.map_or(0, |_| RETRY_CAPACITY);

    let Some(data) = message.data.as_deref() else {
        return Ok(encode_message_string_no_data(&message, header_len));
    };
    let base_capacity = header_len + data.len() + 8;

    let Some(first_line_ending_idx) = memchr::memchr2(b'\r', b'\n', data.as_bytes()) else {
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
        dst.push_str(data);
        dst.push_str("\n\n");

        return Ok(dst);
    };

    Ok(encode_message_string_multiline(
        &message,
        data,
        header_len,
        base_capacity,
        first_line_ending_idx,
    ))
}

#[inline(never)]
fn encode_message_string_multiline(
    message: &Message,
    data: &str,
    header_len: usize,
    base_capacity: usize,
    first_line_ending_idx: usize,
) -> String {
    let first_end = line_ending_end(data.as_bytes(), first_line_ending_idx);
    let capacity = multiline_string_capacity(base_capacity, data.len(), first_end, 6);

    let mut dst = String::with_capacity(capacity);

    if header_len > 0 {
        write_headers_string(
            &mut dst,
            message.id.as_deref(),
            message.event.as_deref(),
            message.retry,
        );
    }

    encode_string_lines::<true>(&mut dst, data, first_end);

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

#[cold]
#[inline(never)]
fn encode_message_bytes_no_data(message: &Message, header_len: usize, dst: &mut BytesMut) {
    if message.id.is_none() && message.event.is_none() {
        if let Some(retry) = message.retry {
            let mut buffer = itoa::Buffer::new();
            let digits = buffer.format(retry.as_millis());
            dst.reserve(9 + digits.len());
            dst.extend_from_slice(b"retry: ");
            dst.extend_from_slice(digits.as_bytes());
        }
        dst.extend_from_slice(b"\n\n");
        return;
    }

    dst.reserve(header_len + 2);
    write_headers_bytes_coalesced(
        dst,
        message.id.as_deref(),
        message.event.as_deref(),
        message.retry,
    );
    dst.extend_from_slice(b"\n\n");
}

fn encode_message_bytes(message: Message, dst: &mut BytesMut) -> Result<(), EncodeError> {
    validate_message(&message)?;

    let header_len = message.id.as_ref().map_or(0, |id| id.len() + 5)
        + message.event.as_ref().map_or(0, |event| event.len() + 8)
        + message.retry.map_or(0, |_| RETRY_CAPACITY);

    let Some(data) = message.data.as_deref() else {
        encode_message_bytes_no_data(&message, header_len, dst);
        return Ok(());
    };
    let data = data.as_bytes();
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

    encode_message_bytes_multiline(&message, data, first_line_ending_idx, dst);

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
    data: &[u8],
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
#[inline(always)]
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

/// Estimates the output capacity for a multiline string field without scanning the full input.
fn multiline_string_capacity(
    base_capacity: usize,
    text_len: usize,
    first_end: usize,
    prefix_len: usize,
) -> usize {
    let stride = first_end.max(4);
    let estimated_lines = (text_len / stride).max(1);
    let estimated_extra = estimated_lines
        .saturating_mul(prefix_len)
        .min(text_len.saturating_mul(2));

    base_capacity.saturating_add(estimated_extra)
}

#[inline(always)]
fn push_string_prefix<const IS_DATA: bool>(dst: &mut String) {
    if IS_DATA {
        dst.push_str("data: ");
    } else {
        dst.push_str(": ");
    }
}

/// Prefixes each line, copies its original ending, and appends a blank line.
fn encode_string_lines<const IS_DATA: bool>(dst: &mut String, text: &str, first_end: usize) {
    push_string_prefix::<IS_DATA>(dst);
    dst.push_str(&text[..first_end]);

    let rest = &text[first_end..];

    if rest.len() >= 64 {
        dispatch!(Level::new(), simd => write_string_lines_simd::<_, IS_DATA>(simd, dst, rest));
    } else {
        write_string_lines_scalar::<IS_DATA>(dst, rest);
    }
}

#[inline]
fn write_string_lines_scalar<const IS_DATA: bool>(dst: &mut String, mut rest: &str) {
    while let Some(idx) = memchr::memchr2(b'\r', b'\n', rest.as_bytes()) {
        let end = line_ending_end(rest.as_bytes(), idx);

        push_string_prefix::<IS_DATA>(dst);
        dst.push_str(&rest[..end]);
        rest = &rest[end..];
    }

    push_string_prefix::<IS_DATA>(dst);
    dst.push_str(rest);
    dst.push_str("\n\n");
}

#[inline(always)]
fn write_string_lines_simd<S: Simd, const IS_DATA: bool>(simd: S, dst: &mut String, rest: &str) {
    let bytes = rest.as_bytes();
    let lf_needle = u8x64::splat(simd, b'\n');
    let cr_needle = u8x64::splat(simd, b'\r');

    let mut span_start = 0usize;
    let mut offset = 0usize;
    let (chunks, _) = bytes.as_chunks::<64>();

    for chunk in chunks {
        let v = u8x64::from_slice(simd, chunk);
        let either = v.simd_eq(lf_needle) | v.simd_eq(cr_needle);

        if either.any_true() {
            let mut mask = either.to_bitmask();

            // Skip a leading LF already consumed as part of a CRLF at the end of the previous
            // 64-byte chunk.
            mask &= !u64::from(span_start > offset);

            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                mask &= mask - 1;

                let idx = offset + bit;
                let mut end = idx + 1;

                if chunk[bit] == b'\r' && bytes.get(end) == Some(&b'\n') {
                    end += 1;

                    if bit < 63 {
                        mask &= !(1u64 << (bit + 1));
                    }
                }

                push_string_prefix::<IS_DATA>(dst);
                dst.push_str(&rest[span_start..end]);
                span_start = end;
            }
        }

        offset += 64;
    }

    let mut scan_from = offset.max(span_start);

    while let Some(rel) = memchr::memchr2(b'\r', b'\n', &bytes[scan_from..]) {
        let end = line_ending_end(bytes, scan_from + rel);

        push_string_prefix::<IS_DATA>(dst);
        dst.push_str(&rest[span_start..end]);
        span_start = end;
        scan_from = end;
    }

    push_string_prefix::<IS_DATA>(dst);
    dst.push_str(&rest[span_start..]);
    dst.push_str("\n\n");
}

/// Returns the offset after the line ending that starts at `idx`.
#[inline]
fn line_ending_end(bytes: &[u8], idx: usize) -> usize {
    let next = idx + 1;
    next + usize::from(bytes[idx] == b'\r' && bytes.get(next) == Some(&b'\n'))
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

/// Prefixes each line, copies its original ending, and appends a blank line.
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
            let end = line_ending_end(bytes, idx);
            let line = &bytes[start..end];

            out[pos..pos + P].copy_from_slice(prefix);
            pos += P;
            copy_bytes_fast(&mut out[pos..pos + line.len()], line);
            pos += line.len();

            start = end;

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
                    data: Some("café\r\n世界".into()),
                    event: Some("update".into()),
                    id: Some("42".into()),
                    retry: None,
                }),
                "id: 42\nevent: update\ndata: café\r\ndata: 世界\n\n",
            ),
            (Event::Comment("keep-alive".into()), ": keep-alive\n\n"),
            (
                Event::Message(Message {
                    retry: Some(Duration::from_millis(1500)),
                    ..Message::default()
                }),
                "retry: 1500\n\n",
            ),
        ];

        for (event, expected) in cases {
            assert_eq!(event.into_bytestring().unwrap(), expected);
        }
    }

    #[test]
    fn preserves_empty_lines_and_utf8_with_each_line_ending() {
        for (text, expected) in [
            ("", "data: \n\n"),
            ("\r\n", "data: \r\ndata: \n\n"),
            ("\r\r\n\n", "data: \rdata: \r\ndata: \ndata: \n\n"),
            (
                "é\r\n世界\r🦀\n",
                "data: é\r\ndata: 世界\rdata: 🦀\ndata: \n\n",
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
    fn encodes_maximum_retry_with_and_without_data() {
        for (event, expected) in [
            (
                Event::Message(Message {
                    retry: Some(Duration::MAX),
                    ..Message::default()
                }),
                "retry: 18446744073709551615999\n\n",
            ),
            (
                Event::Message(Message {
                    retry: Some(Duration::MAX),
                    ..Message::data("")
                }),
                "retry: 18446744073709551615999\ndata: \n\n",
            ),
        ] {
            assert_eq!(event.into_bytestring().unwrap(), expected);
        }
    }

    #[test]
    fn encodes_retries_across_the_initial_capacity() {
        for millis in [9_999_999, 10_000_000] {
            let retry = Duration::from_millis(millis);

            assert_eq!(
                Event::Message(Message {
                    retry: Some(retry),
                    ..Message::default()
                })
                .into_bytestring()
                .unwrap(),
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
        let expected = format!("{}data: {long_line}\r\ndata: \n\n", "data: \n".repeat(128),);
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
                data: Some("hello".into()),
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
                data: Some("hello".into()),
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
                data: Some("hello".into()),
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
        for cr_pos in [
            0, 6, 7, 8, 15, 16, 31, 32, 62, 63, 64, 65, 127, 128, 255, 256, 263, 16_319, 16_320,
        ] {
            let mut data = "a".repeat(cr_pos);
            data.push_str("\r\n\x0b");
            data.push_str(&"b\r\n".repeat(12));
            data.push('\r');

            let expected = format!(
                "data: {}\r\ndata: \x0bb\r\n{}data: \rdata: \n\n",
                "a".repeat(cr_pos),
                "data: b\r\n".repeat(11),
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
    fn multiline_stats_matches_scalar_across_boundaries() {
        fn scalar_stats(rest: &[u8], prefix_len: usize) -> (usize, bool) {
            let mut lf = 0usize;
            let mut cr = 0usize;
            let mut crlf = 0usize;
            let mut prev_cr = false;

            for &byte in rest {
                lf += usize::from(byte == b'\n');
                cr += usize::from(byte == b'\r');
                crlf += usize::from(prev_cr && byte == b'\n');
                prev_cr = byte == b'\r';
            }

            if cr == 0 {
                (lf * prefix_len, false)
            } else {
                let line_breaks = lf + cr - crlf;
                (line_breaks * prefix_len, true)
            }
        }

        let cases = [
            Vec::new(),
            b"\n".to_vec(),
            b"\r".to_vec(),
            b"\r\n".to_vec(),
            b"\n\r".to_vec(),
            vec![b'\n'; 20_000],
            vec![b'\r'; 20_000],
            b"\r\n".repeat(10_000),
        ];

        for case in &cases {
            for prefix_len in [2usize, 6usize] {
                let expected = scalar_stats(case, prefix_len);

                assert_eq!(multiline_stats(case, prefix_len), expected);
                assert_eq!(
                    dispatch!(Level::baseline(), simd => multiline_stats_simd(simd, case, prefix_len)),
                    expected,
                );
            }
        }
    }

    #[test]
    fn encodes_bare_cr_only_multiline_data() {
        let bare_cr = "line1\rline2\r".repeat(16);
        let expected = format!("{}data: \n\n", "data: line1\rdata: line2\r".repeat(16));
        let event = Event::Message(Message::data(bare_cr));

        assert_eq!(event.clone().into_bytestring().unwrap(), expected);

        let mut dst = BytesMut::new();
        event.encode_into(&mut dst).unwrap();
        assert_eq!(dst.as_ref(), expected.as_bytes());
    }

    #[test]
    fn write_string_lines_simd_matches_scalar_across_boundaries() {
        let cases = [
            // Cross-chunk CRLF at byte 63/64 followed by a single remainder byte.
            format!("{}\r\n", "a".repeat(63)),
            // Cross-chunk CRLF at byte 63/64 followed by another chunk and trailing text.
            format!("{}\r\n{}b\r\nc", "a".repeat(63), "x".repeat(70)),
            // Bare CR at byte 63 followed by non-LF and another CR at byte 64.
            format!("{}\r\r\n{}", "a".repeat(63), "y".repeat(64)),
            // Consecutive CR/LF combinations spanning the 64-byte boundary.
            format!("{}\r\r\n\n\r\n\r", "é".repeat(31)),
            // Break-free middle chunks between line breaks.
            format!(
                "first\n{}\ncafé\r\n世界\r{}",
                "z".repeat(200),
                "w".repeat(65)
            ),
            // All-newline and all-CR payloads.
            "\n".repeat(130),
            "\r".repeat(130),
            "\r\n".repeat(66),
        ];

        for case in &cases {
            let mut expected_data = String::new();
            write_string_lines_scalar::<true>(&mut expected_data, case);

            let mut native_data = String::new();
            dispatch!(Level::new(), simd => write_string_lines_simd::<_, true>(simd, &mut native_data, case));
            assert_eq!(native_data, expected_data, "native data case: {case:?}");

            let mut baseline_data = String::new();
            dispatch!(Level::baseline(), simd => write_string_lines_simd::<_, true>(simd, &mut baseline_data, case));
            assert_eq!(baseline_data, expected_data, "baseline data case: {case:?}");

            let mut expected_comment = String::new();
            write_string_lines_scalar::<false>(&mut expected_comment, case);

            let mut native_comment = String::new();
            dispatch!(Level::new(), simd => write_string_lines_simd::<_, false>(simd, &mut native_comment, case));
            assert_eq!(
                native_comment, expected_comment,
                "native comment case: {case:?}"
            );

            let mut baseline_comment = String::new();
            dispatch!(Level::baseline(), simd => write_string_lines_simd::<_, false>(simd, &mut baseline_comment, case));
            assert_eq!(
                baseline_comment, expected_comment,
                "baseline comment case: {case:?}"
            );
        }
    }
}
