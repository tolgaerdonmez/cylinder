//! Requests the owner signs for a box (B-1, B-3, H-2, H-5, H-6).
//!
//! The owner's machine reaches a box's `cy-priv` over SSH and sends `{"op": "signed", "body",
//! "signature"}`: `body` is the hex of the exact body JSON bytes and `signature` the ed25519
//! signature over those bytes with the owner signing key (the key that also signs secret
//! manifests). The box verifies it against its configured owner key, refuses another box's name,
//! a time more than [`MAX_SKEW_MS`] away and a nonce it has already accepted.

use cylinder_approval::Signed;
use ed25519_dalek::{Signature, Signer as _, SigningKey, Verifier as _, VerifyingKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::request::{Op, scan};
use crate::fsutil;
use crate::output::{CyError, CyResult};
use crate::redact::Secret;
use crate::rootstore::{AppRecord, UserToken};

/// How far a signed request's time may be from the box's clock.
pub const MAX_SKEW_MS: i64 = 10 * crate::clock::MINUTE;

/// What a signed request carries.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    /// The box it is for.
    #[serde(rename = "box")]
    pub box_name: String,
    /// When the owner's machine made it (unix ms).
    pub issued_at: i64,
    /// 32 random hex characters, accepted once.
    pub nonce: String,
    /// What to do.
    pub action: Action,
}

/// The signed actions.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Action {
    /// Create the box identity if needed and store what is given.
    Receive(Box<Receive>),
    /// Replace the App key after GitHub accepts the new one.
    RotateKey(Box<RotateKey>),
    /// End every live grant on the box.
    Panic {
        /// Why (audited).
        reason: String,
    },
    /// Turn remote approvals on: create the box's approval key if needed and answer with its
    /// public half, and store the roster when one is given.
    Approvals {
        /// The owner-signed roster.
        #[serde(default)]
        roster: Option<Signed>,
    },
}

impl Action {
    /// The action's name.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Receive(_) => "receive",
            Self::RotateKey(_) => "rotate-key",
            Self::Panic { .. } => "panic",
            Self::Approvals { .. } => "approvals",
        }
    }
}

/// Root material for the box, all optional; nothing given only reports the box identity.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receive {
    /// The box's own GitHub App.
    #[serde(default)]
    pub app: Option<AppRecord>,
    /// The device-flow user token.
    #[serde(default)]
    pub user_token: Option<UserToken>,
    /// The argon2 hash of the owner's passphrase, for `strong` approvals on the box.
    #[serde(default)]
    pub passphrase_hash: Option<String>,
    /// Replace a different App already stored.
    #[serde(default)]
    pub replace: bool,
}

/// A new key for the box's App.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotateKey {
    /// The App it is for (must be the stored one).
    pub app_id: u64,
    /// The new private key, PEM.
    pub key_pem: Secret,
}

/// Signs `action` for `box_name` at `now_ms` into a `signed` request.
///
/// # Errors
///
/// The body cannot be serialized.
pub fn sign(key: &SigningKey, box_name: &str, now_ms: i64, action: Action) -> CyResult<Op> {
    let body = Body {
        box_name: box_name.to_owned(),
        issued_at: now_ms,
        nonce: fsutil::random_hex(16),
        action,
    };
    let bytes = Zeroizing::new(serde_json::to_vec(&body).map_err(CyError::internal)?);
    let signature = key.sign(&bytes);
    Ok(Op::Signed {
        body: fsutil::hex(&bytes),
        signature: fsutil::hex(&signature.to_bytes()),
    })
}

fn refused(message: impl Into<String>) -> CyError {
    CyError::new("priv.signature", message)
}

/// Verifies a signed request for `box_name` at `now_ms` and returns its body.
///
/// # Errors
///
/// `priv.signature` for a bad signature, another box, a stale or future time, or a malformed
/// body.
pub fn verify(
    key: &VerifyingKey,
    box_name: &str,
    now_ms: i64,
    body_hex: &str,
    signature_hex: &str,
) -> CyResult<Body> {
    let bytes = Zeroizing::new(
        fsutil::unhex(body_hex).ok_or_else(|| refused("the signed body is not hex"))?,
    );
    let signature = fsutil::unhex(signature_hex)
        .and_then(|s| <[u8; 64]>::try_from(s.as_slice()).ok())
        .map(|s| Signature::from_bytes(&s))
        .ok_or_else(|| refused("the signature is not 64 bytes of hex"))?;
    key.verify(&bytes, &signature)
        .map_err(|_| refused("the request is not signed by the owner key this box trusts"))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| refused(format!("the signed body is not JSON: {e}")))?;
    scan(&value, "body")?;
    let body: Body = serde_json::from_value(value)
        .map_err(|e| refused(format!("the signed body is malformed: {e}")))?;
    if body.box_name != box_name {
        return Err(refused(format!(
            "the request is for box `{}`, this is `{box_name}`",
            body.box_name
        )));
    }
    if (body.issued_at - now_ms).abs() > MAX_SKEW_MS {
        return Err(
            refused("the request's time is more than ten minutes from this box's clock")
                .hint("check both clocks and send it again"),
        );
    }
    let nonce_ok = body.nonce.len() == 32 && body.nonce.bytes().all(|b| b.is_ascii_hexdigit());
    if !nonce_ok {
        return Err(refused("the nonce is not 32 hex characters"));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn parts(op: &Op) -> (String, String) {
        match op {
            Op::Signed { body, signature } => (body.clone(), signature.clone()),
            _ => unreachable!(),
        }
    }

    #[test]
    fn signed_requests_verify_for_their_box_and_time() {
        let op = sign(
            &key(1),
            "devbox",
            1_000_000,
            Action::Panic { reason: "x".into() },
        )
        .unwrap();
        let (body, sig) = parts(&op);
        let pk = key(1).verifying_key();
        let ok = verify(&pk, "devbox", 1_000_000 + 60_000, &body, &sig).unwrap();
        assert_eq!(ok.action.name(), "panic");
        assert!(verify(&pk, "nas", 1_000_000, &body, &sig).is_err());
        assert!(verify(&pk, "devbox", 1_000_000 + MAX_SKEW_MS + 1, &body, &sig).is_err());
        assert!(verify(&key(2).verifying_key(), "devbox", 1_000_000, &body, &sig).is_err());
        let mut tampered = body.clone();
        tampered.replace_range(2..4, if &body[2..4] == "00" { "11" } else { "00" });
        assert!(verify(&pk, "devbox", 1_000_000, &tampered, &sig).is_err());
    }
}
