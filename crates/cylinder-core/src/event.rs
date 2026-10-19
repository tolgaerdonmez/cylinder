//! Typed events whose dispatch mode is part of the type.
//!
//! An event declares exactly one mode through [`Event::Mode`]. Every dispatcher and listener
//! registration is bounded on that mode, so using an event in the wrong mode is a type error.
//!
//! | Mode | Listener | Dispatch |
//! |---|---|---|
//! | [`mode::Emit`] | sync, no result | every listener runs; errors are isolated and recorded |
//! | [`mode::Parallel`] | async, no result | concurrent; the first error is returned |
//! | [`mode::Serial`] | async, `Option<Out>` | in order; the first `Some` stops dispatch |
//! | [`mode::Bail`] | sync, `Option<Out>` | in order; the first `Some` stops dispatch |
//! | [`mode::Waterfall`] | async, gets `next` | around-middleware; not calling `next` short-circuits |

use std::any::{Any, TypeId};
use std::future::Future;
use std::sync::Arc;

use futures::future::{BoxFuture, join_all};

use crate::effect::Disposer;
use crate::error::{BoxError, Error, Result};
use crate::runtime::{Ctx, ListenerEntry};

/// Dispatch modes. Sealed: an event picks one of these five.
pub mod mode {
    mod sealed {
        pub trait Sealed {}
    }

    /// A dispatch mode.
    pub trait Mode: sealed::Sealed + 'static {}

    macro_rules! modes {
        ($($(#[$doc:meta])* $name:ident),*) => {$(
            $(#[$doc])*
            #[derive(Debug)]
            pub enum $name {}
            impl sealed::Sealed for $name {}
            impl Mode for $name {}
        )*};
    }

    modes!(
        /// Synchronous notification, no result, errors isolated.
        Emit,
        /// Awaited concurrently, no result.
        Parallel,
        /// Awaited in order, first result wins.
        Serial,
        /// Synchronous, in order, first result wins.
        Bail,
        /// Around-middleware with `next`.
        Waterfall
    );
}

/// A typed event.
pub trait Event: 'static {
    /// The event's name, for diagnostics.
    const NAME: &'static str;
    /// What listeners receive.
    type Args: Send + Sync + 'static;
    /// What `serial`, `bail` and `waterfall` return; `()` for the other modes.
    type Out: Send + 'static;
    /// The single dispatch mode of this event.
    type Mode: mode::Mode;
}

/// The rest of a waterfall chain. Calling it delegates; dropping it short-circuits.
pub type Next<E> = Box<
    dyn FnOnce(<E as Event>::Args) -> BoxFuture<'static, Result<<E as Event>::Out, BoxError>>
        + Send,
>;

/// Listener registration options.
#[derive(Debug, Clone, Copy, Default)]
pub struct On {
    /// Run before every listener registered so far.
    pub prepend: bool,
}

impl On {
    /// Register at the front of the list.
    #[must_use]
    pub fn first() -> Self {
        Self { prepend: true }
    }
}

type EmitFn<A> = dyn Fn(&A) -> Result<(), BoxError> + Send + Sync;
type ParallelFn<A> = dyn Fn(Arc<A>) -> BoxFuture<'static, Result<(), BoxError>> + Send + Sync;
type SerialFn<A, O> =
    dyn Fn(Arc<A>) -> BoxFuture<'static, Result<Option<O>, BoxError>> + Send + Sync;
type BailFn<A, O> = dyn Fn(&A) -> Result<Option<O>, BoxError> + Send + Sync;
type WaterfallFn<E> = dyn Fn(<E as Event>::Args, Next<E>) -> BoxFuture<'static, Result<<E as Event>::Out, BoxError>>
    + Send
    + Sync;

// Typed holders so entries can be stored as `dyn Any` and downcast at dispatch.
struct Holder<F: ?Sized>(Arc<F>);

impl Ctx {
    fn register<E: Event, F: ?Sized + Send + Sync + 'static>(&self, opts: On, f: Arc<F>) {
        let key = TypeId::of::<E>();
        let id = {
            let mut state = self.shared.lock();
            state.next_listener += 1;
            let id = state.next_listener;
            let entry = ListenerEntry {
                id,
                f: Arc::new(Holder(f)) as Arc<dyn Any + Send + Sync>,
            };
            let old = state
                .listeners
                .get(&key)
                .cloned()
                .unwrap_or_else(|| Arc::from([]));
            let mut list: Vec<ListenerEntry> = Vec::with_capacity(old.len() + 1);
            let copy = |e: &ListenerEntry| ListenerEntry {
                id: e.id,
                f: e.f.clone(),
            };
            if opts.prepend {
                list.push(entry);
                list.extend(old.iter().map(copy));
            } else {
                list.extend(old.iter().map(copy));
                list.push(entry);
            }
            state.listeners.insert(key, Arc::from(list));
            id
        };
        let shared = self.shared.clone();
        self.add_disposer(
            &format!("on {}", E::NAME),
            Disposer::sync(move || {
                let mut state = shared.lock();
                if let Some(old) = state.listeners.get(&key).cloned() {
                    let list: Vec<ListenerEntry> = old
                        .iter()
                        .filter(|e| e.id != id)
                        .map(|e| ListenerEntry {
                            id: e.id,
                            f: e.f.clone(),
                        })
                        .collect();
                    state.listeners.insert(key, Arc::from(list));
                }
                Ok(())
            }),
        );
    }

