use std::sync::Arc;

use cylinder_core::{Inject, Service};

trait Store: Send + Sync {}

impl Service for dyn Store {
    const NAME: &'static str = "store";
}

#[derive(Inject)]
struct Deps {
    #[inject(optional)]
    store: Arc<dyn Store>,
}

fn main() {}
