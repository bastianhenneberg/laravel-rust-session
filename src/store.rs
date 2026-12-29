//! The session store behind the `database` driver.
//!
//! The framework reads a session when a request starts and writes all of it back when the request ends, so a request
//! that only looked at the session still replaces what another one stored in between. This store remembers what the
//! request read and leaves a payload the request didn't change alone.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use laravel::config::session::Session as SessionConfig;
use laravel::context::Context;
use laravel::crypt;
use laravel::db::{self, Builder, DatabaseManager, Value, col, values};
use laravel::session::{Identity, SessionStore, Write};
use laravel::time::Timestamp;
use serde_json::{Map, Value as Json};

/// Keeps each session in a row of the framework's `sessions` table.
#[derive(Debug)]
pub(crate) struct DatabaseStore {
    database: Arc<DatabaseManager>,
    connection: Option<String>,
    table: String,
    encrypted: bool,
}

impl DatabaseStore {
    pub(crate) fn new(database: Arc<DatabaseManager>, config: &SessionConfig) -> Self {
        Self {
            database,
            connection: config.connection.clone(),
            table: config.table.clone(),
            encrypted: config.encrypt,
        }
    }

    fn sessions(&self) -> laravel::Result<Builder> {
        let connection = match &self.connection {
            Some(name) => self.database.connection(name)?,
            None => self.database.default_connection()?,
        };

        Ok(connection.table(self.table.as_str()))
    }

    async fn create(&self, id: &str, payload: String, identity: &Identity) -> laravel::Result<()> {
        let row = values! {
            id: id,
            user_id: identity.user_id().map(|id| db::expr(user_id(id))),
            ip_address: identity.ip_address().map(|ip| ip.to_string()),
            user_agent: identity.user_agent(),
            payload: payload,
            last_activity: now(),
        };
        let replaced = ["user_id", "ip_address", "user_agent", "payload", "last_activity"];
        self.sessions()?.upsert(row, ["id"], replaced).await?;

        Ok(())
    }

    /// Keeps the session alive without touching what it holds.
    async fn renew(&self, id: &str, identity: &Identity) -> laravel::Result<()> {
        self.sessions()?
            .filter(col("id").eq(id))
            .update(values! {
                ip_address: identity.ip_address().map(|ip| ip.to_string()),
                user_agent: identity.user_agent(),
                last_activity: now(),
            })
            .await?;

        Ok(())
    }

    async fn overwrite(&self, id: &str, payload: String, identity: &Identity) -> laravel::Result<()> {
        self.sessions()?
            .filter(col("id").eq(id))
            .update(values! {
                user_id: identity.user_id().map(|id| db::expr(user_id(id))),
                ip_address: identity.ip_address().map(|ip| ip.to_string()),
                user_agent: identity.user_agent(),
                payload: payload,
                last_activity: now(),
            })
            .await?;

        Ok(())
    }

    /// The session's values, or none for a payload the application can't read, as the framework has it.
    fn decode(&self, payload: &str) -> Map<String, Json> {
        let json = if self.encrypted {
            crypt::decrypt_string(payload).unwrap_or_default()
        } else {
            payload.to_owned()
        };

        serde_json::from_str(&json).unwrap_or_default()
    }
}

impl SessionStore for DatabaseStore {
    async fn read(&self, id: &str, lifetime: Duration) -> laravel::Result<Option<String>> {
        let payload: Option<String> = self
            .sessions()?
            .filter(col("id").eq(id) & col("last_activity").ge(idle_since(lifetime)))
            // A replica may not have the previous request's write yet...
            .use_write_connection()
            .value("payload")
            .await?;

        if let Some(seen) = Seen::of(id).await {
            seen.remember(payload.clone());
        }

        Ok(payload)
    }

    async fn write(
        &self,
        id: &str,
        payload: String,
        _lifetime: Duration,
        identity: &Identity,
        write: Write,
    ) -> laravel::Result<()> {
        if write == Write::New {
            return self.create(id, payload, identity).await;
        }

        let read = Seen::of(id).await.and_then(|seen| seen.take());
        match read {
            Some(read) if self.decode(&read) == self.decode(&payload) => self.renew(id, identity).await,
            _ => self.overwrite(id, payload, identity).await,
        }
    }

    async fn destroy(&self, id: &str) -> laravel::Result<()> {
        self.sessions()?.filter(col("id").eq(id)).delete().await?;

        Ok(())
    }

    async fn destroy_others(&self, user_id: &serde_json::Value, except: &str) -> laravel::Result<()> {
        self.sessions()?
            .filter(col("user_id").eq(self::user_id(user_id)) & col("id").ne(except))
            .delete()
            .await?;

        Ok(())
    }

    async fn collect_garbage(&self, lifetime: Duration) -> laravel::Result<()> {
        self.sessions()?
            .filter(col("last_activity").lt(idle_since(lifetime)))
            .delete()
            .await?;

        Ok(())
    }
}

/// The payload the running request read, kept for as long as the request runs.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Option<String>>>);

impl Seen {
    /// The request's memory of the session `id`, or `None` outside of a request.
    async fn of(id: &str) -> Option<Self> {
        Context::current()?;

        Some(laravel::once_for(id.to_owned(), |_| std::future::ready(Self::default())).await)
    }

    fn remember(&self, payload: Option<String>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = payload;
    }

    fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The account's ID for the table's `user_id` column: a number, or a text, which a UUID column takes as well.
fn user_id(id: &serde_json::Value) -> Value<'_> {
    match id {
        serde_json::Value::Number(number) if number.is_i64() => Value::BigInteger(number.as_i64()),
        serde_json::Value::Number(number) if number.is_u64() => Value::UnsignedInteger(number.as_u64()),
        serde_json::Value::String(text) => Value::Text(Some(text.as_str().into())),
        other => Value::Text(Some(other.to_string().into())),
    }
}

fn now() -> Timestamp {
    laravel::now().timestamp()
}

/// The last activity before which a session has expired.
fn idle_since(lifetime: Duration) -> Timestamp {
    now().checked_sub(lifetime).unwrap_or(Timestamp::MIN)
}
