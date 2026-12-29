//! A request that arrives with the ID a session had before finds no session. Its answer must not take the browser out
//! of the new one, and the ID must open nothing.

use std::collections::BTreeMap;
use std::future::pending;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use laravel::cache;
use laravel::config::cache::StoreConfig;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::task::TimedOut;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::Value;

use crate::app::{self, row};
use crate::cookie::{assert_sets_no_session, assert_sets_session, session_after};

const CHANGES: [&str; 4] = ["/login", "/confirm", "/password", "/logout"];

/// Signs in and gives the session a new ID with `path`: the session before and the one after.
async fn changed(app: &Application, path: &str) -> (TestResponse, TestResponse) {
    let before = app.post("/login").await;
    let after = app.post(path).with_cookies_from(&before).await;
    assert_ne!(after.text(), before.text());

    (before, after)
}

async fn sessions() -> u64 {
    db::table("sessions")
        .count()
        .await
        .expect("the sessions can be counted")
}

#[laravel::test(app = app::create)]
async fn a_request_with_the_id_before_leaves_the_browser_in_its_session(app: Application) {
    for path in CHANGES {
        let (before, after) = changed(&app, path).await;
        let stored = sessions().await;

        let late = app.post("/theme").with_cookies_from(&before).await;

        assert_sets_no_session(&app, &late);
        late.assert_cookie("theme", "dark");
        assert_eq!(session_after(&app, [&after, &late]).await["id"], after.text(), "{path}");
        assert_eq!(sessions().await, stored, "the guest's session isn't stored");
    }
}

#[laravel::test(app = app::create)]
async fn the_id_before_opens_nothing(app: Application) {
    let (before, _) = changed(&app, "/confirm").await;

    let late = app.get("/account").with_cookies_from(&before).await;
    late.assert_ok().assert_json_path("account", Value::Null);
    let late = app.get("/session").with_cookies_from(&before).await.json();

    assert_ne!(late["id"], before.text());
    assert_eq!(late["values"]["confirmed"], Value::Null);
    assert!(row(&before.text()).await.is_none());
}

#[laravel::test(app = app::create)]
async fn a_late_request_of_the_stateful_api_sets_no_cookie(app: Application) {
    let (before, _) = changed(&app, "/confirm").await;

    let late = app.post("/api/nothing").with_cookies_from(&before).await;

    assert_sets_no_session(&app, &late);
}

/// The answer with the new ID got lost, and the browser has only the one before.
#[laravel::test(app = app::create)]
async fn a_browser_with_the_id_before_can_sign_in_again(app: Application) {
    let (before, _) = changed(&app, "/confirm").await;

    let login = app.post("/login").with_cookies_from(&before).await;
    assert_sets_session(&app, &login, &login.text()).await;

    let page = app.get("/account").with_cookies_from(&login).await;
    page.assert_json_path("account", 7);
}

/// The same browser, with an account that asks for a second factor: in the step between, nobody is signed in.
#[laravel::test(app = app::create)]
async fn a_browser_with_the_id_before_gets_to_the_second_factor(app: Application) {
    let (before, _) = changed(&app, "/confirm").await;

    let password = app.post("/login/first-step").with_cookies_from(&before).await;
    assert_sets_session(&app, &password, &password.text()).await;

    let code = app.post("/login/second-step").with_cookies_from(&password).await;
    assert_sets_session(&app, &code, &code.text()).await;
    let page = app.get("/account").with_cookies_from(&code).await;
    page.assert_json_path("account", 7);
}

/// The framework gives a session a new ID with every sign-in; an application that signs in its own way may not.
#[laravel::test(app = app::create)]
async fn a_session_somebody_is_signed_in_to_always_gets_its_cookie(app: Application) {
    let (before, _) = changed(&app, "/confirm").await;

    let signed_in = app
        .post("/put")
        .with_cookies_from(&before)
        .json(json!({ "_auth": { "web": { "id": 7 } } }))
        .await;

    assert_sets_session(&app, &signed_in, &signed_in.text()).await;
}

#[laravel::test(app = app::create)]
async fn a_remembered_browser_with_the_id_before_gets_the_cookie(app: Application) {
    let before = app.post("/login/remember").await;
    app.post("/confirm").with_cookies_from(&before).await.assert_ok();

    let visit = app.get("/account").with_cookies_from(&before).await;

    visit.assert_json_path("account", 7);
    let id = visit.json()["id"].as_str().expect("an ID").to_owned();
    assert_sets_session(&app, &visit, &id).await;
}

#[laravel::test(app = app::create)]
async fn the_id_before_is_forgotten_after_a_minute(app: Application) {
    app.freeze_time();
    let (before, _) = changed(&app, "/confirm").await;
    let request = || app.post("/nothing").with_cookies_from(&before);

    app.travel(59.seconds());
    assert_sets_no_session(&app, &request().await);

    app.travel(2.seconds());
    let guest = request().await;
    assert_sets_session(&app, &guest, &guest.text()).await;
}

/// Only the browser that got a new ID has another session. One that was signed out from elsewhere starts over at once.
#[laravel::test(app = app::create)]
async fn a_session_ended_from_elsewhere_starts_over(app: Application) {
    let other = app.post("/login").await;
    let own = app.post("/login").await;
    app.post("/password").with_cookies_from(&own).await.assert_ok();
    assert!(row(&other.text()).await.is_none());

    let next = app.post("/nothing").with_cookies_from(&other).await;

    assert_sets_session(&app, &next, &next.text()).await;
}

