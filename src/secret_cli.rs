//! `cy box …` and `cy secret …`: the secrets commands of the `cy` binary.

use std::io::{IsTerminal as _, Read as _};
use std::path::{Path, PathBuf};

use clap::Subcommand;
use cylinder_core::Cause;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::app::App;
use crate::host::Host;
use crate::project::ProjectId;
use crate::secrets::identity::{self, PassphraseInput};
use crate::secrets::owner::{Checkout, Report, Tools};
use crate::secrets::sops::Sops;
use crate::secrets::{self, Error, SecretsConfig, Value, service};
use crate::state;

/// `cy box`.
#[derive(Debug, Subcommand)]
pub enum BoxCommand {
    /// Print this box's age recipient, creating its identity if needed (the identity itself is
    /// never printed).
    Identity,
    /// Register a box's recipient in a checkout and allow it on secret files (owner).
    Add {
        /// The box name.
        name: String,
        /// Its age recipient (`age1…`) or `ssh-ed25519` public key.
        #[arg(long)]
        recipient: String,
        /// Secret files the box may decrypt.
        #[arg(long = "file")]
        files: Vec<String>,
        #[command(flatten)]
        owner: OwnerArgs,
    },
    /// Remove a box from every secret file, rotate their data keys and list the values to
    /// rotate at their source (owner).
    Remove {
        /// The box name.
        name: String,
        #[command(flatten)]
        owner: OwnerArgs,
    },
}

/// `cy secret`.
#[derive(Debug, Subcommand)]
pub enum SecretCommand {
    /// Create `.cylinder/recipients.toml` in a checkout.
    Init {
        /// The project (`owner/repo`).
        #[arg(long)]
        project: String,
        /// The owner's age recipient.
        #[arg(long)]
        owner: String,
        /// The checkout (default: the current directory).
        #[arg(long, default_value = ".")]
        repo_dir: PathBuf,
    },
    /// The owner signing key for secret manifests.
    #[command(subcommand)]
    OwnerKey(OwnerKeyCommand),
    /// Set a value from stdin (or the terminal, without echo) and sign the manifest (owner).
    Set {
        /// The secret file, such as `agent`.
        file: String,
        /// The key in it.
        key: String,
        #[command(flatten)]
        owner: OwnerArgs,
    },
    /// Allow boxes to decrypt a secret file and sign the manifest (owner).
    Allow {
        /// The secret file.
        file: String,
        /// The boxes.
        #[arg(long = "box", required = true)]
        boxes: Vec<String>,
        #[command(flatten)]
        owner: OwnerArgs,
    },
    /// List secret files, their keys and boxes - names only, never values.
    List {
        /// The checkout (default: the current directory).
        #[arg(long, default_value = ".")]
        repo_dir: PathBuf,
    },
    /// Check a project's default-branch manifest and files against the owner key, without
    /// decrypting.
    Verify {
        /// The project (`owner/repo`).
        project: String,
    },
}

