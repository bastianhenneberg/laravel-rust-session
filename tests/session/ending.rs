//! A session that ended while a request ran stays ended, whether the request changed it or not.

use laravel::db;
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};

use crate::app::{self, overlapping, row};

fn changing_nothing(app: &Application, session: &TestResponse) -> TestRequest {
    app.post("/nothing").with_cookies_from(session)
}

fn changing(app: &Application, session: &TestResponse) -> TestRequest {
    app.post("/put")
        .with_cookies_from(session)
        .json(json!({ "late": "value" }))
}

/// Runs `end` while a request of `session` is held, and expects its row to be gone afterwards.
async fn assert_stays_ended<T>(
    app: &Application,
    held: TestRequest,
    session: &TestResponse,
    end: impl IntoFuture<Output = T>,
) {
    let (held, _) = overlapping(app, held, end).await;
    held.assert_ok();

    assert_eq!(row(&session.text()).await, None, "the session is stored again");
}

#[laravel::test(app = app::create)]
async fn signing_out_ends_the_session_for_requests_in_flight(app: Application) {
    for held in [changing_nothing, changing] {
        let login = app.post("/login").await;
        let end = app.post("/logout").with_cookies_from(&login);
        assert_stays_ended(&app, held(&app, &login), &login, end).await;
    }
}

#[laravel::test(app = app::create)]
async fn a_new_id_ends_the_old_one_for_requests_in_flight(app: Application) {
    for held in [changing_nothing, changing] {
        let login = app.post("/login").await;
        let end = app.post("/regenerate").with_cookies_from(&login);
        assert_stays_ended(&app, held(&app, &login), &login, end).await;
    }
}

#[laravel::test(app = app::create)]
async fn a_new_password_ends_other_devices_with_requests_in_flight(app: Application) {
    for held in [changing_nothing, changing] {
        let other_device = app.post("/login").await;
        let login = app.post("/login").await;
        let end = app.post("/password").with_cookies_from(&login);
        assert_stays_ended(&app, held(&app, &other_device), &other_device, end).await;
    }
}

#[laravel::test(app = app::create)]
async fn a_row_an_administrator_deleted_stays_deleted(app: Application) {
    for held in [changing_nothing, changing] {
        let login = app.post("/login").await;
        let end = db::table("sessions").delete();
        assert_stays_ended(&app, held(&app, &login), &login, end).await;
    }
}

/// A limit of the framework no store can lift: every answer sets the session's cookie, a late one the ID of before. The
/// session behind it is gone, so the browser is signed out, never signed in to an ended session.
#[laravel::test(app = app::create)]
async fn a_late_answer_sets_the_cookie_back_to_the_ended_session(app: Application) {
    let guest = app.post("/nothing").await;
    let (late, login) = overlapping(
        &app,
        changing_nothing(&app, &guest),
        app.post("/login").with_cookies_from(&guest),
    )
    .await;

    let cookie = &app.config().session.cookie;
    assert_eq!(late.cookie(cookie), Some(guest.text()));
    assert_ne!(login.cookie(cookie), Some(guest.text()));
    app.get("/session")
        .with_cookies_from(&late)
        .await
        .assert_json_missing_path("values._auth");
}
