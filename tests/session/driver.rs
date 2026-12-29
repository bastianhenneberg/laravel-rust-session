//! What the driver has in common with the framework's: rows, identity, expiry and ending sessions.

use laravel::config::session::Driver;
use laravel::db;
use laravel::lottery::Lottery;
use laravel::testing::prelude::*;
use uuid::Uuid;

use crate::app::{self, row, stored, user_id};

fn with_uuids() -> Application {
    app::configure::<Uuid>()
        .with_env("SESSION_TABLE", "uuid_sessions")
        .create()
}

fn with_texts() -> Application {
    app::configure::<String>()
        .with_env("SESSION_TABLE", "string_sessions")
        .create()
}

fn on_the_memory_driver() -> Application {
    app::configure::<i64>().with_env("SESSION_DRIVER", "memory").create()
}

fn always_collecting() -> Application {
    app::configure::<i64>()
        .with_config(|config, _| config.session.lottery = Lottery::odds(1, 1))
        .create()
}

#[laravel::test(app = app::create)]
async fn a_session_keeps_its_id_and_its_values(app: Application) -> laravel::Result<()> {
    let first = app.post("/put").json(json!({ "name": "Taylor" })).await;
    let id = first.assert_ok().text();
    let second = app
        .post("/put")
        .with_cookies_from(&first)
        .json(json!({ "city": "Bonn" }))
        .await;

    assert_eq!(second.assert_ok().text(), id);
    let stored = stored(&id).await;
    assert_eq!(stored["name"], "Taylor");
    assert_eq!(stored["city"], "Bonn");
    assert_eq!(db::table("sessions").count().await?, 1);

    Ok(())
}

#[laravel::test(app = app::create)]
async fn a_row_names_the_last_requests_address_browser_and_time(app: Application) {
    app.freeze_time();
    let first = app
        .post("/put")
        .with_ip([203, 0, 113, 7])
        .header("user-agent", "First")
        .json(json!({ "name": "Taylor" }))
        .await;
    let id = first.text();
    app.travel(5.minutes());
    app.get("/session")
        .with_cookies_from(&first)
        .with_ip([198, 51, 100, 9])
        .header("user-agent", "Second")
        .await
        .assert_ok();

    let row = row(&id).await.expect("the session is stored");
    assert_eq!(row.ip_address.as_deref(), Some("198.51.100.9"));
    assert_eq!(row.user_agent.as_deref(), Some("Second"));
    assert_eq!(row.last_activity.as_second(), laravel::now().timestamp().as_second());
}

#[laravel::test(app = app::create)]
async fn signing_in_and_out_replaces_the_row_and_its_account(app: Application) {
    let guest = app.post("/put").json(json!({ "name": "Taylor" })).await;
    assert_eq!(user_id::<i64>("sessions", &guest.text()).await, None);

    let login = app.post("/login").with_cookies_from(&guest).await;
    assert_eq!(user_id::<i64>("sessions", &login.text()).await, Some(7));
    assert_eq!(row(&guest.text()).await, None);

    let logout = app.post("/logout").with_cookies_from(&login).await;
    assert_eq!(user_id::<i64>("sessions", &logout.text()).await, None);
    assert_eq!(row(&login.text()).await, None);
}

#[laravel::test(app = app::create)]
async fn a_new_password_ends_the_accounts_other_sessions_only(app: Application) {
    let guest = app.post("/put").json(json!({ "name": "Taylor" })).await;
    let other_device = app.post("/login").await;
    let login = app.post("/login").await;

    let changed = app.post("/password").with_cookies_from(&login).await;

    assert_eq!(row(&other_device.text()).await, None);
    assert!(row(&changed.assert_ok().text()).await.is_some());
    assert!(row(&guest.text()).await.is_some());
}

#[laravel::test(app = with_uuids)]
async fn an_account_with_a_uuid_is_named_and_its_other_sessions_end(app: Application) -> laravel::Result<()> {
    let other_device = app.post("/login").await.assert_ok().text();
    let login = app.post("/login").await;
    let named = user_id::<Uuid>("uuid_sessions", &login.text()).await;
    assert_eq!(named, Some(app::KnownId::known()));

    app.post("/password").with_cookies_from(&login).await.assert_ok();
    let left: Vec<String> = db::table("uuid_sessions").pluck("id").await?;
    assert_eq!(left.len(), 1);
    assert!(!left.contains(&other_device));

    Ok(())
}

#[laravel::test(app = with_texts)]
async fn an_account_with_a_text_is_named_and_its_other_sessions_end(app: Application) -> laravel::Result<()> {
    let other_device = app.post("/login").await.assert_ok().text();
    let login = app.post("/login").await;
    let named = user_id::<String>("string_sessions", &login.text()).await;
    assert_eq!(named.as_deref(), Some("ada"));

    app.post("/password").with_cookies_from(&login).await.assert_ok();
    let left: Vec<String> = db::table("string_sessions").pluck("id").await?;
    assert_eq!(left.len(), 1);
    assert!(!left.contains(&other_device));

    Ok(())
}

#[laravel::test(app = app::create)]
async fn a_session_expires_after_its_lifetime(app: Application) {
    app.freeze_time();
    let first = app.post("/put").json(json!({ "name": "Taylor" })).await;
    let cookie = app.config().session.cookie.clone();
    let value = first.cookie(&cookie).expect("the session cookie");

    app.travel(120.minutes());
    app.get("/session")
        .cookie(&cookie, &value)
        .await
        .assert_json_path("values.name", "Taylor");

    app.travel(7201.seconds());
    app.get("/session")
        .cookie(&cookie, &value)
        .await
        .assert_ok()
        .assert_json_missing_path("values.name");
}

#[laravel::test(app = always_collecting)]
async fn garbage_collection_deletes_only_expired_sessions(app: Application) {
    app.freeze_time();
    let expired = app.post("/put").json(json!({ "name": "Old" })).await.text();
    app.travel(60.minutes());
    let kept = app.post("/put").json(json!({ "name": "Kept" })).await.text();
    app.travel(3601.seconds());

    app.get("/session").await.assert_ok();

    assert_eq!(row(&expired).await, None);
    assert!(row(&kept).await.is_some());
}

#[laravel::test(app = on_the_memory_driver)]
async fn another_configured_driver_stays_in_charge(app: Application) -> laravel::Result<()> {
    assert_eq!(app.config().session.driver, Driver::Memory);
    let first = app.post("/put").json(json!({ "name": "Taylor" })).await;

    app.get("/session")
        .with_cookies_from(&first)
        .await
        .assert_json_path("values.name", "Taylor");
    assert_eq!(db::table("sessions").count().await?, 0);

    Ok(())
}
