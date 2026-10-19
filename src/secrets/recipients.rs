//! `.cylinder/recipients.toml`: who each secret file is encrypted to.
//!
//! ```toml
//! project = "acme/app"
//! owner = "age1…"
//!
//! [box.mac]
//! recipient = "age1…"              # or "ssh-ed25519 AAAA…"
//!
//! [file."agent"]
//! boxes = ["mac", "devbox"]
//!
//! [file."prod/deploy"]
//! boxes = []                        # production files are owner-only
//! ```
//!
//! Every recipient is validated before it can reach `.sops.yaml`, which is generated from this
//! file and never edited by hand.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use cylinder_core::ConfigSet;
use serde::{Deserialize, Serialize};

use super::{Error, Result, check_box, check_file, is_prod, relative_path, usage};
use crate::project::ProjectId;

/// A registered box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoxEntry {
    /// Its age recipient or `ssh-ed25519` public key.
    pub recipient: String,
}

/// A secret file's recipients beyond the owner.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    /// The boxes it is encrypted to, sorted.
    #[serde(default)]
    pub boxes: BTreeSet<String>,
}

/// The parsed `recipients.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipients {
    /// The project, `owner/repo`.
    pub project: String,
    /// The owner's recipient.
    pub owner: String,
    /// Registered boxes by name.
    #[serde(default, rename = "box")]
    pub boxes: BTreeMap<String, BoxEntry>,
    /// Secret files by name.
    #[serde(default, rename = "file")]
    pub files: BTreeMap<String, FileEntry>,
}

/// Checks a recipient: an age X25519 recipient (`age1…`, bech32-checked) or an `ssh-ed25519`
/// public key without a comment.
///
/// # Errors
///
/// [`Error::Usage`] naming the problem.
pub fn check_recipient(recipient: &str) -> Result<()> {
    let ok = if recipient.starts_with("age1") {
        recipient
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && bech32::decode(recipient)
                .is_ok_and(|(hrp, data)| hrp.as_str() == "age" && data.len() == 32)
    } else if let Some(key) = recipient.strip_prefix("ssh-ed25519 ") {
        !key.is_empty()
            && key.len() <= 128
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    } else {
        false
    };
    if ok {
        Ok(())
    } else {
        Err(usage(format!(
            "invalid recipient `{}`: expected an age X25519 recipient (age1…) or `ssh-ed25519 \
             <key>` without a comment",
            super::shown(recipient)
        )))
    }
}

/// Escapes a file path for a sops `path_regex`; names are `[a-z0-9._/-]`, so only `.` needs it.
fn regex(path: &str) -> String {
    format!("^{}$", path.replace('.', "\\."))
}

impl Recipients {
    /// A new recipients file for `project` with the owner's recipient.
    ///
    /// # Errors
    ///
    /// An invalid project or recipient.
    pub fn new(project: &str, owner: &str) -> Result<Self> {
        let r = Self {
            project: project.to_owned(),
            owner: owner.to_owned(),
            boxes: BTreeMap::new(),
            files: BTreeMap::new(),
        };
        r.validate()?;
        Ok(r)
    }

    /// Parses and validates `recipients.toml`; `label` names the file in errors.
    ///
    /// # Errors
    ///
    /// A syntax error located by file and line, or a validation error.
    pub fn parse(label: &str, text: &str) -> Result<Self> {
        let set = ConfigSet::from_sources(&[(label, text)]).map_err(|e| usage(e.to_string()))?;
        let r: Self = set.get("").map_err(|e| usage(e.to_string()))?;
        r.validate().map_err(|e| usage(format!("{label}: {e}")))?;
        Ok(r)
    }

    /// Checks every name, recipient and box reference, and that production files list no box.
    ///
    /// # Errors
    ///
    /// [`Error::Usage`] naming the first problem.
    pub fn validate(&self) -> Result<()> {
        ProjectId::parse(&self.project).map_err(usage)?;
        check_recipient(&self.owner)?;
        for (name, entry) in &self.boxes {
            check_box(name)?;
            check_recipient(&entry.recipient)?;
        }
        for (name, entry) in &self.files {
            check_file(name)?;
            if is_prod(name) && !entry.boxes.is_empty() {
                return Err(usage(format!(
                    "`{name}` is a production file: only the owner may decrypt it, so it lists \
                     no box"
                )));
            }
            if let Some(unknown) = entry.boxes.iter().find(|b| !self.boxes.contains_key(*b)) {
                return Err(usage(format!(
                    "`{name}` lists box `{unknown}`, which is not registered"
                )));
            }
        }
        Ok(())
    }

    /// The project.
    ///
    /// # Errors
    ///
    /// The project name is invalid (never after [`Self::validate`]).
    pub fn project_id(&self) -> Result<ProjectId> {
        ProjectId::parse(&self.project).map_err(Error::Failed)
    }

