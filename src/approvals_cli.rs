//! `cy approvals`: turn remote approvals on, see how they are set up, and sync with the hub.

use std::fmt::Write as _;
use std::path::PathBuf;

use clap::Subcommand;
use cylinder_approval::{BoxKind, group_fingerprint};
use serde_json::{Value, json};

use crate::app::App;
use crate::approval::carrier::{Call, Carrier, Http, Method, TOTAL};
use crate::approval::owner::{self, InitOptions, LocalOwner, OffOptions, OwnerKey};
use crate::approval::{SyncReport, enable, store, sync};
use crate::host::Host;
use crate::output::{CyError, CyResult, Outcome, Report};
use crate::privileged::carry::Carry;
use crate::privileged::client::Client;

/// How many calls one `cy approvals sync` makes to hand over a long audit log.
const MAX_ROUNDS: usize = 20;

/// `cy approvals …`.
#[derive(Debug, Subcommand)]
pub enum ApprovalsCommand {
    /// Turn remote approvals on for this box (the owner confirms in person): creates its approval
    /// key and signs the first roster. Run again with another address to move the hub.
    Init {
        /// The hub's address for devices and remote boxes, such as
        /// `https://<mac>.<tailnet>.ts.net:8443`; repeat for several.
        #[arg(long = "hub-url", required = true)]
        hub_urls: Vec<String>,
        /// This machine's own way to the hub, tried first: `unix:<path>` or
        /// `http://127.0.0.1:<port>`.
        #[arg(long)]
        local_url: Option<String>,
        /// Read the owner passphrase (when the owner key is sealed with one) from the first line
        /// of this file.
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
    /// Turn remote approvals on for a remote box (the owner confirms in person): the box makes its
    /// approval key, the next roster lists it, and the box gets that roster.
    EnableBox {
        /// The box.
        name: String,
        /// Its SSH host (default: the one from `cy box add --ssh`).
        #[arg(long)]
        ssh: Option<String>,
        /// Read the owner passphrase (when the owner key is sealed with one) from the first line
        /// of this file.
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
    /// Turn remote approvals off on this box (the owner confirms in person): removes its roster and
    /// approval key. Pending grants stay and are decided here; the audit log stays too.
    Off {
        /// Go on although devices are paired: they lose access and have to be paired again.
        #[arg(long)]
        remove_devices: bool,
        /// Go on although the hub does not answer and so cannot tell the other boxes that the
        /// devices are gone.
        #[arg(long)]
        without_hub: bool,
        /// Read the owner passphrase (when the owner key is sealed with one) from the first line
        /// of this file.
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
    /// Show the roster, its devices and boxes, and whether the hub answers.
    Status,
    /// Hand new requests and activity to the hub and apply what the owner decided. Exits 3 when
    /// the hub does not answer.
    Sync,
}

/// Runs `cy approvals`.
///
/// # Errors
///
/// What the command could not do.
pub async fn run(app: &App, command: ApprovalsCommand) -> CyResult<Report> {
    match command {
        ApprovalsCommand::Init {
            hub_urls,
            local_url,
            passphrase_file,
        } => {
            let options = InitOptions {
                hub_urls,
                local_url,
            };
            init(app, &LocalOwner::new(app, passphrase_file), &options).await
        }
        ApprovalsCommand::EnableBox {
            name,
            ssh,
            passphrase_file,
        } => enable_box(app, &LocalOwner::new(app, passphrase_file), &name, ssh).await,
        ApprovalsCommand::Off {
            remove_devices,
            without_hub,
            passphrase_file,
        } => {
            let options = OffOptions {
                remove_devices,
                without_hub,
            };
            let hub = match store::Me::load(app)? {
                Some(me) => carrier(app, &me)?,
                None => Http::new(&[]),
            };
            off(app, &LocalOwner::new(app, passphrase_file), &hub, options).await
        }
        ApprovalsCommand::Status => status(app).await,
        ApprovalsCommand::Sync => sync_now(app).await,
    }
}

async fn init(app: &App, key: &LocalOwner<'_>, options: &InitOptions) -> CyResult<Report> {
    let roster = owner::init(app, key, options)?;
    let note = match store::Me::load(app)? {
        Some(me) => owner::publish(app, &carrier(app, &me)?).await?,
        None => None,
    };
    let mut text = format!(
        "remote approvals are on: roster version {}, hub {}\nowner key: {}\nnext: start the hub \
         with `cy-hub serve --owner-key {}`, then pair a device with `cy device pair`",
        roster.version,
        roster.hub.urls.join(", "),
        group_fingerprint(&roster.owner_key.fingerprint()),
        roster.owner_key,
    );
    if let Some(note) = &note {
        let _ = write!(text, "\nnote: {note}");
    }
    Ok(Report::ok(
        json!({
            "roster_version": roster.version,
            "hub_urls": roster.hub.urls,
            "owner_key": roster.owner_key,
            "note": note,
        }),
        text,
    ))
}

/// `cy approvals off`.
///
/// # Errors
///
/// As [`owner::turn_off`].
pub async fn off(
    app: &App,
    owner: &dyn OwnerKey,
    hub: &dyn Carrier,
    options: OffOptions,
) -> CyResult<Report> {
    let Some(done) = owner::turn_off(app, owner, hub, options).await? else {
        return Ok(Report::ok(
            json!({ "enabled": false, "changed": false }),
            "remote approvals are off on this box already",
        ));
    };
    let mut text = "remote approvals are off on this box".to_owned();
    if !done.devices.is_empty() {
        let _ = write!(text, "\nlost access: {}", done.devices.join(", "));
    }
    if done.open_requests > 0 {
        let _ = write!(
            text,
            "\nstill pending: {} grant(s); decide them here with `cy approve` or `cy deny` (`cy \
             grant list`)",
            done.open_requests
        );
    }
    if !done.boxes.is_empty() {
        let _ = write!(
            text,
            "\nother boxes: {}; each still holds a roster. {} Then remove \
             /var/lib/cylinder/roster.json there as root",
            done.boxes.join(", "),
            if done.hub_error.is_none() {
                "Keep the hub running for a few minutes, until they synced and know that no device \
                 may approve."
            } else {
                "The hub did not take the last one, so devices can still approve there until you do \
                 this:"
            }
        );
    }
    let _ = write!(
        text,
        "\nthe hub: stop it, with its login service if it has one, and take only its own port out \
         of Tailscale Serve. Then delete its folder (~/.local/state/cylinder-hub, or its --dir): it \
         holds copies only, and your push key if you put it there (Apple gives it out once)"
    );
    if let Some(why) = &done.hub_error {
        let _ = write!(
            text,
            ". Do it now: it did not hear that approvals are off ({why}), so devices can still read \
             what it holds"
        );
    }
    let _ = write!(
        text,
        "\n`cy approvals init` turns approvals on again, with roster version {}, whether you kept \
         the hub's folder or not",
        done.roster_version.saturating_add(1)
    );
    let mut json = serde_json::to_value(&done).map_err(CyError::internal)?;
    json["enabled"] = json!(false);
    json["changed"] = json!(true);
    Ok(Report::ok(json, text))
}

async fn enable_box(
    app: &App,
    owner: &LocalOwner<'_>,
    name: &str,
    ssh: Option<String>,
) -> CyResult<Report> {
    let Some(me) = store::Me::load(app)? else {
        return Err(CyError::new("approval.off", "this box has no roster")
            .hint("turn remote approvals on here first with `cy approvals init --hub-url <url>`"));
    };
    let host = crate::boxes::remote_host(app, name, ssh)?.ok_or_else(|| {
        CyError::new("boxes.unknown", format!("no remote box `{name}`"))
            .hint("pass --ssh <host>, or register it with `cy box add <name> --ssh <host>`")
    })?;
    let hub = carrier(app, &me)?;
    let plugins = Host::start(app).await?;
    let done = match crate::boxes::service(&plugins) {
        Ok(ssh) => enable::enable_box(app, owner, &ssh, &hub, name, &host).await,
        Err(e) => Err(e),
    };
    plugins.stop().await;
    done
}

pub(crate) fn carrier(app: &App, me: &store::Me) -> CyResult<Http> {
    Ok(Http::new(&sync::hub_urls(app, me)?))
}

/// Whether the hub answers at `url`, and which one it is. Says whether it pushes to iPhones.
async fn probe(url: &str, owner_fingerprint: &str) -> Result<bool, String> {
    let call = Call {
        method: Method::Get,
        path: "/v1/info".to_owned(),
        body: Vec::new(),
        within: TOTAL,
    };
    let answer = Http::new(&[url.to_owned()])
        .call(call)
        .await
        .map_err(|e| e.to_string())?;
    let info: Value = serde_json::from_slice(&answer).map_err(|_| "not a hub".to_owned())?;
    match info["owner_key_fingerprint"].as_str() {
        Some(other) if other != owner_fingerprint => {
            Err("this hub belongs to another owner key".to_owned())
        }
        _ if info["protocols"].is_array() => Ok(info["features"]["push"] == true),
        _ => Err("not a hub".to_owned()),
    }
}

/// `cy approvals status`.
///
/// # Errors
///
/// A roster or key that does not count, or a database error.
pub async fn status(app: &App) -> CyResult<Report> {
    let Some(me) = store::Me::load(app)? else {
        return Ok(Report::ok(
            json!({ "enabled": false }),
            "remote approvals are off on this box\nturn them on with `cy approvals init --hub-url \
             <url>` on the owner's machine",
        ));
    };
    let roster = &me.roster;
    let owner = roster.owner_key.fingerprint();
    let mut hubs = Vec::new();
    for url in sync::hub_urls(app, &me)? {
        let (push, problem) = match probe(&url, &owner).await {
            Ok(push) => (Some(push), None),
            Err(problem) => (None, Some(problem)),
        };
        hubs.push(json!({
            "url": url, "answers": problem.is_none(), "problem": problem, "push": push,
            "for_everyone": roster.hub.urls.contains(&url),
        }));
    }
    let reachable = hubs
        .iter()
        .any(|h| h["for_everyone"] == true && h["answers"] == true);
    let public = me.public();
    let enforced = roster
        .boxes
        .iter()
        .find(|b| b.key == public)
        .map_or_else(|| app.is_privileged(), |b| b.enforced);
    let undelivered = sync::undelivered(app)?;
    let json = json!({
        "enabled": true,
        "box": me.name,
        "box_key_fingerprint": public.fingerprint(),
        "roster_version": roster.version,
        "owner_key_fingerprint": owner,
        "devices": roster.devices,
        "boxes": roster.boxes,
        "hub": hubs,
        "reachable_by_others": reachable,
        "enforced": enforced,
        "undelivered": undelivered,
    });
    let mut text = format!(
        "box: {} (key {})\nroster: version {}, owner key {}\n",
        me.name,
        group_fingerprint(&public.fingerprint()),
        roster.version,
        group_fingerprint(&owner)
    );
    for hub in &hubs {
        let state = match hub["problem"].as_str() {
            None if hub["push"] == true => "answers, push is on".to_owned(),
            None => "answers, push is off".to_owned(),
            Some(why) => why.to_owned(),
        };
        let _ = writeln!(text, "hub: {}  {state}", hub["url"].as_str().unwrap_or(""));
    }
    if !reachable {
        text.push_str("devices and remote boxes cannot reach the hub\n");
    }
    for b in &roster.boxes {
        let kind = match b.kind {
            BoxKind::Macos => "macos",
            BoxKind::Linux => "linux",
        };
        let worth = if b.enforced { "enforced" } else { "advisory" };
        let _ = writeln!(text, "box {}: {kind}, {worth}", b.name);
    }
    text.push_str(&crate::device_cli::list_text(roster));
    for what in &undelivered {
        let _ = write!(text, "\nthe hub did not take {what}");
    }
    if !enforced {
        text.push_str(
            "\napprovals on this box are advisory: agents here run as the same user as cylinder",
        );
    }
    Ok(Report::ok(json, text))
}

async fn sync_now(app: &App) -> CyResult<Report> {
    if store::Me::load(app)?.is_none() {
        return Err(CyError::new("approval.off", "this box has no roster")
            .hint("turn remote approvals on with `cy approvals init --hub-url <url>`"));
    }
    // Someone asked for it, so a hub that was away before is tried again.
    sync::retry_hub(app)?;
    let mut total = sync(app, None).await?;
    for _ in 1..MAX_ROUNDS {
        if !total.reached || !total.more {
            break;
        }
        total.merge(sync(app, None).await?);
    }
    report(&total)
}

/// `cy approvals sync` on a box with the privileged interface.
///
/// # Errors
///
/// What `cy-priv` refused, or approvals are off.
pub async fn sync_through(client: &Client) -> CyResult<Report> {
    let carry = Carry::new(client, None)?;
    let mut total = carry.sync(None, true).await?.ok_or_else(|| {
        CyError::new("approval.off", "this box has no roster")
            .hint("turn remote approvals on with `cy approvals enable-box` on the owner's machine")
    })?;
    for _ in 1..MAX_ROUNDS {
        if !total.reached || !total.more {
            break;
        }
        match carry.sync(None, true).await? {
            Some(next) => total.merge(next),
            None => break,
        }
    }
    report(&total)
}

fn report(total: &SyncReport) -> CyResult<Report> {
    let text = if total.reached {
        format!(
            "synced: {} approved, {} denied, {} refused, {} command(s), {} audit record(s)",
            total.approved.len(),
            total.denied.len(),
            total.refused.len(),
            total.commands,
            total.records
        )
    } else {
        "not synced".to_owned()
    };
    let text = match &total.hub_error {
        Some(e) => format!("{text}\n{e}"),
        None => text,
    };
    let text = total.undelivered.iter().fold(text, |text, what| {
        format!("{text}\nthe hub did not take {what}")
    });
    let mut json = serde_json::to_value(total).map_err(CyError::internal)?;
    // An answer that can still be taken back is nobody's business yet.
    for field in ["held", "over"] {
        json.as_object_mut().map(|json| json.remove(field));
    }
    Ok(Report::with(
        if total.reached {
            Outcome::Ok
        } else if total.away {
            // Nothing is wrong here: it is handed over when the hub is back.
            Outcome::Pending
        } else {
            Outcome::Problems
        },
        json,
        text,
    ))
}
