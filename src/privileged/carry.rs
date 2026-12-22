//! The unprivileged half of a sync on a `cy-priv` box: `cy` takes a signed body from `cy-priv`,
//! carries it to the hub and hands the answer back. It holds signed bytes and no key.

use std::time::{Duration, Instant};

use cylinder_approval::b64_encode;

use super::client::Client;
use super::request::{Op, WaitOn};
use crate::approval::carrier::{Carrier, Http, TOTAL, WAIT_EXTRA};
use crate::approval::sync::sync_call;
use crate::approval::{SyncOut, SyncReport};
use crate::grant::wait::Syncer;
use crate::output::{CyError, CyResult};

/// One sync, and a second one when the hub should hear what became of what it handed over.
/// `None` when there was nothing to call for: approvals are off here, or the hub was away just
/// now, nothing waits and `retry` is not set.
///
/// # Errors
///
/// What `cy-priv` refused. A hub that does not answer is not an error.
pub async fn sync(
    client: &Client,
    wait: Option<(&str, u32)>,
    retry: bool,
) -> CyResult<Option<SyncReport>> {
    let started = Instant::now();
    let Some(mut report) = once(client, wait, retry, TOTAL).await? else {
        return Ok(None);
    };
    if report.reached && report.has_news() {
        let left = if wait.is_some() {
            TOTAL
        } else {
            TOTAL.saturating_sub(started.elapsed())
        };
        if let Some(second) = once(client, None, false, left).await? {
            report.merge(second);
        }
    }
    Ok(Some(report))
}

async fn once(
    client: &Client,
    wait: Option<(&str, u32)>,
    retry: bool,
    left: Duration,
) -> CyResult<Option<SyncReport>> {
    let answer = client.report(&Op::SyncOut {
        parent: None,
        lease: None,
        wait: wait.map(|(request, seconds)| WaitOn {
            request: request.to_owned(),
            seconds,
        }),
        retry,
    })?;
    let malformed =
        |e: serde_json::Error| CyError::new("priv.bad_response", format!("cy-priv answered {e}"));
    let Some(out): Option<SyncOut> = serde_json::from_value(answer.json).map_err(malformed)? else {
        return Ok(None);
    };
    let within = if wait.is_some() {
        Duration::from_secs(u64::from(out.wait_s)) + WAIT_EXTRA
    } else {
        left
    };
    let called = Http::new(&out.urls)
        .call(sync_call(&out.signed, within)?)
        .await;
    let take = |answer: Option<&[u8]>| {
        client.report(&Op::SyncIn {
            parent: None,
            lease: None,
            sent: out.signed.clone(),
            answer: answer.map(b64_encode),
        })
    };
    let away = |why: String| {
        Some(SyncReport {
            hub_error: Some(why),
            ..SyncReport::default()
        })
    };
    match called {
        Ok(answer) => match take(Some(&answer)) {
            Ok(report) => serde_json::from_value(report.json)
                .map(Some)
                .map_err(malformed),
            Err(e) if e.code == "approval.hub_answer" => Ok(away(e.message)),
            Err(e) => Err(e),
        },
        Err(e) => {
            take(None)?;
            Ok(away(e.to_string()))
        }
    }
}

/// The sync after another command; it never fails that command.
pub async fn after(client: &Client) {
    if let Err(e) = sync(client, None, false).await {
        crate::output::errln(&format!("cy: approvals did not sync: {}", e.message));
    }
}

/// The [`Syncer`] of a waiting `cy` on a `cy-priv` box. A job's `cy` has none: the box itself
/// fetches its answer.
#[derive(Debug)]
pub struct ClientSync<'a>(pub &'a Client);

impl Syncer for ClientSync<'_> {
    fn sync(&self, wait_on: Option<(&str, u32)>) -> CyResult<bool> {
        if wait_on.is_none() {
            return Ok(false);
        }
        crate::approval::sync::on_a_thread(sync(self.0, wait_on, false))
            .map(|report| report.is_some_and(|r| r.reached))
    }
}
