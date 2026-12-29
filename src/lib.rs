//! A `database` session driver for Laravel for Rust that keeps what overlapping requests store.
//!
//! This is a community package. It is not made, maintained or endorsed by Laravel.
#![warn(missing_docs, missing_debug_implementations)]

mod merge;
mod store;

use laravel::container::Registrar;
use laravel::db::DatabaseManager;
use laravel::foundation::ServiceProvider;

use self::store::DatabaseStore;

/// Replaces the framework's `database` session driver with the package's.
///
/// The driver keeps its name, so `SESSION_DRIVER=database`, the `sessions` table and everything that asks for the
/// `database` driver stay as they are. With another driver configured, the provider changes nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionServiceProvider;

impl ServiceProvider for SessionServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.sessions().extend("database", |app| async move {
            let database = app.resolve::<DatabaseManager>().await?;

            Ok(DatabaseStore::new(database, &app.config().session))
        });
    }
}
