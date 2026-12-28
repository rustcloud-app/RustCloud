//! Cooperative request cancellation.

use std::sync::Arc;

use tokio::sync::watch;

/// Cloneable cancellation token for aborting in-flight API requests.
///
/// Dropping the request future (through `select!` inside the client) cancels
/// the underlying HTTP request as well.
#[derive(Debug, Clone)]
pub struct CancellationToken {
    tx: Arc<watch::Sender<bool>>,
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancellationToken {
    /// Creates a fresh, not-yet-cancelled token.
    pub fn new() -> Self {
        let (tx, _) = watch::channel(false);
        Self { tx: Arc::new(tx) }
    }

    /// Cancels the token and wakes all waiters. Idempotent.
    pub fn cancel(&self) {
        self.tx.send_replace(true);
    }

    /// Returns `true` after [`Self::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Resolves once the token has been cancelled.
    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        let mut rx = self.tx.subscribe();
        // The watch channel stays alive as long as `self` is alive, so an
        // error simply means the token was dropped (treat as cancelled).
        let _ = rx.wait_for(|cancelled| *cancelled).await;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn cancel_before_wait_resolves_immediately() {
        let token = CancellationToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
        tokio::time::timeout(Duration::from_millis(50), token.cancelled())
            .await
            .expect("pre-cancelled token must resolve immediately");
    }

    #[tokio::test]
    async fn cancel_wakes_pending_waiters() {
        let token = CancellationToken::new();
        let waiter = token.clone();
        let task = tokio::spawn(async move {
            waiter.cancelled().await;
            waiter.is_cancelled()
        });
        tokio::task::yield_now().await;
        token.cancel();
        let cancelled = tokio::time::timeout(Duration::from_millis(200), task)
            .await
            .expect("cancellation must wake the waiter")
            .expect("task must not panic");
        assert!(cancelled);
    }
}
