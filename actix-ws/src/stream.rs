use std::{
    collections::VecDeque,
    future::{poll_fn, Future},
    io, mem,
    pin::Pin,
    task::{ready, Context, Poll},
};

use actix_codec::{Decoder, Encoder};
use actix_http::{
    ws::{Codec, Frame, Message, ProtocolError},
    Payload,
};
use actix_web::{
    web::{Bytes, BytesMut},
    Error,
};
use bytestring::ByteString;
use futures_core::stream::Stream;
use tokio::sync::{
    mpsc::{self, Receiver},
    oneshot,
};
use tokio_util::sync::PollSender;

use crate::{AggregatedMessageStream, Session};

// RFC 6455: Control frames MUST have payload length <= 125 bytes.
// Close payload is: 2-byte close code + optional UTF-8 reason, therefore the reason is <= 123 bytes.
const MAX_CONTROL_PAYLOAD_BYTES: usize = 125;
const MAX_CLOSE_REASON_BYTES: usize = MAX_CONTROL_PAYLOAD_BYTES - 2;

/// Response body for a WebSocket.
pub struct StreamingBody {
    session_rx: Receiver<Message>,
    pong_setup: Option<oneshot::Receiver<Receiver<Bytes>>>,
    pong_rx: Option<Receiver<Bytes>>,
    connection_closed: Option<oneshot::Sender<()>>,
    messages: VecDeque<Message>,
    buf: BytesMut,
    codec: Codec,
    closing: bool,
}

impl StreamingBody {
    fn new(session_rx: Receiver<Message>) -> Self {
        StreamingBody {
            session_rx,
            pong_setup: None,
            pong_rx: None,
            connection_closed: None,
            messages: VecDeque::new(),
            buf: BytesMut::new(),
            codec: Codec::new(),
            closing: false,
        }
    }

    fn poll_message(&mut self, cx: &mut Context<'_>) -> Poll<Option<Message>> {
        // Give Session the first chance on every poll, including between automatic replies.
        if let Poll::Ready(msg) = self.session_rx.poll_recv(cx) {
            return Poll::Ready(msg);
        }

        if let Some(setup) = &mut self.pong_setup {
            self.pong_rx = ready!(Pin::new(setup).poll(cx)).ok();
            self.pong_setup = None;
        }

        if let Some(rx) = &mut self.pong_rx {
            match ready!(rx.poll_recv(cx)) {
                Some(bytes) => return Poll::Ready(Some(Message::Pong(bytes))),
                None => self.pong_rx = None,
            }
        }

        Poll::Pending
    }

    fn close(&mut self) {
        self.closing = true;
        self.session_rx.close();
        self.pong_setup = None;
        self.pong_rx = None;
    }
}

enum PongSender {
    Manual {
        setup: oneshot::Sender<Receiver<Bytes>>,
        capacity: usize,
        closed: oneshot::Receiver<()>,
    },
    Automatic {
        tx: PollSender<Bytes>,
        closed: oneshot::Receiver<()>,
    },
    Closed,
}

pub(super) fn connection(
    payload: Payload,
    capacity: usize,
) -> (StreamingBody, Session, MessageStream) {
    let (tx, rx) = mpsc::channel(capacity);
    let (setup_tx, setup_rx) = oneshot::channel();
    let (closed_tx, closed_rx) = oneshot::channel();
    let session = Session::new(tx);

    let mut body = StreamingBody::new(rx);
    body.connection_closed = Some(closed_tx);
    body.pong_setup = Some(setup_rx);

    let mut stream = MessageStream::new(payload);
    stream.connection_closed = Some(closed_rx);
    stream.pong_tx = Some(PongSender::Manual {
        setup: setup_tx,
        capacity,
        closed: session.pong_close_signal(),
    });

    (body, session, stream)
}

/// Stream of messages from a WebSocket client.
pub struct MessageStream {
    payload: Payload,
    connection_closed: Option<oneshot::Receiver<()>>,
    pong_tx: Option<PongSender>,

    messages: VecDeque<Message>,
    buf: BytesMut,
    codec: Codec,
    closing: bool,
}

impl MessageStream {
    pub(super) fn new(payload: Payload) -> Self {
        MessageStream {
            payload,
            connection_closed: None,
            pong_tx: None,
            messages: VecDeque::new(),
            buf: BytesMut::new(),
            codec: Codec::new(),
            closing: false,
        }
    }

