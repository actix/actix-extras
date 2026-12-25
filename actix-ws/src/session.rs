use std::{
    fmt,
    future::poll_fn,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Poll},
};

use actix_http::ws::{CloseReason, Item, Message};
use actix_web::web::Bytes;
use bytestring::ByteString;
use futures_sink::Sink;
use futures_util::task::AtomicWaker;
use tokio_util::sync::PollSender;

// RFC 6455: Control frames MUST have payload length <= 125 bytes.
// Close payload is: 2-byte close code + optional UTF-8 reason, therefore the reason is <= 123 bytes.
// ref. https://www.rfc-editor.org/info/rfc6455/#section-5.5
const MAX_CONTROL_PAYLOAD_BYTES: usize = 125;
const MAX_CLOSE_REASON_BYTES: usize = MAX_CONTROL_PAYLOAD_BYTES - 2;

mod local;

use self::local::{LocalReceiver, LocalSender};

/// A handle for sending messages to the WebSocket client.
///
/// A session and its clones stay on the connection's worker. Use [`SharedSession`] to send from
/// other threads. Both session types implement [`Sink<Message>`] and buffer up to 32 messages.
#[derive(Clone)]
pub struct Session<S = LocalSender> {
    inner: S,
}

/// A session that can be cloned and sent to other threads.
///
/// Use [`handle_shared_session()`](crate::handle_shared_session) to keep the stream on the worker
/// or [`SharedWebSocket`](crate::SharedWebSocket) to move both halves to another thread.
pub type SharedSession = Session<SharedSender>;

#[derive(Clone)]
pub struct SharedSender {
    inner: PollSender<Message>,
    state: Arc<SharedState>,
}

#[derive(Default)]
pub(crate) struct SharedState {
    closed: AtomicBool,
    receiver: AtomicWaker,
}

pub(crate) enum SessionReceiver {
    Local(LocalReceiver),
    Shared(tokio::sync::mpsc::Receiver<Message>, Arc<SharedState>),
}

impl SessionReceiver {
    pub(crate) fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Option<Message>> {
        match self {
            Self::Local(rx) => futures_core::Stream::poll_next(Pin::new(rx), cx),
            Self::Shared(rx, state) => {
                if let Poll::Ready(item) = rx.poll_recv(cx) {
                    return Poll::Ready(item);
                }

                // Sink::poll_close() must wake the body even if an idle clone owns a sender.
                state.receiver.register(cx.waker());
                if state.closed.load(Ordering::Acquire) {
                    // A final message may have arrived between polling and observing the close.
                    Poll::Ready(rx.try_recv().ok())
                } else {
                    Poll::Pending
                }
            }
        }
    }
}

impl Drop for SessionReceiver {
    fn drop(&mut self) {
        if let Self::Shared(_, state) = self {
            state.receiver.take();
        }
    }
}

pub(crate) fn local_channel() -> (Session, SessionReceiver) {
    let (inner, rx) = local::channel(32);
    (Session { inner }, SessionReceiver::Local(rx))
}

pub(crate) fn shared_channel() -> (SharedSession, SessionReceiver) {
    let (tx, rx) = tokio::sync::mpsc::channel(32);
    let state = Arc::<SharedState>::default();
    let inner = SharedSender {
        inner: PollSender::new(tx),
        state: state.clone(),
    };

    (Session { inner }, SessionReceiver::Shared(rx, state))
}

/// The error representing a closed websocket session
#[derive(Debug)]
pub struct Closed;

impl fmt::Display for Closed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Session is closed")
    }
}

impl std::error::Error for Closed {}

impl<S: Sink<Message, Error = Closed> + Unpin> Session<S> {
    async fn send_message(&mut self, msg: Message) -> Result<(), Closed> {
        poll_fn(|cx| Pin::new(&mut *self).poll_ready(cx)).await?;
        Pin::new(&mut *self).start_send(msg)
    }

    /// Sends text into the WebSocket.
    ///
    /// ```no_run
    /// # use actix_ws::Session;
    /// # async fn test(mut session: Session) {
    /// if session.text("Some text").await.is_err() {
    ///     // session closed
    /// }
    /// # }
    /// ```
    pub async fn text(&mut self, msg: impl Into<ByteString>) -> Result<(), Closed> {
        self.send_message(Message::Text(msg.into())).await
    }

