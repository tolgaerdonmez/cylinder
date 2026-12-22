//! The owner's presence: on a Mac whose Keychain root holds the owner signing key, owner-only
//! actions are confirmed at a macOS `LocalAuthentication` prompt (Touch ID, or the account
//! password) instead of a cylinder passphrase.
//!
//! [`Presence`] is the seam: commands ask it with a reason, [`SystemPresence`] shows the real
//! prompt, and tests put a [`Fixed`] answer on the [`crate::app::App`] so no test shows a dialog.
//!
//! What a yes proves is narrow: someone who can unlock this Mac accepted the reason shown. The
//! check runs in `cy`'s own code (a file-based keychain item cannot demand Touch ID itself), so
//! it holds only while `cy` is hardened; and a same-user program can still write cylinder's
//! journal directly (`separation: none`).

use std::sync::Mutex;
use std::time::Duration;

/// How long a prompt waits for the owner before it closes.
pub const TIMEOUT: Duration = Duration::from_secs(120);

/// Why the owner's presence was not confirmed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PresenceError {
    /// The prompt was shown and the owner cancelled, failed or did not answer in time.
    #[error("not confirmed: {0}")]
    Declined(String),
    /// No prompt could be shown (`CYLINDER_NO_TTY`, no GUI session, not macOS).
    #[error("no prompt available: {0}")]
    Unavailable(String),
}

/// Asks the owner to confirm an action in person.
pub trait Presence: Send + Sync {
    /// Shows a prompt for `reason` (macOS words it as "\"cy\" is trying to <reason>.") and waits
    /// for the answer.
    ///
    /// # Errors
    ///
    /// The owner did not confirm, or no prompt could be shown.
    fn confirm(&self, reason: &str) -> Result<(), PresenceError>;

    /// [`Presence::confirm`] with another time limit than [`TIMEOUT`].
    ///
    /// # Errors
    ///
    /// As [`Presence::confirm`].
    fn confirm_within(&self, reason: &str, timeout: Duration) -> Result<(), PresenceError> {
        let _ = timeout;
        self.confirm(reason)
    }

    /// Whether a prompt could be shown now, without showing one.
    ///
    /// # Errors
    ///
    /// Why it could not.
    fn available(&self) -> Result<(), String> {
        Ok(())
    }
}

/// The real prompt: `LocalAuthentication` on macOS, never shown with `CYLINDER_NO_TTY` set (which
/// only ever makes `cy` stricter), unavailable elsewhere.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemPresence;

fn no_tty() -> Option<PresenceError> {
    std::env::var_os("CYLINDER_NO_TTY")
        .map(|_| PresenceError::Unavailable("CYLINDER_NO_TTY is set".to_owned()))
}

impl Presence for SystemPresence {
    fn confirm(&self, reason: &str) -> Result<(), PresenceError> {
        self.confirm_within(reason, TIMEOUT)
    }

    fn confirm_within(&self, reason: &str, timeout: Duration) -> Result<(), PresenceError> {
        if let Some(e) = no_tty() {
            return Err(e);
        }
        platform::confirm(reason, timeout)
    }

    fn available(&self) -> Result<(), String> {
        if let Some(e) = no_tty() {
            return Err(e.to_string());
        }
        platform::available()
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::time::Duration;

    use cylinder_sys::presence::{self, Outcome};

    use super::PresenceError;

    pub fn confirm(reason: &str, timeout: Duration) -> Result<(), PresenceError> {
        match presence::confirm(reason, timeout, true) {
            Outcome::Confirmed => Ok(()),
            Outcome::Declined(why) => Err(PresenceError::Declined(why)),
            Outcome::Unavailable(why) => Err(PresenceError::Unavailable(why)),
        }
    }

    pub fn available() -> Result<(), String> {
        presence::available()
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::PresenceError;

    const WHY: &str = "owner presence prompts need macOS";

    pub fn confirm(_: &str, _: std::time::Duration) -> Result<(), PresenceError> {
        Err(PresenceError::Unavailable(WHY.to_owned()))
    }

    pub fn available() -> Result<(), String> {
        Err(WHY.to_owned())
    }
}

/// A fixed answer that records every reason it was asked with, for tests.
#[derive(Debug)]
pub struct Fixed {
    answer: Result<(), PresenceError>,
    asked: Mutex<Vec<String>>,
}

impl Fixed {
    /// Always confirms.
    #[must_use]
    pub fn confirm() -> Self {
        Self::new(Ok(()))
    }

    /// Always answers `answer`.
    #[must_use]
    pub fn new(answer: Result<(), PresenceError>) -> Self {
        Self {
            answer,
            asked: Mutex::new(Vec::new()),
        }
    }

    /// The reasons asked so far.
    ///
    /// # Panics
    ///
    /// A poisoned lock.
    #[must_use]
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("lock").clone()
    }
}

impl Presence for Fixed {
    fn confirm(&self, reason: &str) -> Result<(), PresenceError> {
        self.asked.lock().expect("lock").push(reason.to_owned());
        self.answer.clone()
    }
}

/// A reason for the prompt from text that may hold anything: one line, control characters
/// replaced, at most `max` characters.
#[must_use]
pub fn reason_text(text: &str, max: usize) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect();
    if text.chars().count() > max {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_text_is_one_bounded_line() {
        assert_eq!(reason_text("a\nb\tc", 10), "a b c");
        assert_eq!(reason_text("abcdef", 3), "abc…");
    }

    #[test]
    fn fixed_records_reasons() {
        let p = Fixed::new(Err(PresenceError::Declined("no".to_owned())));
        assert!(p.confirm("approve x").is_err());
        assert_eq!(p.asked(), vec!["approve x".to_owned()]);
    }
}
