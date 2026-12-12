# tracing-actix-web-opentelemetry

OpenTelemetry adapter for `tracing-actix-web`.

```toml
[dependencies]
tracing-actix-web = "0.8"
tracing-actix-web-opentelemetry = "0.1"
```

```rust
use tracing_actix_web::TracingLogger;
use tracing_actix_web_opentelemetry::OpenTelemetryTraceContext;

let middleware = TracingLogger::default()
    .with_trace_context(OpenTelemetryTraceContext::new());
```

## Compatibility

This crate supports one `opentelemetry` version per release. Select a release that matches your `opentelemetry` and `tracing-opentelemetry` versions:

| `tracing-actix-web-opentelemetry` | `opentelemetry` | `tracing-opentelemetry` |
| --------------------------------- | --------------- | ----------------------- |
| `0.1`                             | `0.33`          | `0.34`                  |
