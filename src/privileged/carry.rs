//! The unprivileged half of a sync on a `cy-priv` box: `cy` takes a signed body from `cy-priv`,
//! carries it to the hub and hands the answer back. It holds signed bytes and no key.

use std::time::{Duration, Instant};

use cylinder_approval::b64_encode;

use super::client::Client;
use super::request::{Op, WaitOn};
use crate::approval::carrier::{Carrier, Http, HubError, TOTAL, WAIT_EXTRA};
use crate::approval::sync::{Heard, stay, sync_call};
use crate::approval::{SyncOut, SyncReport};
use crate::grant::wait::Syncer;
use crate::output::{CyError, CyResult, errln};

/// The way of an unprivileged `cy` to the hub and back.
#[derive(Debug)]
pub struct Carry<'a> {
    client: &'a Client,
    /// The grant this process runs under and its lease, for a job.
    job: Option<(String, String)>,
}

impl<'a> Carry<'a> {
    /// For the job that runs under the grant `job`, which carries only its own requests, or for
    /// a user who may speak for the box.
    ///
    /// # Errors
    ///
    /// `priv.no_lease` when the job's lease cannot be read.
    pub fn new(client: &'a Client, job: Option<&str>) -> CyResult<Self> {
        let job = job
            .map(|grant| Ok::<_, CyError>((grant.to_owned(), client.lease(grant)?)))
            .transpose()?;
        Ok(Self { client, job })
    }

    /// One sync, and a second one when the hub should hear what became of what it handed over. When
    /// it took an answer that can still be taken back, it stays until that counts
    /// ([`crate::approval::sync::stay`]).
    /// `None` when there was nothing to call for: approvals are off here, or the hub was away
    /// just now, nothing waits and `retry` is not set.
    ///
    /// # Errors
    ///
    /// What `cy-priv` refused. A hub that does not answer is not an error.
    pub async fn sync(
        &self,
        wait: Option<(&str, u32)>,
        retry: bool,
    ) -> CyResult<Option<SyncReport>> {
        let started = Instant::now();
        let Some(Heard { mut report, news }) = self.once(wait, retry, TOTAL).await? else {
            return Ok(None);
        };
        if news {
            let left = if wait.is_some() {
                TOTAL
            } else {
                TOTAL.saturating_sub(started.elapsed())
            };
            if let Some(second) = self.once(None, false, left).await? {
                report.merge(second.report);
            }
        }
        stay(&mut report, |wait| {
            Box::pin(async move {
                let wait = wait
                    .as_ref()
                    .map(|(request, seconds)| (request.as_str(), *seconds));
                self.once(wait, false, TOTAL).await
            })
        })
        .await?;
        Ok(Some(report))
    }

    async fn once(
        &self,
        wait: Option<(&str, u32)>,
        retry: bool,
        left: Duration,
    ) -> CyResult<Option<Heard>> {
        let (parent, lease) = self.job.clone().unzip();
        let answer = self.client.report(&Op::SyncOut {
            parent: parent.clone(),
            lease: lease.clone(),
            wait: wait.map(|(request, seconds)| WaitOn {
                request: request.to_owned(),
                seconds,
            }),
            retry,
        })?;
        let malformed = |e: serde_json::Error| {
            CyError::new("priv.bad_response", format!("cy-priv answered {e}"))
        };
        let out: Option<SyncOut> = serde_json::from_value(answer.json).map_err(malformed)?;
        let Some(out) = out else {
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
        let taken = self.client.report(&Op::SyncIn {
            parent,
            lease,
            sent: out.signed,
            answer: called.as_ref().ok().map(|a| b64_encode(a)),
        });
        let failed = |away: bool, why: String| SyncReport {
            away,
            hub_error: Some(why),
            ..SyncReport::default()
        };
        let brought = match (called, taken) {
            (Err(e), Ok(_)) => failed(matches!(e, HubError::Away(_)), e.to_string()),
            (Ok(_), Err(e)) if e.code == "approval.hub_answer" => failed(false, e.message),
            (Ok(_), Ok(report)) => serde_json::from_value(report.json).map_err(malformed)?,
            (_, Err(e)) => return Err(e),
        };
        Ok(Some(Heard::new(out.settled, brought)))
    }

    /// The sync after another command; it never fails that command.
    pub async fn after(&self) {
        match self.sync(None, false).await {
            Ok(report) => {
                for request in report.iter().flat_map(|r| &r.undelivered) {
                    errln(&format!("cy: the hub did not take request {request}"));
                }
            }
            Err(e) => errln(&format!("cy: approvals did not sync: {}", e.message)),
        }
    }
}

impl Syncer for Carry<'_> {
    fn sync(&self, wait_on: Option<(&str, u32)>) -> CyResult<bool> {
        // Without a request there is nothing the hub could answer.
        if wait_on.is_none() {
            return Ok(false);
        }
        crate::approval::sync::on_a_thread(self.sync(wait_on, false))
            .map(|report| report.is_some_and(|r| r.reached))
    }
}
