//! Progress reporting shared by long-running operations.
//!
//! Library code never writes to the terminal. Instead, operations accept a
//! [`Reporter`] and send it typed events, which each frontend renders its own way.

use std::fmt;
use std::sync::Arc;

/// A cloneable callback that receives progress events of type `E`.
///
/// Calls happen synchronously on the reporting task, so callbacks must be cheap
/// and non-blocking (for example, sending on an unbounded channel).
pub struct Reporter<E>(Arc<dyn Fn(E) + Send + Sync>);

impl<E> Reporter<E> {
    /// Creates a reporter from a callback.
    pub fn new(callback: impl Fn(E) + Send + Sync + 'static) -> Self {
        Self(Arc::new(callback))
    }

    /// Delivers one event.
    pub fn report(&self, event: E) {
        (self.0)(event);
    }
}

impl<E> Clone for Reporter<E> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<E> fmt::Debug for Reporter<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Reporter")
    }
}

impl<E: Send + 'static> From<tokio::sync::mpsc::UnboundedSender<E>> for Reporter<E> {
    /// Forwards events to a channel, ignoring sends after the receiver is dropped.
    fn from(sender: tokio::sync::mpsc::UnboundedSender<E>) -> Self {
        Self::new(move |event| {
            let _ = sender.send(event);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_reporter_delivers_and_tolerates_closed_receiver() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let reporter = Reporter::from(tx);
        reporter.report(1);
        reporter.clone().report(2);
        assert_eq!(rx.try_recv().ok(), Some(1));
        assert_eq!(rx.try_recv().ok(), Some(2));
        drop(rx);
        reporter.report(3);
    }
}
