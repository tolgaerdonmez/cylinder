use cylinder_core::{Event, mode};

struct Both;
impl Event for Both {
    const NAME: &'static str = "both";
    type Args = ();
    type Out = ();
    type Mode = mode::Emit;
}
// A second mode for the same event.
impl Event for Both {
    const NAME: &'static str = "both";
    type Args = ();
    type Out = ();
    type Mode = mode::Bail;
}

fn main() {}
