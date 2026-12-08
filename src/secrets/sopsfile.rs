//! Reading a sops JSON file inside `cy`: the age X25519 stanza that wraps the data key, the
//! AES-256-GCM values and the file's MAC, so the box identity never leaves this process (it
//! used to reach `sops` through `SOPS_AGE_KEY`, which any program of the same user can read
//! from `sops`'s environment while it runs).
//!
//! Only what cylinder writes is supported: a flat JSON object of string values (values whose key
//! ends in sops's `_unencrypted` suffix stay plain and are covered by the MAC like the rest).
//! Formats: <https://age-encryption.org/v1> and sops's `ENC[AES256_GCM,…]` values, whose
//! additional data is the value's path followed by `:` and whose MAC is the uppercase hex
//! SHA-512 of every value, in file order, encrypted with `sops.lastmodified` as additional data.

use std::collections::BTreeMap;
use std::fmt;

use aes_gcm::AesGcm;
use aes_gcm::aead::consts::U32;
use aes_gcm::aead::{Aead as _, KeyInit as _, Payload};
use aes_gcm::aes::Aes256;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use chacha20poly1305::ChaCha20Poly1305;
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde::de::{Deserializer, MapAccess, Visitor};
use sha2::{Digest as _, Sha256, Sha512};
use zeroize::Zeroizing;

use super::identity::Identity;
use super::{Error, Result, Value};

type HmacSha256 = Hmac<Sha256>;
type SopsGcm = AesGcm<Aes256, U32>;

const AGE_VERSION: &str = "age-encryption.org/v1";
const X25519_LABEL: &[u8] = b"age-encryption.org/v1/X25519";
const ARMOR_BEGIN: &str = "-----BEGIN AGE ENCRYPTED FILE-----";
const ARMOR_END: &str = "-----END AGE ENCRYPTED FILE-----";
const CHUNK: usize = 64 * 1024;

fn bad(why: &str) -> Error {
    Error::Failed(format!("cannot decrypt the secret file: {why}"))
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    for p in parts {
        mac.update(p);
    }
    mac.finalize().into_bytes().into()
}

/// HKDF-SHA256 with a 32-byte output (one expand block).
fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let prk = Zeroizing::new(hmac(salt, &[ikm]));
    Zeroizing::new(hmac(prk.as_ref(), &[info, &[1]]))
}

struct Stanza {
    kind: String,
    args: Vec<String>,
    body: Vec<u8>,
}

/// The line at `*pos` without its newline; advances `*pos` past it.
fn next_line<'a>(file: &'a [u8], pos: &mut usize) -> Result<&'a [u8]> {
    let rest = file
        .get(*pos..)
        .ok_or_else(|| bad("truncated age header"))?;
    let end = rest
        .iter()
        .position(|&b| b == b'\n')
        .ok_or_else(|| bad("truncated age header"))?;
    *pos += end + 1;
    Ok(&rest[..end])
}

/// A binary age file, split.
struct Header<'a> {
    stanzas: Vec<Stanza>,
    /// The header bytes the MAC covers (through `---`).
    covered: &'a [u8],
    mac: Vec<u8>,
    payload: &'a [u8],
}

/// Splits a binary age file into its stanzas, the header bytes the MAC covers, the MAC and the
/// payload.
fn parse_header(file: &[u8]) -> Result<Header<'_>> {
    let mut pos = 0;
    if next_line(file, &mut pos)? != AGE_VERSION.as_bytes() {
        return Err(bad("not an age v1 file"));
    }
    let mut stanzas = Vec::new();
    loop {
        let start = pos;
        let l = next_line(file, &mut pos)?;
        if let Some(mac) = l.strip_prefix(b"--- ") {
            let covered = &file[..start + 3];
            let mac = STANDARD_NO_PAD
                .decode(mac)
                .map_err(|_| bad("malformed age header MAC"))?;
            return Ok(Header {
                stanzas,
                covered,
                mac,
                payload: &file[pos..],
            });
        }
        let text = std::str::from_utf8(
            l.strip_prefix(b"-> ")
                .ok_or_else(|| bad("malformed age stanza"))?,
        )
        .map_err(|_| bad("malformed age stanza"))?;
        let mut words = text.split(' ').map(str::to_owned);
        let kind = words.next().unwrap_or_default();
        let args: Vec<String> = words.collect();
        let mut body = Vec::new();
        loop {
            let l = next_line(file, &mut pos)?;
            body.extend(
                STANDARD_NO_PAD
                    .decode(l)
                    .map_err(|_| bad("malformed age stanza body"))?,
            );
            if l.len() < 64 {
                break;
            }
        }
        stanzas.push(Stanza { kind, args, body });
    }
}

