//! The keys of the secrets path.
//!
//! - **Box identity**: this box's age X25519 identity, generated here for the user running `cy`
//!   and kept in `<state>/root/age.key` (`0600` in a `0700` directory). Only its recipient is
//!   ever printed. With `identity = "ssh-host-key"` the box decrypts with the machine's SSH host
//!   key instead, which is refused unless `cy` runs as root.
//! - **Owner signing key**: an ed25519 key that signs secret manifests, sealed with the owner's
//!   passphrase (Argon2id + ChaCha20-Poly1305) in `<state>/root/owner-signing.json`.
//! - **Owner identity**: the owner's age identity, kept in 1Password and read with `op read`
//!   only by owner commands.
//!
//! On macOS any process of the same user can read these files (K-4); the passphrase still keeps
//! agents from signing. `cy keychain migrate` moves the box identity into a Keychain item only
//! `cy` can read ([`super::root`]).

use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use argon2::Argon2;
use bech32::{Bech32, Hrp};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use ed25519_dalek::{SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{Error, IdentityMode, Result, Value, hex, unhex};

/// The box identity file, relative to the state directory.
pub const IDENTITY_FILE: &str = "root/age.key";
/// The sealed owner signing key, relative to the state directory.
pub const OWNER_KEY_FILE: &str = "root/owner-signing.json";
/// The SSH host key used in `ssh-host-key` mode.
pub const SSH_HOST_KEY: &str = "/etc/ssh/ssh_host_ed25519_key";

const IDENTITY_HRP: &str = "age-secret-key-";
const RECIPIENT_HRP: &str = "age";

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>> {
    let mut bytes = Zeroizing::new([0u8; N]);
    getrandom::fill(bytes.as_mut()).map_err(|e| Error::Failed(format!("no randomness: {e}")))?;
    Ok(bytes)
}

/// An age X25519 identity.
pub struct Identity {
    secret: Zeroizing<String>,
    recipient: String,
}

impl Identity {
    /// A new random identity.
    ///
    /// # Panics
    ///
    /// The system has no randomness source.
    #[must_use]
    pub fn generate() -> Self {
        let bytes = random::<32>().expect("system randomness");
        Self::from_bytes(&bytes)
    }

    fn from_bytes(bytes: &[u8; 32]) -> Self {
        let secret = x25519_dalek::StaticSecret::from(*bytes);
        let public = x25519_dalek::PublicKey::from(&secret);
        let identity = bech32::encode::<Bech32>(Hrp::parse_unchecked(IDENTITY_HRP), bytes)
            .expect("32 bytes fit in bech32")
            .to_uppercase();
        let recipient =
            bech32::encode::<Bech32>(Hrp::parse_unchecked(RECIPIENT_HRP), public.as_bytes())
                .expect("32 bytes fit in bech32");
        Self {
            secret: Zeroizing::new(identity),
            recipient,
        }
    }

    /// Parses the first `AGE-SECRET-KEY-1…` line of `text` (comments and blank lines skipped).
    ///
    /// # Errors
    ///
    /// No valid identity line; the error never quotes the text.
    pub fn parse(text: &str) -> Result<Self> {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .ok_or_else(|| Error::Failed("no age identity found".to_owned()))?;
        let (hrp, data) = bech32::decode(line)
            .ok()
            .filter(|_| line.starts_with("AGE-SECRET-KEY-1"))
            .ok_or_else(|| Error::Failed("not an age X25519 identity".to_owned()))?;
        let data = Zeroizing::new(data);
        let bytes: Zeroizing<[u8; 32]> = Zeroizing::new(
            data.as_slice()
                .try_into()
                .ok()
                .filter(|_| hrp.to_lowercase() == IDENTITY_HRP)
                .ok_or_else(|| Error::Failed("not an age X25519 identity".to_owned()))?,
        );
        Ok(Self::from_bytes(&bytes))
    }

    /// The public recipient, `age1…`.
    #[must_use]
    pub fn recipient(&self) -> &str {
        &self.recipient
    }

    /// The X25519 key pair, for decrypting inside `cy` ([`super::sopsfile`]).
    ///
    /// # Panics
    ///
    /// Never: the identity was validated when it was parsed or generated.
    #[must_use]
    pub fn x25519(&self) -> (x25519_dalek::StaticSecret, x25519_dalek::PublicKey) {
        let (_, data) = bech32::decode(&self.secret).expect("validated when parsed");
        let data = Zeroizing::new(data);
        let bytes: [u8; 32] = data.as_slice().try_into().expect("validated when parsed");
        let secret = x25519_dalek::StaticSecret::from(bytes);
        let public = x25519_dalek::PublicKey::from(&secret);
        (secret, public)
    }

    /// The identity text, for handing to sops (owner commands) or storing in the Keychain.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.secret
    }

    /// The identity in age's key-file format.
    #[must_use]
    pub fn to_file(&self) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "# public key: {}\n{}\n",
            self.recipient,
            self.secret.as_str()
        ))
    }
}