    /// Automatically replies to each PING frame with a PONG frame that contains the same payload.
    ///
    /// By default, the stream yields PING frames for the application to handle. With this option,
    /// the stream consumes PING frames as you poll it. It still yields incoming PONG frames.
    ///
    /// Messages sent through [`Session`] take priority over automatic replies whenever both are
    /// ready. Automatic replies use a separate bounded queue. If it fills, the stream waits for
    /// space before it yields the next message. A CLOSE frame sent through [`Session`] ends the
    /// response and discards unsent automatic replies.
    ///
    /// Closing the [`Session`] or dropping its last handle cancels any reply still waiting for
    /// queue space. For typed messages, call this method before [`with_codec()`](Self::with_codec).
    #[must_use]
    pub fn auto_pong(mut self) -> Self {
        // Allocate the second bounded queue only for connections that opt in.
        if let Some(PongSender::Manual {
            setup,
            capacity,
            closed,
        }) = self.pong_tx
        {
            let (tx, rx) = mpsc::channel(capacity);
            self.pong_tx = Some(if setup.send(rx).is_ok() {
                PongSender::Automatic {
                    tx: PollSender::new(tx),
                    closed,
                }
            } else {
                PongSender::Closed
            });
        }
        self
    }

    /// Sets the maximum permitted size for received WebSocket frames, in bytes.
    ///
    /// By default, up to 64KiB is allowed.
    ///
    /// Any received frames larger than the permitted value will return
    /// `Err(ProtocolError::Overflow)` instead.
    ///
    /// ```no_run
    /// # use actix_ws::MessageStream;
    /// # fn test(stream: MessageStream) {
    /// // increase permitted frame size from 64KB to 1MB
    /// let stream = stream.max_frame_size(1024 * 1024);
    /// # }
    /// ```
    #[must_use]
    pub fn max_frame_size(mut self, max_size: usize) -> Self {
        self.codec = self.codec.max_size(max_size);
        self
    }

    /// Returns a stream wrapper that collects continuation frames into their equivalent aggregated
    /// forms, i.e., binary or text.
    ///
    /// By default, continuations will be aggregated up to 1MiB in size (customizable with
    /// [`AggregatedMessageStream::max_continuation_size()`]). The stream implementation returns an
    /// error if this size is exceeded.
    #[must_use]
    pub fn aggregate_continuations(self) -> AggregatedMessageStream {
        AggregatedMessageStream::new(self)
    }

    /// Waits for the next item from the message stream
    ///
    /// This is a convenience for calling the [`Stream`](Stream::poll_next()) implementation.
    ///
    /// ```no_run
    /// # use actix_ws::MessageStream;
    /// # async fn test(mut stream: MessageStream) {
    /// while let Some(Ok(msg)) = stream.recv().await {
    ///     // handle message
    /// }
    /// # }
    /// ```
    #[must_use]
    pub async fn recv(&mut self) -> Option<Result<Message, ProtocolError>> {
        poll_fn(|cx| Pin::new(&mut *self).poll_next(cx)).await
    }
}

impl Stream for StreamingBody {
    type Item = Result<Bytes, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        // If close has been initiated and there is no pending buffered data, end the stream.
        if this.closing && this.buf.is_empty() {
            return Poll::Ready(None);
        }

        if !this.closing {
            loop {
                match this.poll_message(cx) {
                    Poll::Ready(Some(msg)) => {
                        let is_close = matches!(msg, Message::Close(_));
                        this.messages.push_back(msg);
                        if is_close {
                            break;
                        }
                    }
                    Poll::Ready(None) => {
                        this.close();
                        break;
                    }
                    Poll::Pending => break,
                }
            }
        }

        while let Some(mut msg) = this.messages.pop_front() {
            let is_close = matches!(msg, Message::Close(_));

            // Avoid emitting invalid control frames. Some clients (e.g., Chromium-based browsers)
            // are strict about RFC 6455 requirements and will treat oversized control frames as
            // malformed.
            match &mut msg {
                Message::Close(Some(reason)) => {
                    if let Some(desc) = reason.description.as_mut() {
                        if desc.len() > MAX_CLOSE_REASON_BYTES {
                            let mut end = MAX_CLOSE_REASON_BYTES;
                            while end > 0 && !desc.is_char_boundary(end) {
                                end -= 1;
                            }
                            desc.truncate(end);
                        }
                    }
                }
                Message::Ping(bytes) | Message::Pong(bytes)
                    if bytes.len() > MAX_CONTROL_PAYLOAD_BYTES =>
                {
                    *bytes = bytes.slice(..MAX_CONTROL_PAYLOAD_BYTES);
                }
                _ => {}
            }

            if let Err(err) = this.codec.encode(msg, &mut this.buf) {
                return Poll::Ready(Some(Err(err.into())));
            }

            if is_close {
                // A WebSocket Close frame is terminal. End the response body after flushing this
                // frame, even if there are still `Session` clones holding the sender.
                this.close();
                this.messages.clear();
                break;
            }
        }

        if !this.buf.is_empty() {
            // Avoid retaining an ever-growing buffer after large payloads:
            // https://github.com/actix/actix-extras/commit/81954844158c27de3aa034d1b727d1c13753f325
            return Poll::Ready(Some(Ok(mem::take(&mut this.buf).freeze())));
        }

