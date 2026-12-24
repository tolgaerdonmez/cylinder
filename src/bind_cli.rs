//! `cy bind …`, `cy exec` and `cy keychain …`: programs bound to secrets by cdhash, and the
//! Keychain root they rely on (the `codehash-exec` change), which on a Mac also holds the owner
//! signing key by default (the `keychain-default` change). On macOS the commands that make the
//! Keychain trust this `cy` or hand it bound secrets refuse on a `cy` that is not hardened
//! ([`crate::hardening`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use clap::Subcommand;

use crate::app::App;
use crate::exec::{self, Ran};
use crate::hardening;
use crate::host::Host;
use crate::project::ProjectId;
use crate::secret_cli::{OwnerArgs, audit, config, exit, print, print_report, tools};
use crate::secrets::identity::{self, PassphraseInput};
use crate::secrets::manifest::{self, Binding, Delivery, Manifest};
use crate::secrets::owner::Checkout;
use crate::secrets::root::{self, Pin, State};
use crate::secrets::{self, Error, MANIFEST_FILE, SIGNATURE_FILE, Value, hex, secret_path};

/// Exit code of a refused `cy exec` (the program was killed before it ran).
pub const EXIT_REFUSED: u8 = 4;

/// `cy bind`.
#[derive(Debug, Subcommand)]
pub enum BindCommand {
    /// Bind secret keys to one program by its exact cdhash, in the signed manifest (owner,
    /// `strong`: shows the program's signature, then asks the owner to confirm with Touch ID, or
    /// for the owner passphrase on a box without the Keychain owner key). Re-binding a name
    /// replaces its cdhash.
    Add {
        /// The binding name, `[a-z0-9-]`.
        name: String,
        /// The program (resolved to its real path; it must be signed with the hardened runtime).
        #[arg(long)]
        program: PathBuf,
        /// A key it receives, `<file>/<key>`; repeat for several.
        #[arg(long = "secret", required = true)]
        secrets: Vec<String>,
        /// A fixed argument; repeat for several, in order.
        #[arg(long = "arg", allow_hyphen_values = true)]
        args: Vec<String>,
        /// Deliver on stdin instead of fd 3.
        #[arg(long)]
        stdin: bool,
        #[command(flatten)]
        owner: OwnerArgs,
    },
    /// Remove a binding from the signed manifest (owner).
    Remove {
        /// The binding name.
        name: String,
        #[command(flatten)]
        owner: OwnerArgs,
    },
    /// List the signed manifest's bindings in a checkout.
    List {
        /// The checkout (default: the current directory).
        #[arg(long, default_value = ".")]
        repo_dir: PathBuf,
    },
}

/// `cy keychain`.
#[derive(Debug, Subcommand)]
pub enum KeychainCommand {
    /// Set up a fresh Mac: create this box's age identity and a new owner signing key directly in
    /// a Keychain item only this `cy` can read. No passphrase: owner actions are then confirmed
    /// with Touch ID or the account password. Prints the owner key for `owner_key`.
    Init {
        /// A keychain file instead of the login keychain.
        #[arg(long)]
        keychain: Option<PathBuf>,
    },
    /// Move this box's age identity (or a new one) and the configured owner key into a Keychain
    /// item only this `cy` can read; removes `root/age.key` after the copy reads back (owner).
    Migrate {
        /// A keychain file instead of the login keychain.
        #[arg(long)]
        keychain: Option<PathBuf>,
        /// Also move the passphrase-sealed owner signing key into the item (asks its passphrase
        /// once); from then on owner actions are confirmed with Touch ID or the account password
        /// instead of a passphrase.
        #[arg(long)]
        owner_key: bool,
        /// With --owner-key: read the passphrase from the first line of this file instead of the
        /// terminal.
        #[arg(long, requires = "owner_key")]
        passphrase_file: Option<PathBuf>,
    },
    /// After a `cy` update: approve this `cy` once at the Keychain prompt (on a terminal), then
    /// rewrite the item so only this `cy` is trusted (owner).
    Trust,
    /// Show where the root lives and whether this `cy` can read it.
    Status,
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v.dedup();
    v
}

