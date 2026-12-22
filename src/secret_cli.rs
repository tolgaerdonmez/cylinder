//! `cy box …` and `cy secret …`: the secrets commands of the `cy` binary.

use std::io::{IsTerminal as _, Read as _};
use std::path::{Path, PathBuf};

use clap::Subcommand;
use cylinder_core::Cause;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::app::App;
use crate::boxes;
use crate::host::Host;
use crate::privileged::signed::Action;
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
    /// Register a box's recipient in a checkout and allow it on secret files (owner). With
    /// `--ssh`, the box generates its identity as `cylinder` and sends its recipient back.
    Add {
        /// The box name.
        name: String,
        /// Its age recipient (`age1…`) or `ssh-ed25519` public key.
        #[arg(long, required_unless_present = "ssh", conflicts_with = "ssh")]
        recipient: Option<String>,
        /// The box's SSH host: ask the box itself (over SSH) and remember it.
        #[arg(long)]
        ssh: Option<String>,
        /// Secret files the box may decrypt.
        #[arg(long = "file")]
        files: Vec<String>,
        #[command(flatten)]
        owner: OwnerArgs,
    },
    /// Remove a box from every secret file, rotate their data keys and list the values to
    /// rotate at their source (owner). A box added with `--ssh` also has its live grants ended
    /// over SSH and its GitHub App listed for deletion.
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
    /// Sign the manifest again with the next serial, changing nothing else (owner). Run it once
    /// to move a project whose manifest predates serials to rollback-protected manifests.
    Sign {
        #[command(flatten)]
        owner: OwnerArgs,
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
    /// Create the owner signing key, sealed with a passphrase, and print its public key (Linux and
    /// remote boxes; on a Mac `cy keychain init` keeps it in the Keychain instead).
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
    /// Read the owner passphrase from the first line of this file instead of the terminal (not
    /// on a Mac whose owner key is in the Keychain: it confirms with Touch ID instead).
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
    let mut tools = Tools::new(
        app.state_dir.clone(),
        config(&app.config.owner)?,
        PassphraseInput {
            file: passphrase_file,
        },
    );
    tools.presence = app.presence.clone();
    Ok(tools)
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
        if let Some(serial) = report.serial {
            println!("serial: {serial}");
        }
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
        "serial": report.serial,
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
pub async fn run_box(app: &App, command: BoxCommand, json: bool) -> u8 {
    let dir = app.state_dir.as_path();
    exit(match command {
        BoxCommand::Identity => box_identity(dir, json),
        BoxCommand::Add {
            name,
            recipient,
            ssh,
            files,
            owner,
        } => box_add(app, &name, recipient, ssh, &files, owner, json).await,
        BoxCommand::Remove { name, owner } => box_remove(app, &name, owner, json).await,
    })
}

fn cy_error(e: &crate::output::CyError) -> Error {
    match e.exit {
        crate::output::EXIT_PENDING => Error::Pending(e.message.clone()),
        crate::output::EXIT_USAGE => Error::Usage(e.message.clone()),
        _ => Error::Failed(format!("{} ({})", e.message, e.code)),
    }
}

async fn box_add(
    app: &App,
    name: &str,
    recipient: Option<String>,
    ssh: Option<String>,
    files: &[String],
    owner: OwnerArgs,
    json: bool,
) -> Result<(), Error> {
    let dir = app.state_dir.as_path();
    secrets::check_box(name)?;
    let tools = tools(app, owner.passphrase_file)?;
    let (recipient, remote) = match (recipient, &ssh) {
        (Some(r), None) => (r, None),
        (None, Some(host)) => {
            // The box makes its own identity (as `cylinder`) and answers with its recipient.
            let key = tools.unseal(&format!("sign a request to box {name}"))?;
            let host_rt = Host::start(app).await.map_err(|e| cy_error(&e))?;
            let answer = boxes::service(&host_rt).and_then(|b| {
                boxes::send(app, &b, &key, name, host, Action::Receive(Box::default()))
            });
            host_rt.stop().await;
            let answer = answer.map_err(|e| cy_error(&e))?;
            let recipient = answer.json["recipient"]
                .as_str()
                .ok_or_else(|| Error::Failed(format!("box `{name}` sent no recipient")))?
                .to_owned();
            (recipient, Some(answer.json))
        }
        _ => {
            return Err(Error::Usage("pass either --recipient or --ssh".to_owned()));
        }
    };
    let mut report = Checkout::new(owner.repo_dir).box_add(&tools, name, &recipient, files)?;
    report_audit(
        dir,
        "box.add",
        &report,
        serde_json::json!({ "box": name, "recipient": recipient, "ssh": ssh }),
    )?;
    if let Some(host) = &ssh {
        let journal = app.journal().map_err(|e| cy_error(&e))?;
        let app_info = remote
            .as_ref()
            .and_then(|r| serde_json::from_value(r["app"].clone()).ok());
        boxes::put(
            &journal,
            &boxes::Entry {
                name: name.to_owned(),
                host: host.clone(),
                recipient: Some(recipient.clone()),
                app: app_info,
            },
            "box.register",
            app.clock.now_ms(),
        )
        .map_err(|e| cy_error(&e))?;
        report.notes.push(format!(
            "box `{name}` at `{host}` is registered; give it its own GitHub App with \
             `cy github setup --box {name} --ssh {host}`"
        ));
        report.remote = Some(serde_json::json!({
            "box": name,
            "host": host,
            "recipient": recipient,
        }));
    }
    print_report(json, &report)
}

async fn box_remove(app: &App, name: &str, owner: OwnerArgs, json: bool) -> Result<(), Error> {
    let dir = app.state_dir.as_path();
    secrets::check_box(name)?;
    let tools = tools(app, owner.passphrase_file)?;
    // First, because this command does not know the box any more once it is out of the secrets.
    let roster_notes = drop_from_roster(app, &tools, name).await?;
    let mut report = Checkout::new(owner.repo_dir)
        .box_remove(&tools, name)
        .inspect_err(|_| {
            for note in &roster_notes {
                crate::output::errln(&format!("cy: {note}"));
            }
        })?;
    report.notes.extend(roster_notes);
    report_audit(
        dir,
        "box.remove",
        &report,
        serde_json::json!({ "box": name }),
    )?;
    let journal = app.journal().map_err(|e| cy_error(&e))?;
    if let Some(entry) = boxes::get(&journal, name).map_err(|e| cy_error(&e))? {
        let key = tools.unseal(&format!("sign a request to box {name}"))?;
        let host_rt = Host::start(app).await.map_err(|e| cy_error(&e))?;
        let ended = boxes::service(&host_rt).and_then(|b| {
            boxes::send(
                app,
                &b,
                &key,
                name,
                &entry.host,
                Action::Panic {
                    reason: format!("box `{name}` removed by the owner"),
                },
            )
        });
        host_rt.stop().await;
        let grants = match &ended {
            Ok(r) => {
                let n = r.json["ended"].as_array().map_or(0, Vec::len);
                report
                    .notes
                    .push(format!("ended {n} live grant(s) on box `{name}`"));
                serde_json::json!({ "reached": true, "ended": r.json["ended"], "failed": r.json["failed"] })
            }
            Err(e) => {
                report.notes.push(format!(
                    "could not end the live grants on box `{name}`: {}; its GitHub tokens \
                     expire within the hour, deleting its App stops it at once",
                    e.message
                ));
                serde_json::json!({ "reached": false, "error": e.message })
            }
        };
        let delete = entry.app.as_ref().map(|a| {
            let page = format!(
                "{}/settings/apps/{}",
                app.github_config().map_or_else(
                    |_| "https://github.com".to_owned(),
                    |c| c.web_url.trim_end_matches('/').to_owned()
                ),
                a.slug
            );
            report.notes.push(format!(
                "delete box `{name}`'s own GitHub App `{}` ({}) on {page} (Advanced → Delete \
                 GitHub App); other boxes keep their Apps",
                a.slug, a.app_id
            ));
            serde_json::json!({ "slug": a.slug, "app_id": a.app_id, "page": page })
        });
        let remote = serde_json::json!({
            "box": name,
            "host": entry.host,
            "grants": grants,
            "delete_at_github": delete.into_iter().collect::<Vec<_>>(),
        });
        boxes::forget(&journal, name, &remote).map_err(|e| cy_error(&e))?;
        report.remote = Some(remote);
    }
    print_report(json, &report)
}

/// Takes a box off the approvals roster, so that the hub and the devices stop taking its requests,
/// and returns what to tell the owner. A roster that cannot be used must not keep the box in the
/// secrets, so that is a note too; only an owner who does not confirm stops the removal.
async fn drop_from_roster(app: &App, tools: &Tools, name: &str) -> Result<Vec<String>, Error> {
    use crate::approval::{owner, store};
    let mut notes = Vec::new();
    let listed = store::Me::load(app)
        .map(|me| me.is_some_and(|me| me.name != name && me.roster.box_named(name).is_some()));
    let done = match listed {
        Ok(false) => return Ok(notes),
        Ok(true) => {
            let key = tools.unseal(&format!(
                "remove box {name} from the approvals roster and from every secret file"
            ))?;
            owner::remove_box(app, &key, name)
        }
        Err(e) => Err(e),
    };
    match done {
        Ok(None) => {}
        Ok(Some(roster)) => {
            notes.push(format!(
                "box `{name}` is off the approvals roster (version {}); to stop it from asking the \
                 hub, remove /var/lib/cylinder/roster.json there",
                roster.version
            ));
            let published = match store::Me::load(app) {
                Ok(Some(me)) => match crate::approvals_cli::carrier(app, &me) {
                    Ok(hub) => owner::publish(app, &hub).await,
                    Err(e) => Err(e),
                },
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };
            notes.extend(published.unwrap_or_else(|e| Some(e.message)));
        }
        Err(e) => notes.push(format!(
            "box `{name}` may still be on the approvals roster: {}",
            e.message
        )),
    }
    Ok(notes)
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
        SecretCommand::Sign { owner } => (|| {
            let tools = tools(app, owner.passphrase_file)?;
            let report = Checkout::new(owner.repo_dir).sign(&tools)?;
            report_audit(dir, "secret.sign", &report, serde_json::json!({}))?;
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
            (Ok(_), Some(source)) => {
                let seen = secrets::serials::highest(&app.state_dir, id.as_str()).ok();
                service::verify(&*source, &id, key.as_ref(), seen).await
            }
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
        if let Some(serial) = result.serial {
            let seen = result.seen.map_or_else(String::new, |s| {
                format!(" (this box has accepted up to {s})")
            });
            println!("serial: {serial}{seen}");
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