    /// The file as TOML.
    ///
    /// # Errors
    ///
    /// Serialization failed.
    pub fn to_toml(&self) -> Result<String> {
        toml::to_string(self)
            .map(|t| format!("# Who each secret file is encrypted to. Managed by cy.\n{t}"))
            .map_err(|e| Error::Failed(format!("cannot write recipients.toml: {e}")))
    }

    /// The recipients of `file`: the owner, then its boxes in name order.
    #[must_use]
    pub fn recipients_for(&self, file: &str) -> Vec<&str> {
        let mut out = vec![self.owner.as_str()];
        if let Some(entry) = self.files.get(file) {
            out.extend(
                entry
                    .boxes
                    .iter()
                    .filter_map(|b| self.boxes.get(b))
                    .map(|b| b.recipient.as_str()),
            );
        }
        out
    }

    /// The files that list `name`.
    #[must_use]
    pub fn files_of(&self, name: &str) -> Vec<String> {
        self.files
            .iter()
            .filter(|(_, e)| e.boxes.contains(name))
            .map(|(f, _)| f.clone())
            .collect()
    }

    /// Adds `boxes` to `file`, creating its entry.
    ///
    /// # Errors
    ///
    /// The file is a production file, or a box is not registered.
    pub fn allow(&mut self, file: &str, boxes: &[String]) -> Result<()> {
        check_file(file)?;
        let entry = self.files.entry(file.to_owned()).or_default();
        entry.boxes.extend(boxes.iter().cloned());
        self.validate()
    }

    /// The generated `.sops.yaml`: one rule per file, matched relative to `.cylinder/`.
    #[must_use]
    pub fn sops_config(&self) -> String {
        let mut out =
            String::from("# Generated by cy from recipients.toml. Do not edit.\ncreation_rules:\n");
        if self.files.is_empty() {
            return out.replace("creation_rules:\n", "creation_rules: []\n");
        }
        for file in self.files.keys() {
            let _ = write!(
                out,
                "  - path_regex: '{}'\n    age: '{}'\n",
                regex(&relative_path(file)),
                self.recipients_for(file).join(",")
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::identity::Identity;

    fn sample() -> Recipients {
        let mut r = Recipients::new("acme/app", Identity::generate().recipient()).unwrap();
        r.boxes.insert(
            "mac".to_owned(),
            BoxEntry {
                recipient: Identity::generate().recipient().to_owned(),
            },
        );
        r
    }

    #[test]
    fn recipients_are_checked() {
        let id = Identity::generate();
        assert!(check_recipient(id.recipient()).is_ok());
        assert!(check_recipient("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIB+x/y=").is_ok());
        let mut flipped = id.recipient().to_owned();
        let last = flipped.pop().unwrap();
        flipped.push(if last == 'q' { 'p' } else { 'q' });
        for bad in [
            flipped.as_str(),
            "age1",
            "ssh-rsa AAAA",
            "ssh-ed25519 AAAA comment",
            "ssh-ed25519 AAAA\n  - path_regex: .*",
            "age1x,age1y",
            "",
        ] {
            assert!(check_recipient(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn prod_files_list_no_box() {
        let mut r = sample();
        assert!(r.allow("agent", &["mac".to_owned()]).is_ok());
        assert!(r.allow("prod/deploy", &["mac".to_owned()]).is_err());
        assert!(r.allow("other", &["nope".to_owned()]).is_err());
    }

    #[test]
    fn round_trip_and_config() {
        let mut r = sample();
        r.allow("agent", &["mac".to_owned()]).unwrap();
        r.allow("prod/deploy", &[]).unwrap();
        let text = r.to_toml().unwrap();
        assert_eq!(Recipients::parse("recipients.toml", &text).unwrap(), r);
        let config = r.sops_config();
        assert!(
            config.contains("path_regex: '^secrets/agent\\.sops\\.json$'"),
            "{config}"
        );
        assert!(config.contains(&format!("age: '{},{}'", r.owner, r.boxes["mac"].recipient)));
        assert!(config.contains(&format!(
            "path_regex: '^secrets/prod/deploy\\.sops\\.json$'\n    age: '{}'\n",
            r.owner
        )));
    }

    #[test]
    fn parse_errors_are_located() {
        let err = Recipients::parse("r.toml", "project = \"acme/app\"\nowner = 3\n").unwrap_err();
        assert!(err.to_string().contains("r.toml"), "{err}");
        let err =
            Recipients::parse("r.toml", "project = \"acme/app\"\nowner = \"x\"\n").unwrap_err();
        assert!(err.to_string().contains("invalid recipient"), "{err}");
    }
}