    fn snapshot<E: Event, F: ?Sized + Send + Sync + 'static>(&self) -> Vec<Arc<F>> {
        let list = self
            .shared
            .lock()
            .listeners
            .get(&TypeId::of::<E>())
            .cloned();
        list.into_iter()
            .flat_map(|l| l.iter().map(|e| e.f.clone()).collect::<Vec<_>>())
            .filter_map(|f| f.downcast_ref::<Holder<F>>().map(|h| h.0.clone()))
            .collect()
    }

    /// Listens to an emit event.
    pub fn on_emit<E, F>(&self, opts: On, f: F)
    where
        E: Event<Mode = mode::Emit>,
        F: Fn(&E::Args) -> Result<(), BoxError> + Send + Sync + 'static,
    {
        self.register::<E, EmitFn<E::Args>>(opts, Arc::new(f));
    }

    /// Listens to a parallel event.
    pub fn on_parallel<E, F, Fut>(&self, opts: On, f: F)
    where
        E: Event<Mode = mode::Parallel>,
        F: Fn(Arc<E::Args>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        let f: Arc<ParallelFn<E::Args>> = Arc::new(move |a| Box::pin(f(a)));
        self.register::<E, ParallelFn<E::Args>>(opts, f);
    }

    /// Listens to a serial event.
    pub fn on_serial<E, F, Fut>(&self, opts: On, f: F)
    where
        E: Event<Mode = mode::Serial>,
        F: Fn(Arc<E::Args>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Option<E::Out>, BoxError>> + Send + 'static,
    {
        let f: Arc<SerialFn<E::Args, E::Out>> = Arc::new(move |a| Box::pin(f(a)));
        self.register::<E, SerialFn<E::Args, E::Out>>(opts, f);
    }

    /// Listens to a bail event.
    pub fn on_bail<E, F>(&self, opts: On, f: F)
    where
        E: Event<Mode = mode::Bail>,
        F: Fn(&E::Args) -> Result<Option<E::Out>, BoxError> + Send + Sync + 'static,
    {
        self.register::<E, BailFn<E::Args, E::Out>>(opts, Arc::new(f));
    }

    /// Listens to a waterfall event as around-middleware.
    pub fn on_waterfall<E, F, Fut>(&self, opts: On, f: F)
    where
        E: Event<Mode = mode::Waterfall>,
        F: Fn(E::Args, Next<E>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<E::Out, BoxError>> + Send + 'static,
    {
        let f: Arc<WaterfallFn<E>> = Arc::new(move |a, n| Box::pin(f(a, n)));
        self.register::<E, WaterfallFn<E>>(opts, f);
    }

    /// Emits: every listener runs; a failing listener is recorded and does not stop the others.
    pub fn emit<E: Event<Mode = mode::Emit>>(&self, args: &E::Args) {
        for listener in self.snapshot::<E, EmitFn<E::Args>>() {
            if let Err(e) = listener(args) {
                self.shared
                    .lock()
                    .record_emit_failure(format!("{}: {e}", E::NAME));
            }
        }
    }

    /// Runs every listener concurrently and waits for all of them.
    ///
    /// # Errors
    ///
    /// The first listener error, after all listeners finished.
    pub async fn parallel<E: Event<Mode = mode::Parallel>>(&self, args: E::Args) -> Result<()> {
        let args = Arc::new(args);
        let listeners = self.snapshot::<E, ParallelFn<E::Args>>();
        let results = join_all(listeners.iter().map(|l| l(args.clone()))).await;
        results
            .into_iter()
            .find_map(Result::err)
            .map_or(Ok(()), |e| Err(listener_error::<E>(&e)))
    }

    /// Runs listeners in order until one returns `Some`.
    ///
    /// # Errors
    ///
    /// The first listener error; later listeners do not run.
    pub async fn serial<E: Event<Mode = mode::Serial>>(
        &self,
        args: E::Args,
    ) -> Result<Option<E::Out>> {
        let args = Arc::new(args);
        for listener in self.snapshot::<E, SerialFn<E::Args, E::Out>>() {
            match listener(args.clone()).await {
                Ok(Some(out)) => return Ok(Some(out)),
                Ok(None) => {}
                Err(e) => return Err(listener_error::<E>(&e)),
            }
        }
        Ok(None)
    }

    /// Runs listeners synchronously in order until one returns `Some`.
    ///
    /// # Errors
    ///
    /// The first listener error; later listeners do not run.
    pub fn bail<E: Event<Mode = mode::Bail>>(&self, args: &E::Args) -> Result<Option<E::Out>> {
        for listener in self.snapshot::<E, BailFn<E::Args, E::Out>>() {
            match listener(args) {
                Ok(Some(out)) => return Ok(Some(out)),
                Ok(None) => {}
                Err(e) => return Err(listener_error::<E>(&e)),
            }
        }
        Ok(None)
    }

    /// Runs the waterfall: the first listener gets `args` and a `next` leading to the second, and
    /// so on; the last `next` calls `inner`.
    ///
    /// # Errors
    ///
    /// The error of whichever listener or `inner` failed.
    pub async fn waterfall<E, F, Fut>(&self, args: E::Args, inner: F) -> Result<E::Out>
    where
        E: Event<Mode = mode::Waterfall>,
        F: FnOnce(E::Args) -> Fut + Send + 'static,
        Fut: Future<Output = Result<E::Out, BoxError>> + Send + 'static,
    {
        let listeners: Arc<[Arc<WaterfallFn<E>>]> = Arc::from(self.snapshot::<E, WaterfallFn<E>>());
        let inner: Next<E> = Box::new(move |a| Box::pin(inner(a)));
        chain::<E>(listeners, 0, inner)(args)
            .await
            .map_err(|e| listener_error::<E>(&e))
    }
}

fn chain<E: Event>(listeners: Arc<[Arc<WaterfallFn<E>>]>, index: usize, inner: Next<E>) -> Next<E> {
    if index >= listeners.len() {
        return inner;
    }
    let listener = listeners[index].clone();
    Box::new(move |args| {
        let next = chain::<E>(listeners, index + 1, inner);
        listener(args, next)
    })
}

fn listener_error<E: Event>(e: &BoxError) -> Error {
    Error::Listener {
        event: E::NAME,
        message: e.to_string(),
    }
}