/// Runs `cy bind …`.
pub fn run_bind(app: &App, command: BindCommand, json: bool) -> u8 {
    let dir = app.state_dir.as_path();
    exit(match command {
        BindCommand::Add {
            name,
            program,
            secrets,
            args,
            stdin,
            owner,
        } => bind_add(
            app,
            dir,
            &name,
            &program,
            sorted(secrets),
            args,
            stdin,
            owner,
            json,
        ),
        BindCommand::Remove { name, owner } => (|| {
            hardening::require("cy bind remove")?;
            let tools = tools(app, owner.passphrase_file)?;
            let report = Checkout::new(owner.repo_dir).bind_remove(&tools, &name)?;
            let unpinned = pin(dir, &report.project, &name, None)?;
            audit(
                dir,
                "bind.remove",
                &format!("{}/{name}", report.project),
                &serde_json::json!({ "binding": name, "unpinned": unpinned }),
            )?;
            print_report(json, &report)
        })(),
        BindCommand::List { repo_dir } => (|| {
            let tools = tools(app, None)?;
            let (project, bindings) = Checkout::new(repo_dir).bind_list(&tools)?;
            let out = serde_json::json!({ "project": project, "bindings": bindings });
            print(json, &out, || {
                println!("project: {project}");
                for b in &bindings {
                    println!(
                        "{}: {} cdhash {} [{}] on {}",
                        b.name,
                        b.program,
                        b.cdhash,
                        b.secrets.join(", "),
                        b.delivery.as_str()
                    );
                }
            })
        })(),
    })
}

/// Records (or with `None` drops) this box's pin of a binding in the Keychain root. `Ok(false)`
/// when the box has no Keychain root.
fn pin(dir: &Path, project: &str, name: &str, value: Option<Pin>) -> Result<bool, Error> {
    let _lock = secrets::serials::lock_root(dir)?;
    let mut root = match root::load(dir)? {
        State::File => return Ok(false),
        State::Ready(root) => root,
        _ => root::require(dir)?,
    };
    // One pin per binding, also when the project was named in another case before.
    for (known, pins) in &mut root.bound {
        if known.eq_ignore_ascii_case(project) {
            pins.remove(name);
        }
    }
    if let Some(pin) = value {
        let pins = root.bound.entry(project.to_owned()).or_default();
        pins.insert(name.to_owned(), pin);
    }
    root.bound.retain(|_, b| !b.is_empty());
    root.save()?;
    Ok(true)
}

#[expect(
    clippy::too_many_arguments,
    reason = "the options of one command, passed on as clap parsed them"
)]
fn bind_add(
    app: &App,
    dir: &Path,
    name: &str,
    program: &Path,
    secrets: Vec<String>,
    args: Vec<String>,
    stdin: bool,
    owner: OwnerArgs,
    json: bool,
) -> Result<(), Error> {
    hardening::require("cy bind add")?;
    secrets::check_box(name)
        .map_err(|_| Error::Usage(format!("invalid binding name `{name}`: expected [a-z0-9-]")))?;
    for s in &secrets {
        manifest::split_secret(s)?;
    }
    // A root this cy cannot read would fail the pin after the manifest is signed: check first.
    if !matches!(root::load(dir)?, State::File | State::Ready(_)) {
        root::require(dir)?;
    }
    let inspection = exec::inspect(program).map_err(Error::Failed)?;
    if let Some(why) = inspection.refusal() {
        return Err(Error::Failed(format!(
            "refusing to bind {}: {why}",
            inspection.program
        )));
    }
    let delivery = if stdin {
        Delivery::Stdin
    } else {
        Delivery::Fd3
    };
    let binding = Binding {
        name: name.to_owned(),
        program: inspection.program.clone(),
        cdhash: inspection.cdhash.clone(),
        identifier: inspection.identifier.clone(),
        args,
        secrets,
        delivery,
    };
    binding.validate()?;
    let checkout = Checkout::new(owner.repo_dir.clone());
    let project = checkout.recipients()?.project;
    eprint!(
        "{}",
        inspection.render(
            &project,
            name,
            &binding.args,
            &binding.secrets,
            if stdin { "stdin" } else { "fd 3" }
        )
    );
    eprintln!(
        "Only this exact build (cdhash {}) will receive these keys, through `cy exec {project} \
         {name}`; the owner approves it (strong).",
        binding.cdhash
    );
    let tools = tools(app, owner.passphrase_file)?;
    let mut report = checkout.bind_add(&tools, binding.clone())?;
    let pinned = pin(
        dir,
        &report.project,
        name,
        Some(Pin {
            cdhash: binding.cdhash.clone(),
            secrets: binding.secrets.iter().cloned().collect::<BTreeSet<_>>(),
        }),
    )?;
    if !pinned {
        report.notes.push(
            "this box has no Keychain root, so `cy exec` refuses here until \
             `cy keychain migrate`"
                .to_owned(),
        );
    }
    audit(
        dir,
        "bind.add",
        &format!("{}/{name}", report.project),
        &serde_json::json!({
            "binding": name,
            "program": binding.program,
            "store_path": inspection.store_path,
            "cdhash": binding.cdhash,
            "identifier": binding.identifier,
            "secrets": binding.secrets,
            "delivery": binding.delivery.as_str(),
            "pinned": pinned,
        }),
    )?;
    let _ = json;
    print_report(json, &report)
}

