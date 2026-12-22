//! `cy device`: pair, list and remove approver devices.

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};
use cylinder_approval::{Presence, Roster, Tier};
use futures::channel::oneshot;
use serde_json::{Value, json};

use crate::app::App;
use crate::approval::carrier::Http;
use crate::approval::owner::{self, LocalOwner, PairEnd, PairOptions, Step};
use crate::approval::{store, sync};
use crate::clock::rfc3339;
use crate::output::{self, CyError, CyResult, EXIT_ERROR, EXIT_OK, Report};

/// What a device may decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Tiers {
    /// `word` requests only.
    Word,
    /// `word` and `strong` requests.
    Strong,
}

/// `cy device …`.
#[derive(Debug, Subcommand)]
pub enum DeviceCommand {
    /// Pair an iPhone or Mac as an approver: shows a one-time link and QR code, then asks the owner
    /// for the six words on the device. It asks up to three times, and some of the words are wrong
    /// on purpose: confirm only the ones the device shows. Cancel prompts you did not start.
    Pair {
        /// The device's name; default the one it gives itself.
        #[arg(long)]
        name: Option<String>,
        /// The most it may decide.
        #[arg(long, value_enum, default_value = "strong")]
        tiers: Tiers,
        /// Accept a Mac device that approves without Touch ID or a password (debug builds).
        #[arg(long)]
        allow_no_presence: bool,
        /// The hub address in the link; default the roster's first. An app on this machine can use
        /// `unix:<path>` or `http://127.0.0.1:<port>`.
        #[arg(long)]
        hub: Option<String>,
        /// Read the owner passphrase (when the owner key is sealed with one) from the first line
        /// of this file.
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
    /// List the approver devices.
    List,
    /// Remove an approver device (the owner confirms in person).
    Remove {
        /// Its name or id.
        device: String,
        /// Read the owner passphrase (when the owner key is sealed with one) from the first line
        /// of this file.
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
}

/// Runs `cy device` and returns its exit code.
pub async fn run(app: &App, command: DeviceCommand, json: bool) -> u8 {
    let done = match command {
        DeviceCommand::Pair {
            name,
            tiers,
            allow_no_presence,
            hub,
            passphrase_file,
        } => {
            let options = PairOptions {
                name,
                word_only: tiers == Tiers::Word,
                allow_no_presence,
                hub,
            };
            pair(app, &LocalOwner::new(app, passphrase_file), &options, json).await
        }
        DeviceCommand::List => list(app).map(|report| output::render(&report, json)),
        DeviceCommand::Remove {
            device,
            passphrase_file,
        } => remove(app, &LocalOwner::new(app, passphrase_file), &device, json).await,
    };
    done.unwrap_or_else(|e| output::render_error(&e, json))
}

fn off() -> CyError {
    CyError::new("approval.off", "this box has no roster")
        .hint("turn remote approvals on with `cy approvals init --hub-url <url>`")
}

fn carrier(app: &App) -> CyResult<Http> {
    let me = store::Me::load(app)?.ok_or_else(off)?;
    Ok(Http::new(&sync::hub_urls(app, &me)?))
}

/// Resolves when standard input closes. The thread may outlive the command; it ends with the
/// process.
fn stdin_closed() -> oneshot::Receiver<()> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        let _ = tx.send(());
    });
    rx
}

/// The link as a QR code for a terminal, light modules drawn so that it reads on a dark
/// background too.
fn qr(link: &str) -> Option<String> {
    use qrcode::render::unicode::Dense1x2;
    let code = qrcode::QrCode::with_error_correction_level(link, qrcode::EcLevel::L).ok()?;
    Some(
        code.render::<Dense1x2>()
            .dark_color(Dense1x2::Dark)
            .light_color(Dense1x2::Light)
            .build(),
    )
}

/// One step as a line of JSON (contract 5.3).
fn show_json(step: &Step) {
    let Ok(mut line) = serde_json::to_string(step) else {
        return;
    };
    line.push('\n');
    // Only the offer holds the secret, and the caller asked for exactly that.
    if matches!(step, Step::Offer { .. }) {
        output::secret_out(&line);
    } else {
        output::out(&line);
    }
}

