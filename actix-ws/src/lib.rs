//! WebSockets for Actix Web.
//!
//! Use the [`WebSocket`] extractor to accept a connection. Return its response from the handler
//! and spawn a task to handle messages on the same worker. Use [`handle_shared_session()`] to send
//! messages from other threads. To move both the session and the incoming stream to another thread,
//! use [`SharedWebSocket`] or [`handle_shared()`].
//!
//! # Examples
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use actix_web::{get, HttpResponse};
//! use tokio::{task::spawn_local, time::interval};
//! use actix_ws::{AggregatedMessage, WebSocket};
//!
//! #[get("/ws")]
//! async fn ws(WebSocket { response, mut session, mut stream }: WebSocket) -> HttpResponse {
//!     // handle messages in a separate task
//!     spawn_local(async move {
//!         let mut interval = interval(Duration::from_secs(5));
//!
//!         loop {
//!             let message = tokio::select! {
//!                 // client sent message
//!                 message = stream.recv() => message,
//!
//!                 // send a heartbeat ping every five seconds
//!                 _ = interval.tick() => {
//!                     if session.ping(b"").await.is_err() {
//!                         // client has disconnected without warning
//!                         return;
//!                     }
//!
//!                     continue;
//!                 }
//!             };
//!
//!             let Some(Ok(message)) = message else {
//!                 break;
//!             };
//!
//!             match message {
//!                 AggregatedMessage::Text(text) => {
//!                     // echo text back to client
//!                     if session.text(text).await.is_err() {
//!                         return;
//!                     }
//!                 }
//!
//!                 AggregatedMessage::Ping(bytes) => {
//!                     let _ = session.pong(&bytes).await;
//!                 }
//!
//!                 AggregatedMessage::Close(reason) => {
//!                     let _ = session.close(reason).await;
//!                     return;
//!                 }
//!
//!                 _ => {}
//!             }
//!         }
//!
//!         let _ = session.close(None).await;
//!     });
//!
//!     // return the handshake response to complete the upgrade
//!     response
//! }
//! ```
//!
//! Use [`handle()`] to receive individual frames, or [`handle_with_protocols()`] to negotiate
//! subprotocols.

#![warn(missing_docs)]
#![doc(html_logo_url = "https://actix.rs/img/logo.png")]
#![doc(html_favicon_url = "https://actix.rs/favicon.ico")]
#![cfg_attr(docsrs, feature(doc_cfg))]

pub use actix_http::ws::{CloseCode, CloseReason, Item, Message, ProtocolError};
use actix_http::{
    body::{BodyStream, MessageBody},
    ws::handshake,
};
use actix_web::{http::header, web, HttpRequest, HttpResponse};
use tokio::sync::oneshot;

mod aggregated;
pub mod codec;
mod extract;
mod session;
mod stream;

pub use self::{
    aggregated::{AggregatedMessage, AggregatedMessageStream, SharedAggregatedMessageStream},
    extract::{SharedWebSocket, WebSocket},
    session::{Closed, Session, SharedSession},
    stream::{MessageStream, SharedMessageStream, StreamingBody},
};

/// Accepts a WebSocket connection on the current worker.
///
/// Use [`handle_with_protocols()`] to negotiate subprotocols or [`handle_shared()`] to move the
/// session and stream to another thread.
///
/// ```no_run
/// use std::io;
/// use actix_web::{middleware::Logger, web, App, HttpRequest, HttpServer, Responder};
/// use actix_ws::Message;
///
/// async fn ws(req: HttpRequest, body: web::Payload) -> actix_web::Result<impl Responder> {
///     let (response, mut session, mut msg_stream) = actix_ws::handle(&req, body)?;
///
///     actix_web::rt::spawn(async move {
///         while let Some(Ok(msg)) = msg_stream.recv().await {
///             match msg {
///                 Message::Ping(bytes) => {
///                     if session.pong(&bytes).await.is_err() {
///                         return;
///                     }
///                 }
///
///                 Message::Text(msg) => println!("Got text: {msg}"),
///                 _ => break,
///             }
///         }
///
///         let _ = session.close(None).await;
///     });
///
///     Ok(response)
/// }
///
/// #[tokio::main(flavor = "current_thread")]
/// async fn main() -> io::Result<()> {
///     HttpServer::new(move || {
///         App::new()
///             .route("/ws", web::get().to(ws))
///             .wrap(Logger::default())
///     })
///     .bind(("127.0.0.1", 8080))?
///     .run()
///     .await
/// }
/// ```
pub fn handle(
    req: &HttpRequest,
    body: web::Payload,
) -> Result<(HttpResponse, Session, MessageStream), actix_web::Error> {
    handle_with_protocols(req, body, &[])
}

