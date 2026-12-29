# Laravel Rust Session

A `database` session driver for [Laravel for Rust](https://github.com/laravel/rust-framework) applications that keeps
what overlapping requests store: messages for the next page no longer get lost when the browser sends two requests at
once.

This is a community package. It is not made, maintained or endorsed by Laravel.

[![crates.io](https://img.shields.io/crates/v/laravel-rust-session.svg)](https://crates.io/crates/laravel-rust-session)
[![docs.rs](https://img.shields.io/docsrs/laravel-rust-session)](https://docs.rs/laravel-rust-session)
[![CI](https://github.com/bastianhenneberg/laravel-rust-session/actions/workflows/ci.yml/badge.svg)](https://github.com/bastianhenneberg/laravel-rust-session/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/crates/l/laravel-rust-session.svg)](LICENSE)

[Deutsch](README.de.md)

The framework reads a session when a request starts and writes all of it back when the request ends. A form is saved
and leaves "Saved" for the next page; a request that began before and ends after it, such as the one that authorizes a
broadcast channel, writes the session back as it was, and the message is gone. With this driver:

- **A request that changed nothing overwrites nothing.** It only keeps the session alive.
- **Two changes at once are both kept**, value by value. A message left while a page shows another
  one is shown on the next page.
- **An ended session stays ended.** Signing out, a new session ID, a new password or a deleted row count at once, for
  requests in flight too.
- **A late answer signs nobody out.** When a request ends after the browser got a new session ID, by signing in or
  confirming a password, its answer doesn't take the cookie back to the old one. Nor does that of a request that arrives
  with the old ID within a minute.
- **A message waits for its page.** A request in the background that answers without one no longer uses up what Inertia
  or a failed validation left for the next page.
- **Who is signed in is never mixed**: the account and its password's fingerprint come whole from one request.
- **No statement more** than the framework's driver, one to read and one to store, unless two changes meet
  or the session ended meanwhile. A new session ID writes one entry to the cache.
- **PostgreSQL, MySQL, MariaDB and SQLite**, with and without `SESSION_ENCRYPT`.

The driver uses the framework's `sessions` table and configuration as they are.

## Quick start

Laravel for Rust 0.7 · Rust 1.99. The application keeps its sessions in the database (`SESSION_DRIVER=database`).

```sh
cargo add laravel-rust-session
```

```rust
use laravel_rust_session::SessionServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(SessionServiceProvider);
    })
```

That is all: no migration, no configuration, and signed-in people stay signed in. Take the line out and the framework's
driver is back.

The [guide on docs.rs](https://docs.rs/laravel-rust-session) says how two changes become one, what it costs and what
the driver can't do.

## Why this and not the framework's own

The framework's `database` driver is the right one while requests of one session don't overlap. As soon as pages load
parts of themselves, authorize broadcast channels or poll, they do. Laravel for PHP answers that with
`Route::block()`, a lock per session you switch on route by route, and requests wait for each other. Here nobody waits,
and no route has to ask for it.

The `file`, `redis`, `memory` and `cookie` drivers stay the framework's; with one of them configured, the provider
changes nothing.

## Status

Early and moving with Laravel for Rust (0.x). A minor version can break your code; every break is listed in the
[CHANGELOG](CHANGELOG.md) with the steps to upgrade. Security fixes go to the latest minor version: report a
vulnerability privately as described in [SECURITY.md](SECURITY.md).

## License

MIT, see [LICENSE](LICENSE).
