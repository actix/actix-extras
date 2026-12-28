use actix_web::cookie::time::{Duration, OffsetDateTime};
use anyhow::{Context as _, Error};
use aws_sdk_dynamodb::{
    config::Credentials,
    operation::{
        put_item::{builders::PutItemFluentBuilder, PutItemError},
        update_item::UpdateItemError,
    },
    types::AttributeValue,
    Client,
};

use super::{
    format::{deserialize_session_state, serialize_session_state},
    generate_session_key,
    interface::SessionState,
    LoadError, SaveError, SessionKey, SessionStore, UpdateError,
};

const IS_LIVE: &str = "#ttl > :now";

/// Use Amazon DynamoDB as session storage backend.
///
/// The table needs a string partition key and no sort key. Enable [Time to Live] on the TTL
/// attribute so DynamoDB deletes expired sessions. Deletion can lag by days, so the store ignores
/// expired sessions itself.
///
/// Create the store once outside `HttpServer::new()` so all workers share its connections.
///
/// ```no_run
/// use actix_session::{storage::DynamoDbSessionStore, SessionMiddleware};
/// use actix_web::{cookie::Key, web, App, HttpResponse, HttpServer};
/// use aws_config::BehaviorVersion;
/// use aws_sdk_dynamodb::Client;
///
/// // The secret key would usually be read from a configuration file/environment variables.
/// fn get_secret_key() -> Key {
///     # todo!()
///     // [...]
/// }
///
/// #[actix_web::main]
/// async fn main() -> std::io::Result<()> {
///     let secret_key = get_secret_key();
///     let aws_config = aws_config::load_defaults(BehaviorVersion::latest()).await;
///     let store = DynamoDbSessionStore::new(Client::new(&aws_config), "sessions");
///
///     HttpServer::new(move || {
///         App::new()
///             .wrap(SessionMiddleware::new(store.clone(), secret_key.clone()))
///             .default_service(web::to(|| HttpResponse::Ok()))
///     })
///     .bind(("127.0.0.1", 8080))?
///     .run()
///     .await
/// }
/// ```
///
/// # Credentials
///
/// The store uses the credentials of the supplied [`Client`]. `aws_config::load_defaults()` looks
/// for them in environment variables, `~/.aws` profiles, and the IAM role of the deployed service.
/// To use a fixed access key instead, see [`DynamoDbSessionStoreBuilder::access_key()`].
///
/// [Time to Live]: https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/TTL.html
#[derive(Clone)]
pub struct DynamoDbSessionStore {
    client: Client,
    configuration: Configuration,
}

#[derive(Clone)]
struct Configuration {
    table_name: String,
    key_name: String,
    state_name: String,
    ttl_name: String,
    consistent_read: bool,
}

impl DynamoDbSessionStore {
    /// Creates a new instance of [`DynamoDbSessionStore`] using the default configuration.
    pub fn new(client: Client, table_name: impl Into<String>) -> Self {
        Self::builder(client, table_name).build()
    }

    /// Returns a fluent API builder to configure [`DynamoDbSessionStore`].
    pub fn builder(client: Client, table_name: impl Into<String>) -> DynamoDbSessionStoreBuilder {
        DynamoDbSessionStoreBuilder {
            client,
            configuration: Configuration {
                table_name: table_name.into(),
                key_name: "id".to_owned(),
                state_name: "state".to_owned(),
                ttl_name: "ttl".to_owned(),
                consistent_read: true,
            },
        }
    }

    fn put(
        &self,
        session_key: &SessionKey,
        state: String,
        expires_at: i64,
    ) -> PutItemFluentBuilder {
        let config = &self.configuration;

        self.client
            .put_item()
            .table_name(&config.table_name)
            .item(&config.key_name, string(session_key.as_ref()))
            .item(&config.state_name, AttributeValue::S(state))
            .item(&config.ttl_name, number(expires_at))
    }
}

/// A fluent builder to construct a [`DynamoDbSessionStore`] instance with custom configuration
/// parameters.
#[must_use]
pub struct DynamoDbSessionStoreBuilder {
    client: Client,
    configuration: Configuration,
}

impl DynamoDbSessionStoreBuilder {
    /// Set the name of the table's partition key.
    ///
    /// Defaults to `id`.
    pub fn key_name(mut self, name: impl Into<String>) -> Self {
        self.configuration.key_name = name.into();
        self
    }

    /// Set the name of the attribute that holds the session state.
    ///
    /// Defaults to `state`.
    pub fn state_name(mut self, name: impl Into<String>) -> Self {
        self.configuration.state_name = name.into();
        self
    }

