//! `cy approvals enable-box`: turns remote approvals on for a box that keeps cylinder apart from
//! its agents (`cy-priv`), over the owner-signed path to it.
//!
//! The box makes its own approval key and only ever sends its public half. The owner then signs
//! the next roster with that key on it, and the box takes the roster because its root-owned
//! config names the owner key that signed it.

use cylinder_approval::{BoxKind, PublicKey, RosterBox, Signed};
use serde_json::json;

use super::carrier::Carrier;
use super::owner::{self, OwnerKey};
use super::store;
use crate::app::App;
use crate::boxes::{self, BoxesSsh};
use crate::kernel::prompt::quoted;
use crate::output::{CyError, CyResult, Report};
use crate::privileged::approvals::SEPARATED;
use crate::privileged::signed::Action;

/// Turns approvals on for box `name` at SSH host `host`. Safe to run again: a box that is on the
/// roster with its key gets the current roster and nothing is signed anew.
///
/// # Errors
///
/// This machine has no roster or not the owner key, the owner did not confirm, or the box could
/// not be reached or refused. When only the last step failed, the roster lists the box already.
pub async fn enable_box(
    app: &App,
    owner: &dyn OwnerKey,
    ssh: &BoxesSsh,
    hub: &dyn Carrier,
    name: &str,
    host: &str,
) -> CyResult<Report> {
    let me = store::Me::load(app)?.ok_or_else(owner::off)?;
    owner::own_roster(app, &owner.public()?)?;
    if me.name == name {
        return Err(CyError::new(
            "approval.this_box",
            format!("`{name}` is this machine, and its approvals are on"),
        ));
    }
    let shown = quoted(&super::request::clean(name));
    let key = owner.confirm(&format!("turn on remote approvals on the box {shown}"))?;
    let send = |roster: Option<Signed>| {
        boxes::send(app, ssh, &key, name, host, Action::Approvals { roster })
    };
    let found = entry(name, &send(None)?.json)?;
    let listed = me.roster.boxes.contains(&found);
    let roster = if listed {
        me.roster
    } else {
        owner::add_box(app, owner, &found)?
    };
    let note = if listed {
        None
    } else {
        owner::publish(app, hub).await?
    };
    let version = roster.version;
    send(Some(roster.signed().clone())).map_err(|e| {
        let hint = e
            .hint
            .clone()
            .unwrap_or_else(|| "run the command again".into());
        CyError::new(
            e.code,
            format!(
                "roster version {version} lists `{name}`, but the box did not take it: {}",
                e.message
            ),
        )
        .exit(e.exit)
        .hint(hint)
    })?;
    let worth = if found.enforced {
        "agents there cannot act as cylinder, so your decisions are enforced"
    } else {
        "approvals there are advisory: agents can act as cylinder"
    };
    let mut text = format!(
        "remote approvals are on for box `{name}` (key {}), roster version {version}\n{worth}",
        cylinder_approval::group_fingerprint(&found.key.fingerprint()),
    );
    if let Some(note) = &note {
        text.push_str("\nnote: ");
        text.push_str(note);
    }
    Ok(Report::ok(
        json!({
            "box": name,
            "key_fingerprint": found.key.fingerprint(),
            "enforced": found.enforced,
            "roster_version": version,
            "note": note,
        }),
        text,
    ))
}

/// The roster entry of a box from what it answered.
fn entry(name: &str, answer: &serde_json::Value) -> CyResult<RosterBox> {
    let bad = || {
        CyError::new(
            "approval.box_answer",
            format!("box `{name}` did not say which approval key it has"),
        )
        .hint("update cylinder on the box")
    };
    let key: PublicKey = serde_json::from_value(answer["key"].clone()).map_err(|_| bad())?;
    let kind: BoxKind = serde_json::from_value(answer["kind"].clone()).map_err(|_| bad())?;
    if !matches!(key, PublicKey::Ed25519(_)) {
        return Err(bad());
    }
    Ok(RosterBox {
        name: name.to_owned(),
        key,
        kind,
        enforced: answer["separation"] == SEPARATED,
    })
}