/// How this box decrypts.
pub enum BoxKey {
    /// A generated age identity.
    Age(Identity),
    /// The SSH host key at this path.
    SshHostKey(PathBuf),
}

impl BoxKey {
    /// The recipient this key decrypts for, when known without reading the host key.
    #[must_use]
    pub fn recipient(&self) -> Option<&str> {
        match self {
            Self::Age(id) => Some(id.recipient()),
            Self::SshHostKey(_) => None,
        }
    }
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Writes `bytes` to a new `0600` file at `path`, creating its directory `0700`.
///
/// # Errors
///
/// The file exists or cannot be written.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    if let Some(dir) = path.parent() {
        create_private_dir(dir).map_err(|e| Error::Failed(format!("{}: {e}", dir.display())))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| Error::Failed(format!("{}: {e}", path.display())))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| Error::Failed(format!("{}: {e}", path.display())))
}

/// Reads a protected file: a regular file (not a symlink) that neither group nor others can
/// access. `Ok(None)` when it does not exist.
///
/// # Errors
///
/// Loose permissions, a symlink, or a read error.
pub fn read_private(path: &Path) -> Result<Option<Zeroizing<String>>> {
    use std::os::unix::fs::PermissionsExt as _;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::Failed(format!("{}: {e}", path.display()))),
    };
    if !meta.file_type().is_file() {
        return Err(Error::Failed(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(Error::Failed(format!(
            "{} has mode {mode:o}; it must not be accessible to group or others (chmod 600)",
            path.display()
        )));
    }
    std::fs::read_to_string(path)
        .map(|t| Some(Zeroizing::new(t)))
        .map_err(|e| Error::Failed(format!("{}: {e}", path.display())))
}

/// This box's identity: from the Keychain root when the box uses one ([`super::root`]), else
/// from `root/age.key`, created there when `create` is set and none exists.
///
/// # Errors
///
/// No identity (and `create` unset), a Keychain root this `cy` cannot read, a protected-file
/// error, or an invalid identity file.
pub fn box_identity(state_dir: &Path, create: bool) -> Result<Identity> {
    if let Some(identity) = super::root::identity(state_dir)? {
        return Ok(identity);
    }
    file_identity(state_dir, create)
}

/// This box's identity from `root/age.key` only (never the Keychain root), created when
/// `create` is set and none exists.
///
/// # Errors
///
/// As [`box_identity`] for the file.
pub fn file_identity(state_dir: &Path, create: bool) -> Result<Identity> {
    let path = state_dir.join(IDENTITY_FILE);
    if let Some(text) = read_private(&path)? {
        return Identity::parse(&text)
            .map_err(|e| Error::Failed(format!("{}: {e}", path.display())));
    }
    if !create {
        return Err(Error::Failed(format!(
            "this box has no age identity yet ({}); run `cy box identity`",
            path.display()
        )));
    }
    let identity = Identity::generate();
    write_private(&path, identity.to_file().as_bytes())?;
    Ok(identity)
}

/// The key this box decrypts with under `mode`.
///
/// # Errors
///
/// `ssh-host-key` without root, or a box identity error.
pub fn box_key(state_dir: &Path, mode: IdentityMode) -> Result<BoxKey> {
    match mode {
        IdentityMode::Generated => box_identity(state_dir, false).map(BoxKey::Age),
        IdentityMode::SshHostKey => {
            if rustix::process::geteuid().is_root() {
                Ok(BoxKey::SshHostKey(PathBuf::from(SSH_HOST_KEY)))
            } else {
                Err(Error::Failed(
                    "identity mode `ssh-host-key` needs cy to run as root: it ties the SSH host \
                     key's exposure to cylinder; use the generated identity instead"
                        .to_owned(),
                ))
            }
        }
    }
}

/// Parses an ed25519 public key written as 64 hex characters.
///
/// # Errors
///
/// Not 32 bytes of hex, or not a valid curve point.
pub fn parse_verifying_key(text: &str) -> Result<VerifyingKey> {
    let bytes: [u8; 32] = unhex(text.trim())
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| Error::Failed("`owner_key` must be 64 hex characters".to_owned()))?;
    VerifyingKey::from_bytes(&bytes)
        .map_err(|_| Error::Failed("`owner_key` is not an ed25519 public key".to_owned()))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sealed {
    version: u32,
    public: String,
    salt: String,
    nonce: String,
    ciphertext: String,
}

fn derive(passphrase: &Value, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::default()
        .hash_password_into(passphrase.expose().as_bytes(), salt, key.as_mut())
        .map_err(|e| Error::Failed(format!("cannot derive the sealing key: {e}")))?;
    Ok(key)
}

/// Creates the owner signing key sealed with `passphrase`; returns its public key in hex.
///
/// # Errors
///
/// A key already exists, or it cannot be written.
pub fn create_owner_key(state_dir: &Path, passphrase: &Value) -> Result<String> {
    let path = state_dir.join(OWNER_KEY_FILE);
    if path.exists() {
        return Err(Error::Failed(format!(
            "an owner signing key already exists at {}",
            path.display()
        )));
    }
    let seed = random::<32>()?;
    let signing = SigningKey::from_bytes(&seed);
    let public = hex(signing.verifying_key().as_bytes());
    let salt = random::<16>()?;
    let nonce = random::<12>()?;
    let key = derive(passphrase, salt.as_ref())?;
    let sealed = ChaCha20Poly1305::new(Key::from_slice(key.as_ref()))
        .encrypt(
            Nonce::from_slice(nonce.as_ref()),
            Payload {
                msg: seed.as_ref(),
                aad: public.as_bytes(),
            },
        )
        .map_err(|_| Error::Failed("cannot seal the owner key".to_owned()))?;
    let record = Sealed {
        version: 1,
        public: public.clone(),
        salt: hex(salt.as_ref()),
        nonce: hex(nonce.as_ref()),
        ciphertext: hex(&sealed),
    };
    let text = serde_json::to_string_pretty(&record).map_err(|e| Error::Failed(e.to_string()))?;
    write_private(&path, text.as_bytes())?;
    Ok(public)
}

/// The owner signing key's public half in hex, without the passphrase.
///
/// # Errors
///
/// No key, or a protected-file error.
pub fn owner_public_key(state_dir: &Path) -> Result<String> {
    Ok(load_sealed(state_dir)?.public)
}

fn load_sealed(state_dir: &Path) -> Result<Sealed> {
    let path = state_dir.join(OWNER_KEY_FILE);
    let text = read_private(&path)?.ok_or_else(|| {
        Error::Failed(format!(
            "no owner signing key on this box ({}); run `cy secret owner-key init`",
            path.display()
        ))
    })?;
    serde_json::from_str(&text).map_err(|e| Error::Failed(format!("{}: {e}", path.display())))
}

/// Unseals the owner signing key with `passphrase`.
///
/// # Errors
///
/// No key, a malformed file, or a wrong passphrase.
pub fn unseal_owner_key(state_dir: &Path, passphrase: &Value) -> Result<SigningKey> {
    let sealed = load_sealed(state_dir)?;
    let bad = || Error::Failed(format!("{OWNER_KEY_FILE} is malformed"));
    let salt = unhex(&sealed.salt).ok_or_else(bad)?;
    let nonce = unhex(&sealed.nonce)
        .filter(|n| n.len() == 12)
        .ok_or_else(bad)?;
    let body = unhex(&sealed.ciphertext).ok_or_else(bad)?;
    let key = derive(passphrase, &salt)?;
    let seed = Zeroizing::new(
        ChaCha20Poly1305::new(Key::from_slice(key.as_ref()))
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &body,
                    aad: sealed.public.as_bytes(),
                },
            )
            .map_err(|_| Error::Failed("wrong passphrase for the owner signing key".to_owned()))?,
    );
    let seed: Zeroizing<[u8; 32]> = Zeroizing::new(seed.as_slice().try_into().map_err(|_| bad())?);
    let signing = SigningKey::from_bytes(&seed);
    if hex(signing.verifying_key().as_bytes()) != sealed.public {
        return Err(bad());
    }
    Ok(signing)
}

