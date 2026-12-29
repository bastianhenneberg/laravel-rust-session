# Requirements

- Rust 1.99 or newer
- `laravel-rust` 0.7
- Sessions in the database: `SESSION_DRIVER=database` and the framework's `sessions` table, on PostgreSQL, MySQL,
  MariaDB or SQLite

# Installation

```sh
cargo add laravel-rust-session
```

```rust,no_run
# use laravel::Application;
use laravel_rust_session::SessionServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(SessionServiceProvider);
    })
# ;
```

The provider replaces the driver behind the name `database`. `SESSION_TABLE`, `SESSION_CONNECTION`, `SESSION_LIFETIME`
and `SESSION_ENCRYPT` count as before, stored sessions are read as they are, and everything that asks for the
`database` driver still finds it. With another driver configured, the provider changes nothing.

# What happens to a session

A request reads its session when it starts. What it does to the row when it ends depends on what became of the session
meanwhile:

| The request | Another request meanwhile | The row |
| --- | --- | --- |
| changed nothing | anything | keeps its values; last activity, address and browser are renewed |
| changed something | nothing | gets the new values |
| changed something | changed something too | gets both changes |
| did either | ended the session | stays deleted |
| signed in or out, or took a new ID | anything | is deleted, and a new row holds the new session |

The framework itself writes to the session: every page a browser visits is remembered as the previous one. So most page
views change it, and requests in the background, such as those that authorize a broadcast channel, usually don't.

## How two changes become one

The session a request ends with is compared with the one it read, for each name at the top of the session:

- A value only one request changed or took away is taken from that request.
- A value both changed is the later request's, as it always was. Two messages flashed at once under one name are such a
  value.
- A value one request took away stays when the other one replaced it: a page that shows a message takes away the
  message it showed, not the next one.
- What Inertia leaves for the next page, such as `inertia.flash_data` and `inertia.errors`, counts by these names.
- Messages for the next page stay for exactly one more page, whichever request left them.
- Who is signed in, `_auth`, is one value. The account and the fingerprint of its password come from the same request,
  and signing out counts over a change of the account, whichever of the two is stored first.

# What it costs

One statement reads the session and one stores it, as with the framework's driver. For a request that changed nothing,
the second one no longer sends the values. When two changes meet, the later request reads the row again under a lock and
stores the result, in a transaction of its own: two statements more, and only on that row. When MySQL or MariaDB ends a
change to resolve a deadlock, such as with the clean-up of expired sessions, the driver stores it anew, up to three
times in that transaction.

# Sessions end as before

The driver follows the framework and the
[OWASP Session Management Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html):
a session ends on the server. Signing out, a new session ID and a new password delete rows, and only a new session ever
inserts one. A request that was running at the time finds its row gone and stores nothing.

What a session holds is kept in memory while its request runs. It never reaches a log, an error or a queued job.

# Limits

- **A late answer can sign a browser out.** The framework sends the session's cookie with every answer. When a request
  began before somebody signed in or confirmed a password, and answers after it, it sets the cookie back to the old ID,
  whose session has ended. No session driver sees the cookie. The browser is signed out, never signed in to an ended
  session.
- **A new session ID starts from what its own request read.** What another request stored under the old ID in the
  meantime ends with it. That holds for the end of the session too: a request that takes a new ID while the old session
  is deleted, by an administrator or by signing out other devices, still stores the new one, as with the framework's
  driver.
- **Names below one name count together**, except Inertia's. Of two changes below `cart`, such as `cart.items` and
  `cart.coupon`, the later request's `cart` stays, and what the other one stored there is lost, a message flashed as
  `cart.status` included.
- **The same message twice.** When a request leaves the very message it read, while another one shows it, the message
  counts as unchanged and isn't shown again.
- **Previous keys.** A request that changed nothing leaves the payload encrypted with the key it was written with. After
  you replace `APP_KEY`, keep the old one in `APP_PREVIOUS_KEYS` for at least as long as an open page may go on without
  changing its session.
- **Only the `database` driver.** The framework's others are as they were.
