# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows
[Semantic Versioning](https://semver.org/).

## 0.1.0 – 2026-12-29

The first release: a `database` session driver for `laravel-rust` 0.7.

### Added

- `SessionServiceProvider` replaces the framework's `database` session driver, on PostgreSQL, MySQL, MariaDB and SQLite.
- A request that changed nothing keeps its session alive without writing it back, so it no longer takes away what an
  overlapping request stored.
- Changes of overlapping requests are merged. A session that ended while a request ran stays ended.
