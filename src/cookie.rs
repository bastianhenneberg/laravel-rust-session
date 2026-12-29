//! Keeps the session's cookie out of an answer that comes too late.
//!
//! The framework sets the cookie with every answer. When the session got a new ID while the request ran, because
//! somebody signed in or confirmed a password, a late answer would take the browser back to the old ID, whose session
//! has ended. The store notices that the session is gone, and [`WithholdEndedSession`] takes the cookie out.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use laravel::context::Context;
use laravel::http::header::SET_COOKIE;
use laravel::http::{HeaderMap, HeaderValue, Middleware, Next, Request, Response};

/// The cookie with the session's CSRF token, which the framework sets beside the session's own.
const CSRF_COOKIE: &str = "XSRF-TOKEN";

/// Takes the session's cookies out of the answer when the request's session ended while it ran.
///
/// The ID they would set is the one the browser sent, so the browser misses nothing: it keeps that ID, or the newer one
/// another answer gave it. It runs around the route groups, since `stateful_api()` starts sessions outside of `web`.
#[derive(Debug, Clone)]
pub(crate) struct WithholdEndedSession {
    session_cookie: String,
}

impl WithholdEndedSession {
    pub(crate) const fn new(session_cookie: String) -> Self {
        Self { session_cookie }
    }

    fn withhold(&self, headers: &mut HeaderMap) {
        let cookies: Vec<HeaderValue> = headers.get_all(SET_COOKIE).iter().cloned().collect();
        headers.remove(SET_COOKIE);

        for cookie in cookies {
            if !sets(&cookie, &self.session_cookie) && !sets(&cookie, CSRF_COOKIE) {
                headers.append(SET_COOKIE, cookie);
            }
        }
    }
}

impl Middleware for WithholdEndedSession {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let mut response = next.run(request).await;

        if SessionEnded::in_this_request().await.is_some_and(|ended| ended.get()) {
            self.withhold(response.headers_mut());
        }

        Ok(response)
    }
}

/// Whether the running request found its session gone when it stored it.
#[derive(Debug, Clone, Default)]
pub(crate) struct SessionEnded(Arc<AtomicBool>);

impl SessionEnded {
    /// The running request's, or `None` outside of a request.
    pub(crate) async fn in_this_request() -> Option<Self> {
        Context::current()?;

        Some(laravel::once(|| std::future::ready(Self::default())).await)
    }

    pub(crate) fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Whether a `Set-Cookie` header sets the cookie `name`. Encryption leaves the names as they are.
fn sets(header: &HeaderValue, name: &str) -> bool {
    header
        .as_bytes()
        .strip_prefix(name.as_bytes())
        .is_some_and(|rest| rest.starts_with(b"="))
}
