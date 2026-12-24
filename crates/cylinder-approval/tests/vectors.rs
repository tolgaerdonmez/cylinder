//! Checks the files in `vectors/v1` as any other implementation would: from the files alone.

use std::collections::BTreeSet;
use std::path::Path;

use cylinder_approval::hubauth::{self, Call, CallAuth, CallRefusal, NonceRule};
use cylinder_approval::pairing::{Claim, ClaimRefusal, Offer, Secret, words_input};
use cylinder_approval::{
    CommandContext, Decision, DecisionContext, PublicKey, Refusal, Request, Roster, Signed,
    Verified, accept_roster, b64_decode, check_box_pairing, check_command, check_decision,
    check_decision_command, digest, verify_request,
};
use serde_json::Value;

fn load(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("vectors/v1")
        .join(name);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn cases(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn signed(value: &Value) -> Signed {
    serde_json::from_value(value.clone()).unwrap()
}

/// Checks one signed object of the kind `object` in the file's context, with the values the
/// case replaces.
fn check(object: &str, file: &Value, case: &Value) -> Result<(), Refusal> {
    let context = |name: &str| {
        case.get("context")
            .and_then(|c| c.get(name))
            .unwrap_or(&file["context"][name])
    };
    let owner_key = PublicKey::parse(text(context("owner_key"))).unwrap();
    let object_signed = signed(&case["signed"]);
    if object == "roster" {
        let held = context("held_roster_version").as_u64();
        return accept_roster(&object_signed, &owner_key, held).map(|_| ());
    }
    let roster: Verified<Roster> =
        accept_roster(&signed(context("roster")), &owner_key, None).unwrap();
    let box_name = text(context("box"));
    let now = context("now").as_i64().unwrap();
    match object {
        "request" => verify_request(&object_signed, &roster).map(|_| ()),
        "decision" => {
            let request: Verified<Request> =
                verify_request(&signed(context("request")), &roster).unwrap();
            let context = DecisionContext {
                box_name,
                roster: &roster,
                request: &request,
                pending: context("pending").as_bool().unwrap(),
                now,
            };
            check_decision(&object_signed, &context).map(|_| ())
        }
        "command" => {
            let handled = context("handled").as_bool().unwrap();
            let command_context = CommandContext {
                box_name,
                roster: &roster,
                now,
            };
            let accepted = check_command(&object_signed, &command_context, |_| handled)?;
            if !accepted.command.command.is_about_a_decision() {
                return Ok(());
            }
            let request: Verified<Request> =
                verify_request(&signed(context("request")), &roster).unwrap();
            let held = signed(context("decision"));
            let key = PublicKey::parse(&held.key).unwrap();
            let held: Verified<Decision> = held.open(&key).unwrap();
            check_decision_command(&accepted, &roster, &request, Some(&held))
        }
        "box_pairing" => {
            let path_id = text(context("pairing"));
            check_box_pairing(&object_signed, &roster, path_id, now).map(|_| ())
        }
        other => panic!("unknown object {other}"),
    }
}

fn check_call(case: &Value, key: &PublicKey) -> Result<NonceRule, CallRefusal> {
    let call = Call {
        method: text(&case["method"]),
        target: text(&case["target"]),
        body: text(&case["body"]).as_bytes(),
    };
    let auth = CallAuth::from_headers(|name| case["headers"].get(name).and_then(Value::as_str))?;
    if let Some(expected) = case.get("refusal").is_none().then(|| &case["signed_bytes"]) {
        let made = hubauth::signing_bytes(&call, auth.time, &auth.nonce, auth.valid_until);
        assert_eq!(made, text(expected).as_bytes());
    }
    auth.check(&call, key, case["now"].as_i64().unwrap())
}

#[test]
fn positive_cases() {
    for (name, object) in [
        ("request-grant.json", "request"),
        ("request-grant-job.json", "request"),
        ("request-grant-partial.json", "request"),
        ("request-grant-plugin.json", "request"),
        ("decision-approve.json", "decision"),
        ("decision-approve-scope.json", "decision"),
        ("decision-approve-partial.json", "decision"),
        ("decision-deny.json", "decision"),
        ("command-grant-end.json", "command"),
        ("request-grant-hold.json", "by_case"),
        ("command-decision-undo.json", "command"),
        ("command-decision-hold.json", "command"),
        ("roster.json", "roster"),
        ("box-pairing.json", "box_pairing"),
    ] {
        let file = load(name);
        assert!(cases(&file["cases"]).len() > 1);
        for case in cases(&file["cases"]) {
            let label = format!("{name} {}", case["name"]);
            let object = case.get("object").map_or(object, text);
            check(object, &file, case).unwrap_or_else(|e| panic!("{label}: {e}"));
            let body = signed(&case["signed"]).body_bytes().unwrap();
            assert_eq!(body, text(&case["body"]).as_bytes(), "{label}");
            assert_eq!(digest(&body), text(&case["body_sha256"]), "{label}");
            let covered = [text(&case["domain"]).as_bytes(), b"\n", &body].concat();
            let expected = b64_decode(text(&case["signed_bytes_b64"])).unwrap();
            assert_eq!(covered, expected, "{label}");
            let key = &file["keys"][text(&case["signer"])];
            assert_eq!(key["public"], case["signed"]["key"], "{label}");
            let public = PublicKey::parse(text(&key["public"])).unwrap();
            assert_eq!(public.fingerprint(), text(&key["fingerprint"]), "{label}");
        }
    }
}

#[test]
fn both_forms_of_s_are_in_the_vectors() {
    let file = load("decision-approve.json");
    let high = |name: &str| {
        let mut found = cases(&file["cases"]).iter().filter(|c| c["name"] == name);
        let sig = b64_decode(&signed(&found.next().unwrap()["signed"]).sig).unwrap();
        cylinder_approval::soft::has_high_s(&sig.try_into().unwrap())
    };
    assert!(high("high_s"));
    assert!(!high("low_s"));
}

#[test]
fn pairing_cases() {
    let file = load("pairing.json");
    let expected = &file["offer"];
    let offer = Offer::parse(text(&expected["link"])).unwrap();
    assert_eq!(offer.link(), text(&expected["link"]));
    assert_eq!(offer.id, text(&expected["id"]));
    assert_eq!(offer.owner, text(&expected["owner"]));
    assert_eq!(offer.hub, text(&expected["hub"]));
    assert_eq!(Some(offer.expires_at), expected["expires_at"].as_i64());
    let secret = b64_decode(text(&expected["secret"])).unwrap();
    assert_eq!(offer.secret, Secret(secret.try_into().unwrap()));
    for case in cases(&file["cases"]) {
        let claim: Claim = serde_json::from_value(case["claim"].clone()).unwrap();
        claim.check(&offer.id, &offer.secret, false).unwrap();
        claim.check_signatures(&offer.id).unwrap();
        assert_eq!(
            claim.bytes(&offer.id),
            text(&case["claim_bytes"]).as_bytes()
        );
        assert_eq!(claim.device_id(), text(&case["device_id"]));
        assert_eq!(
            words_input(&claim.auth_key, &claim.decide_key, claim.kem_key.as_ref()),
            text(&case["words_input"])
        );
        assert_eq!(serde_json::json!(claim.words()), case["words"]);
    }
}

#[test]
fn api_auth_cases() {
    let file = load("api-auth.json");
    let key = PublicKey::parse(text(&file["keys"]["phone_auth"]["public"])).unwrap();
    for case in cases(&file["cases"]) {
        let rule = check_call(case, &key).unwrap();
        assert_eq!(rule.repeatable, case["name"] == "summary_valid_until");
    }
}

#[test]
fn negative_cases() {
    let file = load("negative.json");
    let mut reasons = BTreeSet::new();
    for case in cases(&file["cases"]) {
        let object = text(&case["object"]);
        let label = format!("{object} {}", case["name"]);
        let refusal = check(object, &file, case).expect_err(&label);
        assert_eq!(refusal.code(), text(&case["refusal"]), "{label}: {refusal}");
        reasons.insert(refusal.code());
    }
    let every = [
        "box",
        "constraints",
        "decided",
        "device",
        "digest",
        "expired",
        "malformed",
        "owner",
        "presence",
        "replayed",
        "request",
        "signature",
        "stale",
        "tier",
        "time",
        "unsupported_version",
    ];
    assert_eq!(reasons, BTreeSet::from(every), "a reason has no vector");

    let key = PublicKey::parse(text(&file["keys"]["phone_auth"]["public"])).unwrap();
    for case in cases(&file["calls"]) {
        let refusal = check_call(case, &key).unwrap_err();
        assert_eq!(refusal.code(), text(&case["refusal"]), "{}", case["name"]);
    }

    let offer = Offer::parse(text(&file["claims"]["link"])).unwrap();
    for case in cases(&file["claims"]["cases"]) {
        let claim: Claim = serde_json::from_value(case["claim"].clone()).unwrap();
        let refusal: ClaimRefusal = claim.check(&offer.id, &offer.secret, false).unwrap_err();
        assert_eq!(refusal.code(), text(&case["refusal"]), "{}", case["name"]);
    }
}