/// Where the owner's passphrase comes from.
#[derive(Debug, Clone, Default)]
pub struct PassphraseInput {
    /// A file whose first line is the passphrase; else the terminal.
    pub file: Option<PathBuf>,
}

impl PassphraseInput {
    /// Reads the passphrase; on a terminal, `confirm` asks twice.
    ///
    /// # Errors
    ///
    /// [`Error::Pending`] when there is no terminal and no file; an unreadable file; an empty or
    /// mismatched passphrase.
    pub fn read(&self, prompt: &str, confirm: bool) -> Result<Value> {
        let value = if let Some(file) = &self.file {
            let text = Zeroizing::new(
                std::fs::read_to_string(file)
                    .map_err(|e| Error::Failed(format!("{}: {e}", file.display())))?,
            );
            Value::new(text.lines().next().unwrap_or_default().to_owned())
        } else {
            let first = read_tty(&format!("{prompt}: "))?.ok_or_else(|| {
                Error::Pending(
                    "this needs the owner's passphrase: run it on a terminal or pass \
                     --passphrase-file"
                        .to_owned(),
                )
            })?;
            if confirm {
                let again = read_tty("Repeat it: ")?.unwrap_or_else(|| Value::new(String::new()));
                if again.expose() != first.expose() {
                    return Err(Error::Failed("the passphrases do not match".to_owned()));
                }
            }
            first
        };
        if value.expose().is_empty() {
            return Err(Error::Failed("the passphrase is empty".to_owned()));
        }
        Ok(value)
    }
}

