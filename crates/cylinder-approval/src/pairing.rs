//! Pairing: the offer link, a device's claim and the six words (contract 5.3).

use std::fmt;

use hmac::{Hmac, KeyInit as _, Mac as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::Sha256;

use crate::keys::{is_hex, is_id, is_plain_line, sha256};
use crate::sync::MAX_WAIT_SECONDS;
use crate::{
    Body, Domain, JsonText, Platform, Presence, PublicKey, Refusal, Signer, b64_decode, b64_encode,
    device_id, strict,
};

/// The longest device name, in Unicode scalar values.
pub const MAX_NAME_CHARS: usize = 40;

/// The BIP-39 English list, 2048 words.
const WORDS: &str = include_str!("words.txt");
const LINK: &str = "cylinder-approver://pair?";

/// The one-time secret of an offer. Its `Debug` form does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub [u8; 32]);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// An offer to pair, as it travels in the link or QR code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// `pr_…`.
    pub id: String,
    /// The one-time secret.
    pub secret: Secret,
    /// The owner key's fingerprint, 16 hex characters.
    pub owner: String,
    /// When the offer ends.
    pub expires_at: i64,
    /// The hub's base address, opaque.
    pub hub: String,
}

impl Offer {
    /// The offer as a `cylinder-approver://pair` link. It contains the secret.
    #[must_use]
    pub fn link(&self) -> String {
        format!(
            "{LINK}v=1&id={}&secret={}&owner={}&exp={}&hub={}",
            percent_encode(&self.id),
            b64_encode(&self.secret.0),
            percent_encode(&self.owner),
            self.expires_at,
            percent_encode(&self.hub)
        )
    }

    /// Reads a link. Unknown parameters are ignored.
    ///
    /// # Errors
    /// [`Refusal::Unsupported`] for another version and [`Refusal::Malformed`] for another
    /// scheme or a missing, repeated or bad parameter.
    pub fn parse(link: &str) -> Result<Self, Refusal> {
        let query = link
            .strip_prefix(LINK)
            .ok_or_else(|| Refusal::malformed("not a pairing link"))?;
        let get = |name: &str| -> Result<String, Refusal> {
            let mut values = query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .filter(|(key, _)| *key == name);
            match (values.next(), values.next()) {
                (Some((_, value)), None) => percent_decode(value),
                _ => Err(Refusal::Malformed(format!(
                    "`{name}` is not in the link exactly once"
                ))),
            }
        };
        let version = get("v")?;
        if version != "1" {
            return Err(Refusal::Unsupported(format!(
                "pairing link version {version:?}"
            )));
        }
        let offer = Self {
            id: get("id")?,
            secret: Secret(
                b64_decode(&get("secret")?)?
                    .try_into()
                    .map_err(|_| Refusal::malformed("`secret` is not 32 bytes"))?,
            ),
            owner: get("owner")?,
            expires_at: parse_millis(&get("exp")?)?,
            hub: get("hub")?,
        };
        if !is_id("pr_", &offer.id) || !is_hex(&offer.owner, 16) || offer.hub.is_empty() {
            return Err(Refusal::malformed("`id`, `owner` or `hub` is malformed"));
        }
        Ok(offer)
    }
}

/// Reads unix milliseconds: digits only, so that one time has one text.
pub(crate) fn parse_millis(text: &str) -> Result<i64, Refusal> {
    let plain = text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    plain
        .then(|| text.parse().ok())
        .flatten()
        .ok_or_else(|| Refusal::malformed("not unix milliseconds"))
}