fn show_text(step: &Step) {
    match step {
        Step::Offer {
            link, expires_at, ..
        } => {
            if let Some(code) = qr(link.expose()) {
                output::outln("scan this with the approver app:\n");
                output::secret_out(&format!("{code}\n"));
            }
            output::outln(
                "\nor open this link on the device (it works once, keep it to yourself):",
            );
            output::secret_out(&format!("{}\n", link.expose()));
            output::outln(&format!(
                "\nwaiting for the device until {}",
                rfc3339(*expires_at)
            ));
        }
        Step::Claimed {
            device_id,
            name,
            platform,
            replaces,
            ..
        } => {
            output::outln(&format!(
                "\n{name} ({}, {device_id}) wants to become an approver.\n\nIt shows six words now. \
                 cy asks for them, and some of the words it offers are wrong on purpose, so that you \
                 look at the device. Strange words are therefore no sign of an attack: say no to \
                 them and cy goes on. Say yes only to the words on the device's own screen, never to \
                 words from this terminal or a chat.",
                platform.as_str(),
            ));
            if let Some(old) = replaces {
                output::outln(&format!("it replaces the device {old}"));
            }
        }
        // The result is reported at the end.
        Step::Confirmed { .. } | Step::Rejected { .. } | Step::Expired => {}
    }
}

async fn pair(app: &App, key: &LocalOwner<'_>, options: &PairOptions, json: bool) -> CyResult<u8> {
    let hub = carrier(app)?;
    let end = if json {
        let closed = stdin_closed();
        let cancelled = async {
            let _ = closed.await;
        };
        owner::pair(app, key, &hub, options, &mut show_json, cancelled).await?
    } else {
        let cancelled = async {
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        owner::pair(app, key, &hub, options, &mut show_text, cancelled).await?
    };
    // With --json the steps were the output already.
    let ended = |code, message: String| {
        if json {
            EXIT_ERROR
        } else {
            output::render_error(&CyError::new(code, message), false)
        }
    };
    Ok(match end {
        PairEnd::Paired { name, note } => {
            if let Some(note) = note {
                output::errln(&format!("note: {note}"));
            }
            if !json {
                output::outln(&format!("{name} is an approver device now"));
            }
            EXIT_OK
        }
        PairEnd::Rejected(why) => ended("pairing.rejected", format!("nothing was paired: {why}")),
        PairEnd::Expired => ended("pairing.expired", "no device was paired in time".to_owned()),
        PairEnd::Cancelled => ended("pairing.cancelled", "pairing was cancelled".to_owned()),
    })
}

async fn remove(app: &App, key: &LocalOwner<'_>, which: &str, json: bool) -> CyResult<u8> {
    let (device, roster) = match owner::remove_device(app, key, which) {
        Ok(done) => done,
        Err(e) if json => {
            let line = json!({ "step": "rejected", "reason": e.message, "code": e.code });
            output::outln(&line.to_string());
            return Ok(e.exit);
        }
        Err(e) => return Err(e),
    };
    if let Some(note) = owner::publish(app, &carrier(app)?).await? {
        output::errln(&format!("note: {note}"));
    }
    let report = Report::ok(
        json!({ "step": "removed", "device_id": device.id, "roster_version": roster.version }),
        format!("{} can no longer approve anything", device.name),
    );
    Ok(output::render(&report, json))
}

/// The devices of a roster, one line each.
#[must_use]
pub fn list_text(roster: &Roster) -> String {
    if roster.devices.is_empty() {
        return "no approver devices; pair one with `cy device pair`".to_owned();
    }
    let lines: Vec<String> = roster
        .devices
        .iter()
        .map(|d| {
            let tiers = if d.may_decide(Tier::Strong) {
                "word and strong"
            } else {
                "word"
            };
            let presence = match d.presence {
                Presence::None => "no presence check",
                other => other.as_str(),
            };
            format!(
                "device {}: {} ({}), {presence}, decides {tiers}, added {}",
                d.name,
                d.platform.as_str(),
                d.id,
                rfc3339(d.added_at)
            )
        })
        .collect();
    lines.join("\n")
}

/// `cy device list`.
///
/// # Errors
///
/// No roster, or one that does not count.
pub fn list(app: &App) -> CyResult<Report> {
    let roster = store::roster(app)?.ok_or_else(off)?;
    let devices: Vec<Value> = roster
        .devices
        .iter()
        .map(|d| {
            json!({
                "id": d.id, "name": d.name, "platform": d.platform, "presence": d.presence,
                "tiers": d.tiers, "added_at": rfc3339(d.added_at),
            })
        })
        .collect();
    Ok(Report::ok(
        json!({ "devices": devices, "roster_version": roster.version }),
        list_text(&roster),
    ))
}
