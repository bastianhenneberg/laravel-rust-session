//! Requests of one session that overlap and both change it: what one of them stored is not lost to the other.

use laravel::crypt::{Cipher, Encrypter};
use laravel::db::{self, col, values};
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use serde_json::Value;

use crate::app::{self, messages, overlapping, row, stored, user_id};

fn encrypted() -> Application {
    app::configure::<i64>().with_env("SESSION_ENCRYPT", "true").create()
}

const OLD_KEY: &str = "base64:CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk=";

fn with_a_new_key() -> Application {
    app::configure::<i64>()
        .with_env("SESSION_ENCRYPT", "true")
        .with_config(|config, _| config.app.previous_keys = vec![OLD_KEY.to_owned()])
        .create()
}

async fn replace_payload(session: &TestResponse, payload: String) {
    let replaced = db::table("sessions")
        .filter(col("id").eq(session.text()))
        .update(values! { payload: payload });

    assert_eq!(replaced.await.expect("the row is written"), 1);
}

fn put(app: &Application, session: &TestResponse, values: Value) -> TestRequest {
    app.post("/put").with_cookies_from(session).json(values)
}

fn flash(app: &Application, session: &TestResponse, message: &str) -> TestRequest {
    app.post("/flash")
        .with_cookies_from(session)
        .json(json!({ "message": message }))
}

async fn assert_overlapping(app: &Application, held: TestRequest, meanwhile: TestRequest) {
    let (held, meanwhile) = overlapping(app, held, meanwhile).await;
    held.assert_ok();
    meanwhile.assert_ok();
}

#[laravel::test(app = app::create)]
async fn changes_of_two_requests_are_both_kept(app: Application) {
    let session = app.post("/put").json(json!({ "kept": 1, "taken": 1 })).await;

    let forget = app.post("/forget").with_cookies_from(&session).json(json!(["taken"]));
    assert_overlapping(&app, put(&app, &session, json!({ "late": 1 })), forget).await;

    let stored = stored(&session.text()).await;
    assert_eq!(stored["kept"], 1);
    assert_eq!(stored["late"], 1);
    assert_eq!(stored.get("taken"), None, "a value one request used up is back");
}

#[laravel::test(app = app::create)]
async fn the_later_change_of_the_same_value_counts(app: Application) {
    let session = app.post("/put").json(json!({ "name": "first" })).await;

    let late = put(&app, &session, json!({ "name": "late" }));
    assert_overlapping(&app, late, put(&app, &session, json!({ "name": "early" }))).await;

    assert_eq!(stored(&session.text()).await["name"], "late");
}

#[laravel::test(app = app::create)]
async fn a_message_is_shown_once_beside_a_request_that_changes_the_session(app: Application) {
    let session = app.post("/login").await;

    let change = put(&app, &session, json!({ "name": "Taylor" }));
    assert_overlapping(&app, change, flash(&app, &session, "Saved")).await;

    assert_eq!(messages(&app, &session, 2).await, [json!("Saved"), json!(null)]);
    assert_eq!(stored(&session.text()).await["name"], "Taylor");
}

#[laravel::test(app = app::create)]
async fn a_message_left_while_a_page_shows_the_one_before_is_shown_next(app: Application) {
    let session = app.post("/login").await;
    flash(&app, &session, "First").await.assert_ok();

    let page = app.get("/session").with_cookies_from(&session);
    let (page, _) = overlapping(&app, page, flash(&app, &session, "Second")).await;
    page.assert_json_path("values.message", "First");

    assert_eq!(messages(&app, &session, 2).await, [json!("Second"), json!(null)]);
}

/// Inertia keeps its messages and errors below one name, `inertia`, and takes them out itself.
#[laravel::test(app = app::create)]
async fn an_inertia_message_left_while_a_page_shows_the_one_before_is_shown_next(app: Application) {
    let session = app
        .post("/put")
        .json(json!({ "inertia.flash_data": "First", "inertia.errors": "Required" }))
        .await;

    let page = app.get("/page").header("x-inertia", "true").with_cookies_from(&session);
    let second = put(&app, &session, json!({ "inertia.flash_data": "Second" }));
    let (page, _) = overlapping(&app, page, second).await;
    page.assert_json(json!({ "message": "First", "errors": "Required" }));

    let next = app
        .get("/page")
        .header("x-inertia", "true")
        .with_cookies_from(&session)
        .await;
    next.assert_json(json!({ "message": "Second", "errors": null }));
    let last = app
        .get("/page")
        .header("x-inertia", "true")
        .with_cookies_from(&session)
        .await;
    last.assert_json(json!({ "message": null, "errors": null }));
}

