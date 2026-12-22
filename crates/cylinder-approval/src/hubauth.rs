//! The signature of a device's API call (contract 5.1).

use crate::keys::sha256;
use crate::pairing::parse_millis;
use crate::{Domain, PublicKey, Refusal, SKEW_MS, Signer, b64_decode, b64_encode, keys};

/// The longest validity of a repeatable call after its `Cy-Time`: 60 minutes.
pub const MAX_VALIDITY_MS: i64 = 3_600_000;

/// Header names.
pub const DEVICE: &str = "Cy-Device";
/// Unix milliseconds.
pub const TIME: &str = "Cy-Time";
/// 16 random bytes.
pub const NONCE: &str = "Cy-Nonce";
/// Optional; honoured only for the summary call.
pub const VALID_UNTIL: &str = "Cy-Valid-Until";
/// The auth key's signature.
pub const SIGNATURE: &str = "Cy-Signature";

/// The parts of an HTTP call that are signed.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    /// The method, upper case.
    pub method: &'a str,
    /// The path with its query, exactly as sent.
    pub target: &'a str,
    /// The body bytes; empty when there is none.
    pub body: &'a [u8],
}

/// The auth headers of a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallAuth {
    /// The device's id.
    pub device: String,
    /// When the call was signed.
    pub time: i64,
    /// 16 random bytes, base64url.
    pub nonce: String,
    /// Until when a summary call may be repeated.
    pub valid_until: Option<i64>,
    /// The signature, base64url.
    pub signature: String,
}

/// Why a call was refused. [`CallRefusal::code`] is the error code of contract 5.2.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallRefusal {
    /// An auth header is missing.
    #[error("the {0} header is missing")]
    Missing(&'static str),
    /// A header or a part of the call is malformed.
    #[error("malformed: {0}")]
    Invalid(&'static str),
    /// The signature does not verify.
    #[error("the call's signature does not verify")]
    Signature,
    /// The call's time is too far from the hub's, or its validity ran out.
    #[error("the call's time is outside its window")]
    ClockSkew,
}

impl CallRefusal {
    /// The error code of contract 5.2.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Missing(_) => "unauthenticated",
            Self::Invalid(_) => "invalid",
            Self::Signature => "bad_signature",
            Self::ClockSkew => "clock_skew",
        }
    }
}

/// What the hub does with the nonce of a good call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NonceRule {
    /// Remember the nonce until this time (inclusive); later the call is refused anyway.
    pub keep_until: i64,
    /// Whether the same call may come again with this nonce until then.
    pub repeatable: bool,
}

/// The bytes the auth key signs.
#[must_use]
pub fn signing_bytes(call: &Call<'_>, time: i64, nonce: &str, valid_until: Option<i64>) -> Vec<u8> {
    let valid_until = valid_until.map(|t| t.to_string()).unwrap_or_default();
    let text = [
        call.method,
        call.target,
        &time.to_string(),
        nonce,
        &valid_until,
        &keys::hex(&sha256(call.body)),
    ]
    .join("\n");
    Domain::HubAuth.signing_bytes(text.as_bytes())
}

impl CallAuth {
    /// Signs a call with a device's auth key.
    #[must_use]
    pub fn sign(
        call: &Call<'_>,
        device: &str,
        auth_key: &dyn Signer,
        time: i64,
        nonce: [u8; 16],
        valid_until: Option<i64>,
    ) -> Self {
        let nonce = b64_encode(&nonce);
        let signature = auth_key.sign(&signing_bytes(call, time, &nonce, valid_until));
        Self {
            device: device.to_owned(),
            time,
            nonce,
            valid_until,
            signature: b64_encode(&signature),
        }
    }

