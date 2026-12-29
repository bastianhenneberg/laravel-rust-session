//! A message for the next page waits for it, whatever answers without a page in between. With the real Inertia, which
//! drops what waits after every answer that is no page.

use laravel::axum::extract::Path;
use laravel::crypt;

use laravel::inertia::{self, Inertia, RootPage, ValidationErrors, props};
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use laravel::validation::InvalidInput;
use laravel::view::Html;
use serde_json::Value;

use crate::app::{self, overlapping, row, stored};

struct Pages;

impl inertia::Middleware for Pages {
    fn root_view(&self, page: &RootPage<'_>) -> laravel::Result<Html> {
        Ok(page.body())
    }
}

fn with_pages() -> Application {
    pages().create()
}

fn encrypted() -> Application {
    pages().with_env("SESSION_ENCRYPT", "true").create()
}

fn in_memory() -> Application {
    pages().with_env("SESSION_DRIVER", "memory").create()
}

fn pages() -> laravel::foundation::ApplicationBuilder {
    app::configure::<i64>()
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(inertia::middleware(Pages));
            });
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/home", async || inertia::render("Home", props! {}));
                route.post("/save", |Json(toast): Json<String>| async move {
                    inertia::flash("toast", toast)?;
                    Ok::<_, laravel::Error>(Redirect::to("/home"))
                });
                // A request in the background that leaves a message itself.
                route.post("/upload", async || {
                    inertia::flash("toast", "Uploaded.")?;
                    Ok::<_, laravel::Error>("done")
                });
                route.post("/invalid", async || {
                    Err::<Redirect, _>(laravel::Error::from(InvalidInput::new().with("name", "Required.")))
                });
                route.post("/refuse", |inertia: Inertia| async move {
                    inertia.with_errors(ValidationErrors::new().with("name", "Taken."));
                    "refused"
                });
                // Each of them empties the session or signs out, some with the session's ID kept.
                route.post("/empty/{and}", |session: Session, Path(and): Path<String>| async move {
                    session.flush();
                    match and.as_str() {
                        "flash" => session.flash("status", "Emptied."),
                        "now" => session.now("status", "Emptied."),
                        "errors" => session.now("errors", json!({ "name": ["Refused."] })),
                        "reflash" => session.reflash(),
                        "keep" => session.keep(["status"]),
                        "message" => inertia::flash("status", "Emptied.")?,
                        _ => {}
                    }
                    Ok::<_, laravel::Error>("emptied")
                });
                route.post("/invalidate", |session: Session| async move {
                    session.invalidate()?;
                    Ok::<_, laravel::Error>("emptied")
                });
                route.post("/sign-in/other", |session: Session| async move {
                    session.put("_auth.web", json!({ "id": 8, "fingerprint": "" }));
                    "signed in"
                });
                route.post("/forget/one-by-one", |session: Session| async move {
                    for name in session.all().keys() {
                        session.forget(name);
                    }
                    "emptied"
                });
                route.get("/unchanged", async || StatusCode::NOT_MODIFIED);
                route.get("/unread", async || Json(json!({ "unread": 1 })));
                route.get("/away", async || Redirect::to("/home"));
                route.get("/html", async || Html::raw("<p>A page</p>"));
                route.get("/forbidden", async || {
                    Err::<String, _>(laravel::abort(StatusCode::FORBIDDEN))
                });
            });
        })
}

fn save(app: &Application, session: &TestResponse) -> TestRequest {
    app.post("/save").with_cookies_from(session).json("Saved.")
}

/// The message and the errors the next page shows.
async fn page(app: &Application, session: &TestResponse) -> (Value, Value) {
    let page = app
        .get("/home")
        .with_cookies_from(session)
        .await
        .assert_ok()
        .assert_inertia();
    let page = serde_json::to_value(page.page()).expect("the page is JSON");

    (page["flash"]["toast"].clone(), page["props"]["errors"].clone())
}

async fn toasts(app: &Application, session: &TestResponse) -> [Value; 2] {
    [page(app, session).await.0, page(app, session).await.0]
}

fn once(message: &str) -> [Value; 2] {
    [json!(message), Value::Null]
}

