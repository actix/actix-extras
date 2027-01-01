use std::{num::NonZeroU32, ops::Range, str, time::Duration};

use bytes::{Buf as _, BytesMut};
use bytestring::ByteString;
use memchr::memchr2;

use crate::{
    CR, LF,
    decoder::{
        fields::{field_value, parse_id_value, parse_retry},
        share_payload,
    },
    event::Event,
    message::Message,
};

#[derive(Debug, Clone, Copy)]
struct ByteRange {
    start: u32,
    end: NonZeroU32,
}

impl ByteRange {
    /// Creates a byte range for a value at the end of a line starting at `line_start`.
    fn from_suffix(line_start: usize, line_len: usize, value_len: usize) -> Option<Self> {
        let value_end = line_start + line_len;
        let end = NonZeroU32::new(u32::try_from(value_end).ok()?)?;

        Some(Self {
            start: (value_end - value_len) as u32,
            end,
        })
    }

    fn as_range(self) -> Range<usize> {
        self.start as usize..self.end.get() as usize
    }

    fn len(self) -> usize {
        (self.end.get() - self.start) as usize
    }
}

/// Returns the start offset of the value for a known `data` line starting at `line_start`.
fn data_value_start(src: &[u8], line_start: usize, limit: usize) -> usize {
    let mut value_start = line_start + b"data".len();

    if value_start < limit && src[value_start] == b':' {
        value_start += 1;

        if value_start < limit && src[value_start] == b' ' {
            value_start += 1;
        }
    }

    value_start
}

/// Fast-path field offsets for a frame with a contiguous block of `data` lines.
///
/// Tracks optional `event`, `id`, and `retry` fields alongside the `data` block using `u32` byte
/// offsets into the decoder's input buffer.
#[derive(Debug, Clone, Default)]
pub(crate) struct MessageFrame {
    /// Byte range of the `event` field value in `src`, if seen.
    event: Option<ByteRange>,

    /// Byte range of the `id` field value in `src`, if seen.
    id: Option<ByteRange>,

    /// Last valid `retry` delay in this frame, if seen.
    retry: Option<Duration>,

    /// Byte ranges of the first `data` field values in `src`, avoiding a heap allocation for
    /// short multiline payloads.
    ///
    /// Only the first `min(data_count, Self::INLINE_LINES)` entries are valid; `clear` does not
    /// reset this array.
    inline_data: [Option<ByteRange>; Self::INLINE_LINES],

    /// Cached byte ranges for `data` lines beyond `Self::INLINE_LINES`.
    ///
    /// Reused across events and capped at 64 KiB (`Self::MAX_CACHED_RANGES` entries).
    data_ranges: Vec<ByteRange>,

    /// Exclusive end byte offset in `src` of the last recorded `data` value, before its line
    /// terminator.
    data_end: u32,

    /// Exact byte length of the joined `data` payload, including `LF` separators between
    /// consecutive `data` lines.
    data_len: u32,

    /// Number of `data` lines recorded in this frame.
    data_count: u32,

    /// Start byte offset in `src` of the next line to record.
    next_line: u32,

    /// Set once a non-`data` field appears after at least one `data` line.
    ///
    /// Prevents later `data` lines from entering this fast path so the recorded `data` lines stay
    /// contiguous.
    data_closed: bool,
}

impl MessageFrame {
    // Store short multiline payloads inline to avoid allocating the range cache.
    const INLINE_LINES: usize = 2;

    // Cap the reusable range cache at 64 KiB.
    const MAX_CACHED_RANGES: usize = (64 * 1024) / size_of::<ByteRange>();

    // Initial capacity when the range cache is first allocated.
    const INITIAL_CACHE_CAP: usize = 64;

