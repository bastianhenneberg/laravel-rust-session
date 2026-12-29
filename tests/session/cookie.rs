//! Which answers carry the session's cookie: all of them, but those of a request whose session ended while it ran.

use laravel::db;
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use serde_json::Value;

use crate::app::{self, overlapping, row};

const XSRF: &str = "XSRF-TOKEN";
const REMEMBER: &str = "remember_web";

fn changing_nothing(app: &Application) -> TestRequest {
    app.post("/nothing")
}

fn changing(app: &Application) -> TestRequest {
    app.post("/put").json(json!({ "late": "value" }))
}

/// The ID in the session's cookie, if the answer sets it.
fn session_cookie(app: &Application, answer: &TestResponse) -> Option<String> {
    answer.cookie(&app.config().session.cookie)
}

pub fn assert_sets_no_session(app: &Application, answer: &TestResponse) {
    answer.assert_ok().assert_cookie_missing(XSRF);
    assert_eq!(session_cookie(app, answer), None);
}

/// Expects the answer to set the cookie to the session `id`, which is stored.
pub async fn assert_sets_session(app: &Application, answer: &TestResponse, id: &str) {
    answer.assert_ok().assert_cookie_present(XSRF);
    assert_eq!(session_cookie(app, answer).as_deref(), Some(id));
    assert!(row(id).await.is_some(), "the session is stored");
}

/// The session a browser is in once it has received `answers`, one after the other.
pub async fn session_after(app: &Application, answers: [&TestResponse; 2]) -> Value {
    let page = answers
        .into_iter()
        .fold(app.get("/session"), TestRequest::with_cookies_from);

    page.await.assert_ok().json()
}

/// Answers a request of `session` after `path` has given the browser a new session, in which it has to stay.
async fn assert_late_answers_keep_the_new_session(app: &Application, session: &TestResponse, path: &str) -> Value {
    let (late, change) = overlapping(
        app,
        changing_nothing(app).with_cookies_from(session),
        app.post(path).with_cookies_from(session),
    )
    .await;

    assert_sets_session(app, &change, &change.text()).await;
    assert_ne!(change.text(), session.text());
    assert_sets_no_session(app, &late);
    let after = session_after(app, [&change, &late]).await;
    assert_eq!(after["id"], change.text());

    after["values"].clone()
}

#[laravel::test(app = app::create)]
async fn a_late_answer_leaves_a_browser_signed_in(app: Application) {
    let guest = app.post("/nothing").await;
    let values = assert_late_answers_keep_the_new_session(&app, &guest, "/login").await;
    assert_eq!(values["_auth"]["web"]["id"], 7);
}

#[laravel::test(app = app::create)]
async fn a_late_answer_leaves_a_password_confirmed(app: Application) {
    let login = app.post("/login").await;
    let values = assert_late_answers_keep_the_new_session(&app, &login, "/confirm").await;
    assert_eq!(values["_auth"]["web"]["id"], 7);
    assert_eq!(values["confirmed"], true);
}

#[laravel::test(app = app::create)]
async fn a_late_answer_leaves_a_browser_with_a_new_password_signed_in(app: Application) {
    let login = app.post("/login").await;
    let values = assert_late_answers_keep_the_new_session(&app, &login, "/password").await;
    assert_eq!(values["_auth"]["web"]["id"], 7);
}

#[laravel::test(app = app::create)]
async fn a_late_answer_leaves_a_browser_signed_out(app: Application) {
    let login = app.post("/login").await;
    let values = assert_late_answers_keep_the_new_session(&app, &login, "/logout").await;
    assert_eq!(values["_auth"], Value::Null);
}

#[laravel::test(app = app::create)]
async fn a_late_answer_that_changed_the_session_sets_no_cookie_either(app: Application) {
    let login = app.post("/login").await;
    let (late, change) = overlapping(
        &app,
        changing(&app).with_cookies_from(&login),
        app.post("/confirm").with_cookies_from(&login),
    )
    .await;

    assert_sets_no_session(&app, &late);
    assert_eq!(session_after(&app, [&change, &late]).await["id"], change.text());
}

/// The browser keeps the ID it has, which opens no session anymore, and the next answer gives it a new one.
#[laravel::test(app = app::create)]
async fn a_browser_whose_session_an_administrator_ended_starts_over(app: Application) {
    let login = app.post("/login").await;
    let held = changing_nothing(&app).with_cookies_from(&login);
    let (late, _) = overlapping(&app, held, db::table("sessions").delete()).await;
    assert_sets_no_session(&app, &late);

    let next = app
        .get("/account")
        .with_cookies_from(&login)
        .with_cookies_from(&late)
        .await;
    next.assert_json_path("account", Value::Null);
    let id = next.json()["id"].as_str().expect("an ID").to_owned();
    assert_ne!(id, login.text());
    assert_sets_session(&app, &next, &id).await;
}