async fn assert_kept_by_requests_without_a_page(app: Application) {
    let login = app.post("/login").await;
    let background = [
        (app.get("/unread"), 200),
        // As Echo asks for a private channel.
        (app.post("/keep-flash"), 200),
        (app.get("/unchanged"), 304),
        (app.get("/forbidden").header("accept", "application/json"), 403),
        (app.post("/put").json(json!({ "name": "Taylor" })), 200),
    ];

    for (request, status) in background {
        save(&app, &login).await.assert_redirect_to("/home");
        request.with_cookies_from(&login).await.assert_status(status);
        app.get("/unread").with_cookies_from(&login).await.assert_ok();

        assert_eq!(toasts(&app, &login).await, once("Saved."));
    }
}

#[laravel::test(app = with_pages)]
async fn a_message_waits_for_the_next_page(app: Application) {
    assert_kept_by_requests_without_a_page(app).await;
}

#[laravel::test(app = encrypted)]
async fn a_message_waits_in_an_encrypted_session(app: Application) {
    assert_kept_by_requests_without_a_page(app).await;
}

/// A secret an application shows once, such as a new access token: on one page, and in no row afterwards.
#[laravel::test(app = encrypted)]
async fn a_secret_is_shown_once_and_gone(app: Application) {
    const SECRET: &str = "secret-token";
    let login = app.post("/login").await;
    app.post("/save")
        .with_cookies_from(&login)
        .json(SECRET)
        .await
        .assert_redirect();

    for _ in 0..3 {
        for request in [app.get("/unread"), app.post("/keep-flash")] {
            let answer = request.with_cookies_from(&login).await.assert_ok().text();
            assert!(!answer.contains(SECRET), "{answer}");
        }
    }
    assert!(session_holds(&login, SECRET).await, "the secret waits for its page");

    assert_eq!(page(&app, &login).await.0, SECRET);
    assert!(!session_holds(&login, SECRET).await, "the page used the secret up");

    for _ in 0..3 {
        app.get("/unread").with_cookies_from(&login).await.assert_ok();
        assert_eq!(page(&app, &login).await.0, Value::Null);
    }
}

/// Whether the encrypted session in the database holds `text`, which must not be readable there.
async fn session_holds(session: &TestResponse, text: &str) -> bool {
    let payload = row(&session.text()).await.expect("the session is stored").payload;
    assert!(!payload.contains(text), "{payload}");

    crypt::decrypt_string(&payload)
        .expect("the session is encrypted")
        .contains(text)
}

#[laravel::test(app = with_pages)]
async fn a_message_survives_redirects_but_no_other_page(app: Application) {
    let login = app.post("/login").await;

    save(&app, &login).await;
    app.get("/away")
        .with_cookies_from(&login)
        .await
        .assert_redirect_to("/home");
    assert_eq!(toasts(&app, &login).await, once("Saved."));

    save(&app, &login).await;
    app.get("/html").with_cookies_from(&login).await.assert_ok();
    assert_eq!(toasts(&app, &login).await, [Value::Null, Value::Null]);
}

/// What a visit answers without a page stays Inertia's to decide.
#[laravel::test(app = with_pages)]
async fn a_visit_without_a_page_uses_the_message_up(app: Application) {
    let login = app.post("/login").await;
    save(&app, &login).await;

    let visit = app.get("/unread").header("x-inertia", "true").with_cookies_from(&login);
    visit.await;

    assert_eq!(toasts(&app, &login).await, [Value::Null, Value::Null]);
}

/// The request in the background has read the message, a page shows it, and then the request stores its session.
#[laravel::test(app = with_pages)]
async fn a_message_a_page_shows_meanwhile_is_not_shown_again(app: Application) {
    let login = app.post("/login").await;
    let changing = app.post("/put").json(json!({ "name": "Taylor" }));

    for background in [app.get("/unread"), changing] {
        save(&app, &login).await;
        let held = background.with_cookies_from(&login);
        let (_, shown) = overlapping(&app, held, page(&app, &login)).await;

        assert_eq!([shown.0, page(&app, &login).await.0], once("Saved."));
    }
}

