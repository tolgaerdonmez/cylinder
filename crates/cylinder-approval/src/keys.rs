//! Public key strings, fingerprints and signature checks.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Verifier as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest as _, Sha256};

use crate::Refusal;

const P256: &str = "p256:";
const ED25519: &str = "ed25519:";

/// base64url without padding.
#[must_use]
pub fn b64_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Decodes base64url without padding; one text per byte string (no padding, no spare bits).
///
/// # Errors
/// [`Refusal::Malformed`] when `text` is anything else.
pub fn b64_decode(text: &str) -> Result<Vec<u8>, Refusal> {
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| Refusal::malformed("not base64url without padding"))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Whether `text` is exactly `len` lowercase hex characters.
pub(crate) fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether `text` is an id: `prefix` and 1 to 64 lowercase letters or digits. Ids travel in URL
/// paths and in newline-separated signed text, so nothing else is let in.
pub(crate) fn is_id(prefix: &str, text: &str) -> bool {
    text.strip_prefix(prefix).is_some_and(|rest| {
        (1..=64).contains(&rest.len())
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
    })
}

/// Whether `text` is one line that reads in the order it is written: no control characters, no
/// Unicode line separators and no bidirectional control characters, which could reorder what a
/// person reads next to it. Right-to-left letters are fine.
pub(crate) fn is_plain_line(text: &str) -> bool {
    !text.chars().any(|c| {
        c.is_control()
            || matches!(c,
                '\u{2028}' | '\u{2029}' | '\u{61c}' | '\u{200e}' | '\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
}

/// Whether nothing in `text` can be seen: only white space and zero-width characters.
pub(crate) fn is_blank(text: &str) -> bool {
    text.chars().all(|c| {
        c.is_whitespace()
            || c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}')
    })
}

/// A public key: `p256:<65-byte X9.63 point>` or `ed25519:<32 bytes>`, base64url.
#[derive(Clone, PartialEq, Eq)]
pub enum PublicKey {
    /// A device key.
    P256(p256::ecdsa::VerifyingKey),
    /// A box key or the owner key.
    Ed25519(ed25519_dalek::VerifyingKey),
}

impl PublicKey {
    /// Reads a key string.
    ///
    /// # Errors
    /// [`Refusal::Malformed`] for another prefix or length, a compressed point, a point that is
    /// not on the curve, or a weak ed25519 key.
    pub fn parse(text: &str) -> Result<Self, Refusal> {
        let bad = || Refusal::malformed("not a public key");
        if let Some(rest) = text.strip_prefix(P256) {
            let bytes = b64_decode(rest)?;
            if bytes.len() != 65 || bytes.first() != Some(&4) {
                return Err(bad());
            }
            p256::ecdsa::VerifyingKey::from_sec1_bytes(&bytes)
                .map(Self::P256)
                .map_err(|_| bad())
        } else if let Some(rest) = text.strip_prefix(ED25519) {
            let bytes: [u8; 32] = b64_decode(rest)?.try_into().map_err(|_| bad())?;
            let key = ed25519_dalek::VerifyingKey::from_bytes(&bytes).map_err(|_| bad())?;
            if key.is_weak() {
                return Err(bad());
            }
            Ok(Self::Ed25519(key))
        } else {
            Err(bad())
        }
    }

    /// The raw public key bytes: 65 for P-256 (X9.63), 32 for ed25519.
    #[must_use]
    pub fn raw(&self) -> Vec<u8> {
        match self {
            Self::P256(key) => key.to_encoded_point(false).as_bytes().to_vec(),
            Self::Ed25519(key) => key.as_bytes().to_vec(),
        }
    }

    /// Whether this is a P-256 key.
    #[must_use]
    pub fn is_p256(&self) -> bool {
        matches!(self, Self::P256(_))
    }

    /// Whether this is an ed25519 key.
    #[must_use]
    pub fn is_ed25519(&self) -> bool {
        matches!(self, Self::Ed25519(_))
    }

    /// The fingerprint as it is sent: the first 16 hex characters of SHA-256 over [`Self::raw`].
    #[must_use]
    pub fn fingerprint(&self) -> String {
        hex(&sha256(&self.raw())[..8])
    }

    /// Checks a raw 64-byte signature over `message`. For P-256 both forms of `s` count,
    /// because `CryptoKit` returns either.
    ///
    /// # Errors
    /// [`Refusal::Signature`] when it does not verify.
    pub fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), Refusal> {
        match self {
            Self::P256(key) => p256::ecdsa::Signature::from_slice(signature)
                .and_then(|sig| key.verify(message, &sig)),
            Self::Ed25519(key) => ed25519_dalek::Signature::from_slice(signature)
                .and_then(|sig| key.verify_strict(message, &sig)),
        }
        .map_err(|_| Refusal::Signature)
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let prefix = if self.is_p256() { P256 } else { ED25519 };
        write!(f, "{prefix}{}", b64_encode(&self.raw()))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for PublicKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PublicKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// `dv_` and the first 16 hex characters of SHA-256 over the auth key's bytes.
#[must_use]
pub fn device_id(auth_key: &PublicKey) -> String {
    format!("dv_{}", auth_key.fingerprint())
}

/// A fingerprint as it is shown to people: groups of four.
#[must_use]
pub fn group_fingerprint(fingerprint: &str) -> String {
    let chars: Vec<char> = fingerprint.chars().collect();
    let groups: Vec<String> = chars.chunks(4).map(|c| c.iter().collect()).collect();
    groups.join(" ")
}

/// Something that holds a private key. A box or the owner signs with its ed25519 key; software
/// P-256 keys are in `soft`.
pub trait Signer {
    /// The public half.
    fn public_key(&self) -> PublicKey;
    /// The raw 64-byte signature over `message`.
    fn sign(&self, message: &[u8]) -> [u8; 64];
}

impl Signer for ed25519_dalek::SigningKey {
    fn public_key(&self) -> PublicKey {
        PublicKey::Ed25519(self.verifying_key())
    }

    fn sign(&self, message: &[u8]) -> [u8; 64] {
        ed25519_dalek::Signer::sign(self, message).to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soft::{P256Key, ed25519_from_seed};

    #[test]
    fn key_strings_round_trip() {
        for key in [
            P256Key::from_bytes(&[7; 32]).unwrap().public_key(),
            ed25519_from_seed(&[7; 32]).public_key(),
        ] {
            assert_eq!(PublicKey::parse(&key.to_string()).unwrap(), key);
            assert_eq!(key.fingerprint().len(), 16);
        }
    }

    #[test]
    fn hostile_key_strings_are_refused() {
        let good = P256Key::from_bytes(&[7; 32]).unwrap().public_key();
        let mut off_curve = good.raw();
        off_curve[64] ^= 1;
        let mut compressed = good.raw()[..33].to_vec();
        compressed[0] = 2 + (good.raw()[64] & 1);
        let mut hybrid = good.raw();
        hybrid[0] = 6 + (good.raw()[64] & 1);
        for text in [
            String::new(),
            "p256:".into(),
            "é".into(),
            format!("{good}="),
            good.to_string().replace("p256:", "ed25519:"),
            good.to_string().replace("p256:", "P256:"),
            format!("p256:{}", b64_encode(&off_curve)),
            format!("p256:{}", b64_encode(&compressed)),
            format!("p256:{}", b64_encode(&hybrid)),
            format!("p256:{}", b64_encode(&[0])),
            // The identity point: every message verifies under it with a lax check.
            format!(
                "ed25519:{}",
                b64_encode(&{
                    let mut identity = [0; 32];
                    identity[0] = 1;
                    identity
                })
            ),
        ] {
            assert!(PublicKey::parse(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn hostile_signatures_do_not_panic_or_verify() {
        for key in [
            P256Key::from_bytes(&[7; 32]).unwrap().public_key(),
            ed25519_from_seed(&[7; 32]).public_key(),
        ] {
            for sig in [
                vec![],
                vec![0; 63],
                vec![0; 64],
                vec![0xff; 64],
                vec![1; 65],
            ] {
                assert_eq!(key.verify(b"m", &sig), Err(Refusal::Signature));
            }
        }
    }

    #[test]
    fn ids_and_lines() {
        assert!(is_id("ar_", "ar_5h2k"));
        for bad in ["ar_", "ar_A", "ar_a/b", "ar_a\n", "cm_a", ""] {
            assert!(!is_id("ar_", bad), "{bad:?}");
        }
        assert!(is_plain_line("schön, ok"));
        for bad in ["a\nb", "a\rb", "a\u{2028}b", "a\u{85}b", "\u{1b}[2J"] {
            assert!(!is_plain_line(bad));
        }
        assert!(is_plain_line("שלום عربي"));
        let bidi = ['\u{61c}', '\u{200e}', '\u{200f}'];
        for c in bidi
            .into_iter()
            .chain('\u{202a}'..='\u{202e}')
            .chain('\u{2066}'..='\u{2069}')
        {
            assert!(!is_plain_line(&format!("a{c}b")), "{c:?}");
        }
        assert!(is_blank("") && is_blank(" \u{a0}\u{200b}") && !is_blank(" . "));
        assert_eq!(group_fingerprint("9b1d44c07a2e51f3"), "9b1d 44c0 7a2e 51f3");
    }
}
