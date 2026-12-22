# actix-session

> Session management for Actix Web.

<!-- prettier-ignore-start -->

[![crates.io](https://img.shields.io/crates/v/actix-session?label=latest)](https://crates.io/crates/actix-session)
[![Documentation](https://docs.rs/actix-session/badge.svg?version=0.12.2)](https://docs.rs/actix-session/0.12.2)
![Apache 2.0 or MIT licensed](https://img.shields.io/crates/l/actix-session)
[![Dependency Status](https://deps.rs/crate/actix-session/0.12.2/status.svg)](https://deps.rs/crate/actix-session/0.12.2)

<!-- prettier-ignore-end -->

<!-- cargo-rdme start -->

Session management for Actix Web.

The HTTP protocol, at a first glance, is stateless: the client sends a request, the server parses its content, performs some processing and returns a response. The outcome is only influenced by the provided inputs (i.e. the request content) and whatever state the server queries while performing its processing.

Stateless systems are easier to reason about, but they are not quite as powerful as we need them to be - e.g. how do you authenticate a user? The user would be forced to authenticate **for every single request**. That is, for example, how 'Basic' Authentication works. While it may work for a machine user (i.e. an API client), it is impractical for a person—you do not want a login prompt on every single page you navigate to!

There is a solution - **sessions**. Using sessions the server can attach state to a set of requests coming from the same client. They are built on top of cookies - the server sets a cookie in the HTTP response (`Set-Cookie` header), the client (e.g. the browser) will store the cookie and play it back to the server when sending new requests (using the `Cookie` header).

We refer to the cookie used for sessions as a **session cookie**. Its content is called **session key** (or **session ID**), while the state attached to the session is referred to as **session state**.

`actix-session` provides an easy-to-use framework to manage sessions in applications built on top of Actix Web. [`SessionMiddleware`] is the middleware underpinning the functionality provided by `actix-session`; it takes care of all the session cookie handling and instructs the **storage backend** to create/delete/update the session state based on the operations performed against the active [`Session`].

`actix-session` can store session state in a cookie, in memory, in Redis, or in Amazon DynamoDB. You can also implement the [`SessionStore`] trait to use a custom storage backend.

Further reading on sessions:

- [RFC 6265](https://www.rfc-editor.org/info/rfc6265);
- [OWASP's session management cheat-sheet](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html).

## Getting started

To start using sessions in your Actix Web application you must register [`SessionMiddleware`] as a middleware on your `App`:

```rust
use actix_web::{web, App, HttpServer, HttpResponse, Error};
use actix_session::{Session, SessionMiddleware, storage::RedisSessionStore};
use actix_web::cookie::Key;

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    // When using `Key::generate()` it is important to initialize outside of the
    // `HttpServer::new()` closure. When deployed the secret key should be read from a
    // configuration file or environment variables.
    let secret_key = Key::generate();

    let redis_store = RedisSessionStore::new("redis://127.0.0.1:6379")
        .await
        .unwrap();

    HttpServer::new(move ||
            App::new()
            // Add session management to your application using Redis for session state storage
            .wrap(
                SessionMiddleware::new(
                    redis_store.clone(),
                    secret_key.clone(),
                )
            )
            .default_service(web::to(|| HttpResponse::Ok())))
        .bind(("127.0.0.1", 8080))?
        .run()
        .await
}
```

The session state can be accessed and modified by your request handlers using the [`Session`] extractor. Note that this doesn't work in the stream of a streaming response.

```rust
use actix_web::Error;
use actix_session::Session;

fn index(session: Session) -> Result<&'static str, Error> {
    // access the session state
    if let Some(count) = session.get::<i32>("counter")? {
        println!("SESSION value: {}", count);
        // modify the session state
        session.insert("counter", count + 1)?;
    } else {
        session.insert("counter", 1)?;
    }

    Ok("Welcome!")
}
```

## Choosing A Backend

By default, `actix-session` does not provide any storage backend to retrieve and save the state attached to your sessions. You can enable:

- a purely cookie-based "backend", [`CookieSessionStore`], using the `cookie-session` feature flag.

  ```console
  cargo add actix-session --features=cookie-session
  ```

- an in-memory backend, [`MemorySessionStore`], using the `memory-session` feature flag.

  ```console
  cargo add actix-session --features=memory-session
  ```

  Create the store once outside `HttpServer::new()` and clone it for each worker. Sessions belong to one process and are lost on restart. The store removes expired sessions on each operation. At capacity (10,000 sessions by default), it evicts the session that expires first to make room for a new session.

- a Redis-based backend via the [`redis`] crate, [`RedisSessionStore`], using the `redis-session` feature flag.

  ```console
  cargo add actix-session --features=redis-session
  ```

  Add the `redis-session-native-tls` feature flag if you want to connect to Redis using a secure connection (via the `native-tls` crate):

  ```console
  cargo add actix-session --features=redis-session-native-tls
  ```

  If you, instead, prefer depending on `rustls`, use the `redis-session-rustls` feature flag:

  ```console
  cargo add actix-session --features=redis-session-rustls
  ```

- an Amazon DynamoDB-based backend via the [`aws-sdk-dynamodb`] crate, [`DynamoDbSessionStore`], using the `dynamodb` feature flag.

  ```console
  cargo add actix-session --features=dynamodb
  cargo add aws-config
  cargo add aws-sdk-dynamodb --no-default-features
  ```

You can implement your own session storage backend using the [`SessionStore`] trait.

[`SessionStore`]: storage::SessionStore
[`CookieSessionStore`]: https://docs.rs/actix-session/latest/actix_session/storage/struct.CookieSessionStore.html
[`MemorySessionStore`]: https://docs.rs/actix-session/latest/actix_session/storage/struct.MemorySessionStore.html
[`RedisSessionStore`]: https://docs.rs/actix-session/latest/actix_session/storage/struct.RedisSessionStore.html
[`DynamoDbSessionStore`]: https://docs.rs/actix-session/latest/actix_session/storage/struct.DynamoDbSessionStore.html
[`redis`]: https://docs.rs/redis
[`aws-sdk-dynamodb`]: https://docs.rs/aws-sdk-dynamodb

<!-- cargo-rdme end -->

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
