//! Requests that run at the same time on connections of their own, each committing what it stores.

use laravel::db;
use laravel::task;
use laravel::testing::prelude::*;

use crate::app;

const TABLE: &str = "parallel_sessions";

/// Without a transaction around the test, and so with a table of its own in the database itself.
fn committing() -> Application {
    app::committing::<i64>().with_env("SESSION_TABLE", TABLE).create()
}

#[laravel::test(app = committing)]
async fn no_change_of_many_parallel_requests_is_lost(app: Application) -> laravel::Result<()> {
    let database = db::default_connection()?;
    database.schema().drop_if_exists(TABLE).await?;
    database
        .schema()
        .create(TABLE, |table| {
            table.string("id").primary();
            table.big_integer("user_id").nullable();
            table.string("ip_address").length(45).nullable();
            table.text("user_agent").nullable();
            table.long_text("payload");
            table.timestamp("last_activity");
        })
        .await?;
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
    database.schema().drop_if_exists(TABLE).await
}