    /// Records the next line in `src`, where `end` is the index of its line terminator.
    ///
    /// Accepts a contiguous block of `data` lines with optional `event`, `id`, and `retry` fields
    /// before or after the `data` lines (at most one `event` and one `id`).
    ///
    /// Returns false if the line is a comment, unknown field, duplicate `event` or `id`, a `data`
    /// line after non-`data` fields following earlier `data` lines, or exceeds `u32` offsets. The
    /// caller must then clear this state and use the general frame parser.
    pub(crate) fn record_line(&mut self, src: &[u8], end: usize) -> bool {
        let Ok(next_line) = u32::try_from(end + 1) else {
            return false;
        };

        let line_start = self.next_line as usize;
        let line = &src[line_start..end];
        let line = line.strip_suffix(&[CR]).unwrap_or(line);

        match line {
            [b'd', ..] => {
                if self.data_closed {
                    return false;
                }

                let Some(value) = field_value(line, b"data") else {
                    return false;
                };

                self.push_data(line_start, line.len(), value.len(), next_line)
            }

            [b'e', ..] => {
                if self.event.is_some() {
                    return false;
                }

                let Some(value) = field_value(line, b"event") else {
                    return false;
                };

                let Some(range) = ByteRange::from_suffix(line_start, line.len(), value.len())
                else {
                    return false;
                };

                self.event = Some(range);
                self.data_closed |= self.data_count > 0;
                self.next_line = next_line;

                true
            }

            [b'i', ..] => {
                if self.id.is_some() {
                    return false;
                }

                let Some(value) = field_value(line, b"id") else {
                    return false;
                };

                let Some(range) = ByteRange::from_suffix(line_start, line.len(), value.len())
                else {
                    return false;
                };

                self.id = Some(range);
                self.data_closed |= self.data_count > 0;
                self.next_line = next_line;

                true
            }

            [b'r', ..] => {
                let Some(value) = field_value(line, b"retry") else {
                    return false;
                };

                if let Some(delay) = parse_retry(value) {
                    self.retry = Some(delay);
                }

                self.data_closed |= self.data_count > 0;
                self.next_line = next_line;

                true
            }

            _ => false,
        }
    }

    fn push_data(
        &mut self,
        line_start: usize,
        line_len: usize,
        value_len: usize,
        next_line: u32,
    ) -> bool {
        let Some(range) = ByteRange::from_suffix(line_start, line_len, value_len) else {
            return false;
        };

        let extra = value_len as u32 + u32::from(self.data_count > 0);
        let Some(data_len) = self.data_len.checked_add(extra) else {
            return false;
        };

        let index = self.data_count as usize;

        if index < Self::INLINE_LINES {
            self.inline_data[index] = Some(range);
        } else {
            self.push_cached_range(range);
        }

        self.data_end = range.end.get();
        self.data_len = data_len;
        self.data_count += 1;
        self.next_line = next_line;

        true
    }

    /// Appends `range` to the reusable range cache when below the 64 KiB cap.
    #[inline]
    fn push_cached_range(&mut self, range: ByteRange) {
        if self.data_ranges.len() < self.data_ranges.capacity() {
            self.data_ranges.push(range);
        } else if self.data_ranges.len() < Self::MAX_CACHED_RANGES {
            self.push_data_range_cold(range);
        }
    }

    /// Grows the reusable range cache up to `Self::MAX_CACHED_RANGES` and appends `range`.
    #[cold]
    #[inline(never)]
    fn push_data_range_cold(&mut self, range: ByteRange) {
        let next_cap = (self.data_ranges.capacity() * 2)
            .clamp(Self::INITIAL_CACHE_CAP, Self::MAX_CACHED_RANGES);

        self.data_ranges
            .reserve_exact(next_cap - self.data_ranges.len());
        self.data_ranges.push(range);
    }

    /// Builds an event from the recorded fields, consumes `consumed` bytes from `src`, and clears
    /// this state.
    ///
    /// Returns `Ok(None)` when the complete frame produces no event (for example, invalid `retry`
    /// values or an ignored NUL-containing `id` with no `data` or `event`). The frame bytes are
    /// still consumed so the caller can continue to the next frame.
    ///
    /// Large `data` payloads are sliced or compacted in place inside a split slice of `src` to
    /// avoid allocating a new payload buffer.
    #[inline(never)]
    pub(crate) fn finish(
        &mut self,
        src: &mut BytesMut,
        consumed: usize,
    ) -> Result<Option<Event>, str::Utf8Error> {
        let result = self.finish_inner(src, consumed);

        self.clear();

        result
    }