/// Unwraps an X25519 stanza addressed to `identity`; `None` when it is for someone else.
fn unwrap_x25519(stanza: &Stanza, identity: &Identity) -> Result<Option<Zeroizing<[u8; 16]>>> {
    let [share] = stanza.args.as_slice() else {
        return Err(bad("malformed X25519 stanza"));
    };
    let share: [u8; 32] = STANDARD_NO_PAD
        .decode(share)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| bad("malformed X25519 share"))?;
    if stanza.body.len() != 32 {
        return Err(bad("malformed X25519 stanza body"));
    }
    let (secret, public) = identity.x25519();
    let shared = Zeroizing::new(
        secret
            .diffie_hellman(&x25519_dalek::PublicKey::from(share))
            .to_bytes(),
    );
    if shared.iter().all(|&b| b == 0) {
        return Err(bad("low-order X25519 share"));
    }
    let mut salt = share.to_vec();
    salt.extend_from_slice(public.as_bytes());
    let wrap = hkdf(&salt, shared.as_ref(), X25519_LABEL);
    let cipher = ChaCha20Poly1305::new(chacha20poly1305::Key::from_slice(wrap.as_ref()));
    match cipher.decrypt(
        chacha20poly1305::Nonce::from_slice(&[0; 12]),
        stanza.body.as_slice(),
    ) {
        Ok(key) => Ok(Some(Zeroizing::new(
            key.as_slice()
                .try_into()
                .map_err(|_| bad("malformed file key"))?,
        ))),
        Err(_) => Ok(None),
    }
}

/// Decrypts a binary age file with `identity`; `None` when no stanza is for it.
fn age_decrypt(file: &[u8], identity: &Identity) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let Header {
        stanzas,
        covered,
        mac,
        payload,
    } = parse_header(file)?;
    let mut file_key = None;
    for s in stanzas.iter().filter(|s| s.kind == "X25519") {
        if let Some(k) = unwrap_x25519(s, identity)? {
            file_key = Some(k);
            break;
        }
    }
    let Some(file_key) = file_key else {
        return Ok(None);
    };
    let mac_key = hkdf(&[], file_key.as_ref(), b"header");
    let mut check = HmacSha256::new_from_slice(mac_key.as_ref()).expect("any key length");
    check.update(covered);
    check
        .verify_slice(&mac)
        .map_err(|_| bad("the age header MAC does not verify"))?;
    let (nonce, mut rest) = payload
        .split_at_checked(16)
        .ok_or_else(|| bad("truncated age payload"))?;
    let key = hkdf(nonce, file_key.as_ref(), b"payload");
    let cipher = ChaCha20Poly1305::new(chacha20poly1305::Key::from_slice(key.as_ref()));
    let mut out = Zeroizing::new(Vec::new());
    let mut counter: u128 = 0;
    loop {
        let take = rest.len().min(CHUNK + 16);
        let (chunk, tail) = rest.split_at(take);
        let last = tail.is_empty();
        let mut n = [0u8; 12];
        n[..11].copy_from_slice(&counter.to_be_bytes()[5..]);
        n[11] = u8::from(last);
        let plain = cipher
            .decrypt(chacha20poly1305::Nonce::from_slice(&n), chunk)
            .map_err(|_| bad("the age payload does not decrypt"))?;
        out.extend_from_slice(&plain);
        if last {
            return Ok(Some(out));
        }
        rest = tail;
        counter += 1;
    }
}

