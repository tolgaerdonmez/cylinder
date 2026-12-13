//! The `secrets` service: a job's granted keys, read from the resolved default branch.
//!
//! A secret key is the capability `secret:<owner>/<repo>/<file>/<key>#read`. The default
//! provider, [`SopsSecrets`], resolves the project's default-branch commit through
//! `project-source`, verifies the owner-signed manifest with the pinned owner key, checks each
//! needed file's ciphertext hash against it and decrypts the granted keys inside `cy` (the
//! whole file's MAC is checked; sops runs only for the SSH host key). A manifest older than the
//! highest serial this box has accepted is refused ([`super::serials`]). Keys a program binding
//! holds are refused here: only `cy exec` delivers them. It never runs `op`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ed25519_dalek::VerifyingKey;
use futures::future::BoxFuture;

use super::identity::{self, BoxKey};
use super::manifest;
use super::sops::{Key, Sops};
use super::{
    Error, IdentityMode, MANIFEST_FILE, Result, SIGNATURE_FILE, Value, check_file, check_key,
    relative_path, secret_path,
};
use crate::kernel::Capability;
use crate::project::{ProjectId, ProjectSource};

/// One granted secret key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SecretRef {
    /// The project.
    pub project: ProjectId,
    /// The secret file.
    pub file: String,
    /// The key in it.
    pub key: String,
}

impl SecretRef {
    /// The secret key a `secret:` capability names; `Ok(None)` for other providers.
    ///
    /// # Errors
    ///
    /// A `secret:` capability whose access is not `read` or whose resource does not split into
    /// project, file and key.
    pub fn from_capability(capability: &Capability) -> std::result::Result<Option<Self>, String> {
        if capability.provider() != "secret" {
            return Ok(None);
        }
        let bad = |why: &str| format!("invalid secret capability `{capability}`: {why}");
        if capability.access() != "read" {
            return Err(bad("the only access is `read`"));
        }
        let parts: Vec<&str> = capability.resource().split('/').collect();
        if parts.len() < 4 {
            return Err(bad("expected <owner>/<repo>/<file>/<key>"));
        }
        let project =
            ProjectId::parse(&format!("{}/{}", parts[0], parts[1])).map_err(|e| bad(&e))?;
        let file = parts[2..parts.len() - 1].join("/");
        let key = parts[parts.len() - 1].to_owned();
        check_file(&file).map_err(|e| bad(&e.to_string()))?;
        check_key(&key).map_err(|e| bad(&e.to_string()))?;
        Ok(Some(Self { project, file, key }))
    }

    /// `<file>/<key>`.
    #[must_use]
    pub fn name(&self) -> String {
        format!("{}/{}", self.file, self.key)
    }
}

/// The values a job may see, by `<file>/<key>`.
pub struct SecretSet {
    /// The project.
    pub project: ProjectId,
    /// The default-branch commit the values were read from.
    pub commit: String,
    /// Why that commit may be out of date (the project could not be fetched), if it may.
    pub stale: Option<String>,
    /// The serial of the signed manifest the values were checked against (0 when no key was
    /// read, or the manifest predates serials).
    pub serial: u64,
    values: BTreeMap<String, Value>,
}

impl SecretSet {
    /// The value of `key` in `file`, if it was granted.
    #[must_use]
    pub fn get(&self, file: &str, key: &str) -> Option<&Value> {
        self.values.get(&format!("{file}/{key}"))
    }

    /// The `<file>/<key>` names, sorted.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.values.keys().cloned().collect()
    }

    /// How many values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// The secrets engine.
pub trait Secrets: Send + Sync {
    /// The values of the `granted` secret capabilities that belong to `project`. Capabilities
    /// of other providers and other projects are ignored.
    fn read(
        &self,
        project: &ProjectId,
        granted: &[Capability],
    ) -> BoxFuture<'static, std::result::Result<SecretSet, String>>;
}

cylinder_core::service!(pub dyn Secrets => "secrets", SecretsExt::secrets);

