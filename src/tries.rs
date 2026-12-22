//! Wrong owner passphrases: each one is audited, and after a few the next has to wait.
//!
//! The wait is counted from the last wrong try and is short enough that the owner, who types the
//! right one, always gets in. It is kept per calling user, so nobody makes another user wait.

use std::time::Duration;

use cylinder_core::Cause;
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::App;
use crate::fsutil;
use crate::output::{self, CyError, CyResult};
use crate::redact::Secret;

/// Wrong tries in a row that cost nothing: typing errors.
const FREE: u32 = 3;
/// The longest wait before a try.
pub const LONGEST: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Wrong {
    in_a_row: u32,
    last_ms: i64,
}

impl Wrong {
    /// How long the next try has to wait at `now`.
    fn wait(self, now: i64) -> Duration {
        let Some(over) = self.in_a_row.checked_sub(FREE) else {
            return Duration::ZERO;
        };
        let full = Duration::from_secs(1 << over.min(5)).min(LONGEST);
        let since = u64::try_from(now.saturating_sub(self.last_ms)).unwrap_or(0);
        full.saturating_sub(Duration::from_millis(since))
    }
}

/// Whether `passphrase` is the owner's. One try per user at a time, after the wait it has earned.
///
/// # Errors
///
/// No passphrase is set, or a file or database error; the try does not count then.
pub fn passphrase_matches(app: &App, passphrase: &Secret) -> CyResult<bool> {
    // `SUDO_UID` is sudo's word only under `cy-priv`; elsewhere anyone can set it.
    let uid = if crate::privileged::active().is_some() {
        crate::privileged::caller_uid()
    } else {
        rustix::process::getuid().as_raw()
    };
    let journal = app.journal()?;
    let _one_at_a_time = fsutil::lock(&app.state_dir.join(format!("passphrase-{uid}.lock")))
        .map_err(CyError::internal)?;
    let key = format!("passphrase.wrong.{uid}");
    let wrong: Wrong = journal
        .store()
        .read(|conn| {
            Ok(conn
                .query_row("SELECT value FROM app_meta WHERE key = ?1", [&key], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?)
        })?
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let wait = wrong.wait(app.clock.now_ms());
    if !wait.is_zero() {
        output::errln(&format!(
            "cy: {} wrong passphrases in a row; checking this one in {} s",
            wrong.in_a_row,
            wait.as_secs() + 1
        ));
        std::thread::sleep(wait);
    }
    let right = app.rootstore().verify_passphrase(passphrase)?;
    if right && wrong.in_a_row == 0 {
        return Ok(true);
    }
    journal.store().write(|tx| {
        if right {
            tx.conn()
                .execute("DELETE FROM app_meta WHERE key = ?1", [&key])?;
            return Ok(());
        }
        let next = Wrong {
            in_a_row: wrong.in_a_row.saturating_add(1),
            last_ms: app.clock.now_ms(),
        };
        let text = serde_json::to_string(&next)
            .map_err(|e| cylinder_core::Error::Journal(e.to_string()))?;
        tx.conn().execute(
            "INSERT OR REPLACE INTO app_meta (key, value) VALUES (?1, ?2)",
            params![key, text],
        )?;
        tx.audit(
            &Cause::new(crate::grant::KERNEL),
            "approval.passphrase.wrong",
            "owner passphrase",
            &json!({ "uid": uid, "in_a_row": next.in_a_row }),
        )
    })?;
    Ok(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_grows_ends_and_has_a_limit() {
        let wait = |in_a_row, since| {
            Wrong {
                in_a_row,
                last_ms: 0,
            }
            .wait(since)
            .as_millis()
        };
        assert_eq!([0, 1, 2].map(|n| wait(n, 0)), [0, 0, 0]);
        assert_eq!(
            [3, 4, 5, 6, 7, 8, 1000].map(|n| wait(n, 0)),
            [1000, 2000, 4000, 8000, 16_000, 30_000, 30_000]
        );
        assert_eq!(wait(1000, 29_000), 1000);
        assert_eq!(wait(1000, 30_000), 0);
        assert_eq!(
            wait(1000, -5),
            30_000,
            "a clock set back does not add to it"
        );
    }
}
