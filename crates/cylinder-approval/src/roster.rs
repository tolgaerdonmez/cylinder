//! The roster body (contract 4.4).

use serde::{Deserialize, Serialize};

use crate::keys::{PublicKey, device_id, is_plain_line};
use crate::{Body, Domain, Refusal, Tier};

/// What a device declared its decide key needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    /// Face ID or Touch ID.
    Biometry,
    /// The passcode or password.
    Passcode,
    /// Nothing; such a device may decide `word` only.
    None,
}

impl Presence {
    /// The value on the wire.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Biometry => "biometry",
            Self::Passcode => "passcode",
            Self::None => "none",
        }
    }
}

/// A device's platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    /// iPhone.
    Ios,
    /// Mac.
    Macos,
}

impl Platform {
    /// The value on the wire.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Macos => "macos",
        }
    }
}

/// A box's platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BoxKind {
    /// macOS.
    Macos,
    /// Linux.
    Linux,
}

/// Where the hub is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hub {
    /// Its base addresses, opaque.
    pub urls: Vec<String>,
}

/// A box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterBox {
    /// Its name.
    pub name: String,
    /// Its ed25519 key.
    pub key: PublicKey,
    /// Its platform.
    pub kind: BoxKind,
    /// Whether agents there cannot act as cylinder.
    pub enforced: bool,
}

/// An approver device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// Derived from the auth key.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its platform.
    pub platform: Platform,
    /// Signs calls, `deny` and commands.
    pub auth_key: PublicKey,
    /// Signs `approve`.
    pub decide_key: PublicKey,
    /// For later sealing; unused in version 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kem_key: Option<PublicKey>,
    /// What the device declared.
    pub presence: Presence,
    /// What it may decide.
    pub tiers: Vec<Tier>,
    /// When it was paired.
    pub added_at: i64,
}

impl Device {
    /// Whether this device may decide requests of `tier`: the roster says so and, for `strong`,
    /// its decide key needs a person.
    #[must_use]
    pub fn may_decide(&self, tier: Tier) -> bool {
        self.tiers.contains(&tier) && (tier != Tier::Strong || self.presence != Presence::None)
    }
}

/// Which of a device's keys signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRole {
    /// The key that needs no prompt.
    Auth,
    /// The key that needs presence for every signature.
    Decide,
}

/// Who may approve, which boxes exist and where the hub is. Unknown fields are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roster {
    /// The version of the format, 1.
    pub v: u64,
    /// Only rises.
    pub version: u64,
    /// When it was signed.
    pub issued_at: i64,
    /// The key that signed it.
    pub owner_key: PublicKey,
    /// Where the hub is.
    pub hub: Hub,
    /// The boxes.
    pub boxes: Vec<RosterBox>,
    /// The devices.
    pub devices: Vec<Device>,
}

impl Roster {
    /// The device that holds the key string `key`, and which of its keys that is.
    #[must_use]
    pub fn signer(&self, key: &str) -> Option<(&Device, KeyRole)> {
        self.devices.iter().find_map(|device| {
            if device.decide_key.to_string() == key {
                Some((device, KeyRole::Decide))
            } else if device.auth_key.to_string() == key {
                Some((device, KeyRole::Auth))
            } else {
                None
            }
        })
    }

    /// The device with this id.
    #[must_use]
    pub fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == id)
    }

    /// The box with this name.
    #[must_use]
    pub fn box_named(&self, name: &str) -> Option<&RosterBox> {
        self.boxes.iter().find(|b| b.name == name)
    }

    /// The box that holds the key string `key`.
    #[must_use]
    pub fn box_with_key(&self, key: &str) -> Option<&RosterBox> {
        self.boxes.iter().find(|b| b.key.to_string() == key)
    }
}

impl Body for Roster {
    const DOMAIN: Domain = Domain::Roster;

    /// Besides the key types this refuses every roster in which a key or a name could mean two
    /// things. Above all a decide key must not also be an auth key: that would let `approve`
    /// be signed without presence.
    fn validate(&self) -> Result<(), Refusal> {
        let is_name = |name: &str| !name.is_empty() && is_plain_line(name);
        if self.version == 0 {
            return Err(Refusal::malformed("roster version 0"));
        }
        if !self.owner_key.is_ed25519() {
            return Err(Refusal::malformed("the owner key is not ed25519"));
        }
        let mut names = Vec::new();
        let mut keys = vec![self.owner_key.to_string()];
        for b in &self.boxes {
            if !is_name(&b.name) || !b.key.is_ed25519() {
                return Err(Refusal::malformed("a box has a bad name or key"));
            }
            names.push(("box", b.name.as_str()));
            keys.push(b.key.to_string());
        }
        for d in &self.devices {
            let kem_is_p256 = d.kem_key.as_ref().is_none_or(PublicKey::is_p256);
            if !is_name(&d.name)
                || !d.auth_key.is_p256()
                || !d.decide_key.is_p256()
                || !kem_is_p256
                || d.id != device_id(&d.auth_key)
            {
                return Err(Refusal::malformed("a device has a bad name, id or key"));
            }
            names.push(("device", d.name.as_str()));
            keys.push(d.auth_key.to_string());
            keys.push(d.decide_key.to_string());
        }
        let (all_names, all_keys) = (names.len(), keys.len());
        names.sort_unstable();
        names.dedup();
        keys.sort_unstable();
        keys.dedup();
        if names.len() != all_names || keys.len() != all_keys {
            return Err(Refusal::malformed("a name or key appears twice"));
        }
        Ok(())
    }
}