/// The default `secrets` provider: sops files verified against the owner-signed manifest.
#[derive(Clone)]
pub struct SopsSecrets {
    inner: Arc<Inner>,
}

struct Inner {
    source: Arc<dyn ProjectSource>,
    sops: Sops,
    state_dir: std::path::PathBuf,
    mode: IdentityMode,
    owner_key: Option<VerifyingKey>,
}

impl SopsSecrets {
    /// A provider reading through `source` with this box's key from `state_dir`. Without
    /// `owner_key` every read is refused.
    #[must_use]
    pub fn new(
        source: Arc<dyn ProjectSource>,
        sops: Sops,
        state_dir: std::path::PathBuf,
        mode: IdentityMode,
        owner_key: Option<VerifyingKey>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                source,
                sops,
                state_dir,
                mode,
                owner_key,
            }),
        }
    }
}

impl Inner {
    /// The Keychain root and its owner key, when the box has one: they are the authority then
    /// (the owner config is writable by any program of the same user).
    fn root(&self) -> Result<(Option<super::root::Root>, Option<VerifyingKey>)> {
        let root = match super::root::load(&self.state_dir)? {
            super::root::State::File => None,
            super::root::State::Ready(root) => Some(root),
            _ => Some(super::root::require(&self.state_dir)?),
        };
        let key = root
            .as_ref()
            .map(super::root::Root::owner_verifying_key)
            .transpose()?;
        Ok((root, key))
    }

    /// One key of a covered file. The age identity decrypts inside `cy`; only the SSH host key
    /// (root, Linux) goes through sops.
    fn decrypt(&self, key: &BoxKey, ciphertext: &str, r: &SecretRef) -> Result<Value> {
        match key {
            BoxKey::Age(id) => super::sopsfile::extract(ciphertext, &r.key, id),
            BoxKey::SshHostKey(_) => {
                self.sops
                    .extract(ciphertext, &relative_path(&r.file), &r.key, key_of(key))
            }
        }
    }

    async fn file(
        source: &dyn ProjectSource,
        project: &ProjectId,
        commit: &str,
        path: &str,
    ) -> Result<Option<String>> {
        source
            .file(project, commit, path)
            .await
            .map_err(Error::Failed)
    }

    /// The default branch's manifest at `commit`: signed by `owner_key`, for `project`, and
    /// not older than the highest serial this box has accepted (recorded when newer).
    async fn signed(
        &self,
        project: &ProjectId,
        commit: &str,
        owner_key: &VerifyingKey,
    ) -> Result<manifest::Manifest> {
        let source = &*self.source;
        let text = Self::file(source, project, commit, MANIFEST_FILE)
            .await?
            .ok_or_else(|| {
                Error::Failed(format!(
                    "{project} has no signed secrets manifest on its default branch"
                ))
            })?;
        let sig = Self::file(source, project, commit, SIGNATURE_FILE)
            .await?
            .ok_or_else(|| {
                Error::Failed(format!("{project}: the secrets manifest is not signed"))
            })?;
        let signed = manifest::verify(&text, &sig, owner_key)
            .map_err(|e| Error::Failed(format!("{project}: {e}")))?;
        if signed.project != project.as_str() {
            return Err(Error::Failed(format!(
                "{project}: the secrets manifest is for `{}`",
                signed.project
            )));
        }
        super::serials::admit(&self.state_dir, project.as_str(), signed.serial)?;
        Ok(signed)
    }

