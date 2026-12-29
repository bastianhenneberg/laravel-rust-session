//! The session store behind the `database` driver.

use std::sync::Arc;
use std::time::Duration;

use laravel::config::session::Session as SessionConfig;
use laravel::db::{self, Builder, DatabaseManager, Value, col, values};
use laravel::session::{Identity, SessionStore, Write};
use laravel::time::Timestamp;

/// Keeps each session in a row of the framework's `sessions` table.
#[derive(Debug)]
pub(crate) struct DatabaseStore {
    database: Arc<DatabaseManager>,
    connection: Option<String>,
    table: String,
}

impl DatabaseStore {
    pub(crate) fn new(database: Arc<DatabaseManager>, config: &SessionConfig) -> Self {
        Self {
            database,
            connection: config.connection.clone(),
            table: config.table.clone(),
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
}

impl SessionStore for DatabaseStore {
    async fn read(&self, id: &str, lifetime: Duration) -> laravel::Result<Option<String>> {
        self.sessions()?
            .filter(col("id").eq(id) & col("last_activity").ge(idle_since(lifetime)))
            // A replica may not have the previous request's write yet...
            .use_write_connection()
            .value("payload")
            .await
    }

    async fn write(
        &self,
        id: &str,
        payload: String,
        _lifetime: Duration,
        identity: &Identity,
        write: Write,
    ) -> laravel::Result<()> {
        match write {
            Write::New => self.create(id, payload, identity).await,
            Write::Existing => self.overwrite(id, payload, identity).await,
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