        if this.closing {
            return Poll::Ready(None);
        }

        Poll::Pending
    }
}

impl Drop for StreamingBody {
    fn drop(&mut self) {
        if let Some(connection_closed) = self.connection_closed.take() {
            let _ = connection_closed.send(());
        }
    }
}

impl Stream for MessageStream {
    type Item = Result<Message, ProtocolError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            match ready!(self.as_mut().poll_message(cx)) {
                Some(Ok(Message::Ping(bytes))) => {
                    let (tx, closed) = match &mut self.pong_tx {
                        Some(PongSender::Automatic { tx, closed }) => (tx, closed),
                        Some(PongSender::Closed) => continue,
                        _ => return Poll::Ready(Some(Ok(Message::Ping(bytes)))),
                    };

                    if Pin::new(closed).poll(cx).is_ready() {
                        self.pong_tx = Some(PongSender::Closed);
                        continue;
                    }

                    match tx.poll_reserve(cx) {
                        Poll::Ready(Ok(())) => {
                            let _ = tx.send_item(bytes);
                        }
                        // The output closed. Keep draining buffered input.
                        Poll::Ready(Err(_)) => self.pong_tx = Some(PongSender::Closed),
                        Poll::Pending => {
                            // Keep the PING across polls, even if the caller cancels recv().
                            self.messages.push_front(Message::Ping(bytes));
                            return Poll::Pending;
                        }
                    }
                }
                msg @ Some(Ok(Message::Close(_))) => {
                    match self.pong_tx {
                        Some(PongSender::Automatic { .. }) => {
                            self.pong_tx = Some(PongSender::Closed)
                        }
                        Some(PongSender::Manual { .. }) => self.pong_tx = None,
                        _ => {}
                    }
                    return Poll::Ready(msg);
                }
                msg => return Poll::Ready(msg),
            }
        }
    }
}

impl MessageStream {
    fn poll_message(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Message, ProtocolError>>> {
        let this = self.get_mut();

        // Return the first message in the queue if one exists
        //
        // This is faster than polling and parsing
        if let Some(msg) = this.messages.pop_front() {
            return Poll::Ready(Some(Ok(msg)));
        }

        if !this.closing {
            let connection_closed = this
                .connection_closed
                .as_mut()
                .is_some_and(|connection_closed| Pin::new(connection_closed).poll(cx).is_ready());

            if connection_closed {
                this.closing = true;
                this.connection_closed = None;
            }

            // Read in bytes until there's nothing left to read
            loop {
                match Pin::new(&mut this.payload).poll_next(cx) {
                    Poll::Ready(Some(Ok(bytes))) => {
                        if this.buf.is_empty() {
                            // Avoid a copy when there is no buffered data.
                            this.buf = BytesMut::from(bytes);
                        } else {
                            this.buf.extend_from_slice(&bytes);
                        }
                    }
                    Poll::Ready(Some(Err(err))) => {
                        this.closing = true;
                        return Poll::Ready(Some(Err(ProtocolError::Io(io::Error::other(err)))));
                    }
                    Poll::Ready(None) => {
                        this.closing = true;
                        break;
                    }
                    Poll::Pending => break,
                }
            }
        }

        // Create messages until there's no more bytes left
        while let Some(frame) = this.codec.decode(&mut this.buf)? {
            let message = match frame {
                Frame::Text(bytes) => {
                    ByteString::try_from(bytes)
                        .map(Message::Text)
                        .map_err(|err| {
                            ProtocolError::Io(io::Error::new(io::ErrorKind::InvalidData, err))
                        })?
                }
                Frame::Binary(bytes) => Message::Binary(bytes),
                Frame::Ping(bytes) => Message::Ping(bytes),
                Frame::Pong(bytes) => Message::Pong(bytes),
                Frame::Close(reason) => Message::Close(reason),
                Frame::Continuation(item) => Message::Continuation(item),
            };

            this.messages.push_back(message);
        }

        // Return the first message in the queue
        if let Some(msg) = this.messages.pop_front() {
            return Poll::Ready(Some(Ok(msg)));
        }

        // If we've exhausted our message queue and we're closing, close the stream
        if this.closing {
            return Poll::Ready(None);
        }

        Poll::Pending
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        future::Future,
        io,
        pin::Pin,
        task::{ready, Context, Poll},
    };

    use actix_http::{error::PayloadError, ws::ProtocolError};
    use futures_core::Stream;
    use futures_util::{FutureExt as _, SinkExt, StreamExt as _};
    use tokio::sync::mpsc::{Receiver, Sender};

    use super::{
        Bytes, BytesMut, Codec, Decoder, Encoder, Message, MessageStream, Payload, StreamingBody,
    };
    use crate::Session;

    pub(crate) struct PayloadReceiver {
        rx: Receiver<Bytes>,
    }
    pub(crate) struct PayloadSender {
        codec: Codec,
        tx: Sender<Bytes>,
    }
    impl PayloadSender {
        pub(crate) async fn send(&mut self, message: Message) {
            self.send_many(vec![message]).await
        }
        pub(crate) async fn send_many(&mut self, messages: Vec<Message>) {
            let mut buf = BytesMut::new();

            for message in messages {
                self.codec.encode(message, &mut buf).unwrap();
            }

            self.tx.send(buf.freeze()).await.unwrap()
        }
    }
    impl Stream for PayloadReceiver {
        type Item = Result<Bytes, PayloadError>;

        fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            let opt = ready!(self.get_mut().rx.poll_recv(cx));

            Poll::Ready(opt.map(Ok))
        }
    }
    pub(crate) fn payload_pair(capacity: usize) -> (PayloadSender, Payload) {
        let (tx, rx) = tokio::sync::mpsc::channel(capacity);

        (
            PayloadSender {
                codec: Codec::new().client_mode(),
                tx,
            },
            Payload::Stream {
                payload: Box::pin(PayloadReceiver { rx }),
            },
        )
    }

