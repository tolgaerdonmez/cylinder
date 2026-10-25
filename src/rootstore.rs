//! The root store: this box's root material in protected files (requirements K-1, K-2, K-4).
//!
//! `state/root/` (mode `0700`) holds:
//!
//! - `app.json` - this box's GitHub App: id, client id, slug, the box it belongs to, its private
//!   key and client secret;
//! - `user.json` - the device-flow user access token and refresh token;
//! - `box.key` - 32 random bytes that seal tokens before they are journaled;
//! - `passphrase` - the argon2 hash of the owner's `strong` passphrase.
//!
//! Every file is `0600`, written atomically and refused on read when its permissions are loose.
//! There is no method that returns the App key: JWTs are signed here. On macOS v1 any process
//! running as the same user can read these files; this is a guardrail, not a boundary.

use std::path::{Path, PathBuf};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};

use crate::fsutil::{self, ProtectedError};
use crate::output::CyError;
use crate::redact::Secret;

const APP: &str = "app.json";
const USER: &str = "user.json";
const BOX_KEY: &str = "box.key";
const PASSPHRASE: &str = "passphrase";
const USER_LOCK: &str = "user.lock";

/// A box's GitHub App, as stored.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppRecord {
    /// The box this App belongs to.
    #[serde(rename = "box")]
    pub box_name: String,
    /// The App id.
    pub app_id: u64,
    /// The App slug.
    pub slug: String,
    /// The OAuth client id (also the JWT issuer).
    pub client_id: String,
    /// The App's page.
    pub html_url: Option<String>,
    /// The client secret (for user-token refresh).
    pub client_secret: Secret,
    /// The private key, PEM.
    pub key_pem: Secret,
    /// When it was stored (unix ms).
    pub stored_at: i64,
}

/// What callers may see of the App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInfo {
    /// The box this App belongs to.
    #[serde(rename = "box")]
    pub box_name: String,
    /// The App id.
    pub app_id: u64,
    /// The App slug.
    pub slug: String,
    /// The OAuth client id.
    pub client_id: String,
    /// The App's page.
    pub html_url: Option<String>,
}

/// The device-flow user token, as stored.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserToken {
    /// The user access token.
    pub access_token: Secret,
    /// When it expires (unix ms).
    pub expires_at: i64,
    /// The single-use refresh token.
    pub refresh_token: Option<Secret>,
    /// When the refresh token expires (unix ms).
    pub refresh_expires_at: Option<i64>,
    /// The developer's login, once known.
    pub login: Option<String>,
    /// When it was stored (unix ms).
    pub stored_at: i64,
}

#[derive(Serialize)]
struct Claims<'a> {
    iat: i64,
    exp: i64,
    iss: &'a str,
}

fn protected(e: ProtectedError) -> CyError {
    match e {
        ProtectedError::Missing(path) => CyError::new(
            "rootstore.missing",
            format!("{} does not exist", path.display()),
        ),
        ProtectedError::Unprotected { path, reason } => CyError::new(
            "rootstore.unprotected",
            format!("{} is refused: {reason}", path.display()),
        )
        .hint("root material must be a regular file owned by you with mode 0600"),
        ProtectedError::Io { path, source } => {
            CyError::new("rootstore.io", format!("{}: {source}", path.display()))
        }
    }
}

/// The root store directory of a state directory.
#[must_use]
pub fn dir_of(state_dir: &Path) -> PathBuf {
    state_dir.join("root")
}

/// The root store.
#[derive(Debug, Clone)]
pub struct RootStore {
    dir: PathBuf,
}

impl cylinder_core::Service for RootStore {
    const NAME: &'static str = "rootstore";
}

impl RootStore {
    /// The root store under `state_dir`.
    #[must_use]
    pub fn new(state_dir: &Path) -> Self {
        Self {
            dir: dir_of(state_dir),
        }
    }

    /// The lock that serializes user-token refreshes on this box.
    #[must_use]
    pub fn user_lock_path(&self) -> PathBuf {
        self.dir.join(USER_LOCK)
    }

