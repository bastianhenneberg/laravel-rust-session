//! What the driver costs: no query more than the framework's, unless two changes meet.

use std::sync::{Arc, Mutex};

use laravel::db;
use laravel::testing::prelude::*;

use crate::app::{self, overlapping};

fn on_the_frameworks_driver() -> Application {
    app::without_the_package::<i64>().create()
}

/// The statements on the sessions table while `requests` run.
async fn statements(requests: impl IntoFuture) -> Vec<String> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    db::listen(move |query| {
        if query.sql.contains("sessions") {
            log.lock().expect("the log").push(query.sql.clone());
        }
    });
    requests.await;

    let statements = seen.lock().expect("the log");
    statements.clone()
}

/// One statement reads the session, one stores it, whether the request changed it or not.
async fn assert_two_statements(app: &Application) {
    let session = app.post("/login").await;

    let unchanged = statements(app.post("/nothing").with_cookies_from(&session)).await;
    assert_eq!(unchanged.len(), 2, "{unchanged:#?}");

    let change = app
        .post("/put")
        .with_cookies_from(&session)
        .json(json!({ "name": "Taylor" }));
    let changed = statements(change).await;
    assert_eq!(changed.len(), 2, "{changed:#?}");
}

#[laravel::test(app = app::create)]
async fn a_request_costs_one_statement_to_read_and_one_to_store(app: Application) {
    assert_two_statements(&app).await;
}

#[laravel::test(app = on_the_frameworks_driver)]
async fn the_frameworks_driver_costs_the_same(app: Application) {
    assert_two_statements(&app).await;
}

#[laravel::test(app = app::create)]
async fn an_unchanged_session_is_stored_without_its_values(app: Application) {
    let session = app.post("/login").await;

    let statements = statements(app.post("/nothing").with_cookies_from(&session)).await;

    let update = statements.last().expect("the session is stored");
    assert!(update.to_lowercase().starts_with("update"), "{update}");
    assert!(!update.contains("payload"), "{update}");
}

/// The driver asks once whether the session is gone or only looked the same to the database.
#[laravel::test(app = app::create)]
async fn a_session_that_ended_meanwhile_costs_an_unchanged_request_one_statement_more(app: Application) {
    let session = app.post("/login").await;
    let held = app.post("/nothing").with_cookies_from(&session);

    let statements = statements(overlapping(&app, held, db::table("sessions").delete())).await;

    assert_eq!(statements.len(), 4, "{statements:#?}");
}

/// Both requests cost two statements as ever; the later one reads the row again under a lock and stores both changes.
#[laravel::test(app = app::create)]
async fn two_changes_that_meet_cost_two_statements_more(app: Application) {
    let session = app.post("/login").await;
    let change = |name: &str| app.post("/put").with_cookies_from(&session).json(json!({ name: 1 }));

    let statements = statements(overlapping(&app, change("late"), change("early"))).await;

    assert_eq!(statements.len(), 6, "{statements:#?}");
}
