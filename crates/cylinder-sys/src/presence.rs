//! The owner's presence: a `LocalAuthentication` prompt ("\"cy\" is trying to …", answered with
//! Touch ID, or the account password where Touch ID is missing or fails) that only someone who
//! can unlock this Mac can answer.
//!
//! What it proves is narrow: a person at this Mac, logged in as the user, accepted the reason
//! shown. It is not tied to any key; the caller decides what a yes allows. A program of the same
//! user cannot answer the prompt for the owner, but it can run `cy` and make the prompt appear.
//!
//! Every call here waits for the answer on the calling thread (the reply arrives on a private
//! queue) and gives up after a timeout by invalidating the context, which closes the prompt.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAError, LAPolicy};

/// How a presence check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The owner confirmed.
    Confirmed,
    /// The prompt was shown and not confirmed: cancelled, failed or timed out.
    Declined(String),
    /// No prompt could be shown (no logged-in GUI session, no account password, interaction
    /// not allowed).
    Unavailable(String),
}

fn describe(error: &NSError) -> (isize, String) {
    (error.code(), error.localizedDescription().to_string())
}

fn sort(code: isize, text: String) -> Outcome {
    let code = LAError(code);
    if [
        LAError::UserCancel,
        LAError::UserFallback,
        LAError::SystemCancel,
        LAError::AppCancel,
        LAError::AuthenticationFailed,
    ]
    .contains(&code)
    {
        Outcome::Declined(text)
    } else {
        Outcome::Unavailable(text)
    }
}

/// Whether a prompt could be shown now, without showing one.
///
/// # Errors
///
/// Why no prompt could be shown.
pub fn available() -> Result<(), String> {
    // SAFETY: a fresh context; `canEvaluatePolicy` only queries.
    let context = unsafe { LAContext::new() };
    // SAFETY: as above.
    unsafe { context.canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthentication) }
        .map_err(|e| describe(&e).1)
}

/// Shows the prompt with `reason` (macOS words it as "\"cy\" is trying to <reason>.") and waits
/// up to `timeout` for the answer. With `interactive` false nothing is shown: the check then
/// ends as [`Outcome::Unavailable`] (used to test the path without a dialog).
#[must_use]
pub fn confirm(reason: &str, timeout: Duration, interactive: bool) -> Outcome {
    // SAFETY: a fresh context.
    let context = unsafe { LAContext::new() };
    // SAFETY: a plain property.
    unsafe { context.setInteractionNotAllowed(!interactive) };
    // SAFETY: `canEvaluatePolicy` only queries.
    if let Err(e) = unsafe { context.canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthentication) }
    {
        let (_, text) = describe(&e);
        return Outcome::Unavailable(text);
    }
    let (tx, rx) = mpsc::channel::<Outcome>();
    let reply = RcBlock::new(move |ok: Bool, error: *mut NSError| {
        let outcome = if ok.as_bool() {
            Outcome::Confirmed
        } else {
            // SAFETY: on failure the reply carries NULL or a valid NSError for the call.
            match unsafe { error.as_ref() } {
                Some(e) => {
                    let (code, text) = describe(e);
                    sort(code, text)
                }
                None => Outcome::Declined("not confirmed".to_owned()),
            }
        };
        let _ = tx.send(outcome);
    });
    let text = NSString::from_str(reason);
    // SAFETY: the context, reason and block are live for the call; the block is called once,
    // on another queue, and only sends on a channel.
    unsafe {
        context.evaluatePolicy_localizedReason_reply(
            LAPolicy::DeviceOwnerAuthentication,
            &text,
            &reply,
        );
    }
    if let Ok(outcome) = rx.recv_timeout(timeout) {
        return outcome;
    }
    // SAFETY: invalidating closes the prompt; the reply then arrives with AppCancel.
    unsafe { context.invalidate() };
    let _ = rx.recv_timeout(Duration::from_secs(5));
    Outcome::Declined(format!("no answer within {} seconds", timeout.as_secs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_sort_into_declined_and_unavailable() {
        assert_eq!(
            sort(-2, "cancel".into()),
            Outcome::Declined("cancel".into())
        );
        assert_eq!(sort(-9, "app".into()), Outcome::Declined("app".into()));
        assert_eq!(
            sort(-1004, "not interactive".into()),
            Outcome::Unavailable("not interactive".into())
        );
        assert_eq!(
            sort(-5, "no passcode".into()),
            Outcome::Unavailable("no passcode".into())
        );
    }

    /// The whole call path without a dialog: with interaction off, evaluation must end at once
    /// as unavailable (or, where there is no GUI session at all, fail the same way earlier).
    #[test]
    fn no_dialog_without_interaction() {
        match confirm(
            "test cylinder without a dialog",
            Duration::from_secs(20),
            false,
        ) {
            Outcome::Unavailable(_) => {}
            other => panic!("expected unavailable, got {other:?}"),
        }
    }
}
