//! In-memory reversible effects.

use std::future::Future;

use futures::future::BoxFuture;

use crate::error::BoxError;

/// Undoes one effect. Runs at most once, when the owning fiber unloads or is disposed.
///
/// Disposers own everything they need (`Arc` clones), never a borrow of the context.
pub struct Disposer(Box<dyn FnOnce() -> BoxFuture<'static, Result<(), BoxError>> + Send>);

impl Disposer {
    /// A disposer running an async function.
    pub fn new<F, Fut>(f: F) -> Self
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        Self(Box::new(move || Box::pin(f())))
    }

    /// A disposer running a synchronous function.
    pub fn sync<F>(f: F) -> Self
    where
        F: FnOnce() -> Result<(), BoxError> + Send + 'static,
    {
        Self(Box::new(move || Box::pin(async move { f() })))
    }

    pub(crate) fn run(self) -> BoxFuture<'static, Result<(), BoxError>> {
        (self.0)()
    }
}

impl std::fmt::Debug for Disposer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Disposer")
    }
}