    fn auto_pong_pair() -> (PayloadSender, Session, MessageStream, StreamingBody) {
        let (client, payload) = payload_pair(1);
        let (body, session, stream) = super::connection(payload, 1);
        (client, session, stream.auto_pong(), body)
    }

    fn next_frame(body: &mut StreamingBody) -> Bytes {
        body.next()
            .now_or_never()
            .expect("expected a queued frame")
            .expect("response ended before the queued frame")
            .unwrap()
    }

    #[tokio::test]
    async fn session_messages_take_priority_over_auto_pong() {
        let (mut client, mut session, mut stream, mut body) = auto_pong_pair();
        client.send(Message::Ping("auto".into())).await;
        assert!(stream.recv().now_or_never().is_none());

        // Both frames are ready before the first body poll, with the automatic reply ready first.
        assert!(matches!(session.text("x").now_or_never(), Some(Ok(()))));
        assert_eq!(next_frame(&mut body).as_ref(), b"\x81\x01x\x8a\x04auto");
        assert!(body.next().now_or_never().is_none());
    }

    #[tokio::test]
    async fn manual_pong_keeps_session_order_ahead_of_auto_pong() {
        let (mut client, payload) = payload_pair(1);
        let (mut body, mut session, stream) = super::connection(payload, 3);
        // The response may be polled before the application enables automatic replies.
        assert!(body.next().now_or_never().is_none());
        let mut stream = stream.auto_pong();
        client.send(Message::Ping("auto".into())).await;
        assert!(stream.recv().now_or_never().is_none());

        session.text("a").await.unwrap();
        session.pong(b"manual").await.unwrap();
        session.text("b").await.unwrap();
        assert_eq!(
            next_frame(&mut body).as_ref(),
            b"\x81\x01a\x8a\x06manual\x81\x01b\x8a\x04auto"
        );
    }

    #[tokio::test]
    async fn pending_auto_pong_does_not_reserve_session_capacity() {
        let (mut client, mut session, mut stream, mut body) = auto_pong_pair();
        session.text("x").await.unwrap();
        client.send(Message::Ping("auto".into())).await;
        assert!(stream.recv().now_or_never().is_none());

        let mut send = std::pin::pin!(session.text("y"));
        assert!(send.as_mut().now_or_never().is_none());
        let first = next_frame(&mut body);
        assert!(matches!(send.as_mut().now_or_never(), Some(Ok(()))));
        assert_eq!(first.as_ref(), b"\x81\x01x\x8a\x04auto");
        assert_eq!(next_frame(&mut body).as_ref(), b"\x81\x01y");
    }

    #[tokio::test]
    async fn pending_auto_pong_does_not_keep_session_alive() {
        let (mut client, mut session, mut stream, mut body) = auto_pong_pair();
        session.text("x").await.unwrap();
        client.send(Message::Ping("queued".into())).await;
        assert!(stream.recv().now_or_never().is_none());
        client.send(Message::Ping("pending".into())).await;

        // Cancel recv() with a full queue and leave the stream idle.
        assert!(stream.recv().now_or_never().is_none());
        drop(session);

        assert_eq!(next_frame(&mut body).as_ref(), b"\x81\x01x");
        assert!(matches!(body.next().now_or_never(), Some(None)));
    }

    #[tokio::test]
    async fn auto_pong_respects_sink_close_with_idle_clone() {
        let (mut client, mut session, mut stream, mut body) = auto_pong_pair();
        let _idle = session.clone();
        SinkExt::close(&mut session).await.unwrap();

        client.send(Message::Ping("late".into())).await;
        assert!(stream.recv().now_or_never().is_none());
        assert!(body.next().now_or_never().is_none());
    }