fn dearmor(text: &str) -> Result<Vec<u8>> {
    let body = text
        .trim()
        .strip_prefix(ARMOR_BEGIN)
        .and_then(|t| t.strip_suffix(ARMOR_END))
        .ok_or_else(|| bad("the data key is not an armored age file"))?;
    let joined: String = body.split_whitespace().collect();
    STANDARD
        .decode(joined)
        .map_err(|_| bad("the data key's armor is not base64"))
}

/// A top-level JSON object with its keys in file order.
struct Ordered(Vec<(String, serde_json::Value)>);

impl<'de> serde::Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Ordered, A::Error> {
                let mut out = Vec::new();
                while let Some(entry) = map.next_entry::<String, serde_json::Value>()? {
                    out.push(entry);
                }
                Ok(Ordered(out))
            }
        }
        d.deserialize_map(V)
    }
}

struct Enc {
    data: Vec<u8>,
    iv: Vec<u8>,
    tag: Vec<u8>,
    kind: String,
}

fn parse_enc(text: &str) -> Option<Enc> {
    let inner = text.strip_prefix("ENC[AES256_GCM,")?.strip_suffix(']')?;
    let mut fields = BTreeMap::new();
    for part in inner.split(',') {
        let (k, v) = part.split_once(':')?;
        fields.insert(k, v);
    }
    let decode = |k: &str| STANDARD.decode(fields.get(k)?).ok();
    Some(Enc {
        data: decode("data")?,
        iv: decode("iv")?,
        tag: decode("tag")?,
        kind: (*fields.get("type")?).to_owned(),
    })
}

