# `actix-ws`

> WebSockets for Actix Web, without actors.

<!-- prettier-ignore-start -->

[![crates.io](https://img.shields.io/crates/v/actix-ws?label=latest)](https://crates.io/crates/actix-ws)
[![Documentation](https://docs.rs/actix-ws/badge.svg?version=0.5.0)](https://docs.rs/actix-ws/0.5.0)
![Version](https://img.shields.io/badge/rustc-1.89+-ab6000.svg)
![MIT or Apache 2.0 licensed](https://img.shields.io/crates/l/actix-ws.svg)
<br />
[![Dependency Status](https://deps.rs/crate/actix-ws/0.5.0/status.svg)](https://deps.rs/crate/actix-ws/0.5.0)
[![Download](https://img.shields.io/crates/d/actix-ws.svg)](https://crates.io/crates/actix-ws)
[![Chat on Discord](https://img.shields.io/discord/771444961383153695?label=chat&logo=discord)](https://discord.gg/NWpN5mmg3x)

<!-- prettier-ignore-end -->

## Example

```rust
use actix_web::{middleware::Logger, web, App, HttpRequest, HttpServer, Responder};
use actix_ws::Message;

async fn ws(req: HttpRequest, body: web::Payload) -> actix_web::Result<impl Responder> {
    let (response, mut session, mut msg_stream) = actix_ws::handle(&req, body)?;

    actix_web::rt::spawn(async move {
        while let Some(Ok(msg)) = msg_stream.recv().await {
            match msg {
                Message::Ping(bytes) => {
                    if session.pong(&bytes).await.is_err() {
                        return;
                    }
                }
                Message::Text(msg) => println!("Got text: {msg}"),
                _ => break,
            }
        }

        let _ = session.close(None).await;
    });

    Ok(response)
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    HttpServer::new(move || {
        App::new()
            .wrap(Logger::default())
            .route("/ws", web::get().to(ws))
    })
    .bind("127.0.0.1:8080")?
    .run()
    .await?;

    Ok(())
}
```

## Choosing a worker

We recommend `WebSocket` or `handle()` for most applications. Process messages on the connection's worker and keep the session and its clones there. All clones share a queue of 32 outgoing messages.

The [chat example](examples/chat.rs) uses one worker so all clients join the same room. Run `cargo run -p actix-ws --example chat` and open <http://127.0.0.1:8080/> in two tabs.

Use `handle_shared_session()` to send messages from other workers or threads. The incoming stream stays on the connection's worker. The shared session and its clones share a queue of 32 outgoing messages.

Use `SharedWebSocket` or `handle_shared()` to move the session and incoming stream to another thread. Return the handshake response on the original worker. A local task forwards up to 16 payload chunks through a bounded channel. The receiving task decodes frames. The outgoing queue still holds up to 32 messages.

To distribute work across a multi-threaded Tokio runtime, capture its handle before starting `HttpServer` and pass it to the handler through app data.

If only the incoming stream needs to move, call `stream.into_send_stream(capacity)` on the worker. The capacity counts payload chunks, which can contain part of a frame or multiple frames.

### Shared chat example

Run `cargo run -p actix-ws --example shared` and open these two pages in separate tabs. Both join the [same chat room](examples/shared.rs).

- <http://127.0.0.1:8080/session/> uses `SharedSession` to broadcast across threads and reads messages on the Actix worker.
- <http://127.0.0.1:8080/socket/> uses `SharedWebSocket` to move both the session and the incoming stream to the Tokio pool.

## Typed Messages (Optional)

Enable the `serde-json` feature to send/receive typed messages using `serde_json`.

See `examples/json.rs` and run it with:

```sh
cargo run -p actix-ws --features serde-json --example json
```

## WebSocket Sub-Protocols

Use `handle_with_protocols()`, `handle_shared_session_with_protocols()`, or `handle_shared_with_protocols()` when your server supports one or more `Sec-WebSocket-Protocol` values.

```rust
let (response, session, msg_stream) = actix_ws::handle_with_protocols(
    &req,
    body,
    &["graphql-transport-ws", "graphql-ws"],
)?;
```

When there is an overlap, the first protocol offered by the client that the server supports is returned in the handshake response.

## Resources

- [API Documentation](https://docs.rs/actix-ws)
- [Example Chat Project](https://github.com/actix/examples/tree/main/websockets/chat-actorless)
- Minimum Supported Rust Version (MSRV): 1.89

## License

This project is licensed under either of

- Apache License, Version 2.0, (LICENSE-APACHE or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license (LICENSE-MIT or http://opensource.org/licenses/MIT)

at your option.

## Sponsors

<a href="https://www.blacksmith.sh/">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/actix/actix-extras/main/.github/sponsors/blacksmith-logo-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/actix/actix-extras/main/.github/sponsors/blacksmith-logo-light.svg" />
    <img alt="CI powered by Blacksmith" src="https://raw.githubusercontent.com/actix/actix-extras/main/.github/sponsors/blacksmith-logo-light.svg" width="280" />
  </picture>
</a>
<a href="https://codspeed.io/?utm_source=oss-sponsorship&utm_medium=actix">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/actix/actix-extras/main/.github/sponsors/codspeed-logo-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/actix/actix-extras/main/.github/sponsors/codspeed-logo-light.svg" />
    <img alt="CodSpeed logo" src="https://raw.githubusercontent.com/actix/actix-extras/main/.github/sponsors/codspeed-logo-light.svg" width="280" />
  </picture>
</a>