/// Begin handling websocket traffic with optional sub-protocol negotiation.
///
/// The first protocol offered by the client in the `Sec-WebSocket-Protocol` header that also
/// appears in `protocols` is returned in the handshake response.
///
/// If there is no overlap, no `Sec-WebSocket-Protocol` header is set in the response.
pub fn handle_with_protocols(
    req: &HttpRequest,
    body: web::Payload,
    protocols: &[&str],
) -> Result<(HttpResponse, Session, MessageStream), actix_web::Error> {
    handle_payload(req, body.into_inner(), protocols, session::local_channel)
}

/// Accepts a WebSocket connection with a shared session and a worker-local frame stream.
///
/// Send the session or its clones to other threads. Keep the response and incoming stream on the
/// connection's worker.
pub fn handle_shared_session(
    req: &HttpRequest,
    body: web::Payload,
) -> Result<(HttpResponse, SharedSession, MessageStream), actix_web::Error> {
    handle_shared_session_with_protocols(req, body, &[])
}

/// Like [`handle_shared_session()`], with the subprotocol negotiation of [`handle_with_protocols()`].
pub fn handle_shared_session_with_protocols(
    req: &HttpRequest,
    body: web::Payload,
    protocols: &[&str],
) -> Result<(HttpResponse, SharedSession, MessageStream), actix_web::Error> {
    handle_payload(req, body.into_inner(), protocols, session::shared_channel)
}

/// Accepts a WebSocket connection with a session and frame stream that can move to another thread.
///
/// Keep the response on the worker. See [`SharedWebSocket`] for an example and runtime requirements.
pub fn handle_shared(
    req: &HttpRequest,
    body: web::Payload,
) -> Result<(HttpResponse, SharedSession, SharedMessageStream), actix_web::Error> {
    handle_shared_with_protocols(req, body, &[])
}

/// Like [`handle_shared()`], with the subprotocol negotiation of [`handle_with_protocols()`].
pub fn handle_shared_with_protocols(
    req: &HttpRequest,
    body: web::Payload,
    protocols: &[&str],
) -> Result<(HttpResponse, SharedSession, SharedMessageStream), actix_web::Error> {
    handle_shared_payload(req, body.into_inner(), protocols)
}

fn handle_shared_payload(
    req: &HttpRequest,
    body: actix_web::dev::Payload,
    protocols: &[&str],
) -> Result<(HttpResponse, SharedSession, SharedMessageStream), actix_web::Error> {
    let (response, session, stream) =
        handle_payload(req, body, protocols, session::shared_channel)?;

    Ok((response, session, stream.into_send_stream(16)))
}

fn handle_payload<S>(
    req: &HttpRequest,
    body: actix_web::dev::Payload,
    protocols: &[&str],
    channel: fn() -> (S, session::SessionReceiver),
) -> Result<(HttpResponse, S, MessageStream), actix_web::Error> {
    let mut response = handshake_with_protocols(req, protocols)?;
    let (session, rx) = channel();
    let (connection_closed_tx, connection_closed_rx) = oneshot::channel();

    Ok((
        response
            .message_body(
                BodyStream::new(
                    StreamingBody::new(rx).with_connection_close_signal(connection_closed_tx),
                )
                .boxed(),
            )?
            .into(),
        session,
        MessageStream::new(body).with_connection_close_signal(connection_closed_rx),
    ))
}

fn handshake_with_protocols(
    req: &HttpRequest,
    protocols: &[&str],
) -> Result<actix_http::ResponseBuilder, actix_http::ws::HandshakeError> {
    let mut response = handshake(req.head())?;

    if let Some(protocol) = select_protocol(req, protocols) {
        response.insert_header((header::SEC_WEBSOCKET_PROTOCOL, protocol));
    }

    Ok(response)
}

