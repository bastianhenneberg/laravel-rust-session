//! A small application on the package's driver, with a middleware that holds a request after it has read its session.
// `allow-expect-in-tests` in clippy.toml reaches helpers only inside `cfg(test)`.
#![cfg(test)]

use std::future::ready;
use std::marker::PhantomData;

use laravel::auth::{Auth, Authenticatable, UserProvider};
use laravel::db::{self, col};
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::http::{Next, middleware};
use laravel::lottery::Lottery;
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use laravel::time::Timestamp;
use laravel_rust_session::SessionServiceProvider;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::Notify;
use uuid::Uuid;

laravel::db::migrations!(fn migrations = "tests/migrations");

/// The application with the package's driver.
pub fn create() -> Application {
    configure::<i64>().create()
}

/// The application with accounts whose ID is an `Id`, on the package's driver.
pub fn configure<Id: KnownId>() -> ApplicationBuilder {
    committing::<Id>().refresh_database()
}

/// The application as it runs outside of a test: each statement on the database at `DATABASE_URL` commits.
pub fn committing<Id: KnownId>() -> ApplicationBuilder {
    basic::<Id>().with_providers(|providers| {
        providers.add(SessionServiceProvider);
    })
}

/// The same application on the framework's own `database` driver.
pub fn without_the_package<Id: KnownId>() -> ApplicationBuilder {
    basic::<Id>().refresh_database()
}

fn basic<Id: KnownId>() -> ApplicationBuilder {
    Application::configure()
        // Not the crate's own directory, which holds no application.
        .for_testing(concat!(env!("CARGO_MANIFEST_DIR"), "/tests"))
        .with_migrations(migrations())
        .with_services(|app| {
            app.instance(Gate::default());
            app.instance(Users::<Id>(PhantomData));
        })
        .with_auth(|auth, _| {
            auth.session::<Users<Id>>();
        })
        .with_config(|config, _| {
            // Expired sessions are deleted when a test asks for it, not by chance.
            config.session.lottery = Lottery::odds(0, 1);
        })
        .with_middleware(|middleware, _| {
            middleware.stateful_api();
            middleware.web(|web| {
                web.append(hold);
            });
            middleware.api(|api| {
                api.append(hold);
            });
        })
        .with_routing(|routing, _| {
            routing.web(routes::<Id>);
            routing.api(|route| {
                route.post("/nothing", async || "done");
            });
        })
        .with_envs([("SESSION_DRIVER", "database"), ("CACHE_STORE", "memory")])
}

/// The ID of the only account there is.
pub trait KnownId: Clone + PartialEq + Serialize + DeserializeOwned + Send + Sync + 'static {
    fn known() -> Self;
}

impl KnownId for i64 {
    fn known() -> Self {
        7
    }
}

impl KnownId for Uuid {
    fn known() -> Self {
        Self::from_u128(0x0193_5a4e_7c11_7000_8000_0000_0000_0007)
    }
}

impl KnownId for String {
    fn known() -> Self {
        "ada".to_owned()
    }
}

#[derive(Clone)]
pub struct User<Id>(Id);

impl<Id: KnownId> Authenticatable for User<Id> {
    type Id = Id;

    fn auth_id(&self) -> Id {
        self.0.clone()
    }

    fn auth_password(&self) -> Option<&PasswordHash> {
        None
    }

    fn remember_token(&self) -> Option<&str> {
        Some("the-only-remember-token")
    }
}

struct Users<Id>(PhantomData<Id>);

impl<Id: KnownId> UserProvider for Users<Id> {
    type User = User<Id>;

    fn find(&self, id: &Id) -> impl Future<Output = laravel::Result<Option<User<Id>>>> {
        ready(Ok((*id == Id::known()).then(|| User(id.clone()))))
    }

    fn find_for_login(&self, _: &str) -> impl Future<Output = laravel::Result<Option<User<Id>>>> {
        ready(Ok(None))
    }

    fn update_password(&self, _: &User<Id>, _: &PasswordHash) -> impl Future<Output = laravel::Result<()>> {
        ready(Ok(()))
    }

    fn update_remember_token(&self, _: &User<Id>, _: &str) -> impl Future<Output = laravel::Result<()>> {
        ready(Ok(()))
    }
}

/// Holds requests with the header `x-held` between reading their session and running their handler.
#[derive(Default)]
struct Gate {
    started: Notify,
    release: Notify,
}

#[middleware]
async fn hold(request: Request, next: Next) -> laravel::Result<Response> {
    if request.header("x-held").is_some() {
        let gate = laravel::resolve::<Gate>().await?;
        gate.started.notify_one();
        gate.release.notified().await;
    }

    Ok(next.run(request).await)
}

/// Answers `held`, which has read its session before `meanwhile` starts and stores it after `meanwhile` is through.
pub async fn overlapping<T>(
    app: &Application,
    held: TestRequest,
    meanwhile: impl IntoFuture<Output = T>,
) -> (TestResponse, T) {
    let gate = app.resolve::<Gate>().await;

    laravel::task::join!(held.header("x-held", "1"), async {
        gate.started.notified().await;
        let result = meanwhile.await;
        gate.release.notify_one();
        result
    })
}

