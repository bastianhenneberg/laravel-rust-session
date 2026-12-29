# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows
[Semantic Versioning](https://semver.org/).

## Unreleased

### Behavior changes

- Messages and errors for the next page now wait for a page: `inertia.flash_data`, `inertia.errors` and the errors of a
  failed validation. The framework drops them after the next request, even one in the background that shows no page, so
  a message could be lost between a change and the page it led to. When no page follows, they stay in the session until
  one does, or until it ends, is emptied or changes hands. Other flash data still ends with the next request.
- Signing out without a new session ID, as with `session.flush()`, now ends everything the session holds. What an
  overlapping request changed in it used to stay, for whoever signed in next at the same browser.

### Fixed

- A request that began before somebody signed in or confirmed a password, and answered after it, set the session's
  cookie back to the ended session and signed the browser out. Its answer now goes without the session's cookie and
  without the `XSRF-TOKEN` cookie.
- A request that the browser sent with the ID before, and that arrived after the change, signed the browser out as well.
  The driver now remembers a hash of the replaced ID in the default cache for one minute, and the answer to such a
  request goes without both cookies. The ID opens nothing. A cache that is down is reported and stops nobody.

There is nothing to do. `SessionServiceProvider` now also adds a global middleware and one to `web` and `api`. A request
that changed nothing and finds no row to renew costs one statement more, to tell whether the session ended. A new
session ID writes one entry to the cache, and a request whose session isn't found reads it once.

## 0.1.0 – 2026-12-29

The first release: a `database` session driver for `laravel-rust` 0.7.

### Added

- `SessionServiceProvider` replaces the framework's `database` session driver, on PostgreSQL, MySQL, MariaDB and SQLite.
- A request that changed nothing keeps its session alive without writing it back, so it no longer takes away what an
  overlapping request stored.
- Changes of overlapping requests are merged. A session that ended while a request ran stays ended.