fn percent_encode(text: &str) -> String {
    use fmt::Write as _;
    text.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

fn percent_decode(text: &str) -> Result<String, Refusal> {
    let bad = || Refusal::malformed("bad percent-encoding");
    let nibble = |b: Option<u8>| {
        b.and_then(|b| char::from(b).to_digit(16))
            .and_then(|d| u8::try_from(d).ok())
            .ok_or_else(bad)
    };
    let mut bytes = text.bytes();
    let mut out = Vec::with_capacity(text.len());
    while let Some(b) = bytes.next() {
        out.push(if b == b'%' {
            (nibble(bytes.next())? << 4) | nibble(bytes.next())?
        } else {
            b
        });
    }
    String::from_utf8(out).map_err(|_| bad())
}

/// What a new device says about itself.
#[derive(Debug, Clone)]
pub struct NewDevice {
    /// The name the owner will see.
    pub name: String,
    /// Its platform.
    pub platform: Platform,
    /// Its model, for display.
    pub model: Option<String>,
    /// For later sealing.
    pub kem_key: Option<PublicKey>,
    /// What its decide key needs.
    pub presence: Presence,
}

/// A device's claim on an offer. `model` is not covered by the MAC or the signatures: show
/// it as information, never in the prompt that confirms the device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    /// The version, 1.
    pub v: u64,
    /// The device's name.
    pub name: String,
    /// Its platform.
    pub platform: Platform,
    /// Its model, unsigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The key for calls, `deny` and commands.
    pub auth_key: PublicKey,
    /// The key for `approve`.
    pub decide_key: PublicKey,
    /// For later sealing. Absent, `null` and the empty string mean the same.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "empty_is_none"
    )]
    pub kem_key: Option<PublicKey>,
    /// What the decide key needs.
    pub presence: Presence,
    /// HMAC-SHA256 under the offer's secret over [`Claim::bytes`].
    pub mac: String,
    /// The auth key's signature over the same, domain [`Domain::Pair`].
    pub auth_sig: String,
    /// The decide key's signature over the same.
    pub decide_sig: String,
}

fn empty_is_none<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PublicKey>, D::Error> {
    match Option::<String>::deserialize(d)?.as_deref() {
        None | Some("") => Ok(None),
        Some(text) => PublicKey::parse(text)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

/// Why a claim was refused. [`ClaimRefusal::code`] is the `reason` of `cy device pair --json`,
/// except for `malformed`, which the hub answers as `invalid` before the claim gets that far.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClaimRefusal {
    /// The claim is not one.
    #[error(transparent)]
    Malformed(#[from] Refusal),
    /// The claim was not made with the offer's secret.
    #[error("the claim was not made from this offer")]
    Mac,
    /// The device did not prove that it holds a key.
    #[error("a proof signature does not verify")]
    Signature,
    /// A Mac whose decide key needs no person.
    #[error("a Mac device needs a presence check")]
    Presence,
}

impl ClaimRefusal {
    /// The stable reason name.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Malformed(refusal) => refusal.code(),
            Self::Mac => "mac",
            Self::Signature => "signature",
            Self::Presence => "presence",
        }
    }
}

impl Claim {
    /// Reads a claim strictly. It still has to be checked. Unknown fields are ignored.
    ///
    /// # Errors
    /// [`Refusal::Malformed`] or [`Refusal::Unsupported`].
    pub fn parse(bytes: &[u8]) -> Result<Self, Refusal> {
        strict::from_slice(bytes, false, |_| Ok(()))
    }

    /// Makes a claim on `offer` with the device's keys.
    ///
    /// # Errors
    /// [`Refusal::Malformed`] when the claim would be refused as malformed.
    pub fn new(
        offer: &Offer,
        device: NewDevice,
        auth: &dyn Signer,
        decide: &dyn Signer,
    ) -> Result<Self, Refusal> {
        let mut claim = Self {
            v: 1,
            name: device.name,
            platform: device.platform,
            model: device.model,
            auth_key: auth.public_key(),
            decide_key: decide.public_key(),
            kem_key: device.kem_key,
            presence: device.presence,
            mac: String::new(),
            auth_sig: String::new(),
            decide_sig: String::new(),
        };
        claim.validate(&offer.id)?;
        let bytes = claim.bytes(&offer.id);
        let signed = Domain::Pair.signing_bytes(&bytes);
        claim.mac = b64_encode(&hmac(&offer.secret, &bytes)?.finalize().into_bytes());
        claim.auth_sig = b64_encode(&auth.sign(&signed));
        claim.decide_sig = b64_encode(&decide.sign(&signed));
        Ok(claim)
    }

    /// The bytes the MAC and, after the domain, both signatures cover.
    #[must_use]
    pub fn bytes(&self, pairing_id: &str) -> Vec<u8> {
        [
            pairing_id,
            &self.auth_key.to_string(),
            &self.decide_key.to_string(),
            &self.kem_text(),
            self.presence.as_str(),
            self.platform.as_str(),
            &self.name,
        ]
        .join("\n")
        .into_bytes()
    }

    /// The id the device will have.
    #[must_use]
    pub fn device_id(&self) -> String {
        device_id(&self.auth_key)
    }

    /// The six words of these keys.
    #[must_use]
    pub fn words(&self) -> [&'static str; 6] {
        words(&self.auth_key, &self.decide_key, self.kem_key.as_ref())
    }