fn routes<Id: KnownId>(route: &mut Router) {
    route.get("/session", |session: Session| async move {
        Json(json!({ "id": session.id(), "values": session.all() }))
    });
    route.post(
        "/put",
        |session: Session, Json(values): Json<Map<String, Value>>| async move {
            for (key, value) in values {
                session.put(&key, value);
            }
            session.id()
        },
    );
    route.post(
        "/flash",
        |session: Session, Json(values): Json<Map<String, Value>>| async move {
            for (key, value) in values {
                session.flash(&key, value);
            }
            session.id()
        },
    );
    // As Inertia renders a page: it takes the message and the errors of the request before out of the session.
    route.get("/page", |session: Session| async move {
        let message: Option<Value> = session.pull("inertia.flash_data");
        let errors: Option<Value> = session.pull("inertia.errors");
        Json(json!({ "message": message, "errors": errors }))
    });
    route.post("/nothing", |session: Session| async move { session.id() });
    route.post("/theme", async || Response::new("dark").with_cookie(("theme", "dark")));
    // As the framework authorizes a private broadcast channel.
    route.post("/keep-flash", |session: Session| async move {
        session.reflash();
        session.id()
    });
    route.post(
        "/forget",
        |session: Session, Json(keys): Json<Vec<String>>| async move {
            for key in keys {
                session.forget(&key);
            }
            session.id()
        },
    );
    route.post("/regenerate", |session: Session| async move {
        session.regenerate()?;
        Ok::<_, laravel::Error>(session.id())
    });
    route.post("/login", |auth: Auth<User<Id>>, session: Session| async move {
        auth.login(&User(Id::known())).await?;
        Ok::<_, laravel::Error>(session.id())
    });
    route.post("/login/remember", |auth: Auth<User<Id>>, session: Session| async move {
        auth.login(&User(Id::known())).remember(true).await?;
        Ok::<_, laravel::Error>(session.id())
    });
    // As an application asks for a second factor: the session remembers who gave the password, and signs nobody in yet.
    route.post("/login/first-step", |session: Session| async move {
        session.put("password_given", true);
        session.regenerate()?;
        Ok::<_, laravel::Error>(session.id())
    });
    route.post(
        "/login/second-step",
        |auth: Auth<User<Id>>, session: Session| async move {
            if session.pull::<bool>("password_given") != Some(true) {
                return Err(laravel::abort(403));
            }
            auth.login(&User(Id::known())).await?;
            Ok(session.id())
        },
    );
    route.get("/account", |auth: Auth<User<Id>>, session: Session| async move {
        let account = auth.user().await?.map(|user| user.auth_id());
        Ok::<_, laravel::Error>(Json(json!({ "id": session.id(), "account": account })))
    });
    // As an application asks for the password again before a change that needs it.
    route.post("/confirm", |session: Session| async move {
        session.put("confirmed", true);
        session.regenerate()?;
        Ok::<_, laravel::Error>(session.id())
    });
    route.post("/logout", |auth: Auth<User<Id>>, session: Session| async move {
        auth.logout().await?;
        Ok::<_, laravel::Error>(session.id())
    });
    route.post("/password", |auth: Auth<User<Id>>, session: Session| async move {
        auth.update_password(&"new-password".into()).await?;
        Ok::<_, laravel::Error>(session.id())
    });
}

/// The message `/flash` left for the next page, as each of the next `pages` pages shows it.
pub async fn messages(app: &Application, session: &TestResponse, pages: usize) -> Vec<Value> {
    let mut shown = Vec::new();
    for _ in 0..pages {
        let page = app.get("/session").with_cookies_from(session).await;
        shown.push(page.assert_ok().json()["values"]["message"].clone());
    }

    shown
}

/// A session's row as it is in the table now.
#[derive(Debug, Clone, PartialEq, db::FromRow)]
pub struct Row {
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub payload: String,
    pub last_activity: Timestamp,
}

pub async fn row(id: &str) -> Option<Row> {
    db::table("sessions")
        .filter(col("id").eq(id))
        .select(["ip_address", "user_agent", "payload", "last_activity"])
        .first()
        .await
        .expect("the sessions table can be read")
}

/// What the row holds, as the application wrote it without encryption.
pub async fn stored(id: &str) -> Value {
    let row = row(id).await.expect("the session is stored");

    serde_json::from_str(&row.payload).expect("the payload is JSON")
}

/// The account the session's row names.
pub async fn user_id<Id: db::Decode + Send + 'static>(table: &'static str, id: &str) -> Option<Id> {
    let session = db::table(table).filter(col("id").eq(id));
    assert!(session.clone().exists().await.expect("the table can be read"));

    session.value("user_id").await.expect("the table can be read")
}
