use std::cell::OnceCell;

use actix_web::dev::ServiceRequest;
use opentelemetry::propagation::Extractor;
#[cfg(feature = "opentelemetry_0_13")]
use opentelemetry_0_13_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_14")]
use opentelemetry_0_14_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_15")]
use opentelemetry_0_15_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_16")]
use opentelemetry_0_16_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_17")]
use opentelemetry_0_17_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_18")]
use opentelemetry_0_18_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_19")]
use opentelemetry_0_19_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_20")]
use opentelemetry_0_20_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_21")]
use opentelemetry_0_21_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_22")]
use opentelemetry_0_22_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_23")]
use opentelemetry_0_23_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_24")]
use opentelemetry_0_24_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_25")]
use opentelemetry_0_25_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_26")]
use opentelemetry_0_26_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_27")]
use opentelemetry_0_27_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_28")]
use opentelemetry_0_28_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_29")]
use opentelemetry_0_29_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_30")]
use opentelemetry_0_30_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_31")]
use opentelemetry_0_31_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_32")]
use opentelemetry_0_32_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_33")]
use opentelemetry_0_33_pkg as opentelemetry;
#[cfg(feature = "opentelemetry_0_13")]
use tracing_opentelemetry_0_12_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_14")]
use tracing_opentelemetry_0_13_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_15")]
use tracing_opentelemetry_0_14_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_16")]
use tracing_opentelemetry_0_16_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_17")]
use tracing_opentelemetry_0_17_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_18")]
use tracing_opentelemetry_0_18_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_19")]
use tracing_opentelemetry_0_19_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_20")]
use tracing_opentelemetry_0_21_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_21")]
use tracing_opentelemetry_0_22_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_22")]
use tracing_opentelemetry_0_23_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_23")]
use tracing_opentelemetry_0_24_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_24")]
use tracing_opentelemetry_0_25_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_25")]
use tracing_opentelemetry_0_26_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_26")]
use tracing_opentelemetry_0_27_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_27")]
use tracing_opentelemetry_0_28_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_28")]
use tracing_opentelemetry_0_29_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_29")]
use tracing_opentelemetry_0_30_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_30")]
use tracing_opentelemetry_0_31_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_31")]
use tracing_opentelemetry_0_32_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_32")]
use tracing_opentelemetry_0_33_pkg as tracing_opentelemetry;
#[cfg(feature = "opentelemetry_0_33")]
use tracing_opentelemetry_0_34_pkg as tracing_opentelemetry;

pub(crate) struct RequestHeaderCarrier<'a> {
    headers: &'a actix_web::http::header::HeaderMap,
    tracestate: OnceCell<Option<String>>,
    baggage: OnceCell<Option<String>>,
}

impl<'a> RequestHeaderCarrier<'a> {
    pub(crate) fn new(headers: &'a actix_web::http::header::HeaderMap) -> Self {
        Self {
            headers,
            tracestate: OnceCell::new(),
            baggage: OnceCell::new(),
        }
    }
}

impl Extractor for RequestHeaderCarrier<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        let mut values = self.headers.get_all(key);
        let first = values.next()?.to_str().ok()?;

        if values.len() == 0 {
            return Some(first);
        }

        // The Rust SDK reads these W3C lists through get(), even when get_all() is available.
        let combined = if key.eq_ignore_ascii_case("tracestate") {
            &self.tracestate
        } else if key.eq_ignore_ascii_case("baggage") {
            &self.baggage
        } else {
            return Some(first);
        };

        combined
            .get_or_init(|| {
                let mut list = first.to_owned();

                for value in values {
                    list.push(',');
                    list.push_str(value.to_str().ok()?);
                }

                Some(list)
            })
            .as_deref()
    }

    #[cfg(any(
        feature = "opentelemetry_0_31",
        feature = "opentelemetry_0_32",
        feature = "opentelemetry_0_33",
    ))]
    fn get_all(&self, key: &str) -> Option<Vec<&str>> {
        let values = self.headers.get_all(key);

        if values.len() == 0 {
            return None;
        }

        values.map(|value| value.to_str().ok()).collect()
    }

    fn keys(&self) -> Vec<&str> {
        self.headers.keys().map(|header| header.as_str()).collect()
    }
}

