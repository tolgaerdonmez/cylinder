//! The TOON port against vectors from the reference encoder, `@toon-format/toon` 2.3.1 (the
//! encoder `axi-sdk-js` uses).

use cylinder_axi::node::Node;
use cylinder_axi::toon::encode;

#[test]
fn toon_encoder_matches_reference_vectors() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/toon-vectors.json");
    let cases = Node::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let Node::List(cases) = cases else {
        panic!("{path}: not a list")
    };
    assert!(cases.len() >= 25, "{} cases", cases.len());
    let bad: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let value = case.get("value").cloned().unwrap_or(Node::Null);
            let want = case.str("toon").unwrap();
            let got = encode(&value);
            (got != want).then(|| format!("want {want:?}\n got {got:?}"))
        })
        .collect();
    assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
}
