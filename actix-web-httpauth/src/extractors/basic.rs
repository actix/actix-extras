//! Extractor for the "Basic" HTTP Authentication Scheme.

use std::{
    borrow::Cow,
    fmt,
    future::{ready, Ready},
    sync::Arc,
};

use actix_web::{dev::Payload, http::header::Header, FromRequest, HttpRequest};

use super::{
    config::{AuthExtractorConfig, ErrorHandler},
    errors::AuthenticationError,
};
use crate::headers::{
    authorization::{Authorization, Basic},
    www_authenticate::basic::Basic as Challenge,
};

/// [`BasicAuth`] extractor configuration used for [`WWW-Authenticate`] header later.
///
/// [`WWW-Authenticate`]: crate::headers::www_authenticate::WwwAuthenticate
#[derive(Clone, Default)]
pub struct Config {
    challenge: Challenge,
    error_handler: Option<ErrorHandler<Challenge>>,
}

impl Config {
    /// Set challenge `realm` attribute.
    ///
    /// The "realm" attribute indicates the scope of protection in the manner described in HTTP/1.1
    /// [RFC 2617 §1.2](https://www.rfc-editor.org/info/rfc2617/#section-1.2).
    pub fn realm<T>(mut self, value: T) -> Config
    where
        T: Into<Cow<'static, str>>,
    {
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
    /// use actix_web_httpauth::extractors::basic::{self, BasicAuth};
    ///
    /// async fn index(auth: BasicAuth) -> String {
    ///     format!("Hello, {}!", auth.user_id())
    /// }
    ///
    /// App::new()
    ///     .app_data(basic::Config::default().error_handler(|err, _req| {
    ///         let res = HttpResponse::Unauthorized()
    ///             .content_type("application/json")
    ///             .body(r#"{"error":"missing or invalid credentials"}"#);
    ///
    ///         error::InternalError::from_response(err, res).into()
    ///     }))
    ///     .service(web::resource("/index.html").route(web::get().to(index)));
    /// ```
    pub fn error_handler<F>(mut self, handler: F) -> Config
    where
        F: Fn(AuthenticationError<Challenge>, &HttpRequest) -> actix_web::Error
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

impl AsRef<Challenge> for Config {
    fn as_ref(&self) -> &Challenge {
        &self.challenge
    }
}

impl AuthExtractorConfig for Config {
    type Inner = Challenge;

    fn into_inner(self) -> Self::Inner {
        self.challenge
    }
}

/// Extractor for HTTP Basic auth.
///
/// # Examples
/// ```
/// use actix_web_httpauth::extractors::basic::BasicAuth;
///
/// async fn index(auth: BasicAuth) -> String {
///     format!("Hello, {}!", auth.user_id())
/// }
/// ```
///
/// If authentication fails, this extractor fetches the [`Config`] instance from the [app data] in
/// order to properly form the `WWW-Authenticate` response header.
///
/// # Examples
/// ```
/// use actix_web::{web, App};
/// use actix_web_httpauth::extractors::basic::{self, BasicAuth};
///
/// async fn index(auth: BasicAuth) -> String {
///     format!("Hello, {}!", auth.user_id())
/// }
///
/// App::new()
///     .app_data(basic::Config::default().realm("Restricted area"))
///     .service(web::resource("/index.html").route(web::get().to(index)));
/// ```
///
/// [app data]: https://docs.rs/actix-web/4/actix_web/struct.App.html#method.app_data
#[derive(Debug, Clone)]
pub struct BasicAuth(Basic);

impl BasicAuth {
    /// Returns client's user-ID.
    pub fn user_id(&self) -> &str {
        self.0.user_id()
    }

    /// Returns client's password.
    pub fn password(&self) -> Option<&str> {
        self.0.password()
    }
}

impl From<Basic> for BasicAuth {
    fn from(basic: Basic) -> Self {
        Self(basic)
    }
}

impl FromRequest for BasicAuth {
    type Future = Ready<Result<Self, Self::Error>>;
    type Error = actix_web::Error;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> <Self as FromRequest>::Future {
        ready(
            Authorization::<Basic>::parse(req)
                .map(|auth| BasicAuth(auth.into_scheme()))
                .map_err(|err| {
                    log::debug!("`BasicAuth` extract error: {}", err);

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
    async fn extracts_credentials() {
        let req = TestRequest::default()
            .insert_header((header::AUTHORIZATION, "Basic dXNlcjpwYXNz"))
            .to_http_request();

        let auth = BasicAuth::extract(&req).await.unwrap();
        assert_eq!(auth.user_id(), "user");
        assert_eq!(auth.password(), Some("pass"));
    }

    #[tokio::test(flavor = "local")]
    async fn default_error_response() {
        let req = TestRequest::default()
            .app_data(Config::default().realm("example"))
            .to_http_request();

        let res = BasicAuth::extract(&req).await.unwrap_err().error_response();

        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            res.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            "Basic realm=\"example\"",
        );
    }

    #[tokio::test(flavor = "local")]
    async fn custom_error_handler() {
        let config = Config::default()
            .realm("example")
            .error_handler(|mut err, req| {
                assert_eq!(err.challenge_mut().realm.as_deref(), Some("example"));
                assert_eq!(req.path(), "/protected");

                let res = HttpResponse::Forbidden()
                    .content_type("application/json")
                    .body(r#"{"error":"invalid credentials"}"#);

                InternalError::from_response(err, res).into()
            });

        let req = TestRequest::with_uri("/protected")
            .insert_header((header::AUTHORIZATION, "Bearer token"))
            .app_data(config)
            .to_http_request();

        let res = BasicAuth::extract(&req).await.unwrap_err().error_response();

        assert_eq!(res.status(), StatusCode::FORBIDDEN);
        assert!(res.headers().get(header::WWW_AUTHENTICATE).is_none());

        let body = to_bytes(res.into_body()).await.unwrap();
        assert_eq!(body, r#"{"error":"invalid credentials"}"#);
    }
}