fn select_protocol<'a>(req: &'a HttpRequest, protocols: &[&str]) -> Option<&'a str> {
    for requested_protocols in req.headers().get_all(header::SEC_WEBSOCKET_PROTOCOL) {
        let Ok(requested_protocols) = requested_protocols.to_str() else {
            continue;
        };

        for requested_protocol in requested_protocols.split(',').map(str::trim) {
            if requested_protocol.is_empty() {
                continue;
            }

            if protocols.contains(&requested_protocol) {
                return Some(requested_protocol);
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use actix_web::{
        http::header::{self, HeaderValue},
        test::TestRequest,
        HttpRequest,
    };

    use super::handshake_with_protocols;

    fn ws_request(protocols: Option<&'static str>) -> HttpRequest {
        let mut req = TestRequest::default()
            .insert_header((header::UPGRADE, HeaderValue::from_static("websocket")))
            .insert_header((header::CONNECTION, HeaderValue::from_static("upgrade")))
            .insert_header((
                header::SEC_WEBSOCKET_VERSION,
                HeaderValue::from_static("13"),
            ))
            .insert_header((
                header::SEC_WEBSOCKET_KEY,
                HeaderValue::from_static("x3JJHMbDL1EzLkh9GBhXDw=="),
            ));

        if let Some(protocols) = protocols {
            req = req.insert_header((header::SEC_WEBSOCKET_PROTOCOL, protocols));
        }

        req.to_http_request()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn shared_session_sends_while_stream_stays_local() {
        use actix_web::{body::to_bytes, web, FromRequest as _};

        let req = ws_request(Some("chat"));
        let payload = web::Payload::extract(&req).await.unwrap();
        let (response, mut session, mut stream) =
            super::handle_shared_session_with_protocols(&req, payload, &["chat"]).unwrap();

        assert_eq!(
            response
                .headers()
                .get(header::SEC_WEBSOCKET_PROTOCOL)
                .unwrap(),
            "chat"
        );

        let worker = std::thread::current().id();
        tokio::spawn(async move {
            assert_ne!(worker, std::thread::current().id());
            session.text("hello").await.unwrap();
            session.close(None).await.unwrap();
        })
        .await
        .unwrap();

        let bytes = to_bytes(response.into_body()).await.unwrap();
        assert_eq!(&bytes[..], b"\x81\x05hello\x88\x00");
        assert!(stream.recv().await.is_none());
    }

    #[test]
    fn handshake_selects_first_supported_client_protocol() {
        let req = ws_request(Some("p1,p2,p3"));

        let response = handshake_with_protocols(&req, &["p3", "p2"])
            .unwrap()
            .finish();

        assert_eq!(
            response.headers().get(header::SEC_WEBSOCKET_PROTOCOL),
            Some(&HeaderValue::from_static("p2")),
        );
    }

    #[test]
    fn handshake_omits_protocol_header_without_overlap() {
        let req = ws_request(Some("p1,p2,p3"));

        let response = handshake_with_protocols(&req, &["graphql"])
            .unwrap()
            .finish();

        assert!(response
            .headers()
            .get(header::SEC_WEBSOCKET_PROTOCOL)
            .is_none());
    }

    #[test]
    fn handshake_supports_multiple_protocol_headers() {
        let req = TestRequest::default()
            .insert_header((header::UPGRADE, HeaderValue::from_static("websocket")))
            .insert_header((header::CONNECTION, HeaderValue::from_static("upgrade")))
            .insert_header((
                header::SEC_WEBSOCKET_VERSION,
                HeaderValue::from_static("13"),
            ))
            .insert_header((
                header::SEC_WEBSOCKET_KEY,
                HeaderValue::from_static("x3JJHMbDL1EzLkh9GBhXDw=="),
            ))
            .append_header((header::SEC_WEBSOCKET_PROTOCOL, "p1"))
            .append_header((header::SEC_WEBSOCKET_PROTOCOL, "p2"))
            .to_http_request();

        let response = handshake_with_protocols(&req, &["p2"]).unwrap().finish();

        assert_eq!(
            response.headers().get(header::SEC_WEBSOCKET_PROTOCOL),
            Some(&HeaderValue::from_static("p2")),
        );
    }
}
