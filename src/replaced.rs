//! Recognizes a request that comes with the ID of a session that has just got a new one.
//!
//! The browser sent it before it received the new ID, so it finds no session and runs as a guest. The cookie of the
//! guest's session would replace the one of the session signed in to. For a short time the cache holds the hash of each
//! ID that was replaced. It grants nothing: whoever comes with such an ID is a guest, whose answer sets no cookie.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use laravel::context::Context;
use laravel::{cache, task};
use sha2::{Digest, Sha256};

/// How long a request may take to arrive with the ID before.
const REMEMBERED: Duration = Duration::from_mins(1);

/// How long a request waits for the cache at most.
const PATIENCE: Duration = Duration::from_secs(1);

/// Remembers that the session `id` gets a new ID or ends, at the request of its own browser.
pub(crate) async fn remember(id: &str) {
    if let Err(error) = within_patience(cache::put(&key(id), true, REMEMBERED)).await {
        laravel::report(error);
    }
}

/// Whether the session `id` has just got a new ID. Without the cache nobody knows, and the request goes on as if not.
pub(crate) async fn is_replaced(id: &str) -> bool {
    within_patience(cache::has(&key(id))).await.unwrap_or_else(|error| {
        laravel::report(error);
        false
    })
}

async fn within_patience<T>(answer: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    task::timeout(PATIENCE, answer).await?
}

/// Names the ID by its hash, since the ID itself would open a session.
fn key(id: &str) -> String {
    let mut key = "laravel_rust_session:replaced:".to_owned();
    for byte in Sha256::digest(id) {
        // Writing to a string can't fail...
        let _ = write!(key, "{byte:02x}");
    }

    key
}

/// Whether the running request came with a replaced ID and has started nothing of its own since.
#[derive(Debug, Clone, Default)]
pub(crate) struct CameLate(Arc<AtomicBool>);

impl CameLate {
    /// The running request's, or `None` outside of a request.
    pub(crate) async fn in_this_request() -> Option<Self> {
        Context::current()?;

        Some(laravel::once(|| std::future::ready(Self::default())).await)
    }

    pub(crate) fn set(&self, came_late: bool) {
        self.0.store(came_late, Ordering::Relaxed);
    }

    pub(crate) fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}
