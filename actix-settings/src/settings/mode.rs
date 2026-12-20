use serde::Deserialize;

use crate::{AsResult, Parse};

/// The deployment environment specified by [`actix.mode`](crate::ActixSettings::mode).
///
/// Your application decides how to use this value. For example, it can select a log filter
/// based on the mode.
///
/// ```
/// use actix_settings::{Mode, Settings};
///
/// let settings = Settings::from_default_template();
/// let filter = match settings.actix.mode {
///     Mode::Development => "actix_web=debug",
///     Mode::Production => "actix_web=info",
/// };
///
/// assert_eq!(filter, "actix_web=debug");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Marks development environment.
    Development,

    /// Marks production environment.
    Production,
}

impl Parse for Mode {
    fn parse(string: &str) -> AsResult<Self> {
        match string {
            "development" => Ok(Self::Development),
            "production" => Ok(Self::Production),
            _ => Err(InvalidValue! {
                expected: "\"development\" | \"production\".",
                got: string,
            }),
        }
    }
}