/// `cy secret owner-key`.
#[derive(Debug, Subcommand)]
pub enum OwnerKeyCommand {
    /// Create the owner signing key, sealed with a passphrase, and print its public key.
    Init {
        /// Read the passphrase from the first line of this file instead of the terminal.
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
}

/// The arguments every owner write takes.
#[derive(Debug, clap::Args)]
pub struct OwnerArgs {
    /// The checkout (default: the current directory).
    #[arg(long, default_value = ".")]
    pub(crate) repo_dir: PathBuf,
    /// Read the owner passphrase from the first line of this file instead of the terminal.
    #[arg(long)]
    pub(crate) passphrase_file: Option<PathBuf>,
}

pub(crate) fn config(owner: &crate::policy::Owner) -> Result<SecretsConfig, Error> {
    owner
        .config
        .get(&format!("plugins.{}.config", secrets::PLUGIN))
        .map_err(|e| Error::Failed(e.to_string()))
}

pub(crate) fn tools(app: &App, passphrase_file: Option<PathBuf>) -> Result<Tools, Error> {
    Ok(Tools::new(
        app.state_dir.clone(),
        config(&app.config.owner)?,
        PassphraseInput {
            file: passphrase_file,
        },
    ))
}

pub(crate) fn audit(
    dir: &Path,
    action: &str,
    subject: &str,
    data: &serde_json::Value,
) -> Result<(), Error> {
    let journal = state::open(dir)?;
    journal
        .store()
        .write(|tx| tx.audit(&Cause::new(secrets::PLUGIN), action, subject, data))
        .map_err(|e| Error::Failed(format!("audit: {e}")))
}

pub(crate) fn print<T: Serialize>(json: bool, value: &T, text: impl FnOnce()) -> Result<(), Error> {
    if json {
        println!(
            "{}",
            serde_json::to_string(value).map_err(|e| Error::Failed(e.to_string()))?
        );
    } else {
        text();
    }
    Ok(())
}

pub(crate) fn print_report(json: bool, report: &Report) -> Result<(), Error> {
    print(json, report, || {
        println!("project: {}", report.project);
        let list = |v: &[String]| {
            if v.is_empty() {
                "none".to_owned()
            } else {
                v.join(", ")
            }
        };
        println!("written: {}", list(&report.written));
        println!("signed: {}", list(&report.signed));
        if !report.unsigned.is_empty() {
            println!("unsigned: {}", list(&report.unsigned));
        }
        if !report.rotate.is_empty() {
            println!("rotate at the source:");
            for r in &report.rotate {
                println!("  {r}");
            }
        }
        for note in &report.notes {
            println!("note: {note}");
        }
    })
}

fn report_audit(
    dir: &Path,
    action: &str,
    report: &Report,
    extra: serde_json::Value,
) -> Result<(), Error> {
    let mut data = serde_json::json!({
        "written": report.written,
        "signed": report.signed,
        "unsigned": report.unsigned,
        "rotate": report.rotate,
    });
    if let (Some(d), serde_json::Value::Object(e)) = (data.as_object_mut(), extra) {
        d.extend(e);
    }
    audit(dir, action, &report.project, &data)
}

/// Reads the value for `cy secret set` from stdin, or from the terminal when stdin is one.
/// One trailing newline is dropped.
fn read_value(file: &str, key: &str) -> Result<Value, Error> {
    let raw = if std::io::stdin().is_terminal() {
        identity::read_tty(&format!("Value for {file}/{key}: "))?
            .ok_or_else(|| Error::Pending("no terminal to read the value from".to_owned()))?
    } else {
        let mut text = Zeroizing::new(String::new());
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| Error::Failed(format!("cannot read the value from stdin: {e}")))?;
        let trimmed = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
            .unwrap_or(&text);
        Value::new(trimmed.to_owned())
    };
    if raw.expose().is_empty() {
        return Err(Error::Usage("the value is empty".to_owned()));
    }
    Ok(raw)
}

pub(crate) fn exit(result: Result<(), Error>) -> u8 {
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            e.exit_code()
        }
    }
}

/// Runs `cy box …`.
pub fn run_box(app: &App, command: BoxCommand, json: bool) -> u8 {
    let dir = app.state_dir.as_path();
    exit(match command {
        BoxCommand::Identity => box_identity(dir, json),
        BoxCommand::Add {
            name,
            recipient,
            files,
            owner,
        } => (|| {
            let tools = tools(app, owner.passphrase_file)?;
            let report =
                Checkout::new(owner.repo_dir).box_add(&tools, &name, &recipient, &files)?;
            report_audit(
                dir,
                "box.add",
                &report,
                serde_json::json!({ "box": name, "recipient": recipient }),
            )?;
            print_report(json, &report)
        })(),
        BoxCommand::Remove { name, owner } => (|| {
            let tools = tools(app, owner.passphrase_file)?;
            let report = Checkout::new(owner.repo_dir).box_remove(&tools, &name)?;
            report_audit(
                dir,
                "box.remove",
                &report,
                serde_json::json!({ "box": name }),
            )?;
            print_report(json, &report)
        })(),
    })
}

fn box_identity(dir: &Path, json: bool) -> Result<(), Error> {
    let id = identity::box_identity(dir, true)?;
    let out = serde_json::json!({ "recipient": id.recipient() });
    print(json, &out, || println!("recipient: {}", id.recipient()))
}