/// Runs `cy exec <project> <binding>`; returns the program's exit code, or an error code.
pub async fn run_exec(app: &App, project: &str, name: &str) -> u8 {
    match exec_inner(app, project, name).await {
        Ok(code) => code,
        Err((code, message)) => {
            eprintln!("error: {message}");
            code
        }
    }
}

fn err(e: &Error) -> (u8, String) {
    (e.exit_code(), e.to_string())
}

/// The default branch's binding `name` and its secret files, verified: a freshly fetched
/// commit (a stale one is refused), the owner's signature, a serial not older than this box has
/// accepted (recorded when newer), and each file's hash.
async fn default_branch(
    app: &App,
    project: &ProjectId,
    owner_key: &ed25519_dalek::VerifyingKey,
    name: &str,
) -> Result<(String, Manifest, BTreeMap<String, String>), Error> {
    let journal = app
        .existing_journal()
        .map_err(|e| Error::Failed(e.message))?;
    let host = Host::boot(app, journal)
        .await
        .map_err(|e| Error::Failed(e.message))?;
    let out = async {
        let source = host
            .project_source()
            .ok_or_else(|| Error::Failed("no plugin provides `project-source`".to_owned()))?;
        let inputs = source
            .resolve(project, false)
            .await
            .map_err(|e| Error::Failed(format!("cannot resolve {project}: {e}")))?;
        if let Some(stale) = &inputs.stale {
            return Err(Error::Failed(format!(
                "{project}: refusing `cy exec`: cy reads the project's default branch, and the \
                 copy on this box may be out of date ({stale}; last fetched commit {}); bound \
                 secrets are only delivered from a freshly fetched default branch, so try again \
                 when the project's origin is reachable",
                inputs.commit
            )));
        }
        let commit = inputs.commit;
        let read = |path: String| {
            let source = source.clone();
            let commit = commit.clone();
            async move {
                source
                    .file(project, &commit, &path)
                    .await
                    .map_err(Error::Failed)
            }
        };
        let text = read(MANIFEST_FILE.to_owned())
            .await?
            .ok_or_else(|| Error::Failed(format!("{project} has no signed secrets manifest")))?;
        let sig = read(SIGNATURE_FILE.to_owned()).await?.ok_or_else(|| {
            Error::Failed(format!("{project}: the secrets manifest is not signed"))
        })?;
        let signed = manifest::verify(&text, &sig, owner_key)
            .map_err(|e| Error::Failed(format!("{project}: {e}")))?;
        if !project.is(&signed.project) {
            return Err(Error::Failed(format!(
                "{project}: the secrets manifest is for `{}`",
                signed.project
            )));
        }
        secrets::serials::admit(&app.state_dir, project.as_str(), signed.serial)?;
        let binding = signed.bindings.get(name).ok_or_else(|| {
            Error::Failed(format!(
                "{project}: the signed manifest on the default branch has no binding `{name}`"
            ))
        })?;
        let mut files = BTreeMap::new();
        for s in &binding.secrets {
            let (file, _) = manifest::split_secret(s)?;
            if files.contains_key(file) {
                continue;
            }
            let ciphertext = read(secret_path(file)).await?.ok_or_else(|| {
                Error::Failed(format!("{project}: secret file `{file}` does not exist"))
            })?;
            if !signed.covers(file, ciphertext.as_bytes()) {
                return Err(Error::Failed(format!(
                    "{project}: secret file `{file}` does not match the owner-signed manifest"
                )));
            }
            files.insert(file.to_owned(), ciphertext);
        }
        Ok((commit, signed, files))
    }
    .await;
    host.stop().await;
    out
}

