//! Software keys for tests and development tools (feature `soft`). A real device keeps its keys
//! in the Secure Enclave.

use p256::ecdsa::signature::Signer as _;

use crate::{PublicKey, Refusal, Signer};

/// A P-256 private key in memory.
#[derive(Clone)]
pub struct P256Key(p256::ecdsa::SigningKey);

impl P256Key {
    /// A new random key.
    ///
    /// # Errors
    /// When the system gives no random bytes.
    pub fn generate() -> Result<Self, getrandom::Error> {
        loop {
            // Almost every 32-byte string is a valid scalar.
            if let Ok(key) = Self::from_bytes(&random()?) {
                return Ok(key);
            }
        }
    }

    /// The key with this 32-byte big-endian scalar.
    ///
    /// # Errors
    /// [`Refusal::Malformed`] when the scalar is zero or not below the group order.
    pub fn from_bytes(scalar: &[u8; 32]) -> Result<Self, Refusal> {
        p256::ecdsa::SigningKey::from_slice(scalar)
            .map(Self)
            .map_err(|_| Refusal::Malformed("not a P-256 private key".to_owned()))
    }

    /// The 32-byte scalar.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0.to_bytes().into()
    }
}

impl Signer for P256Key {
    fn public_key(&self) -> PublicKey {
        PublicKey::P256(*self.0.verifying_key())
    }

    fn sign(&self, message: &[u8]) -> [u8; 64] {
        let signature: p256::ecdsa::Signature = self.0.sign(message);
        signature.to_bytes().into()
    }
}

/// The same signature with the other form of `s` (`n - s`), which is just as valid.
///
/// # Errors
/// [`Refusal::Signature`] when `signature` is not a pair of scalars.
#[expect(
    clippy::arithmetic_side_effects,
    reason = "the negative of a scalar is a scalar"
)]
pub fn other_s(signature: &[u8; 64]) -> Result<[u8; 64], Refusal> {
    let signature =
        p256::ecdsa::Signature::from_slice(signature).map_err(|_| Refusal::Signature)?;
    let (r, s) = signature.split_scalars();
    p256::ecdsa::Signature::from_scalars(r.to_bytes(), (-s).to_bytes())
        .map(|flipped| flipped.to_bytes().into())
        .map_err(|_| Refusal::Signature)
}

/// Whether `s` is in the upper half of the group order (not normalized).
#[must_use]
pub fn has_high_s(signature: &[u8; 64]) -> bool {
    p256::ecdsa::Signature::from_slice(signature).is_ok_and(|s| s.normalize_s().is_some())
}

/// The ed25519 key with this seed.
#[must_use]
pub fn ed25519_from_seed(seed: &[u8; 32]) -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(seed)
}

/// A new random ed25519 key.
///
/// # Errors
/// When the system gives no random bytes.
pub fn generate_ed25519() -> Result<ed25519_dalek::SigningKey, getrandom::Error> {
    Ok(ed25519_from_seed(&random()?))
}

fn random() -> Result<[u8; 32], getrandom::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(bytes)
}
