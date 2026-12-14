use std::{borrow::Cow, fmt, str};

use actix_web::{
    http::header::{HeaderValue, InvalidHeaderValue, TryIntoHeaderValue},
    web::{Bytes, BytesMut},
};

use super::{super::Challenge, BearerBuilder, Error};
use crate::utils;

/// Challenge for [`WWW-Authenticate`] header with HTTP Bearer auth scheme, described in [RFC 6750].
///
/// # Examples
/// ```
/// # use actix_web::{web, App, HttpRequest, HttpResponse, HttpServer};
/// use actix_web_httpauth::headers::www_authenticate::bearer::{
///     Bearer, Error,
/// };
/// use actix_web_httpauth::headers::www_authenticate::WwwAuthenticate;
///
/// fn index(_req: HttpRequest) -> HttpResponse {
///     let challenge = Bearer::build()
///         .realm("example")
///         .scope("openid profile email")
///         .error(Error::InvalidToken)
///         .error_description("The access token expired")
///         .error_uri("http://example.org")
///         .finish();
///
///     HttpResponse::Unauthorized()
///         .insert_header(WwwAuthenticate(challenge))
///         .finish()
/// }
/// ```
///
/// [`WWW-Authenticate`]: crate::headers::www_authenticate::WwwAuthenticate
/// [RFC 6750]: https://www.rfc-editor.org/info/rfc6750/#section-3
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Bearer {
    pub(crate) scope: Option<Cow<'static, str>>,
    pub(crate) realm: Option<Cow<'static, str>>,
    pub(crate) error: Option<Error>,
    pub(crate) error_description: Option<Cow<'static, str>>,
    pub(crate) error_uri: Option<Cow<'static, str>>,
    pub(crate) resource_metadata: Option<Cow<'static, str>>,
}

impl Bearer {
    /// Creates the builder for `Bearer` challenge.
    ///
    /// # Examples
    /// ```
    /// # use actix_web_httpauth::headers::www_authenticate::bearer::{Bearer};
    /// let challenge = Bearer::build()
    ///     .realm("Restricted area")
    ///     .scope("openid profile email")
    ///     .finish();
    /// ```
    pub fn build() -> BearerBuilder {
        BearerBuilder::default()
    }
}

#[doc(hidden)]
impl Challenge for Bearer {
    fn to_bytes(&self) -> Bytes {
        let capacity = b"Bearer".len()
            + self.realm.as_ref().map_or(0, |v| v.len() + 10)
            + self.scope.as_ref().map_or(0, |v| v.len() + 10)
            + self.error.as_ref().map_or(0, |v| v.as_str().len() + 10)
            + self.error_description.as_ref().map_or(0, |v| v.len() + 22)
            + self.error_uri.as_ref().map_or(0, |v| v.len() + 14)
            + self.resource_metadata.as_ref().map_or(0, |v| v.len() + 22);

        let mut buffer = BytesMut::with_capacity(capacity);
        buffer.extend_from_slice(b"Bearer");

        if let Some(ref realm) = self.realm {
            buffer.extend_from_slice(b" realm=\"");
            utils::put_quoted(&mut buffer, realm);
            buffer.extend_from_slice(b"\",");
        }

        if let Some(ref scope) = self.scope {
            buffer.extend_from_slice(b" scope=\"");
            utils::put_quoted(&mut buffer, scope);
            buffer.extend_from_slice(b"\",");
        }

        if let Some(ref error) = self.error {
            buffer.extend_from_slice(b" error=\"");
            utils::put_quoted(&mut buffer, error.as_str());
            buffer.extend_from_slice(b"\",");
        }

        if let Some(ref error_description) = self.error_description {
            buffer.extend_from_slice(b" error_description=\"");
            utils::put_quoted(&mut buffer, error_description);
            buffer.extend_from_slice(b"\",");
        }

        if let Some(ref error_uri) = self.error_uri {
            buffer.extend_from_slice(b" error_uri=\"");
            utils::put_quoted(&mut buffer, error_uri);
            buffer.extend_from_slice(b"\",");
        }

        if let Some(ref resource_metadata) = self.resource_metadata {
            buffer.extend_from_slice(b" resource_metadata=\"");
            utils::put_quoted(&mut buffer, resource_metadata);
            buffer.extend_from_slice(b"\",");
        }

        if buffer.last() == Some(&b',') {
            buffer.truncate(buffer.len() - 1);
        }

        buffer.freeze()
    }
}

impl fmt::Display for Bearer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> Result<(), fmt::Error> {
        let bytes = self.to_bytes();

        let repr = str::from_utf8(&bytes)
            // Should not happen since challenges are crafted manually
            // from `&'static str`'s and Strings
            .map_err(|_| fmt::Error)?;

        f.write_str(repr)
    }
}

impl TryIntoHeaderValue for Bearer {
    type Error = InvalidHeaderValue;

    fn try_into_value(self) -> Result<HeaderValue, Self::Error> {
        HeaderValue::from_maybe_shared(self.to_bytes())
    }
}