#[laravel::test(app = encrypted)]
async fn encrypted_sessions_are_merged_and_stay_encrypted(app: Application) {
    let session = app.post("/login").await;

    let change = put(&app, &session, json!({ "name": "Taylor" }));
    assert_overlapping(&app, change, flash(&app, &session, "Saved")).await;

    let row = row(&session.text()).await.expect("the session is stored");
    assert!(!row.payload.contains("Taylor") && !row.payload.contains("Saved"));
    let page = app.get("/session").with_cookies_from(&session).await;
    page.assert_json_path("values.name", "Taylor")
        .assert_json_path("values.message", "Saved");
}

/// Two requests that change who is signed in without a new session ID, as no request of the framework does.
#[laravel::test(app = app::create)]
async fn who_is_signed_in_is_never_put_together_from_two_requests(app: Application) {
    let session = app.post("/login").await;
    let signed_in = stored(&session.text()).await["_auth"].clone();
    assert_eq!(signed_in["web"]["id"], 7);
    let early = json!({ "web": { "id": 8, "password": "early" } });
    let late = json!({ "web": { "id": 9 } });

    let request = put(&app, &session, json!({ "_auth": late }));
    assert_overlapping(&app, request, put(&app, &session, json!({ "_auth": early }))).await;
    assert_eq!(stored(&session.text()).await["_auth"], late);
    assert_eq!(user_id::<i64>("sessions", &session.text()).await, Some(9));
}

/// The held request still knows the account of before; the row must name the one that is signed in now.
#[laravel::test(app = app::create)]
async fn the_row_names_the_account_the_merged_session_is_signed_in_to(app: Application) {
    let session = app.post("/login").await;
    let other = json!({ "web": { "id": 8, "password": "other" } });

    let request = put(&app, &session, json!({ "name": "Taylor" }));
    assert_overlapping(&app, request, put(&app, &session, json!({ "_auth": other }))).await;

    let stored = stored(&session.text()).await;
    assert_eq!((&stored["_auth"], &stored["name"]), (&other, &json!("Taylor")));
    assert_eq!(user_id::<i64>("sessions", &session.text()).await, Some(8));
}

/// MySQL and MariaDB would take the payload for the one the request read.
#[laravel::test(app = app::create)]
async fn a_change_of_case_alone_is_a_change(app: Application) {
    let session = app.post("/put").json(json!({ "name": "taylor" })).await;

    let late = put(&app, &session, json!({ "late": 1 }));
    assert_overlapping(&app, late, put(&app, &session, json!({ "name": "TAYLOR" }))).await;

    assert_eq!(stored(&session.text()).await["name"], "TAYLOR");
}

/// Encrypted with the key the application had before, which it still accepts.
#[laravel::test(app = with_a_new_key)]
async fn a_payload_of_the_key_before_is_read_and_merged(app: Application) {
    let session = app.post("/login").await;
    let old_key = Encrypter::new(OLD_KEY, Cipher::Aes256Cbc).expect("a key");
    let values = app.get("/session").with_cookies_from(&session).await.json()["values"].to_string();
    replace_payload(&session, old_key.encrypt_string(&values).expect("a payload")).await;

    let nothing = app.post("/nothing").with_cookies_from(&session);
    assert_overlapping(&app, nothing, put(&app, &session, json!({ "name": "Taylor" }))).await;

    app.get("/session")
        .with_cookies_from(&session)
        .await
        .assert_json_path("values.name", "Taylor")
        .assert_json_path("values._auth.web.id", 7);
}

/// As when the application's key was replaced: the framework starts over with an empty session.
#[laravel::test(app = encrypted)]
async fn a_payload_the_application_cannot_read_is_replaced(app: Application) {
    let session = app.post("/login").await;
    let another_key = Encrypter::new(Encrypter::generate_key(Cipher::Aes256Cbc), Cipher::Aes256Cbc).expect("a key");
    let unreadable = another_key.encrypt_string("{}").expect("a payload");
    replace_payload(&session, unreadable).await;

    put(&app, &session, json!({ "name": "Taylor" })).await.assert_ok();

    app.get("/session")
        .with_cookies_from(&session)
        .await
        .assert_json_path("values.name", "Taylor")
        .assert_json_missing_path("values._auth");
}
