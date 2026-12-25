use std::future::{ready, Ready};

use actix_web::{dev::Payload, Error, FromRequest, HttpRequest, HttpResponse};

use crate::{
    handle_payload, handle_shared_payload, session, AggregatedMessageStream, Session,
    SharedAggregatedMessageStream, SharedSession,
};

/// Extracts an upgraded WebSocket connection.
///
/// Return `response` from the handler to complete the upgrade, and move `session` and `stream` into
/// a task to process messages. Extraction alone does not send the response or start a task.
///
/// Both halves stay on the worker. Use [`SharedWebSocket`] to move the session and stream to a
/// different thread.
///
/// The extractor accepts frames up to 1 MiB and aggregates fragmented messages up to 2 MiB.
/// Use [`handle()`](crate::handle) to receive individual frames or change these limits.
///
/// This extractor takes ownership of the request payload, so it cannot be combined with another
/// body extractor.
///
/// For subprotocol negotiation, use [`handle_with_protocols()`] instead.
///
/// # Errors
///
/// Failed WebSocket handshakes return an error during extraction:
///
/// - `405 Method Not Allowed` if the request method is not `GET`.
/// - `426 Upgrade Required` if the WebSocket version is unsupported.
/// - `400 Bad Request` for other missing or invalid handshake headers.
///
/// # Examples
///
/// ```no_run
/// use actix_web::{HttpResponse, rt};
/// use actix_ws::{AggregatedMessage, WebSocket};
///
/// async fn ws(WebSocket { response, mut session, mut stream }: WebSocket) -> HttpResponse {
///     rt::spawn(async move {
///         while let Some(Ok(message)) = stream.recv().await {
///             match message {
///                 AggregatedMessage::Ping(bytes) => {
///                     if session.pong(&bytes).await.is_err() {
///                         return;
///                     }
///                 }
///                 AggregatedMessage::Close(reason) => {
///                     let _ = session.close(reason).await;
///                     return;
///                 }
///                 _ => {}
///             }
///         }
///
///         let _ = session.close(None).await;
///     });
///
///     response
/// }
/// ```
///
/// [`handle_with_protocols()`]: crate::handle_with_protocols
pub struct WebSocket {
    /// Handshake response that the handler must return to complete the upgrade.
    pub response: HttpResponse,

    /// Session used to send messages to the client.
    pub session: Session,

    /// Stream of messages from the client, with continuations aggregated.
    pub stream: AggregatedMessageStream,
}

impl FromRequest for WebSocket {
    type Error = Error;
    type Future = Ready<Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, payload: &mut Payload) -> Self::Future {
        ready(
            handle_payload(req, payload.take(), &[], session::local_channel).map(
                |(response, session, stream)| Self {
                    response,
                    session,
                    stream: stream.aggregate_continuations(),
                },
            ),
        )
    }
}

/// Extracts a WebSocket with a [`Send`] session and incoming message stream.
///
/// Return the response on the original worker. Move both halves to another runtime to distribute
/// message processing across threads. Each Actix Web worker has its own single-threaded runtime,
/// so capture the handle of a multi-threaded runtime before starting the server.
///
/// A local task forwards up to 16 payload chunks at a time. The receiving task decodes frames and
/// aggregates messages with the same limits as [`WebSocket`]. Extraction requires a local runtime,
/// as provided by Actix Web workers. Use [`handle_shared()`](crate::handle_shared) for individual
/// frames.
///
/// ```no_run
/// use actix_web::{web, HttpResponse};
/// use actix_ws::{AggregatedMessage, SharedWebSocket};
/// use tokio::runtime::Handle;
///
/// async fn ws(ws: SharedWebSocket, pool: web::Data<Handle>) -> HttpResponse {
///     let SharedWebSocket { response, mut session, mut stream } = ws;
///
///     pool.spawn(async move {
///         while let Some(Ok(msg)) = stream.recv().await {
///             match msg {
///                 AggregatedMessage::Ping(bytes) => {
///                     if session.pong(&bytes).await.is_err() {
///                         return;
///                     }
///                 }
///                 AggregatedMessage::Close(reason) => {
///                     let _ = session.close(reason).await;
///                     return;
///                 }
///                 _ => {}
///             }
///         }
///
///         let _ = session.close(None).await;
///     });
///
///     response
/// }
/// ```
pub struct SharedWebSocket {
    /// Handshake response to return from the handler.
    pub response: HttpResponse,

    /// Session that can send messages from other threads.
    pub session: SharedSession,

    /// Stream of complete messages that can move to another thread.
    pub stream: SharedAggregatedMessageStream,
}

