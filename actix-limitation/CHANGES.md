# Changes

## Unreleased

- Use `tracing` for rate limiter diagnostics and fall back to `log` when no subscriber is installed.
- Omit the Redis URL from the example's startup message to avoid logging credentials.

## 0.7.1

- Add `MemoryStore` and `MemoryStoreBuilder` types.
- Add `Limiter::memory_builder()` constructor for building a limiter backed by a `MemoryStore`.

## 0.7.0

- Use `time` instead of `chrono` to calculate rate limit reset timestamps.
- Use `std::future::{ready, Ready}` instead of `actix-utils` types.
- Update `actix-session` dependency to `0.12`.
- Minimum supported Rust version (MSRV) is now 1.89.

## 0.6.0

- Update `redis` dependency to `1`.
- Update `actix-session` dependency to `0.11`.
- Add `redis` TLS features to `actix-limitation`.
- Minimum supported Rust version (MSRV) is now 1.88.

## 0.5.1

- No significant changes since `0.5.0`.

## 0.5.0

- Update `redis` dependency to `0.23`.
- Update `actix-session` dependency to `0.8`.

## 0.4.0

- Add `Builder::key_by` for setting a custom rate limit key function.
- Implement `Default` for `RateLimiter`.
- `RateLimiter` is marked `#[non_exhaustive]`; use `RateLimiter::default()` instead.
- In the middleware errors from the count function are matched and respond with `INTERNAL_SERVER_ERROR` if it's an unexpected error, instead of the default `TOO_MANY_REQUESTS`.
- Minimum supported Rust version (MSRV) is now 1.59 due to transitive `time` dependency.

## 0.3.0

- `Limiter::builder` now takes an `impl Into<String>`.
- Removed lifetime from `Builder`.
- Updated `actix-session` dependency to `0.7`.

## 0.2.0

- Update Actix Web dependency to v4 ecosystem.
- Update Tokio dependencies to v1 ecosystem.
- Rename `Limiter::{build => builder}()`.
- Rename `Builder::{finish => build}()`.
- Exceeding the rate limit now returns a 429 Too Many Requests response.

## 0.1.4

- Adopted into @actix org from <https://github.com/0xmad/actix-limitation>.