/// Extract trace_id from the incoming request headers using the global propagator.
/// Returns `Some(trace_id)` if a valid remote parent span context is found,
/// `None` otherwise (trace_id will be generated later by OpenTelemetry).
pub(crate) fn extract_trace_id(req: &ServiceRequest) -> Option<String> {
    use opentelemetry::trace::TraceContextExt as _;

    let parent_context = opentelemetry::global::get_text_map_propagator(|propagator| {
        propagator.extract(&RequestHeaderCarrier::new(req.headers()))
    });
    let span_context = parent_context.span().span_context().clone();
    if !span_context.is_valid() {
        return None;
    }

    // opentelemetry 0.13–0.16 expose `TraceId::to_hex()`;
    // 0.17+ removed it, so we format manually instead.
    #[cfg(not(any(
        feature = "opentelemetry_0_17",
        feature = "opentelemetry_0_18",
        feature = "opentelemetry_0_19",
        feature = "opentelemetry_0_20",
        feature = "opentelemetry_0_21",
        feature = "opentelemetry_0_22",
        feature = "opentelemetry_0_23",
        feature = "opentelemetry_0_24",
        feature = "opentelemetry_0_25",
        feature = "opentelemetry_0_26",
        feature = "opentelemetry_0_27",
        feature = "opentelemetry_0_28",
        feature = "opentelemetry_0_29",
        feature = "opentelemetry_0_30",
        feature = "opentelemetry_0_31",
        feature = "opentelemetry_0_32",
        feature = "opentelemetry_0_33",
    )))]
    let trace_id = span_context.trace_id().to_hex();

    #[cfg(any(
        feature = "opentelemetry_0_17",
        feature = "opentelemetry_0_18",
        feature = "opentelemetry_0_19",
        feature = "opentelemetry_0_20",
        feature = "opentelemetry_0_21",
        feature = "opentelemetry_0_22",
        feature = "opentelemetry_0_23",
        feature = "opentelemetry_0_24",
        feature = "opentelemetry_0_25",
        feature = "opentelemetry_0_26",
        feature = "opentelemetry_0_27",
        feature = "opentelemetry_0_28",
        feature = "opentelemetry_0_29",
        feature = "opentelemetry_0_30",
        feature = "opentelemetry_0_31",
        feature = "opentelemetry_0_32",
        feature = "opentelemetry_0_33",
    ))]
    let trace_id = format!("{:032x}", span_context.trace_id());

    Some(trace_id)
}

pub(crate) fn set_otel_parent(req: &ServiceRequest, span: &tracing::Span) {
    use opentelemetry::trace::TraceContextExt as _;
    use tracing_opentelemetry::OpenTelemetrySpanExt as _;

    let parent_context = opentelemetry::global::get_text_map_propagator(|propagator| {
        propagator.extract(&RequestHeaderCarrier::new(req.headers()))
    });
    #[cfg(not(any(
        feature = "opentelemetry_0_31",
        feature = "opentelemetry_0_32",
        feature = "opentelemetry_0_33"
    )))]
    span.set_parent(parent_context);
    #[cfg(any(
        feature = "opentelemetry_0_31",
        feature = "opentelemetry_0_32",
        feature = "opentelemetry_0_33"
    ))]
    let _ = span.set_parent(parent_context);
    // If we have a remote parent span, this will be the parent's trace identifier.
    // If not, it will be the newly generated trace identifier with this request as root span.
    #[cfg(not(any(
        feature = "opentelemetry_0_17",
        feature = "opentelemetry_0_18",
        feature = "opentelemetry_0_19",
        feature = "opentelemetry_0_20",
        feature = "opentelemetry_0_21",
        feature = "opentelemetry_0_22",
        feature = "opentelemetry_0_23",
        feature = "opentelemetry_0_24",
        feature = "opentelemetry_0_25",
        feature = "opentelemetry_0_26",
        feature = "opentelemetry_0_27",
        feature = "opentelemetry_0_28",
        feature = "opentelemetry_0_29",
        feature = "opentelemetry_0_30",
        feature = "opentelemetry_0_31",
        feature = "opentelemetry_0_32",
        feature = "opentelemetry_0_33",
    )))]
    let trace_id = span.context().span().span_context().trace_id().to_hex();

    #[cfg(any(
        feature = "opentelemetry_0_17",
        feature = "opentelemetry_0_18",
        feature = "opentelemetry_0_19",
        feature = "opentelemetry_0_20",
        feature = "opentelemetry_0_21",
        feature = "opentelemetry_0_22",
        feature = "opentelemetry_0_23",
        feature = "opentelemetry_0_24",
        feature = "opentelemetry_0_25",
        feature = "opentelemetry_0_26",
        feature = "opentelemetry_0_27",
        feature = "opentelemetry_0_28",
        feature = "opentelemetry_0_29",
        feature = "opentelemetry_0_30",
        feature = "opentelemetry_0_31",
        feature = "opentelemetry_0_32",
        feature = "opentelemetry_0_33",
    ))]
    let trace_id = {
        let id = span.context().span().span_context().trace_id();
        format!("{:032x}", id)
    };

    span.record("trace_id", tracing::field::display(trace_id));
}

#[cfg(test)]
mod tests {
    use actix_web::test::TestRequest;

    use super::*;

    #[test]
    fn combines_w3c_lists_in_request_order() {
        let req = TestRequest::get()
            .append_header(("tracestate", "one=1,two=2"))
            .append_header(("TraceState", "three=3"))
            .append_header(("baggage", "user=alice"))
            .append_header(("Baggage", "region=eu;flag"))
            .append_header(("traceparent", "first"))
            .append_header(("traceparent", "second"))
            .to_srv_request();

        let carrier = RequestHeaderCarrier::new(req.headers());

        assert_eq!(carrier.get("TraceState"), Some("one=1,two=2,three=3"));
        assert_eq!(carrier.get("baggage"), Some("user=alice,region=eu;flag"));
        assert_eq!(carrier.get("traceparent"), Some("first"));
    }

    #[cfg(any(
        feature = "opentelemetry_0_31",
        feature = "opentelemetry_0_32",
        feature = "opentelemetry_0_33",
    ))]
    #[test]
    fn get_all_returns_each_field_line() {
        let req = TestRequest::get()
            .append_header(("x-context", "one"))
            .append_header(("X-Context", "two"))
            .to_srv_request();

        let carrier = RequestHeaderCarrier::new(req.headers());

        assert_eq!(carrier.get_all("X-Context"), Some(vec!["one", "two"]));
        assert_eq!(carrier.get_all("missing"), None);
    }
}
