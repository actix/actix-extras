//! Extractor for the "Bearer" HTTP Authentication Scheme.

use std::{
    borrow::Cow,
    default::Default,
    fmt,
    future::{ready, Ready},
    sync::Arc,
};

use actix_web::{dev::Payload, http::header::Header, FromRequest, HttpRequest};

use super::{
    config::{AuthExtractorConfig, ErrorHandler},
    errors::AuthenticationError,
};
pub use crate::headers::www_authenticate::bearer::Error;
use crate::headers::{authorization, www_authenticate::bearer};

/// [`BearerAuth`] extractor configuration.
#[derive(Clone, Default)]
pub struct Config {
    challenge: bearer::Bearer,
    error_handler: Option<ErrorHandler<bearer::Bearer>>,
}

impl Config {
    /// Set challenge `scope` attribute.
    ///
    /// The `"scope"` attribute is a space-delimited list of case-sensitive
    /// scope values indicating the required scope of the access token for
    /// accessing the requested resource.
    pub fn scope<T: Into<Cow<'static, str>>>(mut self, value: T) -> Config {
        self.challenge.scope = Some(value.into());
        self
    }

    /// Set challenge `realm` attribute.
    ///
    /// The "realm" attribute indicates the scope of protection in the manner
    /// described in HTTP/1.1 [RFC 2617](https://www.rfc-editor.org/info/rfc2617/#section-1.2).
    pub fn realm<T: Into<Cow<'static, str>>>(mut self, value: T) -> Config {
        self.challenge.realm = Some(value.into());
        self
    }

    /// Set a custom error handler for failed extractions.
    ///
    /// By default, a failed extraction responds with `401 Unauthorized` and a `WWW-Authenticate`
    /// header built from this config. The handler receives that [`AuthenticationError`] and the
    /// request, and can return any error, for example one with a JSON body.
    ///
    /// # Examples
    /// ```
    /// use actix_web::{error, web, App, HttpResponse};
    /// use actix_web_httpauth::extractors::bearer::{self, BearerAuth};
    ///
    /// async fn index(auth: BearerAuth) -> String {
    ///     format!("Hello, {}!", auth.token())
    /// }
    ///
    /// App::new()
    ///     .app_data(bearer::Config::default().error_handler(|err, _req| {
    ///         let res = HttpResponse::Unauthorized()
    ///             .content_type("application/json")
    ///             .body(r#"{"error":"missing or invalid bearer token"}"#);
    ///
    ///         error::InternalError::from_response(err, res).into()
    ///     }))
    ///     .service(web::resource("/index.html").route(web::get().to(index)));
    /// ```
    pub fn error_handler<F>(mut self, handler: F) -> Config
    where
        F: Fn(AuthenticationError<bearer::Bearer>, &HttpRequest) -> actix_web::Error
            + Send
            + Sync
            + 'static,
    {
        self.error_handler = Some(Arc::new(handler));
        self
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("challenge", &self.challenge)
            .field("error_handler", &self.error_handler.is_some())
            .finish()
    }
}

impl AsRef<bearer::Bearer> for Config {
    fn as_ref(&self) -> &bearer::Bearer {
        &self.challenge
    }
}

impl AuthExtractorConfig for Config {
    type Inner = bearer::Bearer;

    fn into_inner(self) -> Self::Inner {
        self.challenge
    }
}

/// Extractor for HTTP Bearer auth
///
/// # Examples
/// ```
/// use actix_web_httpauth::extractors::bearer::BearerAuth;
///
/// async fn index(auth: BearerAuth) -> String {
///     format!("Hello, user with token {}!", auth.token())
/// }
/// ```
///
/// If authentication fails, this extractor fetches the [`Config`] instance
/// from the [app data] in order to properly form the `WWW-Authenticate`
/// response header.
///
/// # Examples
/// ```
/// use actix_web::{web, App};
/// use actix_web_httpauth::extractors::bearer::{self, BearerAuth};
///
/// async fn index(auth: BearerAuth) -> String {
///     format!("Hello, {}!", auth.token())
/// }
///
/// App::new()
///     .app_data(
///         bearer::Config::default()
///             .realm("Restricted area")
///             .scope("email photo"),
///     )
///     .service(web::resource("/index.html").route(web::get().to(index)));
/// ```
#[derive(Debug, Clone)]
pub struct BearerAuth(authorization::Bearer);