    fn read_json<T: for<'de> Deserialize<'de>>(&self, name: &str) -> Result<Option<T>, CyError> {
        match fsutil::read_protected(&self.dir.join(name)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
                CyError::new(
                    "rootstore.corrupt",
                    format!("{}: {e}", self.dir.join(name).display()),
                )
            }),
            Err(ProtectedError::Missing(_)) => Ok(None),
            Err(e) => Err(protected(e)),
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), CyError> {
        fsutil::private_dir(&self.dir).map_err(CyError::internal)?;
        fsutil::write_atomic(&self.dir.join(name), bytes, 0o600).map_err(CyError::internal)
    }

    fn write_json<T: Serialize>(&self, name: &str, value: &T) -> Result<(), CyError> {
        let bytes = serde_json::to_vec_pretty(value).map_err(CyError::internal)?;
        self.write(name, &bytes)
    }

    /// Stores this box's App.
    ///
    /// # Errors
    ///
    /// A filesystem error.
    pub fn put_app(&self, app: &AppRecord) -> Result<(), CyError> {
        self.write_json(APP, app)
    }

    fn app_record(&self) -> Result<Option<AppRecord>, CyError> {
        self.read_json(APP)
    }

    /// The stored App, without its key or secret.
    ///
    /// # Errors
    ///
    /// A refused or corrupt file.
    pub fn app(&self) -> Result<Option<AppInfo>, CyError> {
        Ok(self.app_record()?.map(|a| AppInfo {
            box_name: a.box_name,
            app_id: a.app_id,
            slug: a.slug,
            client_id: a.client_id,
            html_url: a.html_url,
        }))
    }

    /// The App for `box_name`, refusing an App recorded for another box.
    ///
    /// # Errors
    ///
    /// `github.not_imported` or `github.wrong_box`.
    pub fn app_for(&self, box_name: &str) -> Result<AppInfo, CyError> {
        let app = self.app()?.ok_or_else(|| {
            CyError::new("github.not_imported", "this box has no GitHub App").hint(
                "run `cy github import` with the App's metadata and key, or `cy github setup`",
            )
        })?;
        if app.box_name != box_name {
            return Err(CyError::new(
                "github.wrong_box",
                format!(
                    "the stored App `{}` belongs to box `{}`, not `{box_name}`",
                    app.slug, app.box_name
                ),
            )
            .hint("each box mints only with its own App; set it up on this box"));
        }
        Ok(app)
    }

    /// Signs an App JWT for `box_name` at `now_secs` (`iat` 60 s back, `exp` 9 min ahead).
    ///
    /// # Errors
    ///
    /// No App, another box's App, or an unusable key.
    pub fn sign_app_jwt(&self, box_name: &str, now_secs: i64) -> Result<Secret, CyError> {
        self.app_for(box_name)?;
        let app = self
            .app_record()?
            .ok_or_else(|| CyError::new("github.not_imported", "this box has no GitHub App"))?;
        sign_jwt(&app.key_pem, &app.client_id, now_secs)
    }

    /// Replaces the stored App's private key (for `box_name`); returns when the previous key was
    /// stored (unix ms).
    ///
    /// # Errors
    ///
    /// No App, another box's App, or a filesystem error.
    pub fn replace_key(
        &self,
        box_name: &str,
        key_pem: Secret,
        now_ms: i64,
    ) -> Result<i64, CyError> {
        self.app_for(box_name)?;
        let mut app = self
            .app_record()?
            .ok_or_else(|| CyError::new("github.not_imported", "this box has no GitHub App"))?;
        let previous = app.stored_at;
        app.key_pem = key_pem;
        app.stored_at = now_ms;
        self.put_app(&app)?;
        Ok(previous)
    }

    /// The App's client secret, for user-token refresh.
    ///
    /// # Errors
    ///
    /// No App or another box's App.
    pub fn client_secret(&self, box_name: &str) -> Result<Secret, CyError> {
        self.app_for(box_name)?;
        Ok(self
            .app_record()?
            .ok_or_else(|| CyError::new("github.not_imported", "this box has no GitHub App"))?
            .client_secret)
    }

    /// The stored user token.
    ///
    /// # Errors
    ///
    /// A refused or corrupt file.
    pub fn user(&self) -> Result<Option<UserToken>, CyError> {
        self.read_json(USER)
    }

    /// Stores the user token (atomically: a reader sees the old or the new one).
    ///
    /// # Errors
    ///
    /// A filesystem error.
    pub fn put_user(&self, token: &UserToken) -> Result<(), CyError> {
        self.write_json(USER, token)
    }

    fn box_key(&self) -> Result<Key, CyError> {
        let path = self.dir.join(BOX_KEY);
        let bytes = match fsutil::read_protected(&path) {
            Ok(bytes) => bytes,
            Err(ProtectedError::Missing(_)) => {
                let _lock =
                    fsutil::lock(&self.dir.join("box.key.lock")).map_err(CyError::internal)?;
                match fsutil::read_protected(&path) {
                    Ok(bytes) => bytes,
                    Err(ProtectedError::Missing(_)) => {
                        let mut key = vec![0u8; 32];
                        getrandom::fill(&mut key).map_err(CyError::internal)?;
                        self.write(BOX_KEY, &key)?;
                        key
                    }
                    Err(e) => return Err(protected(e)),
                }
            }
            Err(e) => return Err(protected(e)),
        };
        if bytes.len() != 32 {
            return Err(CyError::new("rootstore.corrupt", "box.key is not 32 bytes"));
        }
        Ok(*Key::from_slice(&bytes))
    }

    /// Seals `value` with the box key; the result is hex (nonce, then ciphertext).
    ///
    /// # Errors
    ///
    /// The box key cannot be read or created.
    pub fn seal(&self, value: &Secret) -> Result<String, CyError> {
        let cipher = ChaCha20Poly1305::new(&self.box_key()?);
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(CyError::internal)?;
        let sealed = cipher
            .encrypt(Nonce::from_slice(&nonce), value.expose().as_bytes())
            .map_err(|_| CyError::internal("sealing failed"))?;
        Ok(format!("{}{}", fsutil::hex(&nonce), fsutil::hex(&sealed)))
    }

    /// Opens a value sealed by [`RootStore::seal`].
    ///
    /// # Errors
    ///
    /// Bad hex, a wrong key or tampered ciphertext.
    pub fn unseal(&self, sealed: &str) -> Result<Secret, CyError> {
        let bytes = fsutil::unhex(sealed)
            .filter(|b| b.len() > 12)
            .ok_or_else(|| CyError::new("rootstore.sealed", "sealed value is malformed"))?;
        let cipher = ChaCha20Poly1305::new(&self.box_key()?);
        let plain = cipher
            .decrypt(Nonce::from_slice(&bytes[..12]), &bytes[12..])
            .map_err(|_| CyError::new("rootstore.sealed", "sealed value does not open"))?;
        let text = String::from_utf8(plain)
            .map_err(|_| CyError::new("rootstore.sealed", "sealed value is not text"))?;
        Ok(Secret::new(text))
    }

    /// Stores the argon2 hash of the owner's passphrase.
    ///
    /// # Errors
    ///
    /// A hashing or filesystem error.
    pub fn set_passphrase(&self, passphrase: &Secret) -> Result<(), CyError> {
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).map_err(CyError::internal)?;
        let salt = SaltString::encode_b64(&salt).map_err(CyError::internal)?;
        let hash = argon2::Argon2::default()
            .hash_password(passphrase.expose().as_bytes(), &salt)
            .map_err(CyError::internal)?
            .to_string();
        self.write(PASSPHRASE, hash.as_bytes())
    }

    /// Whether `passphrase` matches the stored hash.
    ///
    /// # Errors
    ///
    /// No passphrase is set, or the hash file is refused (loose permissions) or corrupt.
    pub fn verify_passphrase(&self, passphrase: &Secret) -> Result<bool, CyError> {
        let bytes = fsutil::read_protected(&self.dir.join(PASSPHRASE)).map_err(|e| match e {
            ProtectedError::Missing(_) => {
                CyError::new("approval.no_passphrase", "no owner passphrase is set")
                    .hint("run `cy passphrase set` at a terminal")
            }
            other => protected(other),
        })?;
        let text = String::from_utf8(bytes)
            .map_err(|_| CyError::new("rootstore.corrupt", "passphrase hash is not text"))?;
        let hash = PasswordHash::new(text.trim())
            .map_err(|e| CyError::new("rootstore.corrupt", format!("passphrase hash: {e}")))?;
        Ok(argon2::Argon2::default()
            .verify_password(passphrase.expose().as_bytes(), &hash)
            .is_ok())
    }

    /// The passphrase hash file.
    #[must_use]
    pub fn passphrase_path(&self) -> PathBuf {
        self.dir.join(PASSPHRASE)
    }

    /// The stored passphrase hash (PHC string), to send to another box of the same owner.
    ///
    /// # Errors
    ///
    /// A refused or corrupt file.
    pub fn passphrase_hash(&self) -> Result<Option<String>, CyError> {
        match fsutil::read_protected(&self.dir.join(PASSPHRASE)) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(|t| Some(t.trim().to_owned()))
                .map_err(|_| CyError::new("rootstore.corrupt", "passphrase hash is not text")),
            Err(ProtectedError::Missing(_)) => Ok(None),
            Err(e) => Err(protected(e)),
        }
    }

    /// Stores a passphrase hash received from the owner's machine.
    ///
    /// # Errors
    ///
    /// Not an argon2 hash, or a filesystem error.
    pub fn put_passphrase_hash(&self, hash: &str) -> Result<(), CyError> {
        check_passphrase_hash(hash)?;
        self.write(PASSPHRASE, hash.trim().as_bytes())
    }
}