    /// What the hub can check without the secret: the form and both signatures.
    ///
    /// # Errors
    /// [`ClaimRefusal::Malformed`] or [`ClaimRefusal::Signature`].
    pub fn check_signatures(&self, pairing_id: &str) -> Result<(), ClaimRefusal> {
        self.validate(pairing_id)?;
        let signed = Domain::Pair.signing_bytes(&self.bytes(pairing_id));
        for (key, sig) in [
            (&self.auth_key, &self.auth_sig),
            (&self.decide_key, &self.decide_sig),
        ] {
            b64_decode(sig)
                .and_then(|sig| key.verify(&signed, &sig))
                .map_err(|_| ClaimRefusal::Signature)?;
        }
        Ok(())
    }

    /// The full check on the owner's machine, which alone holds the secret. The owner still has
    /// to compare the words. `allow_no_presence` is `cy device pair --allow-no-presence`.
    ///
    /// # Errors
    /// The first [`ClaimRefusal`]: form, MAC, signatures, presence.
    pub fn check(
        &self,
        pairing_id: &str,
        secret: &Secret,
        allow_no_presence: bool,
    ) -> Result<(), ClaimRefusal> {
        self.validate(pairing_id)?;
        let mac = b64_decode(&self.mac).map_err(|_| ClaimRefusal::Mac)?;
        hmac(secret, &self.bytes(pairing_id))?
            .verify_slice(&mac)
            .map_err(|_| ClaimRefusal::Mac)?;
        self.check_signatures(pairing_id)?;
        if self.platform == Platform::Macos && self.presence == Presence::None && !allow_no_presence
        {
            return Err(ClaimRefusal::Presence);
        }
        Ok(())
    }

    fn validate(&self, pairing_id: &str) -> Result<(), Refusal> {
        if self.v != crate::VERSION {
            Err(Refusal::Unsupported(format!("version {}", self.v)))
        } else if !is_id("pr_", pairing_id) {
            Err(Refusal::malformed("not a pairing id"))
        } else if self.name.trim().is_empty()
            || self.name.chars().count() > MAX_NAME_CHARS
            || !is_plain_line(&self.name)
            || !self.model.as_deref().is_none_or(is_plain_line)
        {
            Err(Refusal::malformed(
                "`name` is empty or longer than 40 characters, or `name` or `model` is not one plain line",
            ))
        } else if !self.auth_key.is_p256()
            || !self.decide_key.is_p256()
            || !self.kem_key.as_ref().is_none_or(PublicKey::is_p256)
        {
            Err(Refusal::malformed("a device key is not P-256"))
        } else if self.auth_key == self.decide_key {
            Err(Refusal::malformed(
                "the auth key and the decide key are the same",
            ))
        } else {
            Ok(())
        }
    }

    fn kem_text(&self) -> String {
        kem_text(self.kem_key.as_ref())
    }
}

fn kem_text(kem_key: Option<&PublicKey>) -> String {
    kem_key.map(ToString::to_string).unwrap_or_default()
}

fn hmac(secret: &Secret, bytes: &[u8]) -> Result<Hmac<Sha256>, Refusal> {
    let mut mac = Hmac::<Sha256>::new_from_slice(&secret.0)
        .map_err(|_| Refusal::malformed("bad secret length"))?;
    mac.update(bytes);
    Ok(mac)
}

/// The longest life of an offer: ten minutes.
pub const MAX_OFFER_MS: i64 = 600_000;

/// What a box does with a pairing at the hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PairingAction {
    /// Opens an offer; needs `expires_at`.
    Open,
    /// Waits for the state to change; needs `wait_s`.
    Poll,
    /// Ends it; needs `reason`.
    Reject,
}

/// Why a box ended a pairing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RejectReason {
    /// The owner said no.
    Declined,
    /// [`ClaimRefusal::Mac`].
    Mac,
    /// [`ClaimRefusal::Signature`].
    Signature,
    /// [`ClaimRefusal::Presence`].
    Presence,
    /// The command ended before a decision.
    Cancelled,
}

/// The body of `POST /v1/box/pairings/{id}`, signed by the box key. Every field is always
/// there; the ones that do not belong to the action are `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoxPairing {
    /// The version, 1.
    pub v: u64,
    /// The box.
    #[serde(rename = "box")]
    pub box_name: String,
    /// When.
    pub time: i64,
    /// 32 hex characters; the hub takes each once.
    pub nonce: String,
    /// The pairing's id, the same as in the path.
    pub pairing: String,
    /// What to do.
    pub action: PairingAction,
    /// Only with `open`: after `time`, by at most [`MAX_OFFER_MS`].
    pub expires_at: Option<i64>,
    /// Only with `poll`: at most 25.
    pub wait_s: Option<u32>,
    /// Only with `reject`.
    pub reason: Option<RejectReason>,
}

