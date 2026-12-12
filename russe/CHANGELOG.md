# Changes

## Unreleased

- Improve multiline message decoding performance by caching `data` field byte ranges.
- Improve multiline `Event::into_bytestring` encoding performance with 64-byte SIMD line-ending scanning and upfront capacity estimation.

## 0.5.0

- The `Message::data` field is now an `Option<ByteString>`.
- Remove `Event::Retry` enum variant.
- Preserve CR and CRLF line endings when encoding message data and comments.

## 0.4.0

- Split `Error` into `EncodeError`, `DecodeError`, and a `ManagerError` for each client module.
- Add `Reconnect` enum.
- Add `Manager::reconnect()` methods.
- Remove top-level `Result` type alias.
- Improve encoding performance by ~2x in many common cases.

## 0.3.6

- Add `ureq-3` crate feature, disabled by default.
- Add `ureq_3::UreqExt` extension trait to read server-sent events with a blocking iterator.

## 0.3.5

- Set `Accept: text/event-stream` in connection managers when the request has no `Accept` header.
- Add `awc-3` crate feature, disabled by default.
- Add `awc_3::AwcExt` extension trait.
- Add `awc_3::Manager` type.

## 0.3.4

- Improve decoding performance up to 20% for common `event`/`id` + multiline `data` messages.
- Improve decoding performance up to 55% for large multiline messages.
- Reduce allocation up to 99% on multiline messages.

## 0.3.3

- Improve decoding performance in many cases by ~3-6x.
- Reduce allocations in many cases by ~80-90%.

## 0.3.2

- Improve decoding performance by ~2x.

## 0.3.1

- Improve encoding performance by 2-3x.

## 0.3.0

- Add `field`, `character`, and `offset` fields to `Error::InvalidFieldValue`.
- Add `Error::Http` with a boxed source error for initial HTTP request failures.
- Make `Manager::send()` wait for response headers and return initial request errors directly in both Reqwest integrations. Allow retry after an initial request failure.

## 0.2.0

- Add `Error::InvalidUtf8` enum variant.
- Rename `Error::Invalid` to `Error::InvalidFieldValue`.
- The `Error` enum now uses struct variants.

## 0.1.2

- No significant changes since `0.1.1`.

## 0.1.1

- Add `Event::into_bytestring()` to encode an SSE event into a `ByteString`.

## 0.1.0

- Preserve leading empty lines in decoded message data.
- Avoid decoder panics for lines with no recognized directive.
- Preserve all lines in decoded multiline comments.
- Preserve message data and retry directives in frames that also contain comments.
- Decode event streams with CRLF line endings.
- Decode bare CR and mixed line endings, including delimiters split across reads.
- Ignore unknown fields and empty frames while continuing to decode buffered events.
- Decode fields without a colon as fields with an empty value.
- Ignore invalid retry values without discarding a previous valid retry value.
- Decode retry delays larger than u64 milliseconds when Duration can represent them.

## 0.0.8

- Add `ReqwestExt` and `Manager` APIs for Reqwest 0.13 through the optional `reqwest-0_13` crate feature.

## 0.0.7

- Add `Encoder` for SSE messages, comments, and retry delays using Tokio's `Encoder<Event>` trait.

## 0.0.6

- Add `reqwest-0_13` crate feature (off-by-default).
- Upgrade to edition 2024.
- Minimum supported Rust version (MSRV) is now 1.88.

## 0.0.5

- The `Message::id` field is now an `Option<ByteString>`.
- The `Manager::commit_id()` method now receives an `impl Into<ByteString>`.
- When decoding, split input only on UNIX newlines.
- When decoding, yield errors when input contains invalid UTF-8 instead of panicking.

## 0.0.4

- Initial release.
