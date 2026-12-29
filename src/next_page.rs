//! Keeps what waits for the next page until there is one.
//!
//! A message or an error for the next page lasts one request, as Laravel has it, and Inertia drops its own after every
//! answer without a page. A request in the background, such as one that authorizes a broadcast channel, can come in
//! between the change and the page it leads to, and used up the message nobody had seen.

use laravel::http::header::CONTENT_TYPE;
use laravel::http::{Middleware, Next, Request, Response, StatusCode};
use laravel::session::Session;
use serde_json::Value;

use crate::merge::AUTH;

/// Where Inertia leaves its messages and errors for the next page.
const INERTIA: [&str; 2] = ["inertia.flash_data", "inertia.errors"];

/// Lies beside them while the request runs. Whatever empties the session takes it away too, and not every way to do so
/// gives the session a new ID.
const UNTOUCHED: &str = "inertia.laravel_rust_session_untouched";

/// Where validation leaves its errors for the next page, by the names of the framework's flash data.
const ERRORS: &str = "errors";

/// The names of the values that end with this request, as the framework keeps them.
const ENDING: &str = "_flash.old";

/// Puts back what Inertia and validation left for the next page when a request in the background answers without one.
///
/// Other flash data ends as ever, since the handler of such a request may be the one it was meant for. It runs inside
/// of the session and around Inertia, which drops its values before the answer gets here.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeepForNextPage;

impl Middleware for KeepForNextPage {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let Some(session) = request.extension::<Session>().cloned() else {
            return Ok(next.run(request).await);
        };
        if request.header("x-inertia").is_some() {
            return Ok(next.run(request).await);
        }

        let waiting = Waiting::in_session(&session);
        let response = next.run(request).await;

        if leads_to_a_page(&response) {
            session.forget(UNTOUCHED);
        } else {
            waiting.put_back(&session);
        }

        Ok(response)
    }
}

/// Whether the answer is a page, or sends the browser to one. Any HTML counts: a message shown twice would be worse
/// than one that is lost.
fn leads_to_a_page(response: &Response) -> bool {
    let is_html = response
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|kind| kind.as_bytes().starts_with(b"text/html"));

    is_html || (response.status().is_redirection() && response.status() != StatusCode::NOT_MODIFIED)
}

/// What a request finds in its session for the next page.
struct Waiting {
    id: String,
    account: Option<Value>,
    inertia: [Option<Value>; 2],
    errors: Option<Value>,
}

impl Waiting {
    fn in_session(session: &Session) -> Self {
        let ending: Vec<String> = session.get(ENDING).unwrap_or_default();
        let inertia = INERTIA.map(|name| session.get(name));
        if inertia.iter().any(Option::is_some) {
            session.put(UNTOUCHED, true);
        }

        Self {
            id: session.id(),
            account: session.get(AUTH),
            inertia,
            errors: session.get(ERRORS).filter(|_| ending.iter().any(|name| name == ERRORS)),
        }
    }

    /// Puts it back unless the request emptied the session or changed who is signed in: the next page may be another
    /// person's. What the request itself left for that page stays.
    fn put_back(self, session: &Session) {
        let is_untouched = session.pull(UNTOUCHED) == Some(true);
        if session.id() != self.id || session.get(AUTH) != self.account {
            return;
        }

        if is_untouched {
            for (name, value) in INERTIA.into_iter().zip(self.inertia) {
                if let Some(value) = value
                    && !session.has(name)
                {
                    session.put(name, value);
                }
            }
        }
        if self.errors.is_some() && session.get(ERRORS) == self.errors {
            session.keep([ERRORS]);
        }
    }
}
