//! The session store behind the `database` driver.
//!
//! The framework reads a session when a request starts and writes all of it back when the request ends, so a request
//! that only looked at the session still replaces what another one stored in between. This store remembers what the
//! request read: a payload the request didn't change is left alone, and a change is stored only over the payload it was
//! made on. When another request was faster, both changes are merged. When the session is gone by then, the answer goes
//! without its cookie.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use laravel::config::session::Session as SessionConfig;
use laravel::context::Context;
use laravel::crypt;
use laravel::db::{
    self, Builder, Condition, Connection, DatabaseError, DatabaseManager, Driver, ErrorKind, Expr, Value, Values, col,
    values,
};
use laravel::session::{Identity, SessionStore, Write};
use laravel::time::Timestamp;
use serde_json::{Map, Value as Json};

use crate::cookie::SessionEnded;
use crate::merge::{AUTH, merge};
use crate::replaced::{self, CameLate};

/// How often a session is stored or ended when the database picks the statement to resolve a deadlock.
const ATTEMPTS: u32 = 5;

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

    fn connection(&self) -> laravel::Result<Connection> {
        match &self.connection {
            Some(name) => self.database.connection(name),
            None => self.database.default_connection(),
        }
    }

    fn sessions(&self) -> laravel::Result<Builder> {
        Ok(self.connection()?.table(self.table.as_str()))
    }

    async fn create(&self, id: &str, payload: String, identity: &Identity) -> laravel::Result<()> {
        let row = replacing(payload, identity)
            .set("id", id)
            .set("user_id", account(identity));
        let replaced = ["user_id", "ip_address", "user_agent", "payload", "last_activity"];
        let sessions = self.sessions()?;

        through_deadlocks(|| sessions.upsert(row.clone(), ["id"], replaced)).await?;

        Ok(())
    }

    /// Keeps the session alive without touching what it holds, and tells whether there still is one.
    async fn renew(&self, id: &str, identity: &Identity) -> laravel::Result<bool> {
        let session = self.sessions()?.filter(col("id").eq(id));

        if through_deadlocks(|| session.update(renewing(identity))).await? > 0 {
            return Ok(true);
        }

        // MySQL and MariaDB don't count a row that already held the same time, address and browser...
        session.use_write_connection().exists().await
    }

    /// Stores what a request made of the payload it `read`, and tells whether there still is a session. One that is
    /// gone by now stays gone.
    async fn change(&self, id: &str, read: &str, payload: String, identity: &Identity) -> laravel::Result<bool> {
        let unchanged = col("id").eq(id) & self.holds(read)?;
        let row = replacing(payload.clone(), identity).set("user_id", account(identity));
        match self.sessions()?.filter(unchanged).update(row).await {
            Ok(0) => {}
            Ok(_) => return Ok(true),
            // The transaction below stores the change, whether or not another one came first...
            Err(error) if is_deadlock(&error) => {}
            Err(error) => return Err(error),
        }

        let (read, mine) = (self.decode(read), self.decode(&payload));
        self.connection()?
            .transaction_with_attempts(ATTEMPTS, async |_| {
                let session = self.sessions()?.filter(col("id").eq(id));
                let stored: Option<String> = session.clone().lock_for_update().value("payload").await?;
                let Some(stored) = stored else {
                    return Ok(false);
                };

                let merged = merge(&read, &self.decode(&stored), &mine);
                let mut row = replacing(self.encode(&merged)?, identity);
                // The column names the account the merged session is signed in to...
                if merged.get(AUTH) == mine.get(AUTH) {
                    row = row.set("user_id", account(identity));
                }
                session.update(row).await?;

                Ok(true)
            })
            .await
    }

    /// Whether the row still holds `payload`, byte by byte: MySQL and MariaDB compare text without regard to case.
    fn holds(&self, payload: &str) -> laravel::Result<Condition> {
        Ok(match self.connection()?.driver() {
            Driver::MySql | Driver::MariaDb => db::raw!("cast(payload as binary) = cast({payload} as binary)").into(),
            _ => col("payload").eq(payload),
        })
    }

    /// Stores a session nobody remembers reading, as outside of a request.
    async fn overwrite(&self, id: &str, payload: String, identity: &Identity) -> laravel::Result<()> {
        let session = self.sessions()?.filter(col("id").eq(id));
        let row = replacing(payload, identity).set("user_id", account(identity));

        through_deadlocks(|| session.update(row.clone())).await?;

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

    fn encode(&self, session: &Map<String, Json>) -> laravel::Result<String> {
        let json = serde_json::to_string(session)?;

        if self.encrypted {
            crypt::encrypt_string(&json)
        } else {
            Ok(json)
        }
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
        if payload.is_none()
            && let Some(late) = CameLate::in_this_request().await
        {
            late.set(replaced::is_replaced(id).await);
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
            // The browser has another session by now, and this one would take its place...
            if identity.user_id().is_none()
                && CameLate::in_this_request().await.is_some_and(|late| late.get())
                && let Some(ended) = SessionEnded::in_this_request().await
            {
                ended.set();
                return Ok(());
            }

            return self.create(id, payload, identity).await;
        }

        let Some(read) = Seen::of(id).await.and_then(|seen| seen.take()) else {
            return self.overwrite(id, payload, identity).await;
        };
        let is_stored = if self.decode(&read) == self.decode(&payload) {
            self.renew(id, identity).await?
        } else {
            self.change(id, &read, payload, identity).await?
        };

        if !is_stored && let Some(ended) = SessionEnded::in_this_request().await {
            ended.set();
        }

        Ok(())
    }

    async fn destroy(&self, id: &str) -> laravel::Result<()> {
        if Seen::of(id).await.is_some_and(|seen| seen.is_some()) {
            // Before the row goes, so that no request finds neither...
            replaced::remember(id).await;
        } else if let Some(late) = CameLate::in_this_request().await {
            // The guest took a new ID, as before the second step of signing in, and needs its cookie...
            late.set(false);
        }

        let session = self.sessions()?.filter(col("id").eq(id));

        through_deadlocks(|| session.delete()).await?;

        Ok(())
    }

    async fn destroy_others(&self, user_id: &Json, except: &str) -> laravel::Result<()> {
        let others = self
            .sessions()?
            .filter(col("user_id").eq(self::user_id(user_id)) & col("id").ne(except));

        through_deadlocks(|| others.delete()).await?;

        Ok(())
    }

    /// Not tried again after a deadlock: the framework carries on, and the next clean-up finds the same sessions.
    async fn collect_garbage(&self, lifetime: Duration) -> laravel::Result<()> {
        self.sessions()?
            .filter(col("last_activity").lt(idle_since(lifetime)))
            .delete()
            .await?;

        Ok(())
    }
}

