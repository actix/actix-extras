# Changelog

## Unreleased

- **Breaking:** `Session` and `StreamingBody` are now worker-local.
- Add `SharedSession`, `handle_shared_session()`, and `handle_shared_session_with_protocols()` to send messages from other threads.
- Add `SharedWebSocket`, `handle_shared()`, and `handle_shared_with_protocols()` for a `Send` session and incoming stream.
- Add `MessageStream::into_send_stream()` and `AggregatedMessageStream::into_send_stream()` to move incoming messages to another thread.
- Use worker-local sessions in the chat example and add a shared chat example for `SharedSession` and `SharedWebSocket`.

## 0.5.0

- Raise the default frame size limit to 1 MiB.
- Raise the default aggregated message size limit to 2 MiB.
- Yield `ProtocolError::Overflow` when a fragmented message exceeds the aggregate size limit.
- Preserve `std::str::Utf8Error` inside `ProtocolError::Io` for fragmented text messages.

## 0.4.1

- Add `WebSocket` extractor.
- Minimum supported Rust version (MSRV) is now 1.89.

## 0.4.0

- feat: Add `handle_with_protocols()` for `Sec-WebSocket-Protocol` negotiation [#479]
- feat: Add optional typed message codecs with serde_json support.
- feat: Implement `Sink<Message>` for `Session`
- fix: Ignore empty continuation chunks [#660]
- fix: Truncate oversized control-frame payloads to avoid emitting invalid frames [#508]
- fix: Fix continuation overflow handling
- fix: Ensure `MessageStream` terminates on abrupt disconnects even if payload stalls (e.g. `wss`) [#672]

[#479]: https://github.com/actix/actix-extras/issues/479
[#660]: https://github.com/actix/actix-extras/pull/660
[#508]: https://github.com/actix/actix-extras/issues/508
[#672]: https://github.com/actix/actix-extras/issues/672

## 0.3.1

- enable actix-web's `ws` feature explicitly.
- Ensure TCP connection is properly shut down when session is dropped.

## 0.3.0

- Add `AggregatedMessage[Stream]` types.
- Add `MessageStream::max_frame_size()` setter method.
- Add `Session::continuation()` method.
- The `Session::text()` method now receives an `impl Into<ByteString>`, making broadcasting text messages more efficient.
- Remove type parameters from `Session::{text, binary}()` methods, replacing with equivalent `impl Trait` parameters.
- Reduce memory usage by `take`-ing (rather than `split`-ing) the encoded buffer when yielding bytes in the response stream.

## 0.2.5

- Adopted into @actix org from <https://git.asonix.dog/asonix/actix-actorless-websockets>.
