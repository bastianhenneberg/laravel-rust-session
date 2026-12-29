//! Requests that run at the same time on connections of their own, each committing what it stores.

use std::time::Duration;

use laravel::db::{self, Driver, col, values};
use laravel::task;
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use laravel::time::Timestamp;
use tokio::sync::{Mutex, Notify};

use crate::app::{self, overlapping};

const TABLE: &str = "parallel_sessions";

/// Held by the test that looks for waiting statements: the server refreshes its view of them only when nobody has asked
/// for 0.1 seconds, so tests that ask at the same time would all see the old one.
static LOOKING_FOR_WAITING_STATEMENTS: Mutex<()> = Mutex::const_new(());

/// Without a transaction around the test, and so with a table of its own in the database itself.
fn committing_to(table: &str) -> Application {
    app::committing::<i64>().with_env("SESSION_TABLE", table).create()
}

fn committing() -> Application {
    committing_to(TABLE)
}

fn deadlocked_new() -> Application {
    committing_to("deadlocked_new")
}

fn deadlocked_renewal() -> Application {
    committing_to("deadlocked_renewal")
}

fn deadlocked_change() -> Application {
    committing_to("deadlocked_change")
}

fn deadlocked_merge() -> Application {
    committing_to("deadlocked_merge")
}

fn deadlocked_logout() -> Application {
    committing_to("deadlocked_logout")
}

fn deadlocked_devices() -> Application {
    committing_to("deadlocked_devices")
}

/// A table like the framework's, with its index on the last activity.
async fn create_table(name: &'static str) -> laravel::Result<()> {
    let database = db::default_connection()?;
    database.schema().drop_if_exists(name).await?;
    database
        .schema()
        .create(name, |table| {
            table.string("id").primary();
            table.big_integer("user_id").nullable().index();
            table.string("ip_address").length(45).nullable();
            table.text("user_agent").nullable();
            table.long_text("payload");
            table.timestamp("last_activity").index();
        })
        .await
}

#[laravel::test(app = committing)]
async fn no_change_of_many_parallel_requests_is_lost(app: Application) -> laravel::Result<()> {
    create_table(TABLE).await?;
    let session = app.post("/login").await;

    let requests = (0..24).map(|n| {
        app.post("/put")
            .with_cookies_from(&session)
            .json(json!({ format!("value{n}"): n }))
    });
    let answers = task::map(requests, 8, async |request| Ok::<_, laravel::Error>(request.await)).await?;
    for answer in &answers {
        answer.assert_ok();
    }

    let page = app.get("/session").with_cookies_from(&session).await;
    for n in 0..24 {
        page.assert_json_path(&format!("values.value{n}"), n);
    }
    db::default_connection()?.schema().drop_if_exists(TABLE).await
}

/// A request that the database ends in a deadlock, as the clean-up of expired sessions can.
struct Deadlock {
    table: &'static str,
    /// The rival holds the entries of this time in the index on the last activity.
    held: Timestamp,
    start: Notify,
    holding: Notify,
}

impl Deadlock {
    /// Sessions in a `table` of their own, or `None` where no deadlock can be: only MySQL and `MariaDB` lock the index
    /// as well.
    async fn on(app: &Application, table: &'static str) -> laravel::Result<Option<Self>> {
        if !matches!(db::default_connection()?.driver(), Driver::MySql | Driver::MariaDb) {
            return Ok(None);
        }
        create_table(table).await?;
        app.freeze_time();

        Ok(Some(Self {
            table,
            held: laravel::now().timestamp(),
            start: Notify::new(),
            holding: Notify::new(),
        }))
    }

    /// Answers `request`, which reads its session, lets `meanwhile` run, and stores the session into the deadlock.
    async fn end<T>(
        &self,
        app: &Application,
        request: TestRequest,
        meanwhile: impl IntoFuture<Output = T>,
    ) -> laravel::Result<(TestResponse, T)> {
        let (answers, rival) = task::join!(
            overlapping(app, request, async {
                let result = meanwhile.await;
                app.travel(1.minutes());
                self.start.notify_one();
                self.holding.notified().await;
                result
            }),
            self.rival()
        );
        rival?;

        Ok(answers)
    }

    /// Holds the index and asks for the rows once the request, which has a row, waits for the index. The database ends
    /// the transaction that has written less: the request's.
    async fn rival(&self) -> laravel::Result<()> {
        self.start.notified().await;

        db::transaction(async |_| {
            for n in 0..50 {
                let later = laravel::now().timestamp() + 1.hours();
                let row = values! { id: format!("other{n}"), payload: "{}", last_activity: later };
                db::table(self.table).insert(row).await?;
            }
            let _: Vec<Timestamp> = db::table(self.table)
                .filter(col("last_activity").eq(self.held))
                .shared_lock()
                .pluck("last_activity")
                .await?;
            self.holding.notify_one();

            self.wait_for_the_request().await?;
            db::table(self.table)
                .filter(col("payload").ne(""))
                .update(values! { ip_address: "203.0.113.9" })
                .await?;

            Ok(())
        })
        .await
    }

