# Changelog

## Unreleased

- Support messages without a `data` field using `Data::none()`.
- Preserve CR and CRLF line endings in message data and comments.
- Upgrade `russe` dependency to `0.5`.

## 0.4.0

- Upgrade `russe` dependency to `0.4`.

## 0.3.0

- Stream type created by `Sse::from_infallible_stream()` constructor now uses `actix_web::body::InfallibleStream`.

## 0.2.0

- Migrate implementation from `actix_web_lab::sse`, including `russe` dependency.
