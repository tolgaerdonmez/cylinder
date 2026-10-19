// A `Secret` can be neither debug-printed nor displayed.
fn main() {
    let s = cylinder::redact::Secret::new("never-printed-value");
    println!("{s:?} {s}");
}