/// Runs a statement that writes, and again when the database ended it to resolve a deadlock, and returns how many rows
/// it counted.
///
/// `MySQL` and `MariaDB` lock a session's row and its entry in the index on the last activity one after the other. The
/// clean-up of expired sessions goes through that index, and so takes them in the other order.
async fn through_deadlocks<F>(statement: impl Fn() -> F) -> laravel::Result<u64>
where
    F: Future<Output = laravel::Result<u64>>,
{
    for _ in 1..ATTEMPTS {
        match statement().await {
            Err(error) if is_deadlock(&error) => {}
            written => return written,
        }
    }

    statement().await
}

fn is_deadlock(error: &laravel::Error) -> bool {
    error
        .downcast_ref::<DatabaseError>()
        .and_then(DatabaseError::as_server_error)
        .is_some_and(|error| error.kind == ErrorKind::Deadlock)
}

/// The columns every change of a session's values writes.
fn replacing(payload: String, identity: &Identity) -> Values {
    renewing(identity).set("payload", payload)
}

/// The columns every request writes.
fn renewing(identity: &Identity) -> Values {
    values! {
        ip_address: identity.ip_address().map(|ip| ip.to_string()),
        user_agent: identity.user_agent(),
        last_activity: now(),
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

    fn is_some(&self) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The account the session is signed in to, for the `user_id` column.
fn account(identity: &Identity) -> Option<Expr> {
    identity.user_id().map(|id| db::expr(user_id(id)))
}

/// The account's ID for the table's `user_id` column: a number, or a text, which a UUID column takes as well.
fn user_id(id: &Json) -> Value<'_> {
    match id {
        Json::Number(number) if number.is_i64() => Value::BigInteger(number.as_i64()),
        Json::Number(number) if number.is_u64() => Value::UnsignedInteger(number.as_u64()),
        Json::String(text) => Value::Text(Some(text.as_str().into())),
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

#[cfg(test)]
mod tests {
    use laravel::testing::prelude::*;

    use super::*;

    const TABLE: &str = "overwritten_sessions";

    fn application() -> Application {
        Application::configure()
            .for_testing(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))
            .with_envs([("SESSION_TABLE", TABLE), ("CACHE_STORE", "memory")])
            .create()
    }

    #[laravel::test(app = application)]
    async fn a_session_nobody_read_is_overwritten_but_never_revived(app: Application) -> laravel::Result<()> {
        let database = app.resolve::<DatabaseManager>().await;
        let connection = database.default_connection()?;
        connection.schema().drop_if_exists(TABLE).await?;
        connection
            .schema()
            .create(TABLE, |table| {
                table.string("id").primary();
                table.big_integer("user_id").nullable();
                table.string("ip_address").length(45).nullable();
                table.text("user_agent").nullable();
                table.long_text("payload");
                table.timestamp("last_activity");
            })
            .await?;
        let store = DatabaseStore::new(database.clone().into(), &app.config().session);
        let hour = Duration::from_secs(3600);
        let write = |payload: &str, write| {
            let payload = payload.to_owned();
            let store = &store;
            async move { store.write("abc", payload, hour, &Identity::default(), write).await }
        };

        // Not through the store, which would remember what it read...
        let stored = || connection.table(TABLE).value::<Option<String>>("payload");

        write("first", Write::New).await?;
        write("second", Write::Existing).await?;
        assert_eq!(stored().await?.flatten().as_deref(), Some("second"));

        store.destroy("abc").await?;
        write("third", Write::Existing).await?;
        assert_eq!(stored().await?, None);

        connection.schema().drop_if_exists(TABLE).await
    }

    #[test]
    fn an_account_id_keeps_its_kind() {
        assert!(matches!(user_id(&json!(7)), Value::BigInteger(Some(7))));
        assert!(matches!(
            user_id(&json!(u64::MAX)),
            Value::UnsignedInteger(Some(u64::MAX))
        ));
        assert!(matches!(user_id(&json!("ada")), Value::Text(Some(text)) if text == "ada"));
    }
}