async fn exec_inner(app: &App, project: &str, name: &str) -> Result<u8, (u8, String)> {
    let dir = app.state_dir.as_path();
    hardening::require("cy exec").map_err(|e| err(&Error::Failed(e)))?;
    let id = ProjectId::parse(project).map_err(|e| err(&Error::Usage(e)))?;
    secrets::check_box(name)
        .map_err(|_| err(&Error::Usage(format!("invalid binding name `{name}`"))))?;
    let root = root::require(dir).map_err(|e| err(&e))?;
    let owner_key = root.owner_verifying_key().map_err(|e| err(&e))?;
    let (commit, signed, files) = default_branch(app, &id, &owner_key, name)
        .await
        .map_err(|e| err(&e))?;
    let binding = signed
        .bindings
        .get(name)
        .expect("checked by default_branch");
    if let Some(pin) = root.pin(id.as_str(), name) {
        let secrets: BTreeSet<String> = binding.secrets.iter().cloned().collect();
        if pin.cdhash != binding.cdhash || pin.secrets != secrets {
            return Err(err(&Error::Failed(format!(
                "the default branch's binding `{name}` (cdhash {}) is not the one this box \
                 approved (cdhash {}); run `cy bind add` again here to approve it",
                binding.cdhash, pin.cdhash
            ))));
        }
    }
    let mut decrypted: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    let mut values = BTreeMap::new();
    for s in &binding.secrets {
        let (file, key) = manifest::split_secret(s).map_err(|e| err(&e))?;
        if !decrypted.contains_key(file) {
            let all = secrets::sopsfile::decrypt(&files[file], &root.identity)
                .map_err(|e| err(&Error::Failed(format!("{project}: `{file}`: {e}"))))?;
            decrypted.insert(file.to_owned(), all);
        }
        let value = decrypted
            .get_mut(file)
            .and_then(|m| m.remove(key))
            .ok_or_else(|| err(&Error::Failed(format!("{project}: `{s}` does not exist"))))?;
        values.insert(s.clone(), value);
    }
    drop(decrypted);
    let payload = exec::payload(&values).map_err(|e| err(&Error::Failed(e)))?;
    drop(values);
    let subject = format!("{project}/{name}");
    let ran = exec::run(binding, payload.as_bytes(), |seen| {
        audit(
            dir,
            "exec.bound.delivered",
            &subject,
            &serde_json::json!({
                "binding": name,
                "program": binding.program,
                "cdhash": seen.cdhash,
                "status": seen.status.map(|s| format!("{s:#x}")),
                "secrets": binding.secrets,
                "delivery": binding.delivery.as_str(),
                "commit": commit,
                "serial": signed.serial,
            }),
        )
        .map_err(|e| e.to_string())
    })
    .map_err(|e| err(&Error::Failed(e)))?;
    match ran {
        Ran::Exited(code, _) => Ok(code),
        Ran::Refused(why, seen) => {
            let _ = audit(
                dir,
                "exec.bound.refused",
                &subject,
                &serde_json::json!({
                    "binding": name,
                    "program": binding.program,
                    "approved": binding.cdhash,
                    "cdhash": seen,
                    "reason": why,
                    "commit": commit,
                }),
            );
            Err((
                EXIT_REFUSED,
                format!(
                    "{why}; nothing was delivered (re-approve with `cy bind add {name} --program \
                     {} …`)",
                    binding.program
                ),
            ))
        }
    }
}

