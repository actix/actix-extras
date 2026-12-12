# actix-extras

> A collection of additional crates supporting [Actix Web].

<!-- prettier-ignore-start -->

[![CI](https://github.com/actix/actix-extras/actions/workflows/ci.yml/badge.svg)](https://github.com/actix/actix-extras/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/actix/actix-extras/branch/main/graph/badge.svg)](https://codecov.io/gh/actix/actix-extras)
[![Chat on Discord](https://img.shields.io/discord/771444961383153695?label=chat&logo=discord)](https://discord.gg/5Ux4QGChWc)
[![Dependency Status](https://deps.rs/repo/github/actix/actix-extras/status.svg)](https://deps.rs/repo/github/actix/actix-extras)

<!-- prettier-ignore-end -->

## Crates by @actix

| Crate                             |                                                                                                                                                                                                                                                                                      |                                                                                 |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------- |
| [actix-cors]                      | [![crates.io](https://img.shields.io/crates/v/actix-cors?label=latest)](https://crates.io/crates/actix-cors) [![dependency status](https://deps.rs/crate/actix-cors/latest/status.svg)](https://deps.rs/crate/actix-cors)                                                            | Cross-Origin Resource Sharing (CORS) controls.                                  |
| [actix-identity]                  | [![crates.io](https://img.shields.io/crates/v/actix-identity?label=latest)](https://crates.io/crates/actix-identity) [![dependency status](https://deps.rs/crate/actix-identity/latest/status.svg)](https://deps.rs/crate/actix-identity)                                            | Identity management.                                                            |
| [actix-limitation]                | [![crates.io](https://img.shields.io/crates/v/actix-limitation?label=latest)](https://crates.io/crates/actix-limitation) [![dependency status](https://deps.rs/crate/actix-limitation/latest/status.svg)](https://deps.rs/crate/actix-limitation)                                    | Rate-limiting using a fixed window counter for arbitrary keys, backed by Redis. |
| [actix-protobuf]                  | [![crates.io](https://img.shields.io/crates/v/actix-protobuf?label=latest)](https://crates.io/crates/actix-protobuf) [![dependency status](https://deps.rs/crate/actix-protobuf/latest/status.svg)](https://deps.rs/crate/actix-protobuf)                                            | Protobuf payload extractor.                                                     |
| [actix-session]                   | [![crates.io](https://img.shields.io/crates/v/actix-session?label=latest)](https://crates.io/crates/actix-session) [![dependency status](https://deps.rs/crate/actix-session/latest/status.svg)](https://deps.rs/crate/actix-session)                                                | Session management.                                                             |
| [actix-settings]                  | [![crates.io](https://img.shields.io/crates/v/actix-settings?label=latest)](https://crates.io/crates/actix-settings) [![dependency status](https://deps.rs/crate/actix-settings/latest/status.svg)](https://deps.rs/crate/actix-settings)                                            | Easily manage Actix Web's settings from a TOML file and environment variables.  |
| [actix-sse]                       | [![crates.io](https://img.shields.io/crates/v/actix-sse?label=latest)](https://crates.io/crates/actix-sse) [![dependency status](https://deps.rs/crate/actix-sse/latest/status.svg)](https://deps.rs/crate/actix-sse)                                                                | Server-Sent Events (SSE) responses for Actix Web.                               |
| [actix-web-httpauth]              | [![crates.io](https://img.shields.io/crates/v/actix-web-httpauth?label=latest)](https://crates.io/crates/actix-web-httpauth) [![dependency status](https://deps.rs/crate/actix-web-httpauth/latest/status.svg)](https://deps.rs/crate/actix-web-httpauth)                            | HTTP authentication schemes.                                                    |
| [actix-ws]                        | [![crates.io](https://img.shields.io/crates/v/actix-ws?label=latest)][actix-ws] [![dependency status](https://deps.rs/crate/actix-ws/latest/status.svg)](https://deps.rs/crate/actix-ws)                                                                                             | WebSockets for Actix Web, without actors.                                       |
| [tracing-actix-web]               | [![crates.io](https://img.shields.io/crates/v/tracing-actix-web?label=latest)][tracing-actix-web] [![dependency status](https://deps.rs/crate/tracing-actix-web/latest/status.svg)](https://deps.rs/crate/tracing-actix-web)                                                         | Structured logging middleware for actix-web.                                    |
| [tracing-actix-web-opentelemetry] | [![crates.io](https://img.shields.io/crates/v/tracing-actix-web-opentelemetry?label=latest)][tracing-actix-web-opentelemetry] [![dependency status](https://deps.rs/crate/tracing-actix-web-opentelemetry/latest/status.svg)](https://deps.rs/crate/tracing-actix-web-opentelemetry) | OpenTelemetry adapter for tracing-actix-web.                                    |
| [russe]                           | [![crates.io](https://img.shields.io/crates/v/russe?label=latest)](https://crates.io/crates/russe) [![dependency status](https://deps.rs/crate/russe/latest/status.svg)](https://deps.rs/crate/russe)                                                                                | Server-Sent Events (SSE) encoder and decoder.                                   |

---

Community crates are listed at <https://actix.rs/community/crates>.

## Sponsors

<a href="https://www.blacksmith.sh/">
  <img src=".github/sponsors/blacksmith.png" alt="CI powered by Blacksmith" width="280" />
</a>

<!-- REFERENCES -->

[actix]: https://github.com/actix/actix
[actix web]: https://github.com/actix/actix-web
[actix-extras]: https://github.com/actix/actix-extras
[actix-cors]: ./actix-cors
[actix-identity]: ./actix-identity
[actix-limitation]: ./actix-limitation
[actix-protobuf]: ./actix-protobuf
[actix-session]: ./actix-session
[actix-settings]: ./actix-settings
[actix-sse]: ./actix-sse
[actix-web-httpauth]: ./actix-web-httpauth
[tracing-actix-web]: https://crates.io/crates/tracing-actix-web
[tracing-actix-web-opentelemetry]: ./tracing-actix-web-opentelemetry
[actix-ws]: https://crates.io/crates/actix-ws
[russe]: ./russe