/// A cache that keeps what it is told, or doesn't answer.
#[derive(Clone, Default)]
struct Probe(Arc<Mutex<Probed>>);

#[derive(Default)]
struct Probed {
    entries: BTreeMap<String, (String, Duration)>,
    reads: usize,
    outage: Option<Outage>,
}

#[derive(Clone, Copy)]
enum Outage {
    Fails,
    Hangs,
}

impl Probe {
    fn with<T>(&self, change: impl FnOnce(&mut Probed) -> T) -> T {
        change(&mut self.0.lock().expect("the cache"))
    }

    async fn answer(&self) -> laravel::Result<()> {
        match self.with(|probed| probed.outage) {
            None => Ok(()),
            Some(Outage::Fails) => Err(std::io::Error::other("the cache is down").into()),
            Some(Outage::Hangs) => pending().await,
        }
    }
}

impl cache::Store for Probe {
    async fn get(&self, key: &str) -> laravel::Result<Option<String>> {
        self.with(|probed| probed.reads += 1);
        self.answer().await?;

        Ok(self.with(|probed| probed.entries.get(key).map(|(value, _)| value.clone())))
    }

    async fn put(&self, key: &str, value: String, ttl: Duration) -> laravel::Result<()> {
        self.answer().await?;
        self.with(|probed| probed.entries.insert(key.to_owned(), (value, ttl)));

        Ok(())
    }

    async fn add(&self, _: &str, _: String, _: Duration) -> laravel::Result<bool> {
        self.answer().await.map(|()| false)
    }

    async fn increment(&self, _: &str, _: i64) -> laravel::Result<Option<i64>> {
        self.answer().await.map(|()| None)
    }

    async fn forget(&self, _: &str) -> laravel::Result<bool> {
        self.answer().await.map(|()| false)
    }

    async fn flush(&self) -> laravel::Result<()> {
        self.answer().await
    }
}

fn with_a_probed_cache() -> Application {
    probed().create()
}

fn probed() -> ApplicationBuilder {
    let probe = Probe::default();

    app::configure::<i64>()
        .with_env("CACHE_STORE", "probe")
        .with_config(|config, _| {
            config.cache.add_store("probe", StoreConfig::custom("probe"));
        })
        .with_services(move |app| {
            app.instance(probe.clone());
            app.cache().extend("probe", move |_, _| {
                let probe = probe.clone();
                async move { Ok(probe) }
            });
        })
}

#[laravel::test(app = with_a_probed_cache)]
async fn the_cache_holds_a_hash_for_a_minute(app: Application) {
    let probe = app.resolve::<Probe>().await;

    let (before, after) = changed(&app, "/confirm").await;

    probe.with(|probed| {
        assert_eq!(probed.entries.len(), 1);
        let (key, (value, ttl)) = probed.entries.first_key_value().expect("one entry");
        for id in [before.text(), after.text()] {
            assert!(!key.contains(&id) && !value.contains(&id), "{key}: {value}");
        }
        assert_eq!(*ttl, Duration::from_mins(1));
    });
}

/// The cache is asked only about an ID that opens no session.
#[laravel::test(app = with_a_probed_cache)]
async fn an_ordinary_request_leaves_the_cache_alone(app: Application) {
    let probe = app.resolve::<Probe>().await;
    let login = app.post("/login").await;
    app.post("/nothing").await.assert_ok();
    for path in ["/nothing", "/keep-flash"] {
        app.post(path).with_cookies_from(&login).await.assert_ok();
    }

    probe.with(|probed| assert_eq!((probed.entries.len(), probed.reads), (0, 0)));

    app.post("/nothing")
        .cookie(&app.config().session.cookie, "a".repeat(40))
        .await
        .assert_ok();
    probe.with(|probed| assert_eq!((probed.entries.len(), probed.reads), (0, 1)));
}

/// Signing in, confirming and signing out work as they did without it, and so does a late request.
async fn assert_works_without(app: &Application, outage: Outage) -> Vec<TestResponse> {
    let probe = app.resolve::<Probe>().await;
    probe.with(|probed| probed.outage = Some(outage));
    let mut last = app.post("/login").await;
    let mut answers = Vec::new();

    for path in ["/confirm", "/logout"] {
        let started = Instant::now();
        let next = app.post(path).with_cookies_from(&last).await;
        assert_sets_session(app, &next, &next.text()).await;
        assert!(row(&last.text()).await.is_none(), "{path} ends the session before");

        let late = app.post("/nothing").with_cookies_from(&last).await;
        assert_sets_session(app, &late, &late.text()).await;
        assert!(started.elapsed() < Duration::from_secs(5), "{path} waits for the cache");
        answers.extend([std::mem::replace(&mut last, next), late]);
    }
    answers.push(last);

    // The first of them signed in without a session before, which needs no cache.
    answers.remove(0);
    answers
}

#[laravel::test(app = with_a_probed_cache)]
async fn a_cache_that_fails_is_reported_and_stops_nobody(app: Application) {
    for answer in assert_works_without(&app, Outage::Fails).await {
        answer.assert_reported::<std::io::Error>();
    }
}

#[laravel::test(app = with_a_probed_cache)]
async fn a_cache_that_hangs_is_reported_and_stops_nobody(app: Application) {
    for answer in assert_works_without(&app, Outage::Hangs).await {
        answer.assert_reported::<TimedOut>();
    }
}