/// Runs `cy keychain …`.
pub fn run_keychain(app: &App, command: KeychainCommand, json: bool) -> u8 {
    let dir = app.state_dir.as_path();
    exit(match command {
        KeychainCommand::Init { keychain } => keychain_init(app, keychain, json),
        KeychainCommand::Migrate {
            keychain,
            owner_key,
            passphrase_file,
        } => keychain_migrate(app, keychain, owner_key, passphrase_file, json),
        KeychainCommand::Trust => (|| {
            hardening::require("cy keychain trust")?;
            let done = root::trust(dir)?;
            audit(
                dir,
                "keychain.trust",
                "root",
                &serde_json::json!({ "keychain": done.keychain, "trusted_cdhash": done.trusted_cdhash }),
            )?;
            print(json, &done, || {
                println!("keychain: {}", done.keychain);
                println!("trusted cdhash: {} (only this cy)", done.trusted_cdhash);
            })
        })(),
        KeychainCommand::Status => {
            let s = root::status(dir);
            let failed = s.problem.is_some() && s.root != "keychain";
            let out = print(json, &s, || {
                println!("root: {}", s.root);
                if let Some(k) = &s.keychain {
                    println!("keychain: {k}");
                }
                if let Some(a) = &s.account {
                    println!("account: {a}");
                }
                println!(
                    "this cy: cdhash {}, hardened {}",
                    s.cdhash.as_deref().unwrap_or("unknown"),
                    s.hardened
                        .map_or("unknown", |h| if h { "yes" } else { "no" })
                );
                if let Some(r) = &s.recipient {
                    println!("recipient: {r}");
                }
                for p in &s.pinned {
                    println!("pinned binding: {p}");
                }
                println!("owner key: {} (confirmed by {})", s.owner, s.owner_factor);
                println!("separation: {}", s.separation());
                if let Some(p) = &s.problem {
                    println!("problem: {p}");
                }
            });
            if failed && out.is_ok() {
                Err(Error::Failed(s.problem.unwrap_or_default()))
            } else {
                out
            }
        }
    })
}

const PRESENCE_NOTE: &str = "owner actions on this Mac (strong approvals, `cy policy accept`, \
                             signing secrets) are now confirmed with Touch ID or the account \
                             password; no passphrase";

fn presence_note(app: &App) -> Option<String> {
    app.presence.available().err().map(|why| {
        format!(
            "no Touch ID or password prompt can be shown in this session ({why}); owner actions \
             wait until you run them at this Mac"
        )
    })
}

/// `cy keychain init`.
fn keychain_init(app: &App, keychain: Option<PathBuf>, json: bool) -> Result<(), Error> {
    hardening::require("cy keychain init")?;
    let dir = app.state_dir.as_path();
    let cfg = config(&app.config.owner)?;
    if let Some(configured) = &cfg.owner_key {
        return Err(Error::Failed(format!(
            "the owner config already names an owner key ({}) that this box does not hold; \
             `cy keychain init` would create another. Move a passphrase-sealed key with \
             `cy keychain migrate --owner-key`, or remove `owner_key` to start a new one",
            configured.trim()
        )));
    }
    let keychain = keychain.map(|k| std::path::absolute(&k).unwrap_or(k));
    let done = root::init(dir, keychain)?;
    audit(
        dir,
        "keychain.init",
        &done.account,
        &serde_json::json!({
            "keychain": done.keychain,
            "recipient": done.recipient,
            "owner_key": done.owner_key,
            "trusted_cdhash": done.trusted_cdhash,
        }),
    )?;
    let hint = format!(
        "add to the owner config (cylinder.toml) on every box:\n[plugins.{}.config]\nowner_key = \
         \"{}\"",
        secrets::PLUGIN,
        done.owner_key
    );
    let note = presence_note(app);
    let out = serde_json::json!({
        "keychain": done.keychain,
        "account": done.account,
        "recipient": done.recipient,
        "owner_key": done.owner_key,
        "trusted_cdhash": done.trusted_cdhash,
        "owner_factor": "presence",
        "hint": hint,
        "note": note,
    });
    print(json, &out, || {
        println!("keychain: {}", done.keychain);
        println!("account: {}", done.account);
        println!("recipient: {}", done.recipient);
        println!("owner_key: {}", done.owner_key);
        println!("trusted cdhash: {}", done.trusted_cdhash);
        println!("{PRESENCE_NOTE}");
        if let Some(n) = &note {
            println!("note: {n}");
        }
        println!("{hint}");
    })
}

