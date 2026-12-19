//! WebSockets for Actix Web.
//!
//! Use the [`WebSocket`] extractor to accept a connection. Return its response from the handler
//! and spawn a task to handle messages. Call [`AggregatedMessageStream::auto_pong()`] to reply to
//! PING frames automatically as you read messages.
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
//! async fn ws(WebSocket { response, mut session, stream }: WebSocket) -> HttpResponse {
//!     // handle messages in a separate task
//!     spawn_local(async move {
//!         let mut stream = stream.auto_pong();
//!         let mut interval = interval(Duration::from_secs(5));
//!
//!         loop {
//!             let message = tokio::select! {
//!                 // client sent message
//!                 message = stream.recv() => message,
//!
//!                 // send a PING frame every five seconds as a heartbeat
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

mod aggregated;
pub mod codec;
mod extract;
mod session;
mod stream;

pub use self::{
    aggregated::{AggregatedMessage, AggregatedMessageStream},
    extract::WebSocket,
    session::{Closed, Session},
    stream::{MessageStream, StreamingBody},
};

/// Begin handling websocket traffic
///
/// To negotiate sub-protocols via `Sec-WebSocket-Protocol`, use [`handle_with_protocols()`].
/// To reply to PING frames automatically, use [`MessageStream::auto_pong()`].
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
    handle_payload(req, body.into_inner(), protocols)
}

fn handle_payload(
    req: &HttpRequest,
    body: actix_web::dev::Payload,
    protocols: &[&str],
) -> Result<(HttpResponse, Session, MessageStream), actix_web::Error> {
    let mut response = handshake_with_protocols(req, protocols)?;
    let (response_body, session, stream) = stream::connection(body, 32);

    Ok((
        response
            .message_body(BodyStream::new(response_body).boxed())?
            .into(),
        session,
        stream,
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

    use super::{handle_payload, handshake_with_protocols, AggregatedMessage, Item, Message};
    use crate::stream::tests::payload_pair;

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

    #[tokio::test]
    async fn pings_are_manual_by_default() {
        let (mut client, payload) = payload_pair(1);
        let (response, session, mut stream) =
            handle_payload(&ws_request(None), payload, &[]).unwrap();

        client.send(Message::Ping("hello".into())).await;
        assert!(matches!(stream.recv().await, Some(Ok(Message::Ping(bytes))) if bytes == "hello"));

        session.close(None).await.unwrap();
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap();
        assert_eq!(body.as_ref(), b"\x88\x00");
    }

    #[tokio::test]
    async fn auto_pong_during_continuation() {
        use std::{future::poll_fn, pin::Pin};

        use actix_web::body::MessageBody as _;
        use futures_util::FutureExt as _;

        let (mut client, payload) = payload_pair(1);
        let (response, session, stream) = handle_payload(&ws_request(None), payload, &[]).unwrap();
        let mut body = response.into_body();
        let mut stream = stream.aggregate_continuations().auto_pong();

        client
            .send_many(vec![
                Message::Continuation(Item::FirstText("he".into())),
                Message::Ping(b"\xff\x00"[..].into()),
                Message::Ping(Default::default()),
            ])
            .await;

        // The replies must be ready before the client sends the final fragment.
        assert!(stream.recv().now_or_never().is_none());
        let replies = poll_fn(|cx| Pin::new(&mut body).poll_next(cx))
            .now_or_never()
            .expect("expected automatic replies")
            .unwrap()
            .unwrap();
        assert_eq!(replies.as_ref(), b"\x8a\x02\xff\x00\x8a\x00");

        client
            .send_many(vec![
                Message::Continuation(Item::Last("llo".into())),
                Message::Pong("heartbeat".into()),
                Message::Close(None),
            ])
            .await;

        assert_eq!(
            stream.recv().await.unwrap().unwrap(),
            AggregatedMessage::Text("hello".into())
        );
        assert_eq!(
            stream.recv().await.unwrap().unwrap(),
            AggregatedMessage::Pong("heartbeat".into())
        );
        assert_eq!(
            stream.recv().await.unwrap().unwrap(),
            AggregatedMessage::Close(None)
        );

        session.close(None).await.unwrap();
        let body = actix_web::body::to_bytes(body).await.unwrap();
        assert_eq!(body.as_ref(), b"\x88\x00");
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
