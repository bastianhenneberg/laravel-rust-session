# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows
[Semantic Versioning](https://semver.org/).

## Unreleased

### Behavior changes

- Messages and errors for the next page now wait for a page: `inertia.flash_data`, `inertia.errors` and the errors of a
  failed validation. The framework drops them after the next request, even one in the background that shows no page, so
  a message could be lost between a change and the page it led to. When no page follows, they stay in the session until
  one does, or until it ends. Other flash data still ends with the next request.

### Fixed

- A request that began before somebody signed in or confirmed a password, and answered after it, set the session's
  cookie back to the ended session and signed the browser out. Its answer now goes without the session's cookie and
  without the `XSRF-TOKEN` cookie.

There is nothing to do. `SessionServiceProvider` now also adds a global middleware. A request that changed nothing and
finds no row to renew costs one statement more, to tell whether the session ended.

## 0.1.0 – 2026-12-29

The first release: a `database` session driver for `laravel-rust` 0.7.

### Added

- `SessionServiceProvider` replaces the framework's `database` session driver, on PostgreSQL, MySQL, MariaDB and SQLite.
- A request that changed nothing keeps its session alive without writing it back, so it no longer takes away what an
  overlapping request stored.
- Changes of overlapping requests are merged. A session that ended while a request ran stays ended.
