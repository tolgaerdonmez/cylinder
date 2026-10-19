//! Service keys, plugins and dependency injection.

use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;

use futures::future::BoxFuture;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;

use crate::error::BoxError;
use crate::runtime::Ctx;

/// A typed name for a service. `T` is usually a trait object such as `dyn Store`.
pub struct ServiceKey<T: ?Sized + 'static> {
    /// The registry name.
    pub name: &'static str,
    _t: PhantomData<fn() -> Arc<T>>,
}

impl<T: ?Sized + 'static> ServiceKey<T> {
    /// A key for the service named `name`.
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            _t: PhantomData,
        }
    }
}

impl<T: ?Sized + 'static> Clone for ServiceKey<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: ?Sized + 'static> Copy for ServiceKey<T> {}

impl<T: ?Sized + 'static> std::fmt::Debug for ServiceKey<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ServiceKey({})", self.name)
    }
}

/// A service type with a default registry name, so `Arc<dyn Trait>` fields can be injected by type.
///
/// Implement it on the trait object: `impl Service for dyn Store { const NAME: &str = "store"; }`.
pub trait Service: Send + Sync + 'static {
    /// The default registry name.
    const NAME: &'static str;

    /// The key under the default name.
    #[must_use]
    fn key() -> ServiceKey<Self> {
        ServiceKey::new(Self::NAME)
    }
}

/// Declares a service type's registry name and a `Ctx` accessor for it.
///
/// `service!(pub dyn Greeter => "greeter", GreeterExt::greeter)` implements [`Service`] for
/// `dyn Greeter` with the name `greeter` and generates `pub trait GreeterExt` with
/// `fn greeter(&self) -> Option<Arc<dyn Greeter>>`, implemented for [`Ctx`]: bring the trait into
/// scope and call `ctx.greeter()`.
#[macro_export]
macro_rules! service {
    ($vis:vis $ty:ty => $name:literal, $ext:ident :: $method:ident) => {
        impl $crate::Service for $ty {
            const NAME: &'static str = $name;
        }

        #[doc = concat!("Access to the `", $name, "` service.")]
        $vis trait $ext {
            #[doc = concat!("The `", $name, "` service visible from this context, if provided.")]
            fn $method(&self) -> ::std::option::Option<::std::sync::Arc<$ty>>;
        }

        impl $ext for $crate::Ctx {
            fn $method(&self) -> ::std::option::Option<::std::sync::Arc<$ty>> {
                self.service::<$ty>()
            }
        }
    };
}

/// One dependency of a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    /// The service name.
    pub name: &'static str,
    /// Whether the plugin can start without it.
    pub optional: bool,
}

/// A plugin's dependency list, resolved before `apply`. Usually derived with `#[derive(Inject)]`.
pub trait Inject: Sized + Send + 'static {
    /// The services this set needs.
    fn requirements() -> Vec<Requirement>;
    /// Resolves every service; `None` when a required one is missing.
    fn resolve(ctx: &Ctx) -> Option<Self>;
}

impl Inject for () {
    fn requirements() -> Vec<Requirement> {
        Vec::new()
    }
    fn resolve(_ctx: &Ctx) -> Option<Self> {
        Some(())
    }
}

/// A typed plugin. Loading it with [`Ctx::plugin`] creates a fiber that starts once `Deps` resolve.
pub trait Plugin: Send + Sync + 'static {
    /// The plugin's name, used in config (`[plugins.<NAME>]`), diagnostics and audit.
    const NAME: &'static str;
    /// The plugin's configuration, validated before it starts.
    type Config: DeserializeOwned + JsonSchema + Clone + Send + Sync + 'static;
    /// The services the plugin injects.
    type Deps: Inject;

    /// The services this plugin provides, used for diagnostics and cycle detection.
    #[must_use]
    fn provides() -> &'static [&'static str] {
        &[]
    }

    /// Starts the plugin. Everything it registers through `ctx` is undone when it unloads.
    fn apply(
        ctx: Ctx,
        config: Self::Config,
        deps: Self::Deps,
    ) -> impl Future<Output = Result<(), BoxError>> + Send;
}

pub(crate) type StartFn =
    Arc<dyn Fn(Ctx) -> BoxFuture<'static, Result<(), BoxError>> + Send + Sync>;

/// A type-erased plugin: name, dependencies, declared services and a start function.
#[derive(Clone)]
pub struct PluginSpec {
    pub(crate) name: String,
    pub(crate) requirements: Vec<Requirement>,
    pub(crate) provides: Vec<String>,
    pub(crate) start: StartFn,
}

impl PluginSpec {
    /// A plugin named `name` whose start function is `start`.
    pub fn new<F, Fut>(name: impl Into<String>, start: F) -> Self
    where
        F: Fn(Ctx) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        Self {
            name: name.into(),
            requirements: Vec::new(),
            provides: Vec::new(),
            start: Arc::new(move |ctx| Box::pin(start(ctx))),
        }
    }

    /// The spec of a typed plugin with its config.
    pub fn of<P: Plugin>(config: P::Config) -> Self {
        Self {
            name: P::NAME.to_owned(),
            requirements: P::Deps::requirements(),
            provides: P::provides().iter().map(|s| (*s).to_owned()).collect(),
            start: Arc::new(move |ctx: Ctx| {
                let config = config.clone();
                Box::pin(async move {
                    let deps = P::Deps::resolve(&ctx)
                        .ok_or_else(|| format!("plugin `{}`: dependencies vanished", P::NAME))?;
                    P::apply(ctx, config, deps).await
                })
            }),
        }
    }

    /// Adds a required service.
    #[must_use]
    pub fn requires(mut self, name: &'static str) -> Self {
        self.requirements.push(Requirement {
            name,
            optional: false,
        });
        self
    }

    /// Declares a provided service.
    #[must_use]
    pub fn provides(mut self, name: impl Into<String>) -> Self {
        self.provides.push(name.into());
        self
    }

    /// The plugin's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl std::fmt::Debug for PluginSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginSpec")
            .field("name", &self.name)
            .field("requirements", &self.requirements)
            .field("provides", &self.provides)
            .finish_non_exhaustive()
    }
}