/// Signs an App JWT with `key_pem` for the App `client_id` at `now_secs` (`iat` 60 s back, `exp`
/// 9 min ahead).
///
/// # Errors
///
/// An unusable key.
pub fn sign_jwt(key_pem: &Secret, client_id: &str, now_secs: i64) -> Result<Secret, CyError> {
    let key = jsonwebtoken::EncodingKey::from_rsa_pem(key_pem.expose().as_bytes())
        .map_err(|e| CyError::new("github.bad_key", format!("App private key: {e}")))?;
    let claims = Claims {
        iat: now_secs - 60,
        exp: now_secs + 540,
        iss: client_id,
    };
    let jwt = jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
        &claims,
        &key,
    )
    .map_err(|e| CyError::new("github.bad_key", format!("signing the App JWT: {e}")))?;
    Ok(Secret::new(jwt))
}

/// Checks that `key_pem` is an RSA private key in PEM.
///
/// # Errors
///
/// `github.bad_key`.
pub fn check_key(key_pem: &Secret) -> Result<(), CyError> {
    jsonwebtoken::EncodingKey::from_rsa_pem(key_pem.expose().as_bytes())
        .map(drop)
        .map_err(|e| {
            CyError::new(
                "github.bad_key",
                format!("not an RSA private key in PEM: {e}"),
            )
        })
}

