# Changelog

## Unreleased

## 0.8.0

- Remove built-in `opentelemetry_0_*` feature flags and OpenTelemetry dependencies from `tracing-actix-web`.
  - Use `tracing-actix-web-opentelemetry` as the OpenTelemetry adapter crate instead.
- Add a backend-neutral `TraceContext` hook to attach distributed tracing context to root spans.

## 0.7.26

- Support OpenTelemetry 0.33.
- Minimum supported Rust version (MSRV) is now 1.89.

## 0.7.25

- Migrate `pin-project` to `pin-project-lite`.

## 0.7.24

- No significant changes since `0.7.22`.

## 0.7.23

- No significant changes since `0.7.22`.

## 0.7.22

- Ensure the OpenTelemetry `trace_id` is populated when request spans are created.
- Support OpenTelemetry 0.32.
- Minimum supported Rust version (MSRV) is now 1.88.

## 0.7.21

- The repository has been moved under the [actix](https://github.com/actix/actix-extras) organization. The future development will happen there.

## 0.7.20

- Support Opentelemetry 0.31