/// Reads one line from the controlling terminal with echo off. `None` when there is no terminal
/// (or `CYLINDER_NO_TTY` is set, which only ever makes `cy` stricter).
///
/// # Errors
///
/// A terminal error after the terminal was opened.
pub fn read_tty(prompt: &str) -> Result<Option<Value>> {
    if std::env::var_os("CYLINDER_NO_TTY").is_some() {
        return Ok(None);
    }
    let Ok(tty) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
    else {
        return Ok(None);
    };
    let Ok(saved) = rustix::termios::tcgetattr(&tty) else {
        return Ok(None);
    };
    let mut quiet = saved.clone();
    quiet.local_modes.remove(rustix::termios::LocalModes::ECHO);
    rustix::termios::tcsetattr(&tty, rustix::termios::OptionalActions::Flush, &quiet)
        .map_err(|e| Error::Failed(format!("terminal: {e}")))?;
    let mut writer = &tty;
    let _ = write!(writer, "{prompt}");
    let _ = writer.flush();
    let mut line = Zeroizing::new(String::new());
    let read = std::io::BufReader::new(&tty).read_line(&mut line);
    let _ = rustix::termios::tcsetattr(&tty, rustix::termios::OptionalActions::Flush, &saved);
    let _ = writeln!(writer);
    read.map_err(|e| Error::Failed(format!("terminal: {e}")))?;
    Ok(Some(Value::new(
        line.trim_end_matches(['\n', '\r']).to_owned(),
    )))
}

/// Reads the owner's age identity from 1Password with `op read <reference>`.
///
/// # Errors
///
/// An invalid reference, `op` missing or failing, or output that is not an age identity.
pub fn owner_identity(op: &str, reference: &str) -> Result<Identity> {
    let valid = reference.starts_with("op://")
        && reference.len() <= 512
        && !reference.chars().any(|c| c.is_control() || c == ' ');
    if !valid {
        return Err(Error::Usage(
            "`owner_identity` must be an op:// reference without spaces".to_owned(),
        ));
    }
    let out = Command::new(op)
        .args(["read", "--no-newline", reference])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Error::Failed(format!("cannot run `{op}` (1Password CLI): {e}")))?;
    let stdout = Zeroizing::new(out.stdout);
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        return Err(Error::Failed(format!(
            "`{op} read` failed: {}",
            first.trim()
        )));
    }
    let text = Zeroizing::new(String::from_utf8_lossy(&stdout).into_owned());
    Identity::parse(&text).map_err(|e| {
        Error::Failed(format!(
            "the owner identity from 1Password is unusable: {e}"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_round_trips() {
        let id = Identity::generate();
        assert!(id.expose().starts_with("AGE-SECRET-KEY-1"));
        assert!(id.recipient().starts_with("age1"));
        let again = Identity::parse(&id.to_file()).unwrap();
        assert_eq!(again.recipient(), id.recipient());
        assert!(Identity::parse("# nothing\n").is_err());
        assert!(Identity::parse(id.recipient()).is_err());
    }

    #[test]
    fn owner_key_seals() {
        let dir = tempfile::tempdir().unwrap();
        let good = Value::new("correct horse".to_owned());
        let public = create_owner_key(dir.path(), &good).unwrap();
        assert_eq!(owner_public_key(dir.path()).unwrap(), public);
        let key = unseal_owner_key(dir.path(), &good).unwrap();
        assert_eq!(hex(key.verifying_key().as_bytes()), public);
        assert!(unseal_owner_key(dir.path(), &Value::new("wrong".to_owned())).is_err());
        assert!(create_owner_key(dir.path(), &good).is_err());
        assert_eq!(parse_verifying_key(&public).unwrap(), key.verifying_key());
        assert!(parse_verifying_key("00").is_err());
    }

    #[test]
    fn loose_files_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let id = box_identity(dir.path(), true).unwrap();
        let path = dir.path().join(IDENTITY_FILE);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            box_identity(dir.path(), false).unwrap().recipient(),
            id.recipient()
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = box_identity(dir.path(), false).err().unwrap();
        assert!(err.to_string().contains("mode 644"), "{err}");
    }
}
