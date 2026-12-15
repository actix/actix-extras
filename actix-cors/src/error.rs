use std::sync::Arc;

use actix_web::{error::HttpError, http::StatusCode, HttpResponse, ResponseError};
use derive_more::derive::{Display, Error};

/// Errors returned by [`Cors::validate()`](crate::Cors::validate).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum CorsConfigError {
    /// The argument to [`Cors::allowed_origin()`](crate::Cors::allowed_origin) is not a valid URI.
    InvalidOrigin {
        /// Source of the URI error.
        source: Arc<HttpError>,
    },

    /// The argument to [`Cors::allowed_origin()`](crate::Cors::allowed_origin) is the wildcard (`*`).
    WildcardOrigin,

    /// An allowed method is invalid.
    InvalidMethod {
        /// Source of the method error.
        source: Arc<HttpError>,
    },

    /// An allowed request header name is invalid.
    InvalidAllowedHeader {
        /// Source of the header name error.
        source: Arc<HttpError>,
    },

    /// An exposed response header name is invalid.
    InvalidExposedHeader {
        /// Source of the header name error.
        source: Arc<HttpError>,
    },

    /// All origins are allowed and both [`Cors::send_wildcard()`](crate::Cors::send_wildcard)
    /// and [`Cors::supports_credentials()`](crate::Cors::supports_credentials) are enabled.
    CredentialsWithWildcardOrigin,
}

impl_more::impl_display_enum! {
    CorsConfigError:
    InvalidOrigin { .. } => "Invalid allowed origin",
    WildcardOrigin => "Wildcard in `allowed_origin` is not allowed; use `send_wildcard`",
    InvalidMethod { .. } => "Invalid allowed method",
    InvalidAllowedHeader { .. } => "Invalid allowed header",
    InvalidExposedHeader { .. } => "Invalid exposed header",
    CredentialsWithWildcardOrigin => "Credentials cannot be supported when all origins are allowed and `send_wildcard` is enabled",
}

impl_more::impl_error_enum! {
    CorsConfigError:
    InvalidOrigin { source } => source.as_ref(),
    InvalidMethod { source } => source.as_ref(),
    InvalidAllowedHeader { source } => source.as_ref(),
    InvalidExposedHeader { source } => source.as_ref(),
}

/// Errors that can occur when validating a CORS request.
///
/// # Custom error responses
///
/// When [`Cors`](crate::Cors) rejects a request, it returns `400 Bad Request` without calling
/// the inner service. Register [`ErrorHandlers`](actix_web::middleware::ErrorHandlers) after
/// `Cors` so it can process these responses. Check for `CorsError` to leave other `400`
/// responses unchanged.
///
/// This example uses the application's JSON error format. It keeps the original status and
/// headers except for `Content-Type`. Browsers do not expose the response body to JavaScript
/// when the CORS check fails.
///
/// ```
/// use actix_cors::{Cors, CorsError};
/// use actix_web::{
///     body::{BoxBody, EitherBody},
///     dev::ServiceResponse,
///     http::{header, StatusCode},
///     middleware::{ErrorHandlerResponse, ErrorHandlers},
///     App, Result,
/// };
///
/// #[derive(serde::Serialize)]
/// struct ApiError {
///     message: String,
/// }
///
/// fn format_cors_error<B>(res: ServiceResponse<B>) -> Result<ErrorHandlerResponse<B>> {
///     let err = res.response().error().and_then(|e| e.as_error::<CorsError>());
///     let Some(err) = err else {
///         return Ok(ErrorHandlerResponse::Response(res.map_into_left_body()));
///     };
///
///     let body = serde_json::to_string(&ApiError {
///         message: err.to_string(),
///     })?;
///
///     let res = res.map_body(|head, _| {
///         head.headers.insert(
///             header::CONTENT_TYPE,
///             header::HeaderValue::from_static("application/json"),
///         );
///
///         EitherBody::right(BoxBody::new(body))
///     });
///
///     Ok(ErrorHandlerResponse::Response(res))
/// }
///
/// # #[actix_web::main]
/// # async fn main() {
/// let cors = Cors::default()
///     .allowed_origin("https://example.com")
///     .block_on_origin_mismatch(true);
///
/// let app = App::new()
///     .wrap(cors)
///     .wrap(ErrorHandlers::new().handler(StatusCode::BAD_REQUEST, format_cors_error));
/// # use actix_web::{test, web, HttpResponse};
/// # let route = web::get().to(|| async { HttpResponse::BadRequest().body("application error") });
/// # let app = test::init_service(app.route("/", route)).await;
/// #
/// # let req = test::TestRequest::get()
/// #     .insert_header((header::ORIGIN, "https://other.example"))
/// #     .to_request();
/// # let res = test::call_service(&app, req).await;
/// # assert_eq!(res.status(), StatusCode::BAD_REQUEST);
/// # assert!(res.headers().contains_key(header::VARY));
/// # assert_eq!(res.headers().get(header::CONTENT_TYPE).unwrap(), "application/json");
/// # let body = test::read_body_json::<serde_json::Value, _>(res).await;
/// # assert_eq!(body["message"], CorsError::OriginNotAllowed.to_string());
/// #
/// # let req = test::TestRequest::get().to_request();
/// # assert_eq!(test::call_and_read_body(&app, req).await, "application error");
/// # }
/// ```
///
/// For non-preflight requests, an origin mismatch only produces a `CorsError` if
/// [`Cors::block_on_origin_mismatch(true)`](crate::Cors::block_on_origin_mismatch) is set.
#[derive(Debug, Clone, Display, Error)]
#[non_exhaustive]
pub enum CorsError {
    /// Allowed origin argument must not be wildcard (`*`).
    #[display("`allowed_origin` argument must not be wildcard (`*`)")]
    WildcardOrigin,

    /// Request header `Origin` is required but was not provided.
    #[display("Request header `Origin` is required but was not provided")]
    MissingOrigin,

    /// Request header `Access-Control-Request-Method` is required but is missing.
    #[display("Request header `Access-Control-Request-Method` is required but is missing")]
    MissingRequestMethod,

    /// Request header `Access-Control-Request-Method` has an invalid value.
    #[display("Request header `Access-Control-Request-Method` has an invalid value")]
    BadRequestMethod,

    /// Request header `Access-Control-Request-Headers` has an invalid value.
    #[display("Request header `Access-Control-Request-Headers` has an invalid value")]
    BadRequestHeaders,

    /// Origin is not allowed to make this request.
    #[display("Origin is not allowed to make this request")]
    OriginNotAllowed,

    /// Request method is not allowed.
    #[display("Requested method is not allowed")]
    MethodNotAllowed,

    /// One or more request headers are not allowed.
    #[display("One or more request headers are not allowed")]
    HeadersNotAllowed,
}

impl ResponseError for CorsError {
    fn status_code(&self) -> StatusCode {
        StatusCode::BAD_REQUEST
    }

    fn error_response(&self) -> HttpResponse {
        HttpResponse::with_body(self.status_code(), self.to_string()).map_into_boxed_body()
    }
}