    #[tokio::test]
    async fn pending_auto_pong_respects_sink_close() {
        use std::{
            sync::{
                atomic::{AtomicBool, Ordering},
                Arc,
            },
            task::{Wake, Waker},
        };

        #[derive(Default)]
        struct WakeFlag(AtomicBool);

        impl Wake for WakeFlag {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let (mut client, mut session, mut stream, mut body) = auto_pong_pair();
        let _idle = session.clone();
        session.text("x").await.unwrap();
        client
            .send_many(vec![
                Message::Ping("queued".into()),
                Message::Ping("pending".into()),
                Message::Close(None),
            ])
            .await;
        // Replace the cancelled receive's waker with the current reader's waker.
        assert!(stream.recv().now_or_never().is_none());
        let flag = Arc::new(WakeFlag::default());
        let waker = Waker::from(flag.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(Pin::new(&mut stream).poll_next(&mut cx).is_pending());
        assert!(!flag.0.load(Ordering::Relaxed));

        SinkExt::close(&mut session).await.unwrap();
        assert!(flag.0.load(Ordering::Relaxed));

        // The buffered CLOSE must be available even though the queue is still full.
        assert!(matches!(
            stream.recv().now_or_never(),
            Some(Some(Ok(Message::Close(None))))
        ));
        assert_eq!(next_frame(&mut body).as_ref(), b"\x81\x01x\x8a\x06queued");
        assert!(body.next().now_or_never().is_none());
    }

    #[tokio::test]
    async fn dropping_stream_cancels_pending_auto_pong() {
        let (mut client, mut session, mut stream, mut body) = auto_pong_pair();
        client
            .send_many(vec![
                Message::Ping("one".into()),
                Message::Ping("two".into()),
            ])
            .await;
        assert!(stream.recv().now_or_never().is_none());

        assert_eq!(next_frame(&mut body).as_ref(), b"\x8a\x03one");
        drop(stream);

        assert!(matches!(session.text("y").now_or_never(), Some(Ok(()))));
        assert_eq!(next_frame(&mut body).as_ref(), b"\x81\x01y");
    }

    #[tokio::test]
    async fn session_close_takes_priority_over_auto_pong() {
        let (mut client, session, mut stream, mut body) = auto_pong_pair();
        client
            .send_many(vec![
                Message::Ping("one".into()),
                Message::Ping("two".into()),
            ])
            .await;
        assert!(stream.recv().now_or_never().is_none());

        assert!(matches!(session.close(None).now_or_never(), Some(Ok(()))));
        assert_eq!(next_frame(&mut body).as_ref(), b"\x88\x00");
        assert!(matches!(body.next().now_or_never(), Some(None)));
    }

    #[tokio::test]
    async fn auto_pong_drains_input_after_body_drop() {
        let (mut client, mut session, mut stream, body) = auto_pong_pair();
        session.text("x").await.unwrap();
        client
            .send_many(vec![
                Message::Ping("pending".into()),
                Message::Ping("late".into()),
                Message::Text("buffered".into()),
            ])
            .await;
        assert!(stream.recv().now_or_never().is_none());

        drop(body);
        assert!(
            matches!(stream.recv().now_or_never(), Some(Some(Ok(Message::Text(text)))) if text == "buffered")
        );
        assert!(matches!(stream.recv().now_or_never(), Some(None)));
    }

    #[tokio::test]
    async fn auto_pong_replies_while_waiting_for_data_until_close() {
        let (mut client, _session, mut stream, mut body) = auto_pong_pair();

        client.send(Message::Ping("hello".into())).await;
        assert!(stream.recv().now_or_never().is_none());
        assert_eq!(next_frame(&mut body).as_ref(), b"\x8a\x05hello");

        client.send(Message::Close(None)).await;
        assert!(matches!(
            stream.recv().await,
            Some(Ok(Message::Close(None)))
        ));

        client.send(Message::Ping("late".into())).await;
        drop(client);
        assert!(stream.recv().await.is_none());
        assert!(body.next().now_or_never().is_none());
    }

    #[tokio::test]
    async fn auto_pong_resumes_after_backpressure() {
        let (mut client, session, mut stream, mut body) = auto_pong_pair();

        client
            .send_many(vec![
                Message::Ping("one".into()),
                Message::Ping("two".into()),
                Message::Text("next".into()),
            ])
            .await;

        // Cancel recv() while the second PONG frame waits for space.
        assert!(stream.recv().now_or_never().is_none());
        assert_eq!(next_frame(&mut body).as_ref(), b"\x8a\x03one");

        assert!(matches!(stream.recv().await, Some(Ok(Message::Text(text))) if text == "next"));
        assert_eq!(next_frame(&mut body).as_ref(), b"\x8a\x03two");

        drop(session);
        assert!(matches!(body.next().now_or_never(), Some(None)));
    }

    #[tokio::test]
    async fn message_stream_yields_messages() {
        std::future::poll_fn(move |cx| {
            let (mut tx, rx) = payload_pair(8);
            let message_stream = MessageStream::new(rx);
            let mut stream = std::pin::pin!(message_stream);

            let messages = [
                Message::Binary(Bytes::from(vec![0, 1, 2, 3])),
                Message::Ping(Bytes::from(vec![3, 2, 1, 0])),
                Message::Close(None),
            ];

            for msg in messages {
                let poll = stream.as_mut().poll_next(cx);
                assert!(
                    poll.is_pending(),
                    "Stream should be pending when no messages are present {poll:?}"
                );

                let fut = tx.send(msg);
                let fut = std::pin::pin!(fut);

                assert!(fut.poll(cx).is_ready(), "Sending should not yield");
                assert!(
                    stream.as_mut().poll_next(cx).is_ready(),
                    "Stream should be ready"
                );
            }

            assert!(
                stream.as_mut().poll_next(cx).is_pending(),
                "Stream should be pending after processing messages"
            );

            Poll::Ready(())
        })
        .await
    }

    #[tokio::test]
    async fn message_stream_yields_consecutive_messages() {
        std::future::poll_fn(move |cx| {
            let (mut tx, rx) = payload_pair(8);
            let message_stream = MessageStream::new(rx);
            let mut stream = std::pin::pin!(message_stream);

            let messages = vec![
                Message::Binary(Bytes::from(vec![0, 1, 2, 3])),
                Message::Ping(Bytes::from(vec![3, 2, 1, 0])),
                Message::Close(None),
            ];

            let size = messages.len();

            let fut = tx.send_many(messages);
            let fut = std::pin::pin!(fut);
            assert!(fut.poll(cx).is_ready(), "Sending should not yield");

            for _ in 0..size {
                assert!(
                    stream.as_mut().poll_next(cx).is_ready(),
                    "Stream should be ready"
                );
            }

            assert!(
                stream.as_mut().poll_next(cx).is_pending(),
                "Stream should be pending after processing messages"
            );

            Poll::Ready(())
        })
        .await
    }

    #[tokio::test]
    async fn message_stream_closes() {
        std::future::poll_fn(move |cx| {
            let (tx, rx) = payload_pair(8);
            drop(tx);
            let message_stream = MessageStream::new(rx);
            let mut stream = std::pin::pin!(message_stream);

            let poll = stream.as_mut().poll_next(cx);
            assert!(
                matches!(poll, Poll::Ready(None)),
                "Stream should be ready when closing {poll:?}"
            );

            Poll::Ready(())
        })
        .await
    }

    #[tokio::test]
    async fn message_stream_closes_after_payload_error() {
        struct ErrorPayload {
            yielded_error: bool,
        }

        impl Stream for ErrorPayload {
            type Item = Result<Bytes, PayloadError>;

            fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
                let this = self.get_mut();

                if this.yielded_error {
                    Poll::Ready(None)
                } else {
                    this.yielded_error = true;

                    Poll::Ready(Some(Err(PayloadError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "simulated abrupt disconnect",
                    )))))
                }
            }
        }