    async fn read_inner(&self, project: &ProjectId, granted: &[Capability]) -> Result<SecretSet> {
        let mut wanted = BTreeSet::new();
        for c in granted {
            if let Some(r) = SecretRef::from_capability(c).map_err(Error::Failed)?
                && &r.project == project
            {
                wanted.insert(r);
            }
        }
        let inputs = self
            .source
            .resolve(project, false)
            .await
            .map_err(|e| Error::Failed(format!("cannot resolve {project}: {e}")))?;
        let commit = inputs.commit;
        let stale = inputs.stale;
        if wanted.is_empty() {
            return Ok(SecretSet {
                project: project.clone(),
                commit,
                stale,
                serial: 0,
                values: BTreeMap::new(),
            });
        }
        let (root, root_key) = self.root()?;
        let owner_key = root_key
            .as_ref()
            .or(self.owner_key.as_ref())
            .ok_or_else(|| {
                Error::Failed(format!(
                    "no owner key is configured (`owner_key` under [plugins.{}.config]), so no \
                 secret file can be verified",
                    super::PLUGIN
                ))
            })?;
        let source = &*self.source;
        let signed = self.signed(project, &commit, owner_key).await?;
        refuse_bound(project, &wanted, &signed, root.as_ref())?;
        let key = match root {
            Some(root) => BoxKey::Age(root.identity),
            None => identity::box_key(&self.state_dir, self.mode)?,
        };
        let mut files: BTreeMap<String, String> = BTreeMap::new();
        let mut values = BTreeMap::new();
        for r in &wanted {
            if !files.contains_key(&r.file) {
                let ciphertext = Self::file(source, project, &commit, &secret_path(&r.file))
                    .await?
                    .ok_or_else(|| {
                        Error::Failed(format!(
                            "{project}: secret file `{}` does not exist",
                            r.file
                        ))
                    })?;
                if !signed.files.contains_key(&r.file) {
                    return Err(Error::Failed(format!(
                        "{project}: secret file `{}` is not covered by the owner-signed manifest",
                        r.file
                    )));
                }
                if !signed.covers(&r.file, ciphertext.as_bytes()) {
                    return Err(Error::Failed(format!(
                        "{project}: secret file `{}` does not match the owner-signed manifest \
                         (hash mismatch)",
                        r.file
                    )));
                }
                files.insert(r.file.clone(), ciphertext);
            }
            let ciphertext = &files[&r.file];
            let value = self
                .decrypt(&key, ciphertext, r)
                .map_err(|e| Error::Failed(format!("{project}: `{}`: {e}", r.name())))?;
            values.insert(r.name(), value);
        }
        Ok(SecretSet {
            project: project.clone(),
            commit,
            stale,
            serial: signed.serial,
            values,
        })
    }
}

/// Refuses keys a program binding holds, by the signed manifest or this box's Keychain pins
/// (pins survive an older manifest pushed back onto the default branch).
fn refuse_bound(
    project: &ProjectId,
    wanted: &BTreeSet<SecretRef>,
    signed: &manifest::Manifest,
    root: Option<&super::root::Root>,
) -> Result<()> {
    for r in wanted {
        let pinned = root.and_then(|root| root.bound_by(project.as_str(), &r.name()));
        let bound = signed.bound_by(&r.file, &r.key).map(|b| b.name.as_str());
        if let Some(binding) = bound.or(pinned) {
            return Err(Error::Failed(format!(
                "{project}: `{}` is bound to the program of binding `{binding}`; only \
                 `cy exec {project} {binding}` delivers it",
                r.name()
            )));
        }
    }
    Ok(())
}

/// One file of [`verify`].
#[derive(Debug, Clone, serde::Serialize)]
pub struct FileCheck {
    /// The secret file.
    pub name: String,
    /// `signed`, `hash-mismatch` or `missing`.
    pub status: String,
}

/// `cy secret verify`: the default branch's manifest and files, checked without decrypting.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Verification {
    /// The project.
    pub project: String,
    /// The resolved commit.
    pub commit: String,
    /// Why the inputs may be out of date.
    pub stale: Option<String>,
    /// The signed manifest's serial (0 before serials), when it verifies.
    pub serial: Option<u64>,
    /// The highest serial this box has accepted for the project, when known.
    pub seen: Option<u64>,
    /// Why the manifest is unusable, if it is.
    pub problem: Option<String>,
    /// The files the manifest names.
    pub files: Vec<FileCheck>,
}

impl Verification {
    /// Whether the manifest verifies and every file it names matches.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.problem.is_none() && self.files.iter().all(|f| f.status == "signed")
    }
}

