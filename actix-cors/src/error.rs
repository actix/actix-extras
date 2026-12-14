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

/// Errors that can occur when processing CORS guarded requests.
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