#[laravel::test(app = with_pages)]
async fn a_message_of_the_request_itself_replaces_the_one_that_waits(app: Application) {
    let login = app.post("/login").await;
    save(&app, &login).await;

    app.post("/upload").with_cookies_from(&login).await.assert_ok();
    app.get("/unread").with_cookies_from(&login).await.assert_ok();

    assert_eq!(toasts(&app, &login).await, once("Uploaded."));
}

#[laravel::test(app = with_pages)]
async fn errors_of_a_form_wait_for_the_next_page(app: Application) {
    let login = app.post("/login").await;
    app.post("/invalid")
        .header("referer", "/home")
        .with_cookies_from(&login)
        .await
        .assert_redirect_to("/home");

    for _ in 0..2 {
        app.get("/unread").with_cookies_from(&login).await.assert_ok();
    }
    app.post("/api/nothing").with_cookies_from(&login).await.assert_ok();

    assert_eq!(page(&app, &login).await.1, json!({ "name": "Required." }));
    assert_eq!(page(&app, &login).await.1, json!({}));
}

/// The errors an application leaves with Inertia itself.
#[laravel::test(app = with_pages)]
async fn errors_left_with_inertia_wait_for_the_next_page(app: Application) {
    let login = app.post("/login").await;
    app.post("/refuse").with_cookies_from(&login).await.assert_ok();

    app.get("/unread").with_cookies_from(&login).await.assert_ok();

    assert_eq!(page(&app, &login).await.1, json!({ "name": "Taken." }));
    assert_eq!(page(&app, &login).await.1, json!({}));
}

/// The handler of such a request may be the one the value was meant for, or may show it itself.
#[laravel::test(app = with_pages)]
async fn other_flash_data_ends_with_the_next_request(app: Application) {
    let login = app.post("/login").await;
    let flash = json!({ "status": "Sent." });
    app.post("/flash")
        .with_cookies_from(&login)
        .json(flash)
        .await
        .assert_ok();

    app.get("/unread").with_cookies_from(&login).await.assert_ok();

    assert_eq!(stored(&login.text()).await["status"], Value::Null);
}

/// A value the application stores as `errors` for good isn't flash data, and must not become it.
#[laravel::test(app = with_pages)]
async fn a_lasting_value_named_errors_stays(app: Application) {
    let login = app.post("/login").await;
    let errors = json!({ "errors": 3 });
    app.post("/put")
        .with_cookies_from(&login)
        .json(errors)
        .await
        .assert_ok();

    for path in ["/unread", "/html", "/unread"] {
        app.get(path).with_cookies_from(&login).await.assert_ok();
    }

    assert_eq!(stored(&login.text()).await["errors"], 3);
}

#[laravel::test(app = with_pages)]
async fn a_message_ends_with_the_session_it_was_left_in(app: Application) {
    let login = app.post("/login").await;
    save(&app, &login).await;

    let logout = app.post("/logout").with_cookies_from(&login).await;

    assert!(!stored(&logout.text()).await.to_string().contains("Saved."));
    assert_eq!(page(&app, &logout).await.0, Value::Null);
}

/// Every way to empty a session or to change who is signed in. Many keep the session's ID, and the next person at this
/// browser signs in to it.
#[laravel::test(app = with_pages)]
async fn a_message_ends_when_the_session_is_emptied_or_changes_hands(app: Application) {
    let emptying = [
        "/empty/only",
        "/empty/flash",
        "/empty/now",
        "/empty/reflash",
        "/empty/keep",
        "/empty/message",
        "/forget/one-by-one",
        "/invalidate",
        "/logout",
    ];
    let changing_hands = ["/sign-in/other", "/password", "/login", "/login/first-step"];

    for path in emptying {
        assert_ends_the_message(&app, "/nothing", app.post(path), path).await;
        assert_ends_the_message(&app, "/login", app.post(path), path).await;
    }
    for path in changing_hands {
        assert_ends_the_message(&app, "/login", app.post(path), path).await;
    }
    for names in [json!(["_auth"]), json!(["_auth.web"]), json!(["inertia"])] {
        let forget = app.post("/forget").json(names.clone());
        assert_ends_the_message(&app, "/login", forget, &names.to_string()).await;
    }
}