/// Resolves `project` and checks its signed manifest and the files it names with `owner_key`,
/// and its serial against `seen`, the highest this box has accepted (nothing is recorded).
///
/// # Errors
///
/// The project cannot be resolved or a file cannot be read.
pub async fn verify(
    source: &dyn ProjectSource,
    project: &ProjectId,
    owner_key: Option<&VerifyingKey>,
    seen: Option<u64>,
) -> Result<Verification> {
    let inputs = source
        .resolve(project, false)
        .await
        .map_err(|e| Error::Failed(format!("cannot resolve {project}: {e}")))?;
    let mut out = Verification {
        project: project.to_string(),
        commit: inputs.commit.clone(),
        stale: inputs.stale,
        serial: None,
        seen,
        problem: None,
        files: Vec::new(),
    };
    let commit = inputs.commit;
    let signed = async {
        let key = owner_key.ok_or_else(|| {
            Error::Failed(format!(
                "no owner key is configured (`owner_key` under [plugins.{}.config])",
                super::PLUGIN
            ))
        })?;
        let text = Inner::file(source, project, &commit, MANIFEST_FILE)
            .await?
            .ok_or_else(|| Error::Failed("no secrets manifest on the default branch".to_owned()))?;
        let sig = Inner::file(source, project, &commit, SIGNATURE_FILE)
            .await?
            .ok_or_else(|| Error::Failed("the secrets manifest is not signed".to_owned()))?;
        let m = manifest::verify(&text, &sig, key)?;
        if m.project == project.as_str() {
            Ok(m)
        } else {
            Err(Error::Failed(format!(
                "the secrets manifest is for `{}`",
                m.project
            )))
        }
    }
    .await;
    match signed {
        Err(e) => out.problem = Some(e.to_string()),
        Ok(m) => {
            out.serial = Some(m.serial);
            if let Some(seen) = seen.filter(|s| m.serial < *s) {
                out.problem =
                    Some(super::serials::rollback(project.as_str(), m.serial, seen).to_string());
            }
            for name in m.files.keys() {
                let status = match Inner::file(source, project, &commit, &secret_path(name)).await?
                {
                    None => "missing",
                    Some(c) if m.covers(name, c.as_bytes()) => "signed",
                    Some(_) => "hash-mismatch",
                };
                out.files.push(FileCheck {
                    name: name.clone(),
                    status: status.to_owned(),
                });
            }
        }
    }
    Ok(out)
}

fn key_of(key: &BoxKey) -> Key<'_> {
    Key::from(key)
}

impl Secrets for SopsSecrets {
    fn read(
        &self,
        project: &ProjectId,
        granted: &[Capability],
    ) -> BoxFuture<'static, std::result::Result<SecretSet, String>> {
        let inner = Arc::clone(&self.inner);
        let project = project.clone();
        let granted = granted.to_vec();
        Box::pin(async move {
            inner
                .read_inner(&project, &granted)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(s: &str) -> Capability {
        Capability::parse(s).unwrap()
    }

    #[test]
    fn secret_capabilities() {
        let r = SecretRef::from_capability(&cap("secret:acme/app/agent/bedesten#read"))
            .unwrap()
            .unwrap();
        assert_eq!(r.project.as_str(), "acme/app");
        assert_eq!((r.file.as_str(), r.key.as_str()), ("agent", "bedesten"));
        let r = SecretRef::from_capability(&cap("secret:acme/app/prod/deploy/token#read"))
            .unwrap()
            .unwrap();
        assert_eq!((r.file.as_str(), r.key.as_str()), ("prod/deploy", "token"));
        assert!(
            SecretRef::from_capability(&cap("github:acme/app#contents=write"))
                .unwrap()
                .is_none()
        );
        for bad in [
            "secret:acme/app/bedesten#read",
            "secret:acme/app/agent/bedesten#write",
            "secret:acme/app/Agent/x#read",
            "secret:acme/app/agent/sops#read",
        ] {
            assert!(SecretRef::from_capability(&cap(bad)).is_err(), "{bad}");
        }
    }
}
