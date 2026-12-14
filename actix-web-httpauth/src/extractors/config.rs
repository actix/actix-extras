use std::sync::Arc;

use actix_web::{Error, HttpRequest};

use super::AuthenticationError;
use crate::headers::www_authenticate::Challenge;

/// Error handler that turns an extractor's [`AuthenticationError`] into a custom error.
pub(crate) type ErrorHandler<C> =
    Arc<dyn Fn(AuthenticationError<C>, &HttpRequest) -> Error + Send + Sync>;

/// Trait implemented for types that provides configuration for the authentication
/// [extractors](crate::extractors).
pub trait AuthExtractorConfig {
    /// Associated challenge type.
    type Inner: Challenge;

    /// Convert the config instance into a HTTP challenge.
    fn into_inner(self) -> Self::Inner;
}

impl<T> From<T> for AuthenticationError<<T as AuthExtractorConfig>::Inner>
where
    T: AuthExtractorConfig,
{
    fn from(config: T) -> Self {
        AuthenticationError::new(config.into_inner())
    }
}