fn decrypt_value(key: &[u8; 32], enc: &Enc, aad: &str) -> Result<Zeroizing<Vec<u8>>> {
    if enc.iv.len() != 32 || enc.tag.len() != 16 {
        return Err(bad("malformed encrypted value"));
    }
    let cipher = SopsGcm::new(aes_gcm::Key::<SopsGcm>::from_slice(key));
    let mut sealed = enc.data.clone();
    sealed.extend_from_slice(&enc.tag);
    cipher
        .decrypt(
            aes_gcm::Nonce::<U32>::from_slice(&enc.iv),
            Payload {
                msg: &sealed,
                aad: aad.as_bytes(),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| bad("a value does not decrypt (wrong key or tampered file)"))
}

/// Decrypts every value of the sops JSON file `ciphertext` with `identity` and checks the
/// file's MAC.
///
/// # Errors
///
/// The file is malformed, is not encrypted to `identity`, a value or the MAC does not decrypt,
/// or the MAC does not match the values.
pub fn decrypt(ciphertext: &str, identity: &Identity) -> Result<BTreeMap<String, Value>> {
    let Ordered(entries) =
        serde_json::from_str(ciphertext).map_err(|_| bad("not a sops JSON object"))?;
    let sops = entries
        .iter()
        .find(|(k, _)| k == "sops")
        .map(|(_, v)| v)
        .ok_or_else(|| bad("no sops metadata"))?;
    let mut data_key: Option<Zeroizing<[u8; 32]>> = None;
    for stanza in sops["age"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let Some(enc) = stanza["enc"].as_str() else {
            continue;
        };
        if let Some(plain) = age_decrypt(&dearmor(enc)?, identity)? {
            data_key = Some(Zeroizing::new(
                plain
                    .as_slice()
                    .try_into()
                    .map_err(|_| bad("the data key is not 32 bytes"))?,
            ));
            break;
        }
    }
    let data_key = data_key.ok_or_else(|| {
        Error::Failed(format!(
            "the secret file is not encrypted to this box's recipient {}",
            identity.recipient()
        ))
    })?;
    let suffix = sops["unencrypted_suffix"]
        .as_str()
        .unwrap_or("_unencrypted");
    let mut hash = Sha512::new();
    let mut values = BTreeMap::new();
    for (key, value) in entries.iter().filter(|(k, _)| k != "sops") {
        let text = value
            .as_str()
            .ok_or_else(|| bad(&format!("`{key}` is not a string")))?;
        let plain = if key.ends_with(suffix) {
            Zeroizing::new(text.as_bytes().to_vec())
        } else {
            let enc = parse_enc(text).ok_or_else(|| bad(&format!("`{key}` is not encrypted")))?;
            if enc.kind != "str" {
                return Err(bad(&format!("`{key}` is not a string value")));
            }
            decrypt_value(&data_key, &enc, &format!("{key}:"))?
        };
        hash.update(plain.as_slice());
        let text = String::from_utf8(plain.to_vec())
            .map_err(|_| Error::Failed(format!("the value of `{key}` is not UTF-8")))?;
        values.insert(key.clone(), Value::new(text));
    }
    let mac_text = sops["mac"].as_str().ok_or_else(|| bad("no MAC"))?;
    let lastmodified = sops["lastmodified"]
        .as_str()
        .ok_or_else(|| bad("no lastmodified"))?;
    let mac_enc = parse_enc(mac_text).ok_or_else(|| bad("malformed MAC"))?;
    let stored = decrypt_value(&data_key, &mac_enc, lastmodified)?;
    let computed = super::hex(&hash.finalize()).to_uppercase();
    if stored.as_slice() != computed.as_bytes() {
        return Err(bad(
            "the file's MAC does not match its values (tampered file)",
        ));
    }
    Ok(values)
}

/// The value of `name` from the sops JSON file `ciphertext`, decrypted with `identity` after
/// the whole file's MAC is checked.
///
/// # Errors
///
/// As [`decrypt`], or `name` is missing.
pub fn extract(ciphertext: &str, name: &str, identity: &Identity) -> Result<Value> {
    let mut values = decrypt(ciphertext, identity)?;
    values
        .remove(name)
        .ok_or_else(|| Error::Failed(format!("the secret file has no key `{name}`")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Written by sops 3.13.3 to two throwaway recipients; the identity below is one of them.
    const FILE: &str = "{\n\t\"username\": \"ENC[AES256_GCM,data:7DuiABB9HwMPNEZ+csm5ZQ==,iv:ueThkwH5xoRZ+hjdyfJoejg3g/iCTS76tbt8V0AKRW8=,tag:SCTXgDszH/wc9pbW/mUyag==,type:str]\",\n\t\"password\": \"ENC[AES256_GCM,data:0R+od/9QLClO0sQRxy9+WibPK3ItowewnMZ0ZDZjlA==,iv:L4mGmr2uiEWdczujxsfG9Cvf13lFL9ZijOpNMTuy9Ys=,tag:Kw/I7KeIrXH3U4HrrLXFfA==,type:str]\",\n\t\"totp_unencrypted\": \"plain\",\n\t\"sops\": {\n\t\t\"age\": [\n\t\t\t{\n\t\t\t\t\"enc\": \"-----BEGIN AGE ENCRYPTED FILE-----\\nYWdlLWVuY3J5cHRpb24ub3JnL3YxCi0+IFgyNTUxOSBsMnlHN1o5WXpFaCs1SEp0\\nL0hGaGVjSDV0T0FlOUI3VE9WWDh2bmJOSUIwClBBakVOQm1GMnVXU0UrV2NnaER4\\nTExzbGJoZUFOaXNvVzlRRWM1RTJIL0UKLS0tIDZ0U3plcWRKUy9PaHhSZ3VrV3Ft\\nelRuTU9MN2syV1JmY0pmWjErMUpQaHMKBaSGi2CJL3gQAdTL2UpFj/WIjf8wASQI\\nW0KQVVdj9WqpUTbaCRrY3zxMgIc2rVZU/f37htqUv8q6Q3k2sPmjPw==\\n-----END AGE ENCRYPTED FILE-----\\n\",\n\t\t\t\t\"recipient\": \"age1nh6nn0l6msmpzchltl50l4265p8lc5cj95288ss4kenzzrepn9usacm9lx\"\n\t\t\t},\n\t\t\t{\n\t\t\t\t\"enc\": \"-----BEGIN AGE ENCRYPTED FILE-----\\nYWdlLWVuY3J5cHRpb24ub3JnL3YxCi0+IFgyNTUxOSBldXRTK0oxYzROQmZ3Y3Jy\\nWUl5MFFJL2ZFazdnajYxcXBCTXZ1ekxiMFM0CjFmZjhZVTMrdnQ3Rjh3TWV1SzVF\\nejM4cUk5V0JmT2t1OHF1YkpiUnpXbmcKLS0tIHBPZ1JrWnlDSEUwUUZVYXdDdm5I\\ncFFnY2lnZXlsWFcveldsQm8vNUorTGsK+TpW5wdvBXVoyDlmlKtSH9zZb9nppxpk\\nvFMZZ338xdJIVdrt6SV2LQYbGIoPL6rN589NadtZGa4dNu8tEIfgwA==\\n-----END AGE ENCRYPTED FILE-----\\n\",\n\t\t\t\t\"recipient\": \"age1zx94f7hyxtlugw9uwt9l6x9rd5udu7qwfsk623ttges3mcfqppuss736eq\"\n\t\t\t}\n\t\t],\n\t\t\"lastmodified\": \"2026-12-05T19:19:54Z\",\n\t\t\"mac\": \"ENC[AES256_GCM,data:rAtO1VROccyuWD9vXFcTSHq6vR9FNY6kvm1KbZb3kO4kuJnJYXFNesJw/oS/jwtuJcvY6D7/dQjYWKnj9VRccGLx0CchgkvTP9J3XBXTuuS1awhie6pG47bbzwlc5YT9RdTo8NxQSr4dUy61gLU5KBX85cVEq+itaqCit69TLfo=,iv:42soCmc+ew1z7PaRhF0i1d3UPB+o/aT9EuHUg72dcbo=,tag:JaGy0iOXa7UeyqlB9XKiGQ==,type:str]\",\n\t\t\"unencrypted_suffix\": \"_unencrypted\",\n\t\t\"version\": \"3.13.3\"\n\t}\n}\n";
    const IDENTITY: &str =
        "AGE-SECRET-KEY-1N7M5P93A3KYRZX0ZMFTQY7FVVVUYD9M7HGP7VUP9GWN92HYSC6QQRMV0YZ";

    #[test]
    fn reads_what_sops_wrote() {
        let id = Identity::parse(IDENTITY).unwrap();
        let values = decrypt(FILE, &id).unwrap();
        assert_eq!(values["username"].expose(), "placeholder-user");
        assert_eq!(
            values["password"].expose(),
            "placeholder-pass with spaces \u{e9}"
        );
        assert_eq!(values["totp_unencrypted"].expose(), "plain");
        assert_eq!(
            extract(FILE, "username", &id).unwrap().expose(),
            "placeholder-user"
        );
        assert!(extract(FILE, "missing", &id).is_err());
    }

    #[test]
    fn refuses_other_keys_and_tampering() {
        let other = Identity::generate();
        let err = decrypt(FILE, &other).err().unwrap().to_string();
        assert!(err.contains("not encrypted to this box"), "{err}");
        let id = Identity::parse(IDENTITY).unwrap();
        // A plain value changed: the MAC no longer matches.
        let tampered = FILE.replace("\"plain\"", "\"plainX\"");
        let err = decrypt(&tampered, &id).err().unwrap().to_string();
        assert!(err.contains("MAC"), "{err}");
        // Two encrypted values swapped: their additional data (the key) no longer matches.
        let v: serde_json::Value = serde_json::from_str(FILE).unwrap();
        let (u, p) = (
            v["username"].as_str().unwrap(),
            v["password"].as_str().unwrap(),
        );
        let swapped = FILE.replace(u, "@@U@@").replace(p, u).replace("@@U@@", p);
        assert!(decrypt(&swapped, &id).is_err());
        assert!(decrypt("{}", &id).is_err());
    }
}
