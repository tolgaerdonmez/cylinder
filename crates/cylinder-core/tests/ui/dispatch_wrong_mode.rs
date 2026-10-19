use cylinder_core::{Event, Runtime, mode};

struct Decide;
impl Event for Decide {
    const NAME: &'static str = "decide";
    type Args = u32;
    type Out = u32;
    type Mode = mode::Waterfall;
}

fn main() {
    let rt = Runtime::new();
    // A waterfall event dispatched with the parallel dispatcher.
    let _ = rt.ctx().parallel::<Decide>(1);
}
