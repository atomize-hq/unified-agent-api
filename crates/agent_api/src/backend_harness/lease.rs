//! Who still wants a run. When nobody does any more, it is stopped.
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use futures_core::Stream;

/// Shared by everything a caller can use a run with: the events, the completion and every clone of the
/// cancel handle. The last one to go stops the run. For a run that has ended, that does nothing.
pub(super) struct Lease(Box<dyn Fn() + Send + Sync>);

impl Lease {
    pub(super) fn new(stop: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self(Box::new(stop)))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// A stream or future that keeps its run alive until it is dropped.
pub(super) struct Leased<T> {
    inner: T,
    _lease: Arc<Lease>,
}

impl<T> Leased<T> {
    pub(super) fn new(inner: T, lease: &Arc<Lease>) -> Self {
        Self {
            inner,
            _lease: Arc::clone(lease),
        }
    }
}

impl<T: Stream + Unpin> Stream for Leased<T> {
    type Item = T::Item;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T::Item>> {
        Pin::new(&mut self.inner).poll_next(cx)
    }
}

impl<T: Future + Unpin> Future for Leased<T> {
    type Output = T::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T::Output> {
        Pin::new(&mut self.inner).poll(cx)
    }
}
