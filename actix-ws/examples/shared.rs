//! One chat room with two ways to share a WebSocket. Open <http://127.0.0.1:8080/session/> and
//! <http://127.0.0.1:8080/socket/> in separate tabs. Messages from either tab appear in both.

use std::{io, sync::Mutex};

use actix_web::{web, App, HttpRequest, HttpResponse, HttpServer};
use actix_ws::{AggregatedMessage, ProtocolError, SharedSession, SharedWebSocket};
use futures_util::{future::join_all, Stream, StreamExt as _};
use slab::Slab;
use tokio::runtime::Handle;

type Room = web::Data<Mutex<Slab<SharedSession>>>;

// Only the sender needs to cross threads. Read messages on the connection's worker.
async fn shared_session(
    req: HttpRequest,
    body: web::Payload,
    room: Room,
) -> actix_web::Result<HttpResponse> {
    let (response, session, stream) = actix_ws::handle_shared_session(&req, body)?;

    actix_web::rt::spawn(chat(room, session, stream.aggregate_continuations()));

    Ok(response)
}

// Move both halves to the Tokio pool. Return the response on the connection's worker.
async fn shared_socket(ws: SharedWebSocket, room: Room, pool: web::Data<Handle>) -> HttpResponse {
    pool.spawn(chat(room, ws.session, ws.stream));

    ws.response
}

async fn chat(
    room: Room,
    mut session: SharedSession,
    mut stream: impl Stream<Item = Result<AggregatedMessage, ProtocolError>> + Unpin,
) {
    let id = room.lock().unwrap().insert(session.clone());
    let mut close_reason = None;

    while let Some(Ok(message)) = stream.next().await {
        match message {
            AggregatedMessage::Text(text) => {
                // Release the room lock before waiting for any client to accept a message.
                let mut peers: Vec<_> = room
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(_, session)| session.clone())
                    .collect();

                let _ = join_all(peers.iter_mut().map(|peer| peer.text(text.clone()))).await;
            }
            AggregatedMessage::Ping(bytes) => {
                if session.pong(&bytes).await.is_err() {
                    break;
                }
            }
            AggregatedMessage::Close(reason) => {
                close_reason = reason;
                break;
            }
            _ => {}
        }
    }

    room.lock().unwrap().remove(id);
    let _ = session.close(close_reason).await;
}

async fn index() -> web::Html {
    web::Html::new(include_str!("chat.html"))
}

#[tokio::main]
async fn main() -> io::Result<()> {
    // Capture the multi-threaded runtime before Actix starts its worker runtimes.
    let pool = web::Data::new(Handle::current());
    let room = web::Data::new(Mutex::new(Slab::<SharedSession>::new()));

    HttpServer::new(move || {
        App::new()
            .app_data(room.clone())
            .app_data(pool.clone())
            .route("/session/", web::get().to(index))
            .route("/session/ws", web::get().to(shared_session))
            .route("/socket/", web::get().to(index))
            .route("/socket/ws", web::get().to(shared_socket))
    })
    .bind("127.0.0.1:8080")?
    .run()
    .await
}