    /// Set the name of the attribute that holds the expiry, in seconds since the Unix epoch.
    ///
    /// Defaults to `ttl`.
    pub fn ttl_name(mut self, name: impl Into<String>) -> Self {
        self.configuration.ttl_name = name.into();
        self
    }

    /// Set whether loading a session uses a strongly consistent read.
    ///
    /// Defaults to `true`. Eventually consistent reads cost half as much, but can return stale
    /// state or a session that was just deleted, such as after a logout.
    pub fn consistent_read(mut self, consistent_read: bool) -> Self {
        self.configuration.consistent_read = consistent_read;
        self
    }

    /// Set a fixed access key to use instead of the credentials of the supplied [`Client`].
    ///
    /// Prefer the client's own credentials, such as an IAM role, as they can be short-lived. Never
    /// hardcode the secret access key.
    pub fn access_key(
        mut self,
        access_key_id: impl Into<String>,
        secret_access_key: impl Into<String>,
    ) -> Self {
        let credentials = Credentials::new(
            access_key_id,
            secret_access_key,
            None,
            None,
            "DynamoDbSessionStoreBuilder",
        );
        let config = self
            .client
            .config()
            .to_builder()
            .credentials_provider(credentials)
            .build();

        self.client = Client::from_conf(config);
        self
    }

    /// Finalises builder and returns a [`DynamoDbSessionStore`] instance.
    ///
    /// # Panics
    /// Panics if the key, state, and TTL attribute names are not distinct.
    #[must_use]
    pub fn build(self) -> DynamoDbSessionStore {
        let Configuration {
            key_name,
            state_name,
            ttl_name,
            ..
        } = &self.configuration;

        assert!(
            key_name != state_name && key_name != ttl_name && state_name != ttl_name,
            "session attribute names must be distinct"
        );

        DynamoDbSessionStore {
            client: self.client,
            configuration: self.configuration,
        }
    }
}

impl SessionStore for DynamoDbSessionStore {
    async fn load(&self, session_key: &SessionKey) -> Result<Option<SessionState>, LoadError> {
        let config = &self.configuration;

        let output = self
            .client
            .get_item()
            .table_name(&config.table_name)
            .key(&config.key_name, string(session_key.as_ref()))
            .consistent_read(config.consistent_read)
            .send()
            .await
            .map_err(|err| LoadError::Other(err.into()))?;

        let Some(item) = output.item else {
            return Ok(None);
        };

        let expires_at = item
            .get(&config.ttl_name)
            .and_then(|ttl| ttl.as_n().ok()?.parse::<i64>().ok());

        if expires_at.is_none_or(|expires_at| expires_at <= unix_now()) {
            return Ok(None);
        }

        item.get(&config.state_name)
            .and_then(|state| state.as_s().ok())
            .context("Session state is not a string attribute")
            .and_then(|state| deserialize_session_state(state))
            .map(Some)
            .map_err(LoadError::Deserialization)
    }

    async fn save(
        &self,
        session_state: SessionState,
        ttl: &Duration,
    ) -> Result<SessionKey, SaveError> {
        let state = serialize_session_state(&session_state).map_err(SaveError::Serialization)?;
        let session_key = generate_session_key();

        // A condition would make the client's retry fail if the first response was lost.
        self.put(&session_key, state, deadline(unix_now(), ttl))
            .send()
            .await
            .map_err(|err| SaveError::Other(err.into()))?;

        Ok(session_key)
    }

    async fn update(
        &self,
        session_key: SessionKey,
        session_state: SessionState,
        ttl: &Duration,
    ) -> Result<SessionKey, UpdateError> {
        let state = serialize_session_state(&session_state).map_err(UpdateError::Serialization)?;
        let now = unix_now();

        let result = self
            .put(&session_key, state, deadline(now, ttl))
            .condition_expression(IS_LIVE)
            .expression_attribute_names("#ttl", &self.configuration.ttl_name)
            .expression_attribute_values(":now", number(now))
            .send()
            .await;

        let Err(err) = result else {
            return Ok(session_key);
        };

        let session_is_gone = err
            .as_service_error()
            .is_some_and(PutItemError::is_conditional_check_failed_exception);

        if !session_is_gone {
            return Err(UpdateError::Other(err.into()));
        }

        self.save(session_state, ttl)
            .await
            .map_err(|err| match err {
                SaveError::Serialization(err) => UpdateError::Serialization(err),
                SaveError::Other(err) => UpdateError::Other(err),
            })
    }