    /// Implements [`Self::finish`] without clearing state.
    ///
    /// Returns `Ok(None)` when the consumed frame produces no event (not when more input is
    /// needed).
    fn finish_inner(
        &self,
        src: &mut BytesMut,
        consumed: usize,
    ) -> Result<Option<Event>, str::Utf8Error> {
        // Validate `event` and `id` in line order before `data` to match `ParsedFrame`.
        let (event, id) = match self.extract_headers(src) {
            Ok(headers) => headers,
            Err(err) => {
                src.advance(consumed);
                return Err(err);
            }
        };

        if self.data_count == 0 {
            src.advance(consumed);

            if event.is_some() || id.is_some() || self.retry.is_some() {
                return Ok(Some(Event::Message(Message {
                    data: None,
                    event,
                    retry: self.retry,
                    id,
                })));
            }

            return Ok(None);
        }

        let Some(first) = self.inline_data[0] else {
            unreachable!("MessageFrame with data_count > 0 must record first line");
        };
        let first_range = first.as_range();
        let data_len = self.data_len as usize;

        let data = if self.data_count == 1 {
            if share_payload(src, first_range.len()) {
                let mut frame = src.split_to(consumed);
                frame.truncate(first_range.end);
                frame.advance(first_range.start);

                ByteString::try_from(frame)
            } else {
                let data = ByteString::try_from(&src[first_range]);
                src.advance(consumed);

                data
            }
        } else if self.data_count == 2 {
            let Some(second) = self.inline_data[1] else {
                unreachable!("MessageFrame with data_count == 2 must record second line");
            };

            if share_payload(src, data_len) {
                let mut frame = src.split_to(consumed);
                let mut write_idx = first_range.end;

                frame[write_idx] = LF;
                write_idx += 1;
                frame.copy_within(second.as_range(), write_idx);
                write_idx += second.len();

                frame.truncate(write_idx);
                frame.advance(first_range.start);

                ByteString::try_from(frame)
            } else {
                let mut data = Vec::with_capacity(data_len);
                data.extend_from_slice(&src[first_range]);
                data.push(LF);
                data.extend_from_slice(&src[second.as_range()]);

                src.advance(consumed);

                ByteString::try_from(data)
            }
        } else {
            let Some(second) = self.inline_data[1] else {
                unreachable!("MessageFrame with data_count > 2 must record second line");
            };
            let cached = &self.data_ranges;
            let has_uncached_tail = (self.data_count as usize) > Self::INLINE_LINES + cached.len();

            if share_payload(src, data_len) {
                let tail_start = if has_uncached_tail {
                    self.tail_start(src)
                } else {
                    0
                };
                let mut frame = src.split_to(consumed);
                let mut write_idx = first_range.end;

                // Reborrow as a plain slice so pointer and length stay in registers across copies.
                let buf: &mut [u8] = &mut frame;

                // The first value is already in place. Compact later values toward it.
                buf[write_idx] = LF;
                write_idx += 1;
                buf.copy_within(second.as_range(), write_idx);
                write_idx += second.len();

                for &value in cached {
                    buf[write_idx] = LF;
                    write_idx += 1;
                    buf.copy_within(value.as_range(), write_idx);
                    write_idx += value.len();
                }

                if has_uncached_tail {
                    write_idx = self.compact_tail(buf, tail_start, write_idx);
                }

                frame.truncate(write_idx);
                frame.advance(first_range.start);

                ByteString::try_from(frame)
            } else {
                let frame_src: &[u8] = &src[..consumed];
                let mut data = Vec::with_capacity(data_len);
                data.extend_from_slice(&frame_src[first_range]);
                data.push(LF);
                data.extend_from_slice(&frame_src[second.as_range()]);

                for &value in cached {
                    data.push(LF);
                    data.extend_from_slice(&frame_src[value.as_range()]);
                }

                if has_uncached_tail {
                    self.append_tail(frame_src, self.tail_start(frame_src), &mut data);
                }

                src.advance(consumed);

                ByteString::try_from(data)
            }
        };

        Ok(Some(Event::Message(Message {
            data: Some(data?),
            event,
            retry: self.retry,
            id,
        })))
    }