impl BearerAuth {
    /// Returns bearer token provided by client.
    pub fn token(&self) -> &str {
        self.0.token()
    }
}

impl FromRequest for BearerAuth {
    type Future = Ready<Result<Self, Self::Error>>;
    type Error = actix_web::Error;

    fn from_request(req: &HttpRequest, _payload: &mut Payload) -> <Self as FromRequest>::Future {
        ready(
            authorization::Authorization::<authorization::Bearer>::parse(req)
                .map(|auth| BearerAuth(auth.into_scheme()))
                .map_err(|_| {
                    let config = req.app_data::<Config>();

                    let err = AuthenticationError::new(
                        config
                            .map(|config| config.challenge.clone())
                            .unwrap_or_default(),
                    );

                    match config.and_then(|config| config.error_handler.as_ref()) {
                        Some(handler) => handler(err, req),
                        None => err.into(),
                    }
                }),
        )
    }
}

/// Extended error customization for HTTP `Bearer` auth.
impl AuthenticationError<bearer::Bearer> {
    /// Attach `Error` to the current Authentication error.
    ///
    /// Error status code will be changed to the one provided by the `kind`
    /// Error.
    pub fn with_error(mut self, kind: Error) -> Self {
        *self.status_code_mut() = kind.status_code();
        self.challenge_mut().error = Some(kind);
        self
    }

    /// Attach error description to the current Authentication error.
    pub fn with_error_description<T>(mut self, desc: T) -> Self
    where
        T: Into<Cow<'static, str>>,
    {
        self.challenge_mut().error_description = Some(desc.into());
        self
    }

    /// Attach error URI to the current Authentication error.
    ///
    /// It is up to implementor to provide properly formed absolute URI.
    pub fn with_error_uri<T>(mut self, uri: T) -> Self
    where
        T: Into<Cow<'static, str>>,
    {
        self.challenge_mut().error_uri = Some(uri.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use actix_web::{
        body::to_bytes,
        error::InternalError,
        http::{header, StatusCode},
        test::TestRequest,
        HttpResponse,
    };

    use super::*;

    #[tokio::test(flavor = "local")]
    async fn extracts_token() {
        let req = TestRequest::default()
            .insert_header((header::AUTHORIZATION, "Bearer mF_9.B5f-4.1JqM"))
            .to_http_request();

        let auth = BearerAuth::extract(&req).await.unwrap();
        assert_eq!(auth.token(), "mF_9.B5f-4.1JqM");
    }

    #[tokio::test(flavor = "local")]
    async fn default_error_response() {
        let req = TestRequest::default()
            .app_data(Config::default().realm("example"))
            .to_http_request();

        let res = BearerAuth::extract(&req)
            .await
            .unwrap_err()
            .error_response();

        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            res.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            "Bearer realm=\"example\"",
        );
    }

    #[tokio::test(flavor = "local")]
    async fn custom_error_handler() {
        let config = Config::default()
            .realm("example")
            .error_handler(|mut err, req| {
                assert_eq!(err.challenge_mut().realm.as_deref(), Some("example"));
                assert_eq!(req.path(), "/protected");

                let res = HttpResponse::Unauthorized()
                    .content_type("application/json")
                    .body(r#"{"error":"invalid token"}"#);

                InternalError::from_response(err, res).into()
            });

        let req = TestRequest::with_uri("/protected")
            .insert_header((header::AUTHORIZATION, "Basic dXNlcjpwYXNz"))
            .app_data(config)
            .to_http_request();

        let res = BearerAuth::extract(&req)
            .await
            .unwrap_err()
            .error_response();

        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json",
        );
        assert!(res.headers().get(header::WWW_AUTHENTICATE).is_none());

        let body = to_bytes(res.into_body()).await.unwrap();
        assert_eq!(body, r#"{"error":"invalid token"}"#);
    }
}