#[laravel::test(app = app::create)]
async fn a_late_answer_keeps_its_other_cookies(app: Application) {
    let login = app.post("/login").await;
    let held = app.post("/theme").with_cookies_from(&login);
    let (late, _) = overlapping(&app, held, app.post("/logout").with_cookies_from(&login)).await;

    assert_sets_no_session(&app, &late);
    late.assert_cookie("theme", "dark").assert_see("dark");
}

#[laravel::test(app = app::create)]
async fn a_late_answer_of_the_stateful_api_sets_no_cookie(app: Application) {
    let login = app.post("/login").await;
    let request = || app.post("/api/nothing").with_cookies_from(&login);
    assert_sets_session(&app, &request().await, &login.text()).await;

    let (late, _) = overlapping(&app, request(), app.post("/confirm").with_cookies_from(&login)).await;
    assert_sets_no_session(&app, &late);
}

#[laravel::test(app = app::create)]
async fn a_first_visit_signing_in_and_signing_out_set_the_cookie(app: Application) {
    let visit = changing_nothing(&app).await;
    assert_sets_session(&app, &visit, &visit.text()).await;

    let mut last = visit;
    for path in ["/login", "/confirm", "/password", "/regenerate", "/logout"] {
        let next = app.post(path).with_cookies_from(&last).await;
        assert_ne!(next.text(), last.text(), "{path}");
        assert_sets_session(&app, &next, &next.text()).await;
        last = next;
    }
}

/// What counts is the session the request ends with: these all start from one that ended while they ran.
#[laravel::test(app = app::create)]
async fn a_request_that_takes_a_new_id_sets_the_cookie_although_its_session_ended(app: Application) {
    for path in ["/login", "/confirm", "/password", "/logout"] {
        let login = app.post("/login").await;
        let held = app.post(path).with_cookies_from(&login);
        let (answer, _) = overlapping(&app, held, db::table("sessions").delete()).await;

        assert_sets_session(&app, &answer, &answer.text()).await;
    }
}

#[laravel::test(app = app::create)]
async fn a_remembered_browser_is_signed_in_and_gets_the_cookie(app: Application) {
    let login = app.post("/login/remember").await;
    let remember = login.cookie(REMEMBER).expect("the remember cookie");
    let session = app.config().session.cookie.clone();

    for ended in [None, Some(login.text())] {
        db::table("sessions").delete().await.expect("the sessions end");
        let mut visit = app.get("/account").cookie(REMEMBER, &remember);
        if let Some(id) = ended {
            visit = visit.cookie(&session, id);
        }
        let visit = visit.await;

        visit.assert_json_path("account", 7);
        let id = visit.json()["id"].as_str().expect("an ID").to_owned();
        assert_sets_session(&app, &visit, &id).await;
    }
}

#[laravel::test(app = app::create)]
async fn an_expired_session_is_replaced_with_its_cookie(app: Application) {
    app.freeze_time();
    let login = app.post("/login").await;
    app.travel(7201.seconds());

    let session = &app.config().session.cookie;
    let next = changing_nothing(&app).cookie(session, login.text()).await;

    assert_ne!(next.text(), login.text());
    assert_sets_session(&app, &next, &next.text()).await;
}

#[laravel::test(app = app::create)]
async fn an_answer_whose_change_met_another_one_sets_the_cookie(app: Application) {
    let login = app.post("/login").await;
    let change = |name: &str| app.post("/put").with_cookies_from(&login).json(json!({ name: 1 }));

    let (late, early) = overlapping(&app, change("late"), change("early")).await;

    for answer in [late, early] {
        assert_sets_session(&app, &answer, &login.text()).await;
    }
}

/// `MySQL` and `MariaDB` count the rows an update changed, not those it found: with the same time, address and browser
/// it changes none.
#[laravel::test(app = app::create)]
async fn a_session_renewed_twice_at_the_same_time_keeps_its_cookie(app: Application) {
    app.freeze_time();
    let login = app.post("/login").await;

    for request in [changing_nothing, changing, changing_nothing] {
        let answer = request(&app).with_cookies_from(&login).await;
        assert_sets_session(&app, &answer, &login.text()).await;
    }
}