impl Body for BoxPairing {
    const DOMAIN: Domain = Domain::BoxPairing;
    // Programs read this body; no free text is in it.
    const PLAIN_TEXT: bool = false;

    fn known(raw: &Value) -> Result<(), Refusal> {
        match ["expires_at", "wait_s", "reason"]
            .iter()
            .find(|name| raw.get(name).is_none())
        {
            Some(name) => Err(Refusal::Malformed(format!("`{name}` is missing"))),
            None => Ok(()),
        }
    }

    fn validate(&self) -> Result<(), Refusal> {
        if !is_hex(&self.nonce, 32) || !is_id("pr_", &self.pairing) {
            return Err(Refusal::malformed("`nonce` or `pairing` is malformed"));
        }
        let fits = match (self.action, self.expires_at, self.wait_s, self.reason) {
            (PairingAction::Open, Some(end), None, None) => {
                end > self.time && end <= self.time.saturating_add(MAX_OFFER_MS)
            }
            (PairingAction::Poll, None, Some(wait), None) => wait <= MAX_WAIT_SECONDS,
            (PairingAction::Reject, None, None, Some(_)) => true,
            _ => false,
        };
        if fits {
            Ok(())
        } else {
            Err(Refusal::malformed(
                "`expires_at`, `wait_s` and `reason` do not fit the action",
            ))
        }
    }
}

/// Where a pairing stands at the hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PairingState {
    /// Nobody claimed it yet.
    Open,
    /// A device claimed it; the owner has not answered.
    Claimed,
    /// A roster lists the claimed keys.
    Confirmed,
    /// The box ended it.
    Rejected,
    /// It ran out of time.
    Expired,
}

/// The hub's answer to a [`BoxPairing`] call. It is not signed: the box checks the claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxPairingAnswer {
    /// Where the pairing stands.
    pub state: PairingState,
    /// The device's claim exactly as it arrived, for [`Claim::parse`].
    pub claim: Option<JsonText>,
    /// The hub's clock.
    pub time: i64,
}

/// The text the six words are derived from.
#[must_use]
pub fn words_input(auth: &PublicKey, decide: &PublicKey, kem: Option<&PublicKey>) -> String {
    format!("cylinder-pair-words/1\n{auth}\n{decide}\n{}", kem_text(kem))
}

/// The BIP-39 English list the six words come from, 2048 words in order.
pub fn word_list() -> impl Iterator<Item = &'static str> {
    WORDS.lines()
}