/// Checks that `hash` is an argon2 PHC string.
///
/// # Errors
///
/// `rootstore.corrupt`.
pub fn check_passphrase_hash(hash: &str) -> Result<(), CyError> {
    let parsed = PasswordHash::new(hash.trim())
        .map_err(|e| CyError::new("rootstore.corrupt", format!("passphrase hash: {e}")))?;
    if parsed.algorithm.as_str().starts_with("argon2") {
        Ok(())
    } else {
        Err(CyError::new(
            "rootstore.corrupt",
            "the passphrase hash is not an argon2 hash",
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn seal_round_trip_and_tamper() {
        let dir = tempfile::tempdir().unwrap();
        let store = RootStore::new(dir.path());
        let sealed = store.seal(&Secret::new("ghs_sealme_0123456789")).unwrap();
        assert!(!sealed.contains("sealme"));
        assert_eq!(
            store.unseal(&sealed).unwrap().expose(),
            "ghs_sealme_0123456789"
        );
        let mut tampered = sealed.clone();
        tampered.replace_range(30..32, if &sealed[30..32] == "00" { "11" } else { "00" });
        assert!(store.unseal(&tampered).is_err());
    }

    #[test]
    fn passphrase_verify_and_loose_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = RootStore::new(dir.path());
        store.set_passphrase(&Secret::new("correct horse")).unwrap();
        assert!(
            store
                .verify_passphrase(&Secret::new("correct horse"))
                .unwrap()
        );
        assert!(
            !store
                .verify_passphrase(&Secret::new("wrong horse!"))
                .unwrap()
        );
        std::fs::set_permissions(
            store.passphrase_path(),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let e = store
            .verify_passphrase(&Secret::new("correct horse"))
            .unwrap_err();
        assert_eq!(e.code, "rootstore.unprotected");
    }
}