    /// Returns the start offset in `src` of the first `data` line after the range cache.
    #[cold]
    #[inline(never)]
    fn tail_start(&self, src: &[u8]) -> usize {
        let Some(last_cached) = self.data_ranges.last() else {
            unreachable!("uncached tail requires a full range cache");
        };
        let last_end = last_cached.end.get() as usize;
        let mut next_start = last_end + 1;

        if src[last_end] == CR && src.get(next_start) == Some(&LF) {
            next_start += 1;
        }

        next_start
    }

    /// Compacts uncached `data` lines in place starting at `read_idx` up to `self.data_end`.
    #[cold]
    #[inline(never)]
    fn compact_tail(&self, frame: &mut [u8], mut read_idx: usize, mut write_idx: usize) -> usize {
        let data_end = self.data_end as usize;

        loop {
            let value_start = data_value_start(frame, read_idx, data_end);

            match memchr2(CR, LF, &frame[value_start..data_end]) {
                Some(offset) => {
                    let eol_idx = value_start + offset;

                    frame[write_idx] = LF;
                    write_idx += 1;
                    frame.copy_within(value_start..eol_idx, write_idx);
                    write_idx += offset;

                    read_idx = eol_idx + 1;

                    if frame[eol_idx] == CR && frame.get(read_idx) == Some(&LF) {
                        read_idx += 1;
                    }
                }

                None => {
                    frame[write_idx] = LF;
                    write_idx += 1;
                    frame.copy_within(value_start..data_end, write_idx);
                    write_idx += data_end - value_start;

                    return write_idx;
                }
            }
        }
    }

    /// Appends uncached `data` lines to `data` starting at `read_idx` up to `self.data_end`.
    #[cold]
    #[inline(never)]
    fn append_tail(&self, src: &[u8], mut read_idx: usize, data: &mut Vec<u8>) {
        let data_end = self.data_end as usize;

        loop {
            let value_start = data_value_start(src, read_idx, data_end);

            match memchr2(CR, LF, &src[value_start..data_end]) {
                Some(offset) => {
                    let pos = value_start + offset;

                    data.push(LF);
                    data.extend_from_slice(&src[value_start..pos]);

                    read_idx = pos + 1;

                    if src[pos] == CR && src.get(read_idx) == Some(&LF) {
                        read_idx += 1;
                    }
                }

                None => {
                    data.push(LF);
                    data.extend_from_slice(&src[value_start..data_end]);

                    return;
                }
            }
        }
    }

    /// Extracts `(event, id)` values from `src`.
    ///
    /// Validates UTF-8 in the order the fields appeared in the frame so error precedence matches
    /// `ParsedFrame`.
    fn extract_headers(
        &self,
        src: &[u8],
    ) -> Result<(Option<ByteString>, Option<ByteString>), str::Utf8Error> {
        match (self.event, self.id) {
            (None, None) => Ok((None, None)),

            (Some(event), None) => Ok((Some(ByteString::try_from(&src[event.as_range()])?), None)),

            (None, Some(id)) => Ok((None, parse_id_value(&src[id.as_range()])?)),

            (Some(event), Some(id)) if id.start < event.start => {
                let id = parse_id_value(&src[id.as_range()])?;
                let event = ByteString::try_from(&src[event.as_range()])?;

                Ok((Some(event), id))
            }

            (Some(event), Some(id)) => {
                let event = ByteString::try_from(&src[event.as_range()])?;
                let id = parse_id_value(&src[id.as_range()])?;

                Ok((Some(event), id))
            }
        }
    }