/// Six words of a device's keys: the first 66 bits of the SHA-256 of [`words_input`], as six
/// big-endian 11-bit indexes into the BIP-39 English list.
#[must_use]
pub fn words(auth: &PublicKey, decide: &PublicKey, kem: Option<&PublicKey>) -> [&'static str; 6] {
    let hash = sha256(words_input(auth, decide, kem).as_bytes());
    let bits = hash[..9]
        .iter()
        .fold(0_u128, |bits, b| (bits << 8) | u128::from(*b));
    std::array::from_fn(|i| {
        #[expect(clippy::arithmetic_side_effects, reason = "`i` is below 6")]
        let index = usize::try_from((bits >> (72 - 11 * (i + 1))) & 0x7ff).unwrap_or_default();
        WORDS.lines().nth(index).unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soft::P256Key;

    fn offer() -> Offer {
        Offer {
            id: "pr_4b6n5h2k9q0v".into(),
            secret: Secret([9; 32]),
            owner: "9b1d44c07a2e51f3".into(),
            expires_at: 1_797_176_000_000,
            hub: "unix:/tmp/a b&c=d/ü.sock".into(),
        }
    }

    fn claim(platform: Platform, presence: Presence) -> Claim {
        let key = |n| P256Key::from_bytes(&[n; 32]).unwrap();
        let device = NewDevice {
            name: "phone".into(),
            platform,
            model: None,
            kem_key: Some(key(3).public_key()),
            presence,
        };
        Claim::new(&offer(), device, &key(1), &key(2)).unwrap()
    }

    #[test]
    fn the_link_round_trips_and_hides_the_secret_in_debug() {
        let link = offer().link();
        assert_eq!(Offer::parse(&link).unwrap(), offer());
        assert!(format!("{:?}", offer()).contains("Secret(..)"));
        for bad in [
            link.replace("v=1", "v=2"),
            link.replace("pair?", "pear?"),
            link.replace("&owner=", "&owner=9b1d44c07a2e51f3&owner="),
            link.replace("exp=1", "exp=-1"),
            link.replace("exp=1", "exp=99999999999999999999"),
            link.replace("%20", "%2x"),
            link.replace("%20", "%ff"),
            link.replace("%20", "%é"),
            format!("{link}%"),
            link.replace("id=pr_", "id=xx_"),
            link.replace("secret=", "secret=AA"),
        ] {
            assert!(Offer::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_claim_is_bound_to_the_offer_and_to_every_field() {
        let good = claim(Platform::Ios, Presence::Biometry);
        let id = offer().id;
        let check = |c: &Claim| c.check(&id, &offer().secret, false);
        check(&good).unwrap();
        let json = serde_json::to_string(&good).unwrap();
        check(&serde_json::from_str(&json).unwrap()).unwrap();

        assert_eq!(
            good.check(&id, &Secret([8; 32]), false),
            Err(ClaimRefusal::Mac)
        );
        assert_eq!(
            good.check("pr_other", &offer().secret, false),
            Err(ClaimRefusal::Mac)
        );
        let changes: [fn(&mut Claim); 6] = [
            |c| c.name = "other".into(),
            |c| c.presence = Presence::Passcode,
            |c| c.platform = Platform::Macos,
            |c| c.kem_key = None,
            |c| c.auth_key = P256Key::from_bytes(&[4; 32]).unwrap().public_key(),
            |c| c.mac = String::new(),
        ];
        for change in changes {
            let mut c = good.clone();
            change(&mut c);
            assert_eq!(check(&c), Err(ClaimRefusal::Mac));
        }
        let mut swapped = good.clone();
        std::mem::swap(&mut swapped.auth_sig, &mut swapped.decide_sig);
        assert_eq!(check(&swapped), Err(ClaimRefusal::Signature));
        assert_eq!(swapped.check_signatures(&id), Err(ClaimRefusal::Signature));
        let mut same = good.clone();
        same.decide_key = same.auth_key.clone();
        assert_eq!(check(&same).unwrap_err().code(), "malformed");
    }

    #[test]
    fn a_mac_without_presence_needs_the_flag() {
        let c = claim(Platform::Macos, Presence::None);
        let (id, secret) = (offer().id, offer().secret);
        assert_eq!(c.check(&id, &secret, false), Err(ClaimRefusal::Presence));
        c.check(&id, &secret, true).unwrap();
        claim(Platform::Ios, Presence::None)
            .check(&id, &secret, false)
            .unwrap();
    }

    #[test]
    fn an_empty_kem_key_is_an_absent_one() {
        let mut json = serde_json::to_value(claim(Platform::Ios, Presence::None)).unwrap();
        json["kem_key"] = "".into();
        assert_eq!(serde_json::from_value::<Claim>(json).unwrap().kem_key, None);
    }

    #[test]
    fn a_claim_is_read_strictly_and_passed_on_as_it_arrived() {
        let good = claim(Platform::Ios, Presence::None);
        let arrived =
            serde_json::to_string_pretty(&good)
                .unwrap()
                .replacen('{', "{ \"later\": 1.50,", 1);
        assert_eq!(Claim::parse(arrived.as_bytes()).unwrap(), good);
        let answer = BoxPairingAnswer {
            state: PairingState::Claimed,
            claim: Some(JsonText::new(arrived.clone()).unwrap()),
            time: 1,
        };
        let sent = serde_json::to_string(&answer).unwrap();
        let read: BoxPairingAnswer = serde_json::from_str(&sent).unwrap();
        assert_eq!(read.claim.unwrap().as_str(), arrived);
        let open = r#"{"state":"open","claim":null,"time":1}"#;
        let read: BoxPairingAnswer = serde_json::from_str(open).unwrap();
        assert_eq!((read.state, read.claim), (PairingState::Open, None));
        for bad in [
            arrived.replace("\"ios\"", "{\"ios\":null}"),
            arrived.replace("\"v\": 1", "\"v\": 2"),
            "[]".to_owned(),
        ] {
            assert!(Claim::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_word_list_is_bip39_english() {
        assert_eq!(
            crate::digest(WORDS.as_bytes()),
            "sha256:2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"
        );
        assert_eq!(WORDS.lines().count(), 2048);
    }
}
