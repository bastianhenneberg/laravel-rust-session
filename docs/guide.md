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

It also adds a middleware around the route groups, for [the session's cookie](#the-sessions-cookie), and one at the end
of `web` and `api`, for [what waits for the next page](#what-waits-for-the-next-page). Inertia's middleware belongs
after it, where `with_middleware` puts it.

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
- Signing out ends what the session holds, even when it keeps its ID, as after `session.flush()`. Nothing that an
  overlapping request stored before or after it stays for whoever signs in next.

# The session's cookie

The framework sends the session's cookie, and the `XSRF-TOKEN` cookie with its CSRF token, with every answer. When a
request began before somebody signed in or confirmed a password, and answers after it, they would take the browser back
to the old ID, whose session has ended. So an answer goes without both cookies when its request kept the session ID it
came with and finds that session gone at the end. The browser keeps the newer cookies of the other answer.

A request can also arrive with the old ID after the change, when the browser sent it before it received the new one. The
driver keeps a SHA-256 hash of each ID its own browser replaced in the default cache, for one minute. A request that
comes with such an ID is a guest like any other with an ended session, but its answer goes without both cookies and its
session isn't stored, unless it signs in or gives the session a new ID itself. The hash opens nothing. When the cache
fails or doesn't answer within a second, the driver reports it and goes on without.

Every other answer sets them as before: the first visit, signing in and out, a new session ID, a session that expired
and a browser that is remembered. When nothing replaced the session, such as after an administrator deleted it, the
browser keeps the ID it has, which opens nothing, and the next request starts a new session.

# What waits for the next page

A message for the next page lasts one request, whatever that request answers: Inertia drops its flash data and errors
after an answer without a page, except a redirect. A request in the background that comes in between a change and the
page it leads to, such as one that authorizes a broadcast channel, used up a message nobody had seen.

With this driver, `inertia.flash_data`, `inertia.errors` and the errors of a failed validation wait for the next page. A
request uses them up when it is an Inertia visit, answers with HTML or, as before, redirects with errors. Any other
request leaves them where they are, and a message of its own replaces the one that waits.

- A message is shown once. When a page shows it while such a request runs, the request doesn't bring it back.
- When no page follows, the message stays in the session until one does, or until the session ends.
- It ends when a request empties the session or changes who is signed in, with or without a new session ID, since the
  next page may be another person's. To take only the messages away, forget `inertia`: a message forgotten by its own
  name, `inertia.flash_data`, looks as if Inertia had dropped it and is put back.
- Two pages that a browser loads at the same time both show it, as with the framework's driver.
- Other flash data ends with the next request, as Laravel has it.

## Secrets shown once

A new access token or a client's secret, flashed with Inertia so that one page shows it, waits like any other message:
it isn't lost to a request in the background, the next page shows it, and then it is gone from the session. Until that
page comes, the secret is part of the session's row, which requests in the background keep alive. Set
`SESSION_ENCRYPT=true` when you flash secrets, so that the database, and every copy of it, holds them only encrypted.

# What it costs

One statement reads the session and one stores it, as with the framework's driver. For a request that changed nothing,
the second one no longer sends the values. When two changes meet, the later request reads the row again under a lock and
stores the result, in a transaction of its own: two statements more, and only on that row. When the statement that
stores an unchanged session counts no row, one more asks whether the session is gone: MySQL and MariaDB don't count a
row that already held the same time, address and browser, as with `DB_TIME_PRECISION=0`. When MySQL or MariaDB ends the
statement that stores or ends a session to resolve a deadlock, such as with the clean-up of expired sessions, the driver
tries again.

A request that gives a stored session a new ID, or ends it, writes one entry to the cache. A request whose session isn't
found reads the cache once. No other request asks it.

# Sessions end as before

The driver follows the framework and the
[OWASP Session Management Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html):
a session ends on the server. Signing out, a new session ID and a new password delete rows, and only a new session ever
inserts one. An ID that was replaced opens nothing from that moment on, without a grace period. A request that was
running at the time finds its row gone and stores nothing.

What a session holds is kept in memory while its request runs. It never reaches a log, an error or a queued job.

# Limits

- **The ID before is remembered for a minute, in the cache.** A request that takes longer to arrive, or a cache that is
  down, `discard` or kept by each process for itself (`memory`), leaves it as without the package: the request gets a
  guest's session, whose cookie can replace the one of the session signed in to. The same happens to a request that read
  the session before the account's password changed and looks up the account after it. The browser is signed out, never
  signed in to an ended session.
- **A browser that lost the answer with its new ID** starts over as a guest whose session isn't kept for up to a minute.
  It can sign in with a password, and a second factor as well, but a message such as "wrong password" isn't shown until
  then. What keeps something in the guest's session between two requests works only after that minute: a passkey, a
  sign-in with another service, and the CSRF token of a browser that sends no `Sec-Fetch-Site`, as over plain HTTP.
- **Another account in the same session** needs a new session ID, as `auth.login()` gives it. When an application writes
  `_auth` itself, what an overlapping request stored for the account before stays.
- **Answers can overtake each other.** When a request stores its session just before another one ends it, both answers
  set the cookie, and the one that reaches the browser last counts.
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
