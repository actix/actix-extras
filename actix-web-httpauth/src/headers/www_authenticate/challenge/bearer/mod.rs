//! Challenge for the "Bearer" HTTP Authentication Scheme.

mod builder;
mod challenge;
mod errors;

pub use self::{builder::BearerBuilder, challenge::Bearer, errors::Error};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_bytes() {
        let bearer = Bearer::build()
            .error(Error::InvalidToken)
            .error_description("Token expired")
            .finish();

        assert_eq!(
            bearer.to_string(),
            "Bearer error=\"invalid_token\", error_description=\"Token expired\"",
        );
    }

    #[test]
    fn bare_bearer_has_no_attributes() {
        assert_eq!(Bearer::default().to_string(), "Bearer");
    }

    #[test]
    fn all_attributes_comma_separated_in_order() {
        let b = Bearer::build()
            .realm("example \"api\"")
            .scope("openid profile email")
            .error(Error::InsufficientScope)
            .error_description("more scope required")
            .error_uri("http://example.org")
            .resource_metadata("https://example.org/.well-known/oauth-protected-resource")
            .finish();
        assert_eq!(
            b.to_string(),
            "Bearer realm=\"example \\\"api\\\"\", scope=\"openid profile email\", \
             error=\"insufficient_scope\", error_description=\"more scope required\", \
             error_uri=\"http://example.org\", \
             resource_metadata=\"https://example.org/.well-known/oauth-protected-resource\""
        );
    }

    #[test]
    fn resource_metadata_only() {
        let b = Bearer::build()
            .resource_metadata("https://resource.example.com/.well-known/oauth-protected-resource")
            .finish();
        assert_eq!(
            b.to_string(),
            "Bearer resource_metadata=\"https://resource.example.com/.well-known/oauth-protected-resource\""
        );
    }

    #[test]
    fn header_value_matches_display() {
        use actix_web::http::header::TryIntoHeaderValue;

        let b = Bearer::build().realm("r").scope("s").finish();
        let hv = b.clone().try_into_value().unwrap();
        assert_eq!(hv.to_str().unwrap(), b.to_string());
    }
}
