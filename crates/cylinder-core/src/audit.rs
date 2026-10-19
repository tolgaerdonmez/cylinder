//! The append-only, hash-chained audit log.
//!
//! Records are appended inside the transaction of the operation they describe (see
//! [`crate::store::Tx::audit`]), so an operation whose audit cannot be written does not happen.
//! Each record's hash covers its fields and the previous hash; triggers refuse `UPDATE` and
//! `DELETE`. Anyone able to write the database file can still rebuild the whole chain, so on its
//! own the chain is evidence against accidents, not against an attacker with write access.

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::error::Result;
use crate::store::{Cause, Store, now_ms};

/// The `prev_hash` of the first record.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// One audit record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Sequence number, starting at 1.
    pub seq: i64,
    /// Unix milliseconds.
    pub at: i64,
    /// The plugin that caused it.
    pub plugin: String,
    /// What happened, such as `journal.intent`.
    pub action: String,
    /// What it happened to, such as a fiber id.
    pub subject: String,
    /// Structured details (JSON text).
    pub data: String,
    /// The previous record's hash.
    pub prev_hash: String,
    /// This record's hash.
    pub hash: String,
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn digest(
    seq: i64,
    at: i64,
    plugin: &str,
    action: &str,
    subject: &str,
    data: &str,
    prev: &str,
) -> String {
    let canonical =
        serde_json::to_string(&(seq, at, plugin, action, subject, data, prev)).unwrap_or_default();
    hex(&Sha256::digest(canonical.as_bytes()))
}

pub(crate) fn append(
    conn: &Connection,
    cause: &Cause,
    action: &str,
    subject: &str,
    data: &serde_json::Value,
) -> Result<()> {
    let last: Option<(i64, String)> = conn
        .query_row(
            "SELECT seq, hash FROM audit ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (seq, prev) = last.map_or((1, GENESIS.to_owned()), |(s, h)| (s + 1, h));
    let at = now_ms();
    let data = serde_json::to_string(data).unwrap_or_else(|_| "null".to_owned());
    let hash = digest(seq, at, &cause.plugin, action, subject, &data, &prev);
    conn.execute(
        "INSERT INTO audit (seq, at, plugin, action, subject, data, prev_hash, hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![seq, at, cause.plugin, action, subject, data, prev, hash],
    )?;
    Ok(())
}

/// Where and why the chain breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainBreak {
    /// The first record that does not verify.
    pub seq: i64,
    /// Why.
    pub reason: String,
}

impl std::fmt::Display for ChainBreak {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "audit chain broken at record {}: {}",
            self.seq, self.reason
        )
    }
}

/// All records in order.
///
/// # Errors
///
/// A database error.
pub fn records(store: &Store) -> Result<Vec<Record>> {
    store.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT seq, at, plugin, action, subject, data, prev_hash, hash FROM audit ORDER BY seq",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Record {
                seq: r.get(0)?,
                at: r.get(1)?,
                plugin: r.get(2)?,
                action: r.get(3)?,
                subject: r.get(4)?,
                data: r.get(5)?,
                prev_hash: r.get(6)?,
                hash: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
}

/// Recomputes the chain. `Ok(Ok(n))` is an intact chain of `n` records.
///
/// # Errors
///
/// A database error (the outer result); a break is the inner `Err`.
pub fn verify(store: &Store) -> Result<Result<usize, ChainBreak>> {
    let records = records(store)?;
    let mut prev = GENESIS.to_owned();
    for (i, r) in records.iter().enumerate() {
        let expected_seq = i64::try_from(i).unwrap_or(i64::MAX) + 1;
        let reason = if r.seq != expected_seq {
            Some(format!("expected sequence {expected_seq}"))
        } else if r.prev_hash != prev {
            Some("previous hash does not match".to_owned())
        } else if digest(
            r.seq,
            r.at,
            &r.plugin,
            &r.action,
            &r.subject,
            &r.data,
            &r.prev_hash,
        ) != r.hash
        {
            Some("record hash does not match its contents".to_owned())
        } else {
            None
        };
        if let Some(reason) = reason {
            return Ok(Err(ChainBreak { seq: r.seq, reason }));
        }
        prev.clone_from(&r.hash);
    }
    Ok(Ok(records.len()))
}