/// `cy keychain migrate [--owner-key]`.
fn keychain_migrate(
    app: &App,
    keychain: Option<PathBuf>,
    move_owner: bool,
    passphrase_file: Option<PathBuf>,
    json: bool,
) -> Result<(), Error> {
    hardening::require("cy keychain migrate")?;
    let dir = app.state_dir.as_path();
    let cfg = config(&app.config.owner)?;
    let sealed = dir.join(identity::OWNER_KEY_FILE).exists();
    // Re-running `--owner-key` after the key moved finds no sealed file and keeps the item's key.
    let signing = if move_owner && (sealed || !root::owner_in_keychain(dir)?) {
        let passphrase = PassphraseInput {
            file: passphrase_file,
        }
        .read(
            "Owner passphrase (moves the owner signing key into the Keychain)",
            false,
        )?;
        Some(identity::unseal_owner_key(dir, &passphrase)?)
    } else {
        None
    };
    let in_root = match root::load(dir)? {
        State::Ready(r) => Some(r.owner_key),
        _ => None,
    };
    let owner_key = match (&signing, cfg.owner_key.clone()) {
        (Some(k), Some(configured)) if configured.trim() != hex(k.verifying_key().as_bytes()) => {
            return Err(Error::Failed(
                "the configured `owner_key` is not this box's owner signing key; nothing was \
                 changed"
                    .to_owned(),
            ));
        }
        (Some(k), _) => hex(k.verifying_key().as_bytes()),
        (None, Some(configured)) => configured,
        (None, None) => in_root.ok_or_else(|| {
            Error::Failed(format!(
                "set `owner_key` under [plugins.{}.config] first: the Keychain root stores it so \
                 a changed owner config cannot swap it",
                secrets::PLUGIN
            ))
        })?,
    };
    let keychain = keychain.map(|k| std::path::absolute(&k).unwrap_or(k));
    let done = root::migrate(dir, keychain, &owner_key, signing)?;
    audit(
        dir,
        "keychain.migrate",
        &done.account,
        &serde_json::json!({
            "keychain": done.keychain,
            "recipient": done.recipient,
            "trusted_cdhash": done.trusted_cdhash,
            "new_identity": done.new_identity,
            "removed": done.removed,
            "owner_signing": done.owner_signing,
            "removed_owner_key": done.removed_owner_key,
        }),
    )?;
    let note = done.owner_signing.then(|| presence_note(app)).flatten();
    let mut out = serde_json::to_value(&done).map_err(|e| Error::Failed(e.to_string()))?;
    out["owner_factor"] = serde_json::json!(if done.owner_signing {
        "presence"
    } else {
        "passphrase"
    });
    out["note"] = serde_json::json!(note);
    print(json, &out, || {
        println!("keychain: {}", done.keychain);
        println!("account: {}", done.account);
        println!("recipient: {}", done.recipient);
        println!("owner key: {}", done.owner_key);
        println!("trusted cdhash: {}", done.trusted_cdhash);
        match &done.removed {
            Some(p) => println!("removed: {p}"),
            None if done.new_identity => {
                println!("note: a new identity was created; add this box with `cy box add`");
            }
            None => {}
        }
        if let Some(p) = &done.removed_owner_key {
            println!("removed: {p}");
        }
        if done.owner_signing {
            println!("{PRESENCE_NOTE}");
        } else if sealed {
            println!(
                "note: the owner key stays sealed with a passphrase; \
                 `cy keychain migrate --owner-key` moves it into the Keychain"
            );
        }
        if let Some(n) = &note {
            println!("note: {n}");
        }
    })
}
