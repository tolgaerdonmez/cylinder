use cylinder_core::{Event, On, Runtime, mode};

struct Approve;
impl Event for Approve {
    const NAME: &'static str = "approve";
    type Args = u32;
    type Out = String;
    type Mode = mode::Serial;
}

fn main() {
    let rt = Runtime::new();
    // An emit listener registered on a serial event.
    rt.ctx().on_emit::<Approve, _>(On::default(), |_| Ok(()));
}