    async fn wait_for_the_request(&self) -> laravel::Result<()> {
        for _ in 0..50 {
            let _alone = LOOKING_FOR_WAITING_STATEMENTS.lock().await;
            task::sleep(Duration::from_millis(150)).await;
            let waiting = db::table("information_schema.innodb_trx")
                .filter(col("trx_state").eq("LOCK WAIT") & col("trx_query").like(format!("%{}%", self.table)))
                .exists()
                .await?;
            if waiting {
                return Ok(());
            }
        }

        panic!("no statement on {} waits for a lock", self.table);
    }

    async fn drop_table(self) -> laravel::Result<()> {
        db::default_connection()?.schema().drop_if_exists(self.table).await
    }
}

#[laravel::test(app = deadlocked_new)]
async fn a_new_session_survives_a_deadlock(app: Application) -> laravel::Result<()> {
    let Some(deadlock) = Deadlock::on(&app, "deadlocked_new").await? else {
        return Ok(());
    };
    app.post("/login").await;

    let new = app.post("/put").json(json!({ "name": "Taylor" }));
    let (new, ()) = deadlock.end(&app, new, async {}).await?;
    new.assert_ok();

    let page = app.get("/session").with_cookies_from(&new).await;
    page.assert_json_path("values.name", "Taylor");
    deadlock.drop_table().await
}

#[laravel::test(app = deadlocked_renewal)]
async fn a_request_that_changed_nothing_survives_a_deadlock(app: Application) -> laravel::Result<()> {
    let Some(deadlock) = Deadlock::on(&app, "deadlocked_renewal").await? else {
        return Ok(());
    };
    let session = app.post("/login").await;

    let nothing = app.post("/nothing").with_cookies_from(&session);
    let (nothing, ()) = deadlock.end(&app, nothing, async {}).await?;
    nothing.assert_ok();

    let active: Option<Timestamp> = db::table(deadlock.table)
        .filter(col("id").eq(session.text()))
        .value("last_activity")
        .await?;
    assert!(active > Some(deadlock.held), "the session is kept alive");
    deadlock.drop_table().await
}

#[laravel::test(app = deadlocked_change)]
async fn a_change_survives_a_deadlock(app: Application) -> laravel::Result<()> {
    let Some(deadlock) = Deadlock::on(&app, "deadlocked_change").await? else {
        return Ok(());
    };
    let session = app.post("/login").await;

    let change = app
        .post("/put")
        .with_cookies_from(&session)
        .json(json!({ "name": "Taylor" }));
    let (change, ()) = deadlock.end(&app, change, async {}).await?;
    change.assert_ok();

    let page = app.get("/session").with_cookies_from(&session).await;
    page.assert_json_path("values.name", "Taylor");
    deadlock.drop_table().await
}

#[laravel::test(app = deadlocked_merge)]
async fn two_changes_survive_a_deadlock_of_their_merge(app: Application) -> laravel::Result<()> {
    let Some(deadlock) = Deadlock::on(&app, "deadlocked_merge").await? else {
        return Ok(());
    };
    let session = app.post("/login").await;

    let put = |values| app.post("/put").with_cookies_from(&session).json(values);
    let change = put(json!({ "name": "Taylor" }));
    let (change, other) = deadlock.end(&app, change, put(json!({ "city": "Bonn" }))).await?;
    other.assert_ok();
    change.assert_ok();

    let page = app.get("/session").with_cookies_from(&session).await;
    page.assert_json_path("values.name", "Taylor");
    page.assert_json_path("values.city", "Bonn");
    deadlock.drop_table().await
}

#[laravel::test(app = deadlocked_logout)]
async fn signing_out_survives_a_deadlock(app: Application) -> laravel::Result<()> {
    let Some(deadlock) = Deadlock::on(&app, "deadlocked_logout").await? else {
        return Ok(());
    };
    let session = app.post("/login").await;

    let logout = app.post("/logout").with_cookies_from(&session);
    let (logout, ()) = deadlock.end(&app, logout, async {}).await?;
    logout.assert_ok();

    let ended = db::table(deadlock.table).filter(col("id").eq(session.text()));
    assert!(!ended.exists().await?);
    deadlock.drop_table().await
}

#[laravel::test(app = deadlocked_devices)]
async fn signing_out_other_devices_survives_a_deadlock(app: Application) -> laravel::Result<()> {
    let Some(deadlock) = Deadlock::on(&app, "deadlocked_devices").await? else {
        return Ok(());
    };
    let other = app.post("/login").await;
    // Only the other device's session is in the rival's way: a guest's entry ends what the rival holds of the index.
    app.travel(1.minutes());
    app.post("/put").json(json!({ "name": "Guest" })).await;
    app.travel(1.minutes());
    let session = app.post("/login").await;

    let password = app.post("/password").with_cookies_from(&session);
    let (password, ()) = deadlock.end(&app, password, async {}).await?;
    password.assert_ok();

    let ended = db::table(deadlock.table).filter(col("id").eq(other.text()));
    assert!(!ended.exists().await?);
    deadlock.drop_table().await
}
