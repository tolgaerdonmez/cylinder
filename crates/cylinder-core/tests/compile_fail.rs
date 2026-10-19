//! plugin-runtime and service-macros: wrong event modes and misused `inject` attributes fail to
//! compile.

#[test]
fn wrong_event_modes_fail_to_compile() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/*.rs");
}
