//! Requests that run at the same time on connections of their own, each committing what it stores.

use std::time::Duration;

use laravel::db::{self, Driver, col, values};
use laravel::task;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use tokio::sync::Notify;

use crate::app::{self, overlapping};

const TABLE: &str = "parallel_sessions";
const DEADLOCKED: &str = "deadlocked_sessions";
const DEADLOCKED_MERGE: &str = "deadlocked_merges";

/// Without a transaction around the test, and so with a table of its own in the database itself.
fn committing_to(table: &str) -> Application {
    app::committing::<i64>().with_env("SESSION_TABLE", table).create()
}

fn committing() -> Application {
    committing_to(TABLE)
}

fn deadlocking() -> Application {
    committing_to(DEADLOCKED)
}

fn deadlocking_merges() -> Application {
    committing_to(DEADLOCKED_MERGE)
}

/// A table like the framework's, with its index on the last activity.
async fn create_table(name: &'static str) -> laravel::Result<()> {
    let database = db::default_connection()?;
    database.schema().drop_if_exists(name).await?;
    database
        .schema()
        .create(name, |table| {
            table.string("id").primary();
            table.big_integer("user_id").nullable();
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

/// Only MySQL and `MariaDB` lock the index as well, which the clean-up of expired sessions goes through.
fn locks_indexes() -> laravel::Result<bool> {
    Ok(matches!(
        db::default_connection()?.driver(),
        Driver::MySql | Driver::MariaDb
    ))
}

/// Ends the statement that stores the session `id` in a deadlock, as the clean-up of expired sessions can.
///
/// Holds the index on the last activity, tells `locked`, and asks for the row once the request, which has the row,
/// waits for the index. The database ends the transaction that has written less: the request's.
async fn deadlock(table: &'static str, id: &str, start: &Notify, locked: &Notify) -> laravel::Result<()> {
    start.notified().await;

    db::transaction(async |_| {
        for n in 0..50 {
            let row = values! { id: format!("other{n}"), payload: "{}", last_activity: laravel::now().timestamp() };
            db::table(table).insert(row).await?;
        }
        let _: Vec<Timestamp> = db::table(table).shared_lock().pluck("last_activity").await?;
        locked.notify_one();

        wait_for_a_waiting_statement_on(table).await?;
        db::table(table)
            .filter(col("id").eq(id))
            .update(values! { ip_address: "203.0.113.9" })
            .await?;

        Ok(())
    })
    .await
}

async fn wait_for_a_waiting_statement_on(table: &str) -> laravel::Result<()> {
    for _ in 0..50 {
        // The server refreshes this view only when nobody has asked for 0.1 seconds...
        task::sleep(Duration::from_millis(150)).await;
        let waiting = db::table("information_schema.innodb_trx")
            .filter(col("trx_state").eq("LOCK WAIT") & col("trx_query").like(format!("%{table}%")))
            .exists()
            .await?;
        if waiting {
            return Ok(());
        }
    }

    panic!("no statement on {table} waits for a lock");
}

#[laravel::test(app = deadlocking)]
async fn a_change_the_database_ends_in_a_deadlock_is_stored(app: Application) -> laravel::Result<()> {
    if !locks_indexes()? {
        return Ok(());
    }
    create_table(DEADLOCKED).await?;
    let session = app.post("/login").await;
    let id = session.text();

    let (start, locked) = (Notify::new(), Notify::new());
    let change = app
        .post("/put")
        .with_cookies_from(&session)
        .json(json!({ "name": "Taylor" }));
    let ((change, ()), rival) = task::join!(
        overlapping(&app, change, async {
            app.travel(1.minutes());
            start.notify_one();
            locked.notified().await;
        }),
        deadlock(DEADLOCKED, &id, &start, &locked)
    );
    rival?;
    change.assert_ok();

    let page = app.get("/session").with_cookies_from(&session).await;
    page.assert_json_path("values.name", "Taylor");
    db::default_connection()?.schema().drop_if_exists(DEADLOCKED).await
}

#[laravel::test(app = deadlocking_merges)]
async fn two_changes_whose_merge_ends_in_a_deadlock_are_both_stored(app: Application) -> laravel::Result<()> {
    if !locks_indexes()? {
        return Ok(());
    }
    create_table(DEADLOCKED_MERGE).await?;
    let session = app.post("/login").await;
    let id = session.text();

    let (start, locked) = (Notify::new(), Notify::new());
    let put = |values| app.post("/put").with_cookies_from(&session).json(values);
    let ((change, other), rival) = task::join!(
        overlapping(&app, put(json!({ "name": "Taylor" })), async {
            let other = put(json!({ "city": "Bonn" })).await;
            app.travel(1.minutes());
            start.notify_one();
            locked.notified().await;
            other
        }),
        deadlock(DEADLOCKED_MERGE, &id, &start, &locked)
    );
    rival?;
    other.assert_ok();
    change.assert_ok();

    let page = app.get("/session").with_cookies_from(&session).await;
    page.assert_json_path("values.name", "Taylor");
    page.assert_json_path("values.city", "Bonn");
    db::default_connection()?
        .schema()
        .drop_if_exists(DEADLOCKED_MERGE)
        .await
}
