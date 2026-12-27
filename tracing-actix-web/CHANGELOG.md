# Changelog

## Unreleased

- Preserve repeated `tracestate` and `baggage` headers during OpenTelemetry context extraction.
- Provide all values to OpenTelemetry propagators that call `Extractor::get_all()` (0.31 and later).
- Add an `error` field to events emitted by the `emit_event_on_error` feature.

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