    async fn update_ttl(&self, session_key: &SessionKey, ttl: &Duration) -> Result<(), Error> {
        let config = &self.configuration;
        let now = unix_now();

        let result = self
            .client
            .update_item()
            .table_name(&config.table_name)
            .key(&config.key_name, string(session_key.as_ref()))
            .update_expression("SET #ttl = :expires_at")
            .condition_expression(IS_LIVE)
            .expression_attribute_names("#ttl", &config.ttl_name)
            .expression_attribute_values(":expires_at", number(deadline(now, ttl)))
            .expression_attribute_values(":now", number(now))
            .send()
            .await;

        let Err(err) = result else {
            return Ok(());
        };

        let session_is_gone = err
            .as_service_error()
            .is_some_and(UpdateItemError::is_conditional_check_failed_exception);

        if session_is_gone {
            Ok(())
        } else {
            Err(err.into())
        }
    }

    async fn delete(&self, session_key: &SessionKey) -> Result<(), Error> {
        let config = &self.configuration;

        self.client
            .delete_item()
            .table_name(&config.table_name)
            .key(&config.key_name, string(session_key.as_ref()))
            .send()
            .await?;

        Ok(())
    }
}

fn string(value: &str) -> AttributeValue {
    AttributeValue::S(value.to_owned())
}

fn number(value: i64) -> AttributeValue {
    AttributeValue::N(value.to_string())
}

fn unix_now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

fn deadline(now: i64, ttl: &Duration) -> i64 {
    now.saturating_add(ttl.whole_seconds())
}

#[cfg(test)]
mod tests {
    use aws_config::{BehaviorVersion, Region};
    use aws_sdk_dynamodb::types::{
        AttributeDefinition, BillingMode, KeySchemaElement, KeyType, ScalarAttributeType,
    };
    use serde_json::json;

    use super::*;
    use crate::test_helpers::acceptance_test_suite;

    async fn client(access_key_id: &str) -> Client {
        let aws_config = aws_config::defaults(BehaviorVersion::latest())
            .region(Region::from_static("us-east-1"))
            .credentials_provider(Credentials::new(access_key_id, "test", None, None, "test"))
            .endpoint_url("http://127.0.0.1:8000")
            .load()
            .await;

        Client::new(&aws_config)
    }

    async fn store_with(
        configure: impl FnOnce(DynamoDbSessionStoreBuilder) -> DynamoDbSessionStoreBuilder,
    ) -> DynamoDbSessionStore {
        let table_name = String::from(generate_session_key());
        let store = configure(DynamoDbSessionStore::builder(
            client("test").await,
            table_name,
        ))
        .build();

        let Configuration {
            table_name,
            key_name,
            ..
        } = &store.configuration;

        store
            .client
            .create_table()
            .table_name(table_name)
            .billing_mode(BillingMode::PayPerRequest)
            .key_schema(
                KeySchemaElement::builder()
                    .attribute_name(key_name)
                    .key_type(KeyType::Hash)
                    .build()
                    .unwrap(),
            )
            .attribute_definitions(
                AttributeDefinition::builder()
                    .attribute_name(key_name)
                    .attribute_type(ScalarAttributeType::S)
                    .build()
                    .unwrap(),
            )
            .send()
            .await
            .unwrap();

        store
    }

    async fn store() -> DynamoDbSessionStore {
        store_with(|builder| builder).await
    }

    fn state() -> SessionState {
        SessionState::from_iter([("user".to_owned(), json!({ "name": "\"ferris\" 🦀" }))])
    }

    async fn stored_ttl(store: &DynamoDbSessionStore, session_key: &SessionKey) -> i64 {
        let output = store
            .client
            .get_item()
            .table_name(&store.configuration.table_name)
            .key(&store.configuration.key_name, string(session_key.as_ref()))
            .consistent_read(true)
            .send()
            .await
            .unwrap();

        output.item.unwrap()[&store.configuration.ttl_name]
            .as_n()
            .unwrap()
            .parse()
            .unwrap()
    }

    #[tokio::test(flavor = "local")]
    async fn test_session_workflow() {
        let store = store().await;
        acceptance_test_suite(move || store.clone(), true).await;
    }

    #[tokio::test(flavor = "local")]
    async fn custom_configuration_round_trips() {
        let store = store_with(|builder| {
            builder
                .key_name("PK")
                .state_name("session data")
                .ttl_name("expires.at")
                .consistent_read(false)
        })
        .await;
        let ttl = Duration::minutes(1);

        let key = store.save(SessionState::new(), &ttl).await.unwrap();
        let original = key.as_ref().to_owned();
        let key = store.update(key, state(), &ttl).await.unwrap();
        store.update_ttl(&key, &ttl).await.unwrap();

        assert_eq!(key.as_ref(), original);
        assert_eq!(store.load(&key).await.unwrap(), Some(state()));
    }

