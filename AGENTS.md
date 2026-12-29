# laravel-rust-session

An open-source Laravel for Rust package: a `database` session driver that keeps what overlapping requests store. The
crate is meant to be read and reused by others, so it is held to library standards, not application standards.

## Layout

- The crate is the repository root: `src/lib.rs` is the service provider, `src/store.rs` the driver, `src/merge.rs`
  how two changes of one session become one, `src/cookie.rs` the middleware that keeps an ended session's cookie out of
  a late answer, `src/next_page.rs` the one that keeps messages until there is a page.
  `src/replaced.rs` recognizes a request that comes with the ID a session had before.
- `tests/session/`: the driver in an application, one test crate; `app.rs` is the application, with the middleware
  that holds a request while another one runs. `tests/migrations/` are its tables.
- `tests/readme.rs` keeps both READMEs and `docs/readme-examples.md` the same.
- `docs/guide.md` is the crate's documentation on docs.rs.
- `.agents/skills/`: agent skills (see Skills below).

## Commands

- Lint: `cargo clippy --all-targets --locked -- -D warnings`
- Test: `cargo test --locked`, with `DATABASE_URL` naming a Postgres, MySQL, MariaDB or SQLite database; each test gets
  a copy of its own. The SQL is meant for all four: run them all after a change to `src/store.rs`.
- Format: `cargo fmt --all`
- Docs: `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --features laravel-rust/database-postgres --locked`
- Package: `cargo package --locked --features laravel-rust/database-postgres` (builds the crate on its own, as
  crates.io will)
- Dependencies: `cargo deny check`; `scripts/deny-like-ci.sh` runs it as CI does (needs Docker).
- CI's Rust: `scripts/rust-like-ci.sh` runs the steps of the Rust and database jobs with the Rust CI pins
  (`.github/rust-version`) in Docker, with databases of its own. Run it on a clean checkout: `cargo package` refuses
  uncommitted changes.

## Skills

Load the relevant skill under `.agents/skills/` (Claude Code finds them through `.claude/skills`; `skills-lock.json`
pins the ones installed with `npx skills add`):

- `writing-laravel-rust-apps`: locating the version-matched framework docs (`scripts/docs-path.mjs`), structure and
  Rust style. Never guess a Laravel for Rust API from Laravel for PHP.
- `database-and-models`: the query builder.
- `testing-laravel-rust-apps`: the test application and its assertions.
- `rust-best-practices`: general Rust: borrowing, errors, clippy, docs.

When skills disagree, the Laravel for Rust skills win for anything the framework covers.

## Rules for the crate

- Never bring a session back. A session that logging out, a new ID, a new password or an administrator ended has no
  row; only a new session (`Write::New`) may insert one. Every other write is an `UPDATE` that names the row.
- A request that changed nothing writes no payload and costs no query more than the framework's driver.
- An answer goes without the session's cookie only when the request kept the ID it came with and found no row for it, or
  came with an ID that was just replaced and is a guest's that took no new ID itself. Every other answer sets it:
  signing in and out depend on it.
- Who is signed in is never put together from two requests: `_auth` comes whole from one of them.
- What a session holds never reaches a log, an error, a job or `Debug`.
- Follow the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/checklist.html) and the
  [Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines/).
- Lints live in `Cargo.toml`; fix a lint rather than silencing it, and when silencing is right, use
  `#[expect(.., reason = "..")]`.
- No dead code, leftovers or comments that narrate the code; comments only for a non-obvious *why*.
- Every new dependency is justified (license, maintenance, why the framework doesn't cover it); `cargo deny check` stays
  green.
- Semver: anything public changes only in a new minor version while the crate is 0.x, with a `CHANGELOG.md` entry that
  says what an application does about it.
