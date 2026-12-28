//! Pluggable storage backends for session state.

#[cfg(feature = "cookie-session")]
mod cookie;
#[cfg(feature = "dynamodb")]
mod dynamodb;
#[cfg(any(
    feature = "cookie-session",
    feature = "dynamodb",
    feature = "redis-session",
    test
))]
mod format;
mod interface;
#[cfg(feature = "memory-session")]
mod memory;
#[cfg(feature = "redis-session")]
mod redis_rs;
mod session_key;
mod utils;

#[cfg(feature = "cookie-session")]
pub use self::cookie::CookieSessionStore;
#[cfg(feature = "dynamodb")]
pub use self::dynamodb::{DynamoDbSessionStore, DynamoDbSessionStoreBuilder};
#[cfg(feature = "memory-session")]
pub use self::memory::MemorySessionStore;
#[cfg(feature = "redis-session")]
pub use self::redis_rs::{RedisSessionStore, RedisSessionStoreBuilder};
pub use self::{
    interface::{LoadError, SaveError, SessionStore, UpdateError},
    session_key::SessionKey,
    utils::generate_session_key,
};