    /// Sends raw bytes into the WebSocket.
    ///
    /// ```no_run
    /// # use actix_ws::Session;
    /// # async fn test(mut session: Session) {
    /// if session.binary(&b"some bytes"[..]).await.is_err() {
    ///     // session closed
    /// }
    /// # }
    /// ```
    pub async fn binary(&mut self, msg: impl Into<Bytes>) -> Result<(), Closed> {
        self.send_message(Message::Binary(msg.into())).await
    }

    /// Pings the client.
    ///
    /// For many applications, it will be important to send regular pings to keep track of if the
    /// client has disconnected
    ///
    /// Ping payloads longer than 125 bytes are truncated to comply with RFC 6455 control frame
    /// size limits.
    ///
    /// ```no_run
    /// # use actix_ws::Session;
    /// # async fn test(mut session: Session) {
    /// if session.ping(b"").await.is_err() {
    ///     // session is closed
    /// }
    /// # }
    /// ```
    pub async fn ping(&mut self, msg: &[u8]) -> Result<(), Closed> {
        let msg = if msg.len() > MAX_CONTROL_PAYLOAD_BYTES {
            &msg[..MAX_CONTROL_PAYLOAD_BYTES]
        } else {
            msg
        };
        self.send_message(Message::Ping(Bytes::copy_from_slice(msg)))
            .await
    }

    /// Pongs the client.
    ///
    /// Pong payloads longer than 125 bytes are truncated to comply with RFC 6455 control frame
    /// size limits.
    ///
    /// ```no_run
    /// # use actix_ws::{Message, Session};
    /// # async fn test(mut session: Session, msg: Message) {
    /// match msg {
    ///     Message::Ping(bytes) => {
    ///         let _ = session.pong(&bytes).await;
    ///     }
    ///     _ => (),
    /// }
    /// # }
    pub async fn pong(&mut self, msg: &[u8]) -> Result<(), Closed> {
        let msg = if msg.len() > MAX_CONTROL_PAYLOAD_BYTES {
            &msg[..MAX_CONTROL_PAYLOAD_BYTES]
        } else {
            msg
        };
        self.send_message(Message::Pong(Bytes::copy_from_slice(msg)))
            .await
    }

    /// Manually controls sending continuations.
    ///
    /// Be wary of this method. Continuations represent multiple frames that, when combined, are
    /// presented as a single message. They are useful when the entire contents of a message are
    /// not available all at once. However, continuations MUST NOT be interrupted by other Text or
    /// Binary messages. Control messages such as Ping, Pong, or Close are allowed to interrupt a
    /// continuation.
    ///
    /// Continuations must be initialized with a First variant, and must be terminated by a Last
    /// variant, with only Continue variants sent in between.
    ///
    /// ```no_run
    /// # use actix_ws::{Item, Session};
    /// # async fn test(mut session: Session) -> Result<(), Box<dyn std::error::Error>> {
    /// session.continuation(Item::FirstText("Hello".into())).await?;
    /// session.continuation(Item::Continue(b", World"[..].into())).await?;
    /// session.continuation(Item::Last(b"!"[..].into())).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn continuation(&mut self, msg: Item) -> Result<(), Closed> {
        self.send_message(Message::Continuation(msg)).await
    }

    /// Sends a close message, and consumes the session.
    ///
    /// All clones will return `Err(Closed)` if used after this call.
    ///
    /// Close reason descriptions longer than 123 bytes are truncated to comply with RFC 6455
    /// control frame size limits.
    ///
    /// ```no_run
    /// # use actix_ws::{Closed, Session};
    /// # async fn test(mut session: Session) -> Result<(), Closed> {
    /// session.close(None).await
    /// # }
    /// ```
    pub async fn close(mut self, reason: Option<CloseReason>) -> Result<(), Closed> {
        let mut reason = reason;

        if let Some(reason) = reason.as_mut() {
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

        self.send_message(Message::Close(reason)).await?;
        poll_fn(|cx| Pin::new(&mut self).poll_close(cx)).await
    }
}

impl<S: Sink<Message, Error = Closed> + Unpin> Sink<Message> for Session<S> {
    type Error = Closed;

    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Closed>> {
        Pin::new(&mut self.inner).poll_ready(cx)
    }

    fn start_send(mut self: Pin<&mut Self>, item: Message) -> Result<(), Closed> {
        Pin::new(&mut self.inner).start_send(item)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Closed>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Closed>> {
        Pin::new(&mut self.inner).poll_close(cx)
    }
}

impl Sink<Message> for SharedSender {
    type Error = Closed;

    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Closed>> {
        if self.state.closed.load(Ordering::Acquire) {
            return Poll::Ready(Err(Closed));
        }

        self.inner.poll_reserve(cx).map_err(|_| Closed)
    }