impl FromRequest for SharedWebSocket {
    type Error = Error;
    type Future = Ready<Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, payload: &mut Payload) -> Self::Future {
        ready(
            handle_shared_payload(req, payload.take(), &[]).map(|(response, session, stream)| {
                Self {
                    response,
                    session,
                    stream: stream.aggregate_continuations(),
                }
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use actix_web::{
        body::to_bytes,
        http::{header, StatusCode},
        test, web, App, FromRequest, HttpResponse,
    };

    use super::{SharedWebSocket, WebSocket};

    fn fragmented_text() -> test::TestRequest {
        test::TestRequest::get()
            .insert_header((header::UPGRADE, "websocket"))
            .insert_header((header::CONNECTION, "upgrade"))
            .insert_header((header::SEC_WEBSOCKET_VERSION, "13"))
            .insert_header((header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ=="))
            // Masked text and continuation frames containing "h" and "i".
            .set_payload(web::Bytes::from_static(&[
                0x01,
                0x81,
                1,
                2,
                3,
                4,
                b'h' ^ 1,
                0x80,
                0x81,
                1,
                2,
                3,
                4,
                b'i' ^ 1,
            ]))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shared_halves_work_on_another_thread() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let (req, mut payload) = fragmented_text().to_http_parts();
                let SharedWebSocket {
                    response,
                    mut session,
                    mut stream,
                } = SharedWebSocket::from_request(&req, &mut payload)
                    .await
                    .unwrap();
                let worker = std::thread::current().id();

                tokio::spawn(async move {
                    assert_ne!(worker, std::thread::current().id());
                    let Some(Ok(crate::AggregatedMessage::Text(text))) = stream.recv().await else {
                        panic!("expected a complete text message");
                    };
                    assert_eq!(text, "hi");
                    assert!(stream.recv().await.is_none());

                    session.text(text).await.unwrap();
                    session.close(None).await.unwrap();
                })
                .await
                .unwrap();

                let body = to_bytes(response.into_body()).await.unwrap();
                assert_eq!(body.as_ref(), b"\x81\x02hi\x88\x00");
            })
            .await;
    }

    #[cfg(feature = "serde-json")]
    #[tokio::test(flavor = "local")]
    async fn shared_protocol_and_codec_round_trip() {
        use crate::codec::{CodecMessage, JsonCodec};

        let (req, mut payload) = fragmented_text()
            .insert_header((header::SEC_WEBSOCKET_PROTOCOL, "chat, json"))
            // Masked text frame containing the JSON number 7.
            .set_payload(web::Bytes::from_static(&[0x81, 0x81, 1, 2, 3, 4, b'7' ^ 1]))
            .to_http_parts();
        let body = web::Payload::from_request(&req, &mut payload)
            .await
            .unwrap();
        let (response, session, stream) =
            crate::handle_shared_with_protocols(&req, body, &["json"]).unwrap();

        assert_eq!(
            response
                .headers()
                .get(header::SEC_WEBSOCKET_PROTOCOL)
                .unwrap(),
            "json"
        );

        let mut session = session.with_codec::<u32, _>(JsonCodec::new());
        let mut stream = stream.with_codec::<u32, _>(JsonCodec::new());

        tokio::spawn(async move {
            let Some(Ok(CodecMessage::Item(value))) = stream.recv().await else {
                panic!("expected a JSON number");
            };
            session.send(&(value + 1)).await.unwrap();
            session.close(None).await.unwrap();
        })
        .await
        .unwrap();

        let body = to_bytes(response.into_body()).await.unwrap();
        assert_eq!(body.as_ref(), b"\x81\x018\x88\x00");
    }

    #[tokio::test(flavor = "local")]
    async fn extractor_connects_payload_and_session() {
        let (req, mut payload) = fragmented_text().to_http_parts();

        let WebSocket {
            response,
            mut session,
            mut stream,
        } = WebSocket::from_request(&req, &mut payload).await.unwrap();

        assert!(matches!(payload, actix_web::dev::Payload::None));
        assert!(
            matches!(stream.recv().await, Some(Ok(crate::AggregatedMessage::Text(text))) if text == "hi")
        );

        session.text("hello").await.unwrap();
        session.close(None).await.unwrap();

        let body = to_bytes(response.into_body()).await.unwrap();
        assert_eq!(body.as_ref(), b"\x81\x05hello\x88\x00");
    }

    async fn upgrade(ws: WebSocket) -> HttpResponse {
        ws.response
    }

    #[tokio::test(flavor = "local")]
    async fn extractor_accepts_websocket_handshake() {
        let app = test::init_service(App::new().route("/", web::get().to(upgrade))).await;
        let req = test::TestRequest::get()
            .insert_header((header::UPGRADE, "websocket"))
            .insert_header((header::CONNECTION, "upgrade"))
            .insert_header((header::SEC_WEBSOCKET_VERSION, "13"))
            .insert_header((header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ=="))
            .to_request();

        let response = test::call_service(&app, req).await;

        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        assert_eq!(
            response
                .headers()
                .get(header::SEC_WEBSOCKET_ACCEPT)
                .unwrap(),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[tokio::test(flavor = "local")]
    async fn extractor_rejects_invalid_handshake_before_handler() {
        let app = test::init_service(App::new().route(
            "/",
            web::get().to(|_: WebSocket| async {
                panic!("invalid handshake reached handler");
                #[allow(unreachable_code)]
                HttpResponse::Ok().finish()
            }),
        ))
        .await;

        let response = test::call_service(&app, test::TestRequest::get().to_request()).await;

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}
