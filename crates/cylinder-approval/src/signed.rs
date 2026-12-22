//! The wire form of a signed object and the one place that builds signed bytes.

use std::ops::Deref;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::{PublicKey, Signer, b64_decode, b64_encode, hex, sha256};
use crate::{Refusal, strict};

/// What a signature is for. The domain is part of the signed bytes, so a signature made for one
/// kind of object never counts for another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    /// A request, signed by a box.
    Request,
    /// A decision, signed by a device or the owner key.
    Decision,
    /// A command, signed by a device.
    Command,
    /// The roster, signed by the owner key.
    Roster,
    /// A pairing claim, signed by both keys of a new device.
    Pair,
    /// An API call, signed by a device's auth key.
    HubAuth,
    /// A box's sync call.
    BoxSync,
    /// A box's pairing call.
    BoxPairing,
    /// Reserved: a box-signed summary.
    Summary,
}

impl Domain {
    /// The domain text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "cylinder-approval-request/1",
            Self::Decision => "cylinder-approval-decision/1",
            Self::Command => "cylinder-approval-command/1",
            Self::Roster => "cylinder-roster/1",
            Self::Pair => "cylinder-pair/1",
            Self::HubAuth => "cylinder-hub-auth/1",
            Self::BoxSync => "cylinder-hub-box-sync/1",
            Self::BoxPairing => "cylinder-hub-box-pairing/1",
            Self::Summary => "cylinder-approval-summary/1",
        }
    }

    /// The bytes a signature covers: `UTF8(domain) || 0x0A || body`. Every signature in this
    /// crate is made and checked over the result of this function.
    #[must_use]
    pub fn signing_bytes(self, body: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.as_str().len() + 1 + body.len());
        bytes.extend_from_slice(self.as_str().as_bytes());
        bytes.push(b'\n');
        bytes.extend_from_slice(body);
        bytes
    }
}

/// `sha256:` and the lowercase hex SHA-256 of the exact body bytes, without the domain.
#[must_use]
pub fn digest(body: &[u8]) -> String {
    format!("sha256:{}", hex(&sha256(body)))
}

/// A body that is signed as a whole.
pub trait Body: Serialize + DeserializeOwned {
    /// The domain of its signature.
    const DOMAIN: Domain;
    /// Whether every string and field name in the body, unknown ones included, must be free of
    /// control, line-separator and direction characters. A person reads such a body.
    const PLAIN_TEXT: bool;

    /// Refuses a kind this version does not know, before the fields are read.
    ///
    /// # Errors
    /// [`Refusal::Unsupported`] for an unknown kind.
    fn known(_raw: &Value) -> Result<(), Refusal> {
        Ok(())
    }

    /// Checks the limits the types cannot express.
    ///
    /// # Errors
    /// The refusal of the first limit that does not hold.
    fn validate(&self) -> Result<(), Refusal>;

    /// Reads a body from its exact bytes. This checks no signature: use [`Signed::open`] for
    /// anything that came from outside.
    ///
    /// # Errors
    /// [`Refusal::Malformed`] or [`Refusal::Unsupported`], or what [`Self::validate`] returns.
    fn parse(bytes: &[u8]) -> Result<Self, Refusal> {
        let body: Self = strict::from_slice(bytes, Self::PLAIN_TEXT, Self::known)?;
        body.validate()?;
        Ok(body)
    }
}

/// A signed object on the wire. Nothing in it is trusted until [`Signed::open`] succeeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signed {
    /// The exact body bytes, base64url.
    pub body_b64: String,
    /// The raw 64-byte signature, base64url.
    pub sig: String,
    /// The public key string of the signer, as claimed.
    pub key: String,
}

impl Signed {
    /// Serializes `body` once, signs those bytes and checks that they read back.
    ///
    /// # Errors
    /// The refusal a receiver would give the body, so that nothing invalid is ever signed.
    pub fn seal<T: Body>(body: &T, key: &dyn Signer) -> Result<Verified<T>, Refusal> {
        let bytes = serde_json::to_vec(body).map_err(|e| Refusal::Malformed(e.to_string()))?;
        T::parse(&bytes)?;
        let public_key = key.public_key();
        let signed = Self {
            body_b64: b64_encode(&bytes),
            sig: b64_encode(&key.sign(&T::DOMAIN.signing_bytes(&bytes))),
            key: public_key.to_string(),
        };
        signed.open(&public_key)
    }

    /// The body bytes, unverified: for display and storage, never for a check.
    ///
    /// # Errors
    /// [`Refusal::Malformed`] when `body_b64` is not base64url.
    pub fn body_bytes(&self) -> Result<Vec<u8>, Refusal> {
        b64_decode(&self.body_b64)
    }

    /// Checks the signature under `key`, which the caller took from something it trusts, and
    /// only then reads the body.
    ///
    /// # Errors
    /// [`Refusal::Signature`] when it does not verify, else what [`Body::parse`] returns.
    pub fn open<T: Body>(&self, key: &PublicKey) -> Result<Verified<T>, Refusal> {
        if self.key != key.to_string() {
            return Err(Refusal::Signature);
        }
        let bytes = self.body_bytes()?;
        let sig = b64_decode(&self.sig).map_err(|_| Refusal::Signature)?;
        key.verify(&T::DOMAIN.signing_bytes(&bytes), &sig)?;
        Ok(Verified {
            body: T::parse(&bytes)?,
            bytes,
            signed: self.clone(),
        })
    }
}

/// A body whose signature was checked over exactly the bytes it was read from. Only
/// [`Signed::open`] and [`Signed::seal`] make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified<T> {
    body: T,
    bytes: Vec<u8>,
    signed: Signed,
}

impl<T> Verified<T> {
    /// The signed bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The digest of the signed bytes.
    #[must_use]
    pub fn digest(&self) -> String {
        digest(&self.bytes)
    }

    /// The object as it travels, to store or pass on.
    #[must_use]
    pub fn signed(&self) -> &Signed {
        &self.signed
    }

    /// The body alone.
    #[must_use]
    pub fn into_body(self) -> T {
        self.body
    }
}

impl<T> Deref for Verified<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.body
    }
}
