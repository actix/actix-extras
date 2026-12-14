use actix_web::{dev::ServiceRequest, HttpMessage as _};

/// Trace context extracted from an incoming request.
#[derive(Clone, Debug)]
pub struct ExtractedTraceContext<Parent> {
    /// Trace identifier to record on the root span when known before span creation.
    pub trace_id: Option<String>,

    /// Backend-specific parent context.
    pub parent: Parent,
}

/// Integrates a distributed tracing backend with [`TracingLogger`].
///
/// Implement this trait in an adapter crate to extract remote trace context
/// from request headers and attach it to the root [`tracing::Span`].
///
/// [`TracingLogger`]: crate::TracingLogger
pub trait TraceContext: Clone + 'static {
    /// Backend-specific parent context.
    type Parent;

    /// Extracts the backend-specific parent context from the incoming request.
    fn extract(&self, request: &ServiceRequest) -> ExtractedTraceContext<Self::Parent>;

    /// Attaches the extracted parent context to the root span.
    fn attach(&self, parent: Self::Parent, span: &tracing::Span);
}

/// Trace context implementation used when no distributed tracing backend is configured.
#[derive(Clone, Debug, Default)]
pub struct NoopTraceContext;

impl TraceContext for NoopTraceContext {
    type Parent = ();

    fn extract(&self, _request: &ServiceRequest) -> ExtractedTraceContext<Self::Parent> {
        ExtractedTraceContext {
            trace_id: None,
            parent: (),
        }
    }

    fn attach(&self, _parent: Self::Parent, _span: &tracing::Span) {}
}

#[derive(Clone, Debug)]
pub(crate) struct RequestTraceId(pub(crate) String);

pub(crate) fn insert_trace_id(request: &ServiceRequest, trace_id: Option<String>) {
    if let Some(trace_id) = trace_id {
        request.extensions_mut().insert(RequestTraceId(trace_id));
    }
}

pub(crate) fn extract_trace_id(request: &ServiceRequest) -> Option<String> {
    request
        .extensions()
        .get::<RequestTraceId>()
        .map(|trace_id| trace_id.0.clone())
}

#[cfg(test)]
mod tests {
    use std::{
        fmt,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
    };

    use actix_web::{dev::ServiceRequest, test, web, App, HttpResponse};
    use tracing::{field::Field, span, Subscriber};
    use tracing_subscriber::{layer::Context, prelude::*, Layer};

    use super::{ExtractedTraceContext, TraceContext};
    use crate::TracingLogger;

    #[tokio::test(flavor = "local")]
    async fn trace_context_sets_trace_id_before_span_creation_and_attaches_parent() {
        let trace_id_seen = Arc::new(AtomicBool::new(false));
        let parent_attached = Arc::new(AtomicBool::new(false));

        let subscriber = tracing_subscriber::registry().with(TraceIdLayer {
            trace_id_seen: Arc::clone(&trace_id_seen),
        });
        let _default = tracing::subscriber::set_default(subscriber);

        let app = test::init_service(
            App::new()
                .wrap(
                    TracingLogger::default().with_trace_context(TestTraceContext {
                        parent_attached: Arc::clone(&parent_attached),
                    }),
                )
                .route("/", web::get().to(HttpResponse::Ok)),
        )
        .await;

        let req = test::TestRequest::get().uri("/").to_request();
        let response = test::call_service(&app, req).await;

        assert!(response.status().is_success());
        assert!(trace_id_seen.load(Ordering::SeqCst));
        assert!(parent_attached.load(Ordering::SeqCst));
    }

    #[derive(Clone)]
    struct TestTraceContext {
        parent_attached: Arc<AtomicBool>,
    }

    impl TraceContext for TestTraceContext {
        type Parent = ();

        fn extract(&self, _request: &ServiceRequest) -> ExtractedTraceContext<Self::Parent> {
            ExtractedTraceContext {
                trace_id: Some("trace-from-context".to_owned()),
                parent: (),
            }
        }

        fn attach(&self, _parent: Self::Parent, _span: &span::Span) {
            self.parent_attached.store(true, Ordering::SeqCst);
        }
    }

    struct TraceIdLayer {
        trace_id_seen: Arc<AtomicBool>,
    }

    impl<S> Layer<S> for TraceIdLayer
    where
        S: Subscriber,
    {
        fn on_new_span(&self, attrs: &span::Attributes<'_>, _id: &span::Id, _ctx: Context<'_, S>) {
            let mut visitor = TraceIdVisitor::default();
            attrs.record(&mut visitor);

            if visitor.trace_id_seen {
                self.trace_id_seen.store(true, Ordering::SeqCst);
            }
        }
    }

    #[derive(Default)]
    struct TraceIdVisitor {
        trace_id_seen: bool,
    }

    impl tracing::field::Visit for TraceIdVisitor {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            if field.name() == "trace_id" && format!("{value:?}").contains("trace-from-context") {
                self.trace_id_seen = true;
            }
        }
    }
}
