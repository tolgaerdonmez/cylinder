//! `cy grant wait`: an agent waits for the owner's answer.
//!
//! The loop reads this box's own state, so an approval by any path ends the wait. Between two
//! looks it lets a [`Syncer`] collect decisions from the hub; when there is no hub, or it does not
//! answer, it only looks more often.

use std::time::Duration;

use tokio::time::Instant;

use super::{State, expired, get, request_id, result, resume, sweep};
use crate::app::App;
use crate::output::{CyError, CyResult, Report};

/// The default `--timeout`: ten minutes.
pub const DEFAULT_TIMEOUT_MS: i64 = 10 * crate::clock::MINUTE;
/// How long one sync may wait at the hub for a decision, in seconds.
const HUB_WAIT_SECS: u32 = 25;
/// How often the box's own state is read.
const POLL: Duration = Duration::from_secs(2);
/// How long a hub that did not answer is left alone.
const HUB_RETRY: Duration = Duration::from_secs(30);

/// Exchanges requests and decisions with the hub.
pub trait Syncer {
    /// Syncs once; `wait_on` is a request id and the seconds the hub may hold the call until that
    /// request is decided. `false`: the hub is away.
    ///
    /// # Errors
    ///
    /// The sync failed; a waiting command treats it like a hub that is away.
    fn sync(&self, wait_on: Option<(&str, u32)>) -> CyResult<bool>;
}

/// A box without a hub.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSync;

impl Syncer for NoSync {
    fn sync(&self, _wait_on: Option<(&str, u32)>) -> CyResult<bool> {
        Ok(false)
    }
}

/// Waits until the grant `id` leaves `pending`, at most `timeout_ms`. An approved grant is issued
/// and reported like `cy grant resume` does; a denied one is reported with the owner's note
/// (exit 4); after the timeout the grant is reported as still pending (exit 3).
///
/// # Errors
///
/// `grant.not_found`, `grant.expired`, `grant.withdrawn`, or a failure while issuing.
pub async fn wait(app: &App, id: &str, timeout_ms: i64, syncer: &dyn Syncer) -> CyResult<Report> {
    let timeout = Duration::from_millis(u64::try_from(timeout_ms).unwrap_or(0));
    let started = Instant::now();
    let journal = app.journal()?;
    let mut hub_retry_at = started;
    loop {
        let turn = Instant::now();
        sweep(app)?;
        let grant = get(&journal, id)?;
        match grant.state {
            State::Pending => {}
            State::Approved => return resume(app, id).await,
            State::Expired => return Err(expired(&grant)),
            State::Ended if grant.issued_at.is_none() => {
                return Err(CyError::new(
                    "grant.withdrawn",
                    format!("grant `{id}` was withdrawn before it was issued"),
                ));
            }
            State::Ended => {
                return Err(CyError::new(
                    "grant.inactive",
                    format!("grant `{id}` is ended"),
                ));
            }
            State::Active | State::Denied | State::Failed => return Ok(result(app, &grant)),
        }
        let left = timeout.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Ok(result(app, &grant));
        }
        if turn >= hub_retry_at {
            let request = request_id(app, id);
            let secs = u32::try_from(left.as_millis().div_ceil(1000))
                .unwrap_or(HUB_WAIT_SECS)
                .min(HUB_WAIT_SECS);
            if !syncer
                .sync(request.as_deref().map(|r| (r, secs)))
                .unwrap_or(false)
            {
                hub_retry_at = Instant::now() + HUB_RETRY;
            }
            // The sync may just have brought the decision.
            if get(&journal, id)?.state != State::Pending {
                continue;
            }
        }
        // A sync that already took a while needs no pause; one that answered at once does.
        let pause = POLL
            .saturating_sub(turn.elapsed())
            .min(timeout.saturating_sub(started.elapsed()));
        tokio::time::sleep(pause).await;
    }
}
