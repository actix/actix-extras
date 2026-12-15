use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use actix_web::{cookie::time::SignedDuration, rt::time::Instant};
use anyhow::Context as _;
use parking_lot::{Mutex, MutexGuard};

use super::{
    generate_session_key, interface::SessionState, LoadError, SaveError, SessionKey, SessionStore,
    UpdateError,
};

#[derive(Default)]
struct Sessions {
    entries: HashMap<Arc<str>, (Instant, SessionState)>,
    // Keep one deadline per session so refreshes cannot grow the index.
    expirations: BTreeSet<(Instant, Arc<str>)>,
}

impl Sessions {
    fn fresh_key(&self) -> SessionKey {
        loop {
            let key = generate_session_key();
            if !self.entries.contains_key(key.as_ref()) {
                return key;
            }
        }
    }

    fn remove(&mut self, key: &str) -> Option<(Arc<str>, SessionState)> {
        let (key, (expires_at, state)) = self.entries.remove_entry(key)?;
        self.expirations.remove(&(expires_at, key.clone()));
        Some((key, state))
    }

    fn insert(&mut self, key: Arc<str>, state: SessionState, expires_at: Instant) {
        self.expirations.insert((expires_at, key.clone()));
        self.entries.insert(key, (expires_at, state));
    }

    fn evict_first(&mut self) {
        if let Some((_, key)) = self.expirations.pop_first() {
            self.entries.remove(&key);
        }
    }
}

/// Stores session state in memory in a single process.
///
/// Enable the `memory-session` feature to use this store. Clones share sessions. Separate stores
/// and separate processes do not share sessions. A restart discards all sessions.
///
/// The default limit is 10,000 sessions. The limit applies to the session count, not the size of
/// the data. Each operation removes expired sessions. If the store is full, a new session replaces
/// the session that expires first. This can log a user out before their session cookie expires.
///
/// Saving, updating, or refreshing a session sets its expiry from the supplied TTL. A zero or
/// negative TTL expires it immediately. Loading a session does not extend its lifetime.
///
/// Create the store and cookie key outside `HttpServer::new` so all workers use the same sessions.
///
/// ```no_run
/// use actix_session::{storage::MemorySessionStore, Session, SessionMiddleware};
/// use actix_web::{cookie::Key, web, App, HttpServer};
///
/// #[actix_web::main]
/// async fn main() -> std::io::Result<()> {
///     let store = MemorySessionStore::with_capacity(5_000);
///     let key = Key::generate();
///
///     HttpServer::new(move || {
///         App::new()
///             .wrap(SessionMiddleware::new(store.clone(), key.clone()))
///             .route("/", web::get().to(|session: Session| async move {
///                 let visits = session.get::<u64>("visits")?.unwrap_or(0) + 1;
///                 session.insert("visits", visits)?;
///                 Ok::<_, actix_web::Error>(format!("Visits: {visits}"))
///             }))
///     })
///     .bind(("127.0.0.1", 8080))?
///     .run()
///     .await
/// }
/// ```
#[derive(Clone)]
pub struct MemorySessionStore {
    sessions: Arc<Mutex<Sessions>>,
    capacity: usize,
}

impl_more::impl_default_by_new!(MemorySessionStore);

impl MemorySessionStore {
    /// Creates a store that holds up to 10,000 sessions.
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(10_000)
    }

    /// Creates a store that holds at most `capacity` sessions across all clones.
    ///
    /// # Panics
    /// Panics if `capacity` is zero.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(capacity > 0, "session capacity must be positive");

        Self {
            sessions: Arc::default(),
            capacity,
        }
    }

    fn sessions(&self) -> MutexGuard<'_, Sessions> {
        let mut sessions = self.sessions.lock();
        let now = Instant::now();

        while sessions
            .expirations
            .first()
            .is_some_and(|(expiry, _)| *expiry <= now)
        {
            sessions.evict_first();
        }

        sessions
    }

    fn write(
        &self,
        key: Option<SessionKey>,
        state: SessionState,
        ttl: SignedDuration,
    ) -> anyhow::Result<SessionKey> {
        let mut sessions = self.sessions();
        let expires_at = deadline(ttl)?;

        // An update can race with expiry or deletion. Never reuse an invalidated key.
        let key = match key {
            Some(key) if sessions.remove(key.as_ref()).is_some() => key,
            _ => sessions.fresh_key(),
        };

        if let Some(expires_at) = expires_at {
            if sessions.entries.len() == self.capacity {
                sessions.evict_first();
            }

            sessions.insert(Arc::from(key.as_ref()), state, expires_at);
        }

        Ok(key)
    }
}

impl SessionStore for MemorySessionStore {
    async fn load(&self, session_key: &SessionKey) -> Result<Option<SessionState>, LoadError> {
        Ok(self
            .sessions()
            .entries
            .get(session_key.as_ref())
            .map(|(_, state)| state.clone()))
    }

    async fn save(
        &self,
        session_state: SessionState,
        ttl: &SignedDuration,
    ) -> Result<SessionKey, SaveError> {
        self.write(None, session_state, *ttl)
            .map_err(SaveError::Other)
    }

    async fn update(
        &self,
        session_key: SessionKey,
        session_state: SessionState,
        ttl: &SignedDuration,
    ) -> Result<SessionKey, UpdateError> {
        self.write(Some(session_key), session_state, *ttl)
            .map_err(UpdateError::Other)
    }

