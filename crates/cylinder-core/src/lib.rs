//! `cylinder-core`: a generic, Cordis-style plugin runtime with durable effects.
//!
//! - [`runtime`]: scopes (isolated, owned, intercepted), a typed service registry, plugins as
//!   fibers with dependency waiting, and diagnostics.
//! - [`effect`]: in-memory effects torn down in reverse order, one at a time.
//! - [`event`]: typed events whose dispatch mode is checked at compile time.
//! - [`config`]: TOML layers that never execute code, validated per plugin.
//! - [`store`], [`audit`], [`journal`]: SQLite state, an in-transaction hash-chained audit log,
//!   and the durable effect journal that lets a later process undo what an earlier one did.
//!
//! The crate knows nothing about the application built on it.

pub mod audit;
pub mod config;
pub mod effect;
pub mod error;
pub mod event;
pub mod journal;
pub mod path;
pub mod plugin;
pub mod runtime;
pub mod store;

pub use config::{Catalog, ConfigError, ConfigSet};
pub use cylinder_core_macros::Inject;
pub use effect::Disposer;
pub use error::{BoxError, Error, MissingService, Result};
pub use event::{Event, Next, On, mode};
pub use journal::{Compensation, EffectKind, FiberRecord, Intent, Journal, JournalOptions};
pub use path::{Name, Roots};
pub use plugin::{Inject, Plugin, PluginSpec, Requirement, Service, ServiceKey};
pub use runtime::{
    Ctx, Diagnostics, FiberHandle, FiberReport, FiberState, ProvideRequest, Runtime, ScopeHandle,
    ScopeReport, ServiceReport,
};
pub use store::{Cause, Store, Tx};