        std::future::poll_fn(move |cx| {
            let payload = Payload::Stream {
                payload: Box::pin(ErrorPayload {
                    yielded_error: false,
                })
                    as Pin<Box<dyn Stream<Item = Result<Bytes, PayloadError>>>>,
            };
            let message_stream = MessageStream::new(payload);
            let mut stream = std::pin::pin!(message_stream);

            let poll = stream.as_mut().poll_next(cx);
            assert!(
                matches!(poll, Poll::Ready(Some(Err(ProtocolError::Io(_))))),
                "stream should surface payload error: {poll:?}"
            );

            let poll = stream.as_mut().poll_next(cx);
            assert!(
                matches!(poll, Poll::Ready(None)),
                "stream should terminate after payload error: {poll:?}"
            );

            Poll::Ready(())
        })
        .await
    }

    #[tokio::test]
    async fn message_stream_closes_when_response_body_drops() {
        struct PendingPayload;

        impl Stream for PendingPayload {
            type Item = Result<Bytes, PayloadError>;

            fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
                Poll::Pending
            }
        }

        std::future::poll_fn(move |cx| {
            let payload = Payload::Stream {
                payload: Box::pin(PendingPayload)
                    as Pin<Box<dyn Stream<Item = Result<Bytes, PayloadError>>>>,
            };
            let (response_body, _session, message_stream) = super::connection(payload, 1);
            let mut stream = std::pin::pin!(message_stream);

            let poll = stream.as_mut().poll_next(cx);
            assert!(
                poll.is_pending(),
                "stream should be pending before close signal: {poll:?}"
            );

            drop(response_body);

            let poll = stream.as_mut().poll_next(cx);
            assert!(
                matches!(poll, Poll::Ready(None)),
                "stream should terminate when response body drops: {poll:?}"
            );

            Poll::Ready(())
        })
        .await
    }

    #[tokio::test]
    async fn stream_produces_bytes_from_messages() {
        std::future::poll_fn(move |cx| {
            let (tx, rx) = tokio::sync::mpsc::channel(1);

            let stream = StreamingBody::new(rx);

            let messages = [
                Message::Binary(Bytes::from(vec![0, 1, 2, 3])),
                Message::Ping(Bytes::from(vec![3, 2, 1, 0])),
                Message::Close(None),
            ];

            let mut stream = std::pin::pin!(stream);

            for msg in messages {
                assert!(
                    stream.as_mut().poll_next(cx).is_pending(),
                    "Stream should be pending when no messages are present"
                );

                let fut = tx.send(msg);
                let fut = std::pin::pin!(fut);

                assert!(fut.poll(cx).is_ready(), "Sending should not yield");
                assert!(
                    stream.as_mut().poll_next(cx).is_ready(),
                    "Stream should be ready"
                );
            }

            assert!(
                matches!(stream.as_mut().poll_next(cx), Poll::Ready(None)),
                "stream should close after processing close message"
            );

            Poll::Ready(())
        })
        .await;
    }

    #[tokio::test]
    async fn stream_processes_many_consecutive_messages() {
        std::future::poll_fn(move |cx| {
            let (tx, rx) = tokio::sync::mpsc::channel(3);

            let stream = StreamingBody::new(rx);

            let messages = [
                Message::Binary(Bytes::from(vec![0, 1, 2, 3])),
                Message::Ping(Bytes::from(vec![3, 2, 1, 0])),
                Message::Close(None),
            ];

            let mut stream = std::pin::pin!(stream);

            assert!(stream.as_mut().poll_next(cx).is_pending());

            for msg in messages {
                let fut = tx.send(msg);
                let fut = std::pin::pin!(fut);
                assert!(fut.poll(cx).is_ready(), "Sending should not yield");
            }

            assert!(
                stream.as_mut().poll_next(cx).is_ready(),
                "Stream should be ready"
            );
            assert!(
                matches!(stream.as_mut().poll_next(cx), Poll::Ready(None)),
                "stream should close after processing close message"
            );

            Poll::Ready(())
        })
        .await;
    }

    #[tokio::test]
    async fn stream_closes_after_close_message_even_if_sender_alive() {
        std::future::poll_fn(move |cx| {
            let (tx, rx) = tokio::sync::mpsc::channel(1);

            let stream = StreamingBody::new(rx);
            let mut stream = std::pin::pin!(stream);

            assert!(
                stream.as_mut().poll_next(cx).is_pending(),
                "stream should start pending"
            );

            // Send a Close frame but keep the sender alive (e.g. a `Session` clone held elsewhere).
            {
                let fut = tx.send(Message::Close(None));
                let fut = std::pin::pin!(fut);
                assert!(fut.poll(cx).is_ready(), "Sending should not yield");
            }

            assert!(
                stream.as_mut().poll_next(cx).is_ready(),
                "stream should yield close frame bytes"
            );

            let poll = stream.as_mut().poll_next(cx);
            assert!(
                matches!(poll, Poll::Ready(None)),
                "stream should close after close frame even if sender is still alive"
            );

            Poll::Ready(())
        })
        .await;
    }

    #[tokio::test]
    async fn stream_closes() {
        std::future::poll_fn(move |cx| {
            let (tx, rx) = tokio::sync::mpsc::channel(3);

            drop(tx);
            let stream = StreamingBody::new(rx);

            let mut stream = std::pin::pin!(stream);

            let poll = stream.as_mut().poll_next(cx);

            assert!(
                matches!(poll, Poll::Ready(None)),
                "stream should close after dropped tx"
            );

            Poll::Ready(())
        })
        .await;
    }

    #[tokio::test]
    async fn stream_truncates_oversized_close_reason() {
        use actix_http::ws::{CloseCode, CloseReason, Frame};
        use futures_util::StreamExt as _;

        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let mut stream = StreamingBody::new(rx);

        let reason = CloseReason {
            code: CloseCode::Normal,
            description: Some("a".repeat(200)),
        };

        tx.send(Message::Close(Some(reason))).await.unwrap();

        let bytes = stream.next().await.unwrap().unwrap();

        assert_eq!(bytes[0], 0x88, "FIN + Close opcode");
        assert_eq!(bytes[1] & 0x80, 0, "server frames must not be masked");
        assert_eq!(
            (bytes[1] & 0x7F) as usize,
            2 + super::MAX_CLOSE_REASON_BYTES,
            "Close payload must be limited to 125 bytes (2-byte code + 123-byte reason)"
        );

        let mut buf = BytesMut::from(&bytes[..]);
        let mut codec = Codec::new().client_mode();

        let frame = codec.decode(&mut buf).unwrap().unwrap();
        match frame {
            Frame::Close(Some(reason)) => {
                assert_eq!(reason.code, CloseCode::Normal);
                let desc = reason.description.unwrap();
                assert_eq!(desc.len(), super::MAX_CLOSE_REASON_BYTES);
                assert_eq!(desc, "a".repeat(super::MAX_CLOSE_REASON_BYTES));
            }
            other => panic!("expected Close frame, got: {other:?}"),
        }

        assert!(buf.is_empty(), "should decode entire buffer");
    }

    #[tokio::test]
    async fn stream_truncates_close_reason_at_utf8_boundary() {
        use actix_http::ws::{CloseCode, CloseReason, Frame};
        use futures_util::StreamExt as _;

        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let mut stream = StreamingBody::new(rx);

        // Create a reason where truncating at 123 bytes would split a multi-byte UTF-8 character.
        let description = format!("{}{}b", "a".repeat(122), "\u{00E9}");
        assert!(description.len() > super::MAX_CLOSE_REASON_BYTES);

        let reason = CloseReason {
            code: CloseCode::Normal,
            description: Some(description),
        };

        tx.send(Message::Close(Some(reason))).await.unwrap();

        let bytes = stream.next().await.unwrap().unwrap();

        assert_eq!(bytes[0], 0x88, "FIN + Close opcode");
        assert_eq!(bytes[1] & 0x80, 0, "server frames must not be masked");
        assert!(
            (bytes[1] & 0x7F) <= 125,
            "control frames must have payload length <= 125"
        );

        let mut buf = BytesMut::from(&bytes[..]);
        let mut codec = Codec::new().client_mode();

        let frame = codec.decode(&mut buf).unwrap().unwrap();
        match frame {
            Frame::Close(Some(reason)) => {
                assert_eq!(reason.code, CloseCode::Normal);
                let desc = reason.description.unwrap();
                assert_eq!(desc, "a".repeat(122));
            }
            other => panic!("expected Close frame, got: {other:?}"),
        }

        assert!(buf.is_empty(), "should decode entire buffer");
    }

    #[tokio::test]
    async fn stream_truncates_oversized_ping_payload() {
        use actix_http::ws::Frame;
        use futures_util::StreamExt as _;

        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let mut stream = StreamingBody::new(rx);

        let payload = Bytes::from(vec![0xAA; 200]);
        let expected = payload.slice(..super::MAX_CONTROL_PAYLOAD_BYTES);

        tx.send(Message::Ping(payload)).await.unwrap();

        let bytes = stream.next().await.unwrap().unwrap();

        assert_eq!(bytes[0], 0x89, "FIN + PING opcode");
        assert_eq!(bytes[1] & 0x80, 0, "server frames must not be masked");
        assert_eq!(
            (bytes[1] & 0x7F) as usize,
            super::MAX_CONTROL_PAYLOAD_BYTES,
            "PING frame payload must be <= 125 bytes"
        );

        let mut buf = BytesMut::from(&bytes[..]);
        let mut codec = Codec::new().client_mode();

        let frame = codec.decode(&mut buf).unwrap().unwrap();
        match frame {
            Frame::Ping(pl) => {
                assert_eq!(pl, expected);
            }
            other => panic!("expected PING frame, got: {other:?}"),
        }

        assert!(buf.is_empty(), "should decode entire buffer");
    }

    #[tokio::test]
    async fn stream_truncates_oversized_pong_payload() {
        use actix_http::ws::Frame;
        use futures_util::StreamExt as _;

        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let mut stream = StreamingBody::new(rx);

        let payload = Bytes::from(vec![0xBB; 200]);
        let expected = payload.slice(..super::MAX_CONTROL_PAYLOAD_BYTES);

        tx.send(Message::Pong(payload)).await.unwrap();

        let bytes = stream.next().await.unwrap().unwrap();

        assert_eq!(bytes[0], 0x8A, "FIN + PONG opcode");
        assert_eq!(bytes[1] & 0x80, 0, "server frames must not be masked");
        assert_eq!(
            (bytes[1] & 0x7F) as usize,
            super::MAX_CONTROL_PAYLOAD_BYTES,
            "PONG frame payload must be <= 125 bytes"
        );

        let mut buf = BytesMut::from(&bytes[..]);
        let mut codec = Codec::new().client_mode();

        let frame = codec.decode(&mut buf).unwrap().unwrap();
        match frame {
            Frame::Pong(pl) => {
                assert_eq!(pl, expected);
            }
            other => panic!("expected PONG frame, got: {other:?}"),
        }

        assert!(buf.is_empty(), "should decode entire buffer");
    }
}