    /// The headers to send.
    #[must_use]
    pub fn headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![
            (DEVICE, self.device.clone()),
            (TIME, self.time.to_string()),
            (NONCE, self.nonce.clone()),
            (SIGNATURE, self.signature.clone()),
        ];
        if let Some(until) = self.valid_until {
            headers.push((VALID_UNTIL, until.to_string()));
        }
        headers
    }

    /// Reads the headers; `get` looks one up by name.
    ///
    /// # Errors
    /// [`CallRefusal::Missing`] or [`CallRefusal::Invalid`].
    pub fn from_headers<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Result<Self, CallRefusal> {
        let need = |name| get(name).ok_or(CallRefusal::Missing(name));
        let millis = |text: &str, name| parse_millis(text).map_err(|_| CallRefusal::Invalid(name));
        Ok(Self {
            device: need(DEVICE)?.to_owned(),
            time: millis(need(TIME)?, TIME)?,
            nonce: need(NONCE)?.to_owned(),
            valid_until: get(VALID_UNTIL)
                .map(|text| millis(text, VALID_UNTIL))
                .transpose()?,
            signature: need(SIGNATURE)?.to_owned(),
        })
    }

    /// Checks the call under `auth_key`, the key the roster has for [`Self::device`]. The hub
    /// then refuses a nonce it has seen, following the [`NonceRule`].
    ///
    /// # Errors
    /// The first [`CallRefusal`]: form, signature, time.
    pub fn check(
        &self,
        call: &Call<'_>,
        auth_key: &PublicKey,
        now: i64,
    ) -> Result<NonceRule, CallRefusal> {
        // The signed text is split by line feeds, so no part may bring its own.
        if [call.method, call.target]
            .iter()
            .any(|part| part.is_empty() || part.chars().any(|c| c.is_control() || c == ' '))
        {
            return Err(CallRefusal::Invalid("method or target"));
        }
        if b64_decode(&self.nonce).map_or(0, |n| n.len()) != 16 {
            return Err(CallRefusal::Invalid(NONCE));
        }
        let signed = signing_bytes(call, self.time, &self.nonce, self.valid_until);
        b64_decode(&self.signature)
            .and_then(|sig| auth_key.verify(&signed, &sig))
            .map_err(|_: Refusal| CallRefusal::Signature)?;

        let path = call.target.split('?').next().unwrap_or_default();
        let repeatable_until = self
            .valid_until
            .filter(|_| call.method == "GET" && path == "/v1/summary");
        let earliest = self.time.saturating_sub(SKEW_MS);
        let latest = match repeatable_until {
            Some(until) if until > self.time.saturating_add(MAX_VALIDITY_MS) => {
                return Err(CallRefusal::Invalid(VALID_UNTIL));
            }
            Some(until) => until,
            None => self.time.saturating_add(SKEW_MS),
        };
        if (earliest..=latest).contains(&now) {
            Ok(NonceRule {
                keep_until: latest,
                repeatable: repeatable_until.is_some(),
            })
        } else {
            Err(CallRefusal::ClockSkew)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soft::P256Key;

    const T: i64 = 1_797_175_400_000;

    fn call(target: &str) -> Call<'_> {
        Call {
            method: "GET",
            target,
            body: b"",
        }
    }

    fn sign(call: &Call<'_>, until: Option<i64>) -> CallAuth {
        CallAuth::sign(call, "dv_1", &key(), T, [5; 16], until)
    }

    fn key() -> P256Key {
        P256Key::from_bytes(&[1; 32]).unwrap()
    }

    #[test]
    fn a_call_is_bound_to_all_its_parts() {
        let c = call("/v1/requests?state=all");
        let auth = sign(&c, None);
        let key = key().public_key();
        let headers = auth.headers();
        let read = CallAuth::from_headers(|name| {
            let found = headers.iter().find(|(n, _)| *n == name);
            found.map(|(_, v)| v.as_str())
        });
        assert_eq!(read.unwrap(), auth);
        assert_eq!(
            auth.check(&c, &key, T).unwrap(),
            NonceRule {
                keep_until: T + SKEW_MS,
                repeatable: false
            }
        );
        for other in [
            call("/v1/requests"),
            Call {
                method: "POST",
                ..c
            },
            Call { body: b"x", ..c },
        ] {
            assert_eq!(auth.check(&other, &key, T), Err(CallRefusal::Signature));
        }
        let changes: [fn(&mut CallAuth); 4] = [
            |a| a.time += 1,
            |a| a.nonce = b64_encode(&[6; 16]),
            |a| a.valid_until = Some(T),
            |a| a.signature = "!".into(),
        ];
        for change in changes {
            let mut a = auth.clone();
            change(&mut a);
            assert_eq!(a.check(&c, &key, T), Err(CallRefusal::Signature));
        }
        let mut short = auth.clone();
        short.nonce = b64_encode(&[5; 15]);
        assert_eq!(short.check(&c, &key, T).unwrap_err().code(), "invalid");
    }

    #[test]
    fn time_windows() {
        let key = key().public_key();
        let plain = call("/v1/grants");
        let auth = sign(&plain, Some(T + MAX_VALIDITY_MS));
        // Not the summary call: the longer validity does not count.
        assert!(!auth.check(&plain, &key, T + SKEW_MS).unwrap().repeatable);
        for now in [T + SKEW_MS + 1, T - SKEW_MS - 1, i64::MIN, i64::MAX] {
            assert_eq!(auth.check(&plain, &key, now), Err(CallRefusal::ClockSkew));
        }
        let summary = call("/v1/summary?since=1&wait=300");
        let auth = sign(&summary, Some(T + MAX_VALIDITY_MS));
        let rule = auth.check(&summary, &key, T + MAX_VALIDITY_MS).unwrap();
        assert!(rule.repeatable);
        assert_eq!(rule.keep_until, T + MAX_VALIDITY_MS);
        assert_eq!(
            auth.check(&summary, &key, T + MAX_VALIDITY_MS + 1),
            Err(CallRefusal::ClockSkew)
        );
        let longer = sign(&summary, Some(T + MAX_VALIDITY_MS + 1));
        assert_eq!(
            longer.check(&summary, &key, T),
            Err(CallRefusal::Invalid(VALID_UNTIL))
        );
        let near = call("/v1/summary/x");
        assert!(
            !sign(&near, Some(T + 1))
                .check(&near, &key, T)
                .unwrap()
                .repeatable
        );
    }

    #[test]
    fn headers_are_read_strictly() {
        let read = |time: &'static str| {
            CallAuth::from_headers(move |name| Some(if name == TIME { time } else { "1" }))
        };
        read("0").unwrap();
        for bad in ["", "+1", "01", "-1", " 1", "1.0", "99999999999999999999"] {
            assert_eq!(read(bad), Err(CallRefusal::Invalid(TIME)), "{bad:?}");
        }
        assert_eq!(
            CallAuth::from_headers(|_| None).unwrap_err().code(),
            "unauthenticated"
        );
    }
}
