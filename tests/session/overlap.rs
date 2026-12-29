//! Requests of one session that overlap: each has read the session before the other one stored it.

use laravel::testing::prelude::*;
use serde_json::Value;

use crate::app::{self, messages, overlapping, row};

fn encrypted() -> Application {
    app::configure::<i64>().with_env("SESSION_ENCRYPT", "true").create()
}

fn on_the_frameworks_driver() -> Application {
    app::without_the_package::<i64>().create()
}

/// Leaves a message for the next page while the request `held` runs, and returns what the next two pages show.
async fn messages_beside(app: &Application, held: &str) -> Vec<Value> {
    let session = app.post("/login").await;
    let held = app.post(held).with_cookies_from(&session);
    let flash = app
        .post("/flash")
        .with_cookies_from(&session)
        .json(json!({ "message": "Saved" }));

    let (held, flash) = overlapping(app, held, flash.into_future()).await;
    held.assert_ok();
    flash.assert_ok();

    messages(app, &session, 2).await
}

#[laravel::test(app = app::create)]
async fn a_message_survives_a_request_that_changes_nothing(app: Application) {
    assert_eq!(messages_beside(&app, "/nothing").await, [json!("Saved"), json!(null)]);
}

#[laravel::test(app = app::create)]
async fn a_message_survives_a_request_that_keeps_the_messages(app: Application) {
    assert_eq!(
        messages_beside(&app, "/keep-flash").await,
        [json!("Saved"), json!(null)]
    );
}

#[laravel::test(app = encrypted)]
async fn a_message_survives_in_an_encrypted_session(app: Application) {
    assert_eq!(messages_beside(&app, "/nothing").await, [json!("Saved"), json!(null)]);
}

/// Why the package exists: once this fails, the framework no longer loses the message and the package can go.
#[laravel::test(app = on_the_frameworks_driver)]
async fn the_frameworks_driver_loses_the_message(app: Application) {
    assert_eq!(messages_beside(&app, "/nothing").await, [json!(null), json!(null)]);
}

#[laravel::test(app = app::create)]
async fn a_request_that_changes_nothing_still_keeps_the_session_alive(app: Application) {
    app.freeze_time();
    let session = app.post("/login").with_ip([203, 0, 113, 7]).await;
    let before = row(&session.text()).await.expect("the session is stored");

    app.travel(100.minutes());
    let renewed = app
        .post("/nothing")
        .with_cookies_from(&session)
        .with_ip([198, 51, 100, 9])
        .header("user-agent", "Second")
        .await;
    assert_eq!(renewed.text(), session.text());
    let after = row(&session.text()).await.expect("the session is stored");
    assert_eq!(after.payload, before.payload);
    assert!(after.last_activity > before.last_activity);
    assert_eq!(after.ip_address.as_deref(), Some("198.51.100.9"));
    assert_eq!(after.user_agent.as_deref(), Some("Second"));

    app.travel(100.minutes());
    let later = app.post("/nothing").with_cookies_from(&renewed).await;
    assert_eq!(later.text(), session.text());
}
