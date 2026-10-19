//! plugin-runtime: using an event in the wrong mode fails to compile.

#[test]
fn wrong_event_modes_fail_to_compile() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/*.rs");
}
