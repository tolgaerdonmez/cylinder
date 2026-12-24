//! Why a signed object does not count.

/// Why a signed object was refused. [`Refusal::code`] is the stable name used in audit records
/// and in the test vectors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The body is not the object it should be: bad base64url or JSON, a missing, unknown or
    /// repeated field, or a value outside its limits.
    #[error("malformed: {0}")]
    Malformed(String),
    /// An unknown version, request kind or command: a newer program made it.
    #[error("not supported by this version: {0}")]
    Unsupported(String),
    /// The signature does not verify over these bytes for this kind of object.
    #[error("the signature does not verify")]
    Signature,
    /// No device on the roster holds the signing key, or the body names another device.
    #[error("signed by a key that is not this device's on the roster")]
    Device,
    /// `approve` was signed with the auth key, which needs no presence.
    #[error("approve must be signed with the decide key")]
    Presence,
    /// The device may not decide this tier.
    #[error("this device may not decide this tier")]
    Tier,
    /// The object names another box, or the signing box is not on the roster.
    #[error("made for or by another box")]
    Box,
    /// The decision names another request.
    #[error("the decision names another request")]
    Request,
    /// The decision is for other bytes than the stored request.
    #[error("the decision is for other bytes than this request")]
    Digest,
    /// The request is no longer pending.
    #[error("the request was already decided")]
    Decided,
    /// The request or command ran out of time.
    #[error("expired")]
    Expired,
    /// A time in the body is outside what the contract allows.
    #[error("a time in the body is out of bounds")]
    Time,
    /// The constraints are not a narrowing the request allows.
    #[error("the constraints do not narrow this request")]
    Constraints,
    /// Only a denial can be held longer.
    #[error("only a denial can be held longer")]
    Hold,
    /// This command was handled before.
    #[error("this command was handled before")]
    Replayed,
    /// The roster is not signed by the trusted owner key.
    #[error("the roster is not signed by the trusted owner key")]
    Owner,
    /// The roster is not newer than the one already held.
    #[error("roster version {offered} is not newer than {held}")]
    Stale {
        /// The version already held.
        held: u64,
        /// The version that was offered.
        offered: u64,
    },
}

impl Refusal {
    /// The stable reason name.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Malformed(_) => "malformed",
            Self::Unsupported(_) => "unsupported_version",
            Self::Signature => "signature",
            Self::Device => "device",
            Self::Presence => "presence",
            Self::Tier => "tier",
            Self::Box => "box",
            Self::Request => "request",
            Self::Digest => "digest",
            Self::Decided => "decided",
            Self::Expired => "expired",
            Self::Time => "time",
            Self::Constraints => "constraints",
            Self::Hold => "hold",
            Self::Replayed => "replayed",
            Self::Owner => "owner",
            Self::Stale { .. } => "stale",
        }
    }

    pub(crate) fn malformed(why: impl Into<String>) -> Self {
        Self::Malformed(why.into())
    }
}