    async fn update_ttl(
        &self,
        session_key: &SessionKey,
        ttl: &SignedDuration,
    ) -> anyhow::Result<()> {
        let mut sessions = self.sessions();
        let key = session_key.as_ref();

        if !sessions.entries.contains_key(key) {
            return Ok(());
        }

        let expires_at = deadline(*ttl)?;
        let (key, state) = sessions.remove(key).unwrap();

        if let Some(expires_at) = expires_at {
            sessions.insert(key, state, expires_at);
        }

        Ok(())
    }

    async fn delete(&self, session_key: &SessionKey) -> anyhow::Result<()> {
        self.sessions().remove(session_key.as_ref());
        Ok(())
    }
}

fn deadline(ttl: SignedDuration) -> anyhow::Result<Option<Instant>> {
    if !ttl.is_positive() {
        return Ok(None);
    }

    let expires_at = Instant::now()
        .checked_add(ttl.try_into()?)
        .context("Session TTL is too large")?;

    Ok(Some(expires_at))
}

#[cfg(test)]
mod tests {
    use std::time::Duration as StdDuration;

    use serde_json::json;
    use tokio::time::advance;

    use super::*;
    use crate::test_helpers::acceptance_test_suite;

    #[tokio::test(flavor = "local")]
    async fn test_session_workflow() {
        let store = MemorySessionStore::new();
        acceptance_test_suite(move || store.clone(), true).await;
    }

    #[test]
    #[should_panic(expected = "session capacity must be positive")]
    fn zero_capacity_is_invalid() {
        let _ = MemorySessionStore::with_capacity(0);
    }

    #[tokio::test]
    async fn clones_share_state_and_invalidation() {
        let store = MemorySessionStore::new();
        let worker = store.clone();
        let ttl = SignedDuration::minutes(5);
        let mut state = SessionState::new();
        state.insert("user".into(), json!({"id": 42}));

        let key = store.save(state.clone(), &ttl).await.unwrap();
        assert_eq!(worker.load(&key).await.unwrap(), Some(state));
        let separate_store = MemorySessionStore::new();
        assert!(separate_store.load(&key).await.unwrap().is_none());

        worker.delete(&key).await.unwrap();
        store.delete(&key).await.unwrap();
        worker.update_ttl(&key, &ttl).await.unwrap();
        assert!(store.load(&key).await.unwrap().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn update_preserves_live_keys_and_replaces_expired_keys() {
        let store = MemorySessionStore::new();
        let ttl = SignedDuration::seconds(2);
        let key = store.save(SessionState::new(), &ttl).await.unwrap();
        let original = key.as_ref().to_owned();
        let mut state = SessionState::new();
        state.insert("counter".into(), json!(1));

        advance(StdDuration::from_secs(1)).await;
        let key = store.update(key, state.clone(), &ttl).await.unwrap();
        assert_eq!(key.as_ref(), original);

        advance(StdDuration::from_secs(1)).await;
        assert_eq!(store.load(&key).await.unwrap(), Some(state.clone()));

        advance(StdDuration::from_secs(1)).await;
        let key = store.update(key, state.clone(), &ttl).await.unwrap();
        assert_ne!(key.as_ref(), original);
        assert_eq!(store.load(&key).await.unwrap(), Some(state));
    }

    #[tokio::test(start_paused = true)]
    async fn refresh_preserves_state_and_cannot_revive_an_expired_session() {
        let store = MemorySessionStore::new();
        let ttl = SignedDuration::milliseconds(500);
        let mut state = SessionState::new();
        state.insert("counter".into(), json!(1));
        let key = store.save(state.clone(), &ttl).await.unwrap();

        advance(StdDuration::from_millis(250)).await;
        store.update_ttl(&key, &ttl).await.unwrap();
        advance(StdDuration::from_millis(250)).await;
        assert_eq!(store.load(&key).await.unwrap(), Some(state));

        advance(StdDuration::from_millis(250)).await;
        store.update_ttl(&key, &ttl).await.unwrap();
        assert!(store.load(&key).await.unwrap().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn capacity_uses_the_current_expiry_order() {
        let store = MemorySessionStore::with_capacity(2);
        let ttl = SignedDuration::seconds(2);
        let first = store.save(SessionState::new(), &ttl).await.unwrap();
        let second = store.save(SessionState::new(), &ttl).await.unwrap();
        store
            .update_ttl(&first, &SignedDuration::seconds(5))
            .await
            .unwrap();

        let third = store.save(SessionState::new(), &ttl).await.unwrap();
        assert!(store.load(&second).await.unwrap().is_none());
        assert!(store.load(&first).await.unwrap().is_some());
        assert!(store.load(&third).await.unwrap().is_some());

        advance(StdDuration::from_secs(2)).await;
        let fourth = store.save(SessionState::new(), &ttl).await.unwrap();
        assert!(store.load(&third).await.unwrap().is_none());
        assert!(store.load(&first).await.unwrap().is_some());
        assert!(store.load(&fourth).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn non_positive_ttl_expires_immediately_without_evicting_live_sessions() {
        let store = MemorySessionStore::with_capacity(1);
        let key = store
            .save(SessionState::new(), &SignedDuration::minutes(1))
            .await
            .unwrap();

        let expired = store
            .save(SessionState::new(), &SignedDuration::ZERO)
            .await
            .unwrap();
        assert!(store.load(&expired).await.unwrap().is_none());
        assert!(store.load(&key).await.unwrap().is_some());

        store
            .update_ttl(&key, &SignedDuration::seconds(-1))
            .await
            .unwrap();
        assert!(store.load(&key).await.unwrap().is_none());
    }
}