    fn start_send(mut self: Pin<&mut Self>, item: Message) -> Result<(), Closed> {
        if self.state.closed.load(Ordering::Acquire) {
            return Err(Closed);
        }

        self.inner.send_item(item).map_err(|_| Closed)
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Closed>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Closed>> {
        self.state.closed.store(true, Ordering::Release);
        self.state.receiver.wake();
        self.inner.close();
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use std::{future::poll_fn, pin::Pin};

    use actix_http::ws::Message;
    use futures_sink::Sink;
    use futures_util::{FutureExt as _, SinkExt};

    use super::{local_channel, shared_channel};

    #[tokio::test]
    async fn local_clones_share_capacity_and_release_unused_reservations() {
        let (mut session, mut rx) = local_channel();
        let mut other = session.clone();

        for i in 0..31 {
            session.text(i.to_string()).await.unwrap();
        }

        poll_fn(|cx| Pin::new(&mut session).poll_ready(cx))
            .await
            .unwrap();
        let mut send = std::pin::pin!(other.text("last"));
        assert!(futures_util::poll!(&mut send).is_pending());

        drop(session);
        send.await.unwrap();

        for i in 0..31 {
            assert_eq!(
                poll_fn(|cx| rx.poll_recv(cx)).await.unwrap(),
                Message::Text(i.to_string().into())
            );
        }
        assert_eq!(
            poll_fn(|cx| rx.poll_recv(cx)).await.unwrap(),
            Message::Text("last".into())
        );
    }

    #[tokio::test]
    async fn local_sink_close_drains_with_idle_clone() {
        let (mut session, mut rx) = local_channel();
        let mut idle = session.clone();
        session.send(Message::Ping("ping".into())).await.unwrap();

        SinkExt::close(&mut session).await.unwrap();
        assert_eq!(
            poll_fn(|cx| rx.poll_recv(cx)).await.unwrap(),
            Message::Ping("ping".into())
        );
        assert_eq!(poll_fn(|cx| rx.poll_recv(cx)).now_or_never(), Some(None));
        assert!(idle.text("closed").await.is_err());
    }

    #[tokio::test]
    async fn dropping_local_receiver_wakes_blocked_senders() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        use futures_util::task::{waker, ArcWake};

        #[derive(Default)]
        struct Counter(AtomicUsize);

        impl ArcWake for Counter {
            fn wake_by_ref(counter: &Arc<Self>) {
                counter.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let counter = Arc::<Counter>::default();
        let waker = waker(counter.clone());
        let mut cx = std::task::Context::from_waker(&waker);

        let (mut session, rx) = local_channel();
        for _ in 0..32 {
            session.text("queued").await.unwrap();
        }

        let mut other = session.clone();
        assert!(Pin::new(&mut session).poll_ready(&mut cx).is_pending());
        assert!(Pin::new(&mut other).poll_ready(&mut cx).is_pending());

        drop(rx);
        assert_eq!(counter.0.load(Ordering::Relaxed), 2);
        assert!(session.text("closed").await.is_err());
        assert!(other.text("closed").await.is_err());
    }

    #[tokio::test]
    async fn session_implements_sink() {
        let (mut session, mut rx) = shared_channel();

        session
            .send(Message::Text("hello from sink".into()))
            .await
            .unwrap();

        match poll_fn(|cx| rx.poll_recv(cx)).await {
            Some(Message::Text(msg)) => {
                let text: &str = msg.as_ref();
                assert_eq!(text, "hello from sink");
            }
            other => panic!("expected text frame, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn sink_close_closes_all_clones() {
        let (mut session, mut rx) = shared_channel();
        let mut clone = session.clone();

        SinkExt::close(&mut session).await.unwrap();
        assert_eq!(poll_fn(|cx| rx.poll_recv(cx)).now_or_never(), Some(None));
        assert!(clone.text("should fail").await.is_err());
    }

    #[tokio::test]
    async fn close_sends_close_frame_and_closes_all_clones() {
        let (session, mut rx) = shared_channel();
        let mut clone = session.clone();

        session.close(None).await.unwrap();
        assert!(clone.text("should fail").await.is_err());

        match poll_fn(|cx| rx.poll_recv(cx)).await {
            Some(Message::Close(None)) => {}
            other => panic!("expected close frame, got: {other:?}"),
        }
    }
}
