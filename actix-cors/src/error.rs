use std::sync::Arc;

use actix_web::{error::HttpError, http::StatusCode, HttpResponse, ResponseError};
use derive_more::derive::{Display, Error};

/// Errors returned by [`Cors::validate`](crate::Cors::validate).
#[derive(Debug, Clone, Display, Error)]
#[non_exhaustive]
pub enum CorsConfigError {
    /// The argument to `allowed_origin` is not a valid URI.
    #[display("Invalid allowed origin: {_0}")]
    InvalidOrigin(#[error(source)] Arc<HttpError>),

    /// The argument to `allowed_origin` is the wildcard (`*`).
    #[display("Wildcard in `allowed_origin` is not allowed. Use `send_wildcard`.")]
    WildcardOrigin,

    /// An allowed method is invalid.
    #[display("Invalid allowed method: {_0}")]
    InvalidMethod(#[error(source)] Arc<HttpError>),

    /// An allowed request header name is invalid.
    #[display("Invalid allowed header: {_0}")]
    InvalidAllowedHeader(#[error(source)] Arc<HttpError>),

    /// An exposed response header name is invalid.
    #[display("Invalid exposed header: {_0}")]
    InvalidExposedHeader(#[error(source)] Arc<HttpError>),

    /// All origins are allowed and both `send_wildcard` and `supports_credentials` are enabled.
    #[display(
        "Credentials cannot be supported when all origins are allowed and `send_wildcard` is enabled."
    )]
    CredentialsWithWildcardOrigin,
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