/// Runs `cy secret …`.
pub async fn run_secret(app: &App, command: SecretCommand, json: bool) -> u8 {
    let dir = app.state_dir.as_path();
    exit(match command {
        SecretCommand::Init {
            project,
            owner,
            repo_dir,
        } => (|| {
            let report = Checkout::new(repo_dir).init(&project, &owner)?;
            audit(
                dir,
                "secret.init",
                &report.project,
                &serde_json::json!({ "owner": owner }),
            )?;
            print_report(json, &report)
        })(),
        SecretCommand::OwnerKey(OwnerKeyCommand::Init { passphrase_file }) => (|| {
            let tools = tools(app, passphrase_file)?;
            let public = secrets::owner::owner_key_init(&tools)?;
            audit(
                dir,
                "secret.owner-key",
                "owner-signing-key",
                &serde_json::json!({ "public": public }),
            )?;
            let hint = format!(
                "add to the owner config (cylinder.toml) on every box:\n[plugins.{}.config]\n\
                 owner_key = \"{public}\"",
                secrets::PLUGIN
            );
            let out = serde_json::json!({ "owner_key": public, "hint": hint });
            print(json, &out, || {
                println!("owner_key: {public}");
                println!("{hint}");
            })
        })(),
        SecretCommand::Set { file, key, owner } => (|| {
            secrets::check_file(&file)?;
            secrets::check_key(&key)?;
            let tools = tools(app, owner.passphrase_file)?;
            let value = read_value(&file, &key)?;
            let report = Checkout::new(owner.repo_dir).set(&tools, &file, &key, &value)?;
            drop(value);
            report_audit(
                dir,
                "secret.set",
                &report,
                serde_json::json!({ "file": file, "key": key }),
            )?;
            print_report(json, &report)
        })(),
        SecretCommand::Allow { file, boxes, owner } => (|| {
            let tools = tools(app, owner.passphrase_file)?;
            let report = Checkout::new(owner.repo_dir).allow(&tools, &file, &boxes)?;
            report_audit(
                dir,
                "secret.allow",
                &report,
                serde_json::json!({ "file": file, "boxes": boxes }),
            )?;
            print_report(json, &report)
        })(),
        SecretCommand::List { repo_dir } => (|| {
            let tools = tools(app, None)?;
            let listing = Checkout::new(repo_dir).list(&tools)?;
            print(json, &listing, || {
                println!("project: {}", listing.project);
                for (name, recipient) in &listing.boxes {
                    println!("box {name}: {recipient}");
                }
                if let Some(p) = &listing.manifest_problem {
                    println!("manifest: {p}");
                }
                for f in &listing.files {
                    let boxes = if f.boxes.is_empty() {
                        "owner only".to_owned()
                    } else {
                        f.boxes.join(", ")
                    };
                    println!(
                        "{} [{}] ({boxes}): {}",
                        f.name,
                        f.manifest,
                        f.keys.join(", ")
                    );
                }
            })
        })(),
        SecretCommand::Verify { project } => verify(app, &project, json).await,
    })
}

async fn verify(app: &App, project: &str, json: bool) -> Result<(), Error> {
    let id = ProjectId::parse(project).map_err(Error::Usage)?;
    let cfg = config(&app.config.owner)?;
    let key = match &cfg.owner_key {
        Some(_) => Some(cfg.owner_verifying_key()?),
        None => None,
    };
    let result = async {
        let journal = app
            .existing_journal()
            .map_err(|e| Error::Failed(e.message))?;
        let host = Host::boot(app, journal)
            .await
            .map_err(|e| Error::Failed(e.message))?;
        let result = match (&host.plugins, host.project_source()) {
            (Err(e), _) => Err(Error::Failed(e.to_string())),
            (Ok(_), None) => Err(Error::Failed(
                "no plugin provides `project-source`".to_owned(),
            )),
            (Ok(_), Some(source)) => service::verify(&*source, &id, key.as_ref()).await,
        };
        host.stop().await;
        result
    }
    .await?;
    print(json, &result, || {
        println!("project: {} (commit {})", result.project, result.commit);
        if let Some(stale) = &result.stale {
            println!("stale: {stale}");
        }
        if let Some(p) = &result.problem {
            println!("manifest: {p}");
        }
        for f in &result.files {
            println!("  {}: {}", f.name, f.status);
        }
        println!("{}", if result.ok() { "ok" } else { "problems found" });
    })?;
    if result.ok() {
        Ok(())
    } else {
        Err(Error::Failed(
            "the secrets of this project do not verify".to_owned(),
        ))
    }
}

/// The `cy doctor` secrets section.
#[derive(Debug, Serialize)]
pub struct DoctorSecrets {
    /// The sops version, or why it is unusable.
    pub sops: String,
    /// Whether sops is usable.
    pub sops_ok: bool,
    /// The configured owner key, if any.
    pub owner_key: Option<String>,
    /// This box's recipient, if it has an identity.
    pub recipient: Option<String>,
    /// A problem with this box's identity, if any.
    pub identity_problem: Option<String>,
}

/// Collects the doctor secrets section; never fails.
#[must_use]
pub fn doctor(dir: &Path, owner: Option<&crate::policy::Owner>) -> DoctorSecrets {
    let cfg = owner.and_then(|o| config(o).ok()).unwrap_or_default();
    let sops = Sops::new(cfg.sops_program());
    let (sops_text, sops_ok) = match sops.check_version() {
        Ok(()) => (sops.version().unwrap_or_default(), true),
        Err(e) => (e.to_string(), false),
    };
    let keychain = secrets::root::location(dir).ok().flatten().is_some();
    let (recipient, identity_problem) = if keychain || dir.join(identity::IDENTITY_FILE).exists() {
        match identity::box_identity(dir, false) {
            Ok(id) => (Some(id.recipient().to_owned()), None),
            Err(e) => (None, Some(e.to_string())),
        }
    } else {
        (None, None)
    };
    DoctorSecrets {
        sops: sops_text,
        sops_ok,
        owner_key: cfg.owner_key,
        recipient,
        identity_problem,
    }
}