    /// DynamoDB Local keeps separate tables for each access key ID.
    #[tokio::test(flavor = "local")]
    async fn access_key_replaces_the_credentials_of_the_client() {
        let owner = store().await;
        let key = owner.save(state(), &Duration::minutes(1)).await.unwrap();
        let table_name = &owner.configuration.table_name;

        let other = DynamoDbSessionStore::new(client("other").await, table_name);
        assert!(matches!(other.load(&key).await, Err(LoadError::Other(_))));

        let replaced = DynamoDbSessionStore::builder(other.client, table_name)
            .access_key("test", "test")
            .build();
        assert_eq!(replaced.load(&key).await.unwrap(), Some(state()));
    }

    #[tokio::test(flavor = "local")]
    async fn loading_a_missing_or_deleted_session_returns_none() {
        let store = store().await;
        assert!(store.load(&generate_session_key()).await.unwrap().is_none());

        let key = store.save(state(), &Duration::minutes(1)).await.unwrap();
        store.delete(&key).await.unwrap();
        store.delete(&key).await.unwrap();
        assert!(store.load(&key).await.unwrap().is_none());
    }

    #[tokio::test(flavor = "local")]
    async fn loading_an_invalid_session_state_returns_deserialization_error() {
        let store = store().await;
        let key = generate_session_key();
        let expires_at = deadline(unix_now(), &Duration::minutes(1));

        store
            .put(&key, "random-thing-which-is-not-json".into(), expires_at)
            .send()
            .await
            .unwrap();
        assert!(matches!(
            store.load(&key).await.unwrap_err(),
            LoadError::Deserialization(_),
        ));

        store
            .put(&key, String::new(), expires_at)
            .item("state", AttributeValue::Bool(true))
            .send()
            .await
            .unwrap();
        assert!(matches!(
            store.load(&key).await.unwrap_err(),
            LoadError::Deserialization(_),
        ));
    }

    #[tokio::test(flavor = "local")]
    async fn expired_sessions_awaiting_deletion_cannot_be_used() {
        let store = store().await;
        let ttl = Duration::minutes(1);
        let key = store.save(state(), &Duration::ZERO).await.unwrap();
        let original = key.as_ref().to_owned();
        let expired_at = stored_ttl(&store, &key).await;

        assert!(store.load(&key).await.unwrap().is_none());

        store.update_ttl(&key, &ttl).await.unwrap();
        assert_eq!(stored_ttl(&store, &key).await, expired_at);

        let key = store.update(key, state(), &ttl).await.unwrap();
        assert_ne!(key.as_ref(), original);
        assert_eq!(store.load(&key).await.unwrap(), Some(state()));
    }

    #[tokio::test(flavor = "local")]
    async fn updating_a_deleted_session_does_not_revive_its_key() {
        let store = store().await;
        let ttl = Duration::minutes(1);
        let key = store.save(state(), &ttl).await.unwrap();
        let deleted = SessionKey::try_from(key.as_ref().to_owned()).unwrap();
        store.delete(&key).await.unwrap();

        store.update_ttl(&key, &ttl).await.unwrap();
        let key = store.update(key, state(), &ttl).await.unwrap();

        assert_ne!(key, deleted);
        assert!(store.load(&deleted).await.unwrap().is_none());
    }

    #[tokio::test(flavor = "local")]
    async fn refreshing_extends_the_ttl_and_preserves_the_state() {
        let store = store().await;
        let key = store.save(state(), &Duration::minutes(1)).await.unwrap();
        let before = stored_ttl(&store, &key).await;

        store.update_ttl(&key, &Duration::hours(1)).await.unwrap();

        assert!(stored_ttl(&store, &key).await >= before + 59 * 60);
        assert_eq!(store.load(&key).await.unwrap(), Some(state()));
    }

    #[tokio::test(flavor = "local")]
    async fn service_errors_are_not_mistaken_for_missing_sessions() {
        let mut store = store().await;
        store.configuration.table_name = "missing-table".into();
        let key = generate_session_key();
        let ttl = Duration::minutes(1);

        assert!(matches!(store.load(&key).await, Err(LoadError::Other(_))));
        assert!(matches!(
            store.save(state(), &ttl).await,
            Err(SaveError::Other(_))
        ));
        assert!(store.update_ttl(&key, &ttl).await.is_err());
        assert!(store.delete(&key).await.is_err());
        assert!(matches!(
            store.update(key, state(), &ttl).await,
            Err(UpdateError::Other(_))
        ));
    }

    #[tokio::test(flavor = "local")]
    #[should_panic(expected = "session attribute names must be distinct")]
    async fn duplicate_attribute_names_are_invalid() {
        store_with(|builder| builder.key_name("ttl")).await;
    }
}