async fn assert_ends_the_message(app: &Application, start: &str, request: TestRequest, what: &str) {
    let session = app.post(start).await;
    save(app, &session).await.assert_redirect();

    let answer = request.with_cookies_from(&session).await;
    answer.assert_ok();

    for browser in [&session, &answer] {
        assert_eq!(page(app, browser).await.0, Value::Null, "{what} after {start}");
    }
}

/// The errors of a form end with the session's content as well, even when the request shows errors of its own.
#[laravel::test(app = with_pages)]
async fn errors_of_a_form_end_when_the_session_is_emptied(app: Application) {
    for path in ["/empty/only", "/empty/errors"] {
        let session = app.post("/nothing").await;
        app.post("/invalid").with_cookies_from(&session).await.assert_redirect();

        app.post(path).with_cookies_from(&session).await.assert_ok();

        assert_eq!(stored(&session.text()).await["errors"], Value::Null, "{path}");
        assert_eq!(page(&app, &session).await.1, json!({}), "{path}");
    }
}

/// Neither a page nor a request in the background leaves anything of the package's own in the session.
#[laravel::test(app = with_pages)]
async fn the_session_holds_only_what_the_application_left(app: Application) {
    for path in ["/away", "/html", "/unread"] {
        let session = app.post("/nothing").await;
        save(&app, &session).await.assert_redirect();
        app.get(path).with_cookies_from(&session).await;

        let session = stored(&session.text()).await;
        let left: Vec<&String> = session["inertia"]
            .as_object()
            .into_iter()
            .flat_map(|left| left.keys())
            .collect();
        assert!(left.iter().all(|name| *name == "flash_data"), "{path}: {left:?}");
    }
}

/// The account's password changed elsewhere, or the account is gone: asking who is signed in ends the session.
#[laravel::test(app = with_pages)]
async fn a_message_ends_with_an_account_that_is_no_longer_signed_in(app: Application) {
    let login = app.post("/login").await;
    let stale = json!({ "_auth.web": { "id": 7, "fingerprint": "of the password before" } });
    app.post("/put").with_cookies_from(&login).json(stale).await.assert_ok();
    save(&app, &login).await.assert_redirect();

    let answer = app.get("/account").with_cookies_from(&login).await;

    answer.assert_json_path("account", Value::Null);
    for browser in [&login, &answer] {
        assert_eq!(page(&app, browser).await.0, Value::Null);
    }
}

/// The session is emptied while a request in the background runs that found the message.
#[laravel::test(app = with_pages)]
async fn a_message_stays_gone_when_the_session_is_emptied_meanwhile(app: Application) {
    for background in [app.get("/unread"), app.post("/put").json(json!({ "name": "Taylor" }))] {
        let login = app.post("/login").await;
        save(&app, &login).await.assert_redirect();

        let empty = app.post("/empty/only").with_cookies_from(&login);
        overlapping(&app, background.with_cookies_from(&login), empty).await;

        assert_eq!(page(&app, &login).await.0, Value::Null);
    }
}

/// Whoever signs out by emptying the session leaves nothing behind, in whichever order the two are stored.
#[laravel::test(app = with_pages)]
async fn a_message_left_while_the_browser_signs_out_is_gone(app: Application) {
    let login = app.post("/login").await;
    let empty = app.post("/empty/only").with_cookies_from(&login);
    overlapping(&app, save(&app, &login), empty).await;
    assert_eq!(page(&app, &login).await.0, Value::Null, "the message is stored last");

    let login = app.post("/login").await;
    let empty = app.post("/empty/only").with_cookies_from(&login);
    overlapping(&app, empty, save(&app, &login)).await;
    assert_eq!(
        page(&app, &login).await.0,
        Value::Null,
        "the empty session is stored last"
    );
}

#[laravel::test(app = in_memory)]
async fn another_configured_driver_keeps_the_frameworks_rule(app: Application) {
    let login = app.post("/login").await;
    save(&app, &login).await;

    app.get("/unread").with_cookies_from(&login).await.assert_ok();

    assert_eq!(toasts(&app, &login).await, [Value::Null, Value::Null]);
}