    /// Resets the recorded frame state while keeping the cached range allocation for reuse.
    pub(crate) fn clear(&mut self) {
        self.event = None;
        self.id = None;
        self.retry = None;
        self.data_ranges.clear();
        self.data_end = 0;
        self.data_len = 0;
        self.data_count = 0;
        self.next_line = 0;
        self.data_closed = false;
    }
}

#[cfg(test)]
mod tests {
    use tokio_util::codec::Decoder as _;

    use super::*;
    use crate::Decoder;

    #[test]
    fn record_line_rejects_unsupported_layouts() {
        for input in [
            b": comment\n".as_slice(),
            b"unknown: value\n",
            b"event: a\nevent: b\n",
            b"id: 1\nid: 2\n",
            b"data: a\nevent: foo\ndata: b\n",
            b"data: a\nid: 1\ndata: b\n",
            b"data: a\nretry: 100\ndata: b\n",
        ] {
            let mut frame = MessageFrame::default();
            let mut accepted_all = true;

            for (pos, &byte) in input.iter().enumerate() {
                if byte == LF && !frame.record_line(input, pos) {
                    accepted_all = false;
                    break;
                }
            }

            assert!(
                !accepted_all,
                "expected MessageFrame::record_line to reject {:?}",
                str::from_utf8(input),
            );
        }
    }

    #[test]
    fn data_range_cache_is_reused_and_capped_at_64_kib() {
        const {
            assert!(MessageFrame::MAX_CACHED_RANGES * size_of::<ByteRange>() == 64 * 1024);
        }

        let lines = MessageFrame::INLINE_LINES + MessageFrame::MAX_CACHED_RANGES + 128;

        for ending in ["\n", "\r\n", "\r"] {
            // Test both in-place compaction (share_payload = true) and copying into a new Vec
            // (share_payload = false via an oversized input buffer).
            for oversized_buffer in [false, true] {
                let mut decoder = Decoder::default();
                let mut frame = String::new();
                let mut expected = String::new();

                for i in 0..lines {
                    if i > 0 {
                        expected.push('\n');
                    }

                    let line = match i % 4 {
                        0 => "x",
                        1 => "",
                        2 => "ab",
                        _ => "café",
                    };

                    frame.push_str("data: ");
                    frame.push_str(line);
                    frame.push_str(ending);
                    expected.push_str(line);
                }

                frame.push_str(ending);

                let capacity = if oversized_buffer {
                    frame.len() * 4
                } else {
                    frame.len()
                };
                let mut input = BytesMut::with_capacity(capacity);
                input.extend_from_slice(frame.as_bytes());

                let event = decoder.decode(&mut input).unwrap();
                assert_eq!(
                    event,
                    Some(Event::Message(Message::data(expected.as_str()))),
                    "ending: {ending:?}, oversized_buffer: {oversized_buffer}",
                );
                assert!(input.is_empty());
                assert!(
                    decoder.message.data_ranges.capacity() <= MessageFrame::MAX_CACHED_RANGES,
                    "cache exceeded 64 KiB cap",
                );

                // Reuse the same decoder for a smaller multiline event and verify cache pointer
                // and capacity remain bounded.
                let cached_ptr = decoder.message.data_ranges.as_ptr();
                let cached_cap = decoder.message.data_ranges.capacity();
                let small_frame =
                    format!("data: a{ending}data: b{ending}data: c{ending}data: d{ending}{ending}");
                input.extend_from_slice(small_frame.as_bytes());

                let event = decoder.decode(&mut input).unwrap();
                assert_eq!(event, Some(Event::Message(Message::data("a\nb\nc\nd"))));
                assert_eq!(decoder.message.data_ranges.as_ptr(), cached_ptr);
                assert_eq!(decoder.message.data_ranges.capacity(), cached_cap);
            }
        }
    }
}
