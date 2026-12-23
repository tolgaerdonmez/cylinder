//! Who is calling: devices by a signature over the call, boxes by a signed body.

use std::collections::HashMap;

use axum::body::to_bytes;
use axum::extract::{FromRequest, Query, Request};
use axum::http::HeaderMap;
use cylinder_approval::hubauth::{self, CallAuth, CallRefusal};
use cylinder_approval::{Device, PublicKey, Refusal, digest};
use rusqlite::{Connection, OptionalExtension, params};
use serde::de::DeserializeOwned;

use crate::error::{ApiError, ApiResult};
use crate::serve::{Hub, MAX_BODY, MAX_PAGE};
use crate::store::Tx;

/// The largest sync body: 500 audit records, grants and requests.
const MAX_BOX_BODY: usize = 8 * 1024 * 1024;

/// One HTTP call, read whole.
#[derive(Debug)]
pub struct Call {
    method: String,
    target: String,
    headers: HeaderMap,
    query: HashMap<String, String>,
    /// The body bytes.
    pub body: Vec<u8>,
}

impl<S: Send + Sync> FromRequest<S> for Call {
    type Rejection = ApiError;

    async fn from_request(request: Request, _: &S) -> ApiResult<Self> {
        let (parts, body) = request.into_parts();
        let limit = if parts.uri.path().starts_with("/v1/box/") {
            MAX_BOX_BODY
        } else {
            MAX_BODY
        };
        let body = to_bytes(body, limit).await.map_err(|_| {
            ApiError::invalid(format!("the body is unreadable or above {limit} bytes"))
        })?;
        let Query(query) = Query::try_from_uri(&parts.uri)
            .map_err(|_| ApiError::invalid("the query is malformed"))?;
        Ok(Self {
            method: parts.method.to_string(),
            target: parts
                .uri
                .path_and_query()
                .map(ToString::to_string)
                .unwrap_or_default(),
            headers: parts.headers,
            query,
            body: body.to_vec(),
        })
    }
}

impl Call {
    /// A header as text.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// A query parameter; an empty one counts as absent.
    #[must_use]
    pub fn query(&self, name: &str) -> Option<&str> {
        self.query
            .get(name)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// A whole number from the query.
    ///
    /// # Errors
    ///
    /// `invalid` when it is not a number.
    pub fn number(&self, name: &str) -> ApiResult<Option<i64>> {
        self.query(name)
            .map(|v| {
                v.parse()
                    .map_err(|_| ApiError::invalid(format!("`{name}` is not a number")))
            })
            .transpose()
    }

    /// The page size: 50 unless told otherwise, at most 200.
    ///
    /// # Errors
    ///
    /// `invalid` when it is not a number above zero.
    pub fn limit(&self) -> ApiResult<i64> {
        match self.number("limit")? {
            Some(n) if n < 1 => Err(ApiError::invalid("`limit` starts at 1")),
            n => Ok(n.unwrap_or(50).min(MAX_PAGE)),
        }
    }

    /// The body as JSON.
    ///
    /// # Errors
    ///
    /// `invalid` when it is not what was expected.
    pub fn json<T: DeserializeOwned>(&self) -> ApiResult<T> {
        serde_json::from_slice(&self.body).map_err(|e| ApiError::invalid(format!("the body: {e}")))
    }
}

/// The error a caller gets for an object that does not count.
#[must_use]
pub fn refused(refusal: &Refusal) -> ApiError {
    let (status, code) = match refusal {
        Refusal::Unsupported(_) => (400, "unsupported_version"),
        Refusal::Signature | Refusal::Device | Refusal::Owner => (401, "bad_signature"),
        Refusal::Presence => (403, "presence_required"),
        Refusal::Tier => (403, "tier_not_allowed"),
        Refusal::Digest => (409, "digest_mismatch"),
        Refusal::Decided => (409, "already_decided"),
        Refusal::Expired => (410, "expired"),
        Refusal::Time => (401, "clock_skew"),
        Refusal::Replayed => (401, "replayed"),
        Refusal::Malformed(_)
        | Refusal::Box
        | Refusal::Request
        | Refusal::Constraints
        | Refusal::Hold
        | Refusal::Stale { .. } => (400, "invalid"),
    };
    ApiError::new(status, code, refusal.to_string())
}

fn call_refused(refusal: &CallRefusal) -> ApiError {
    let status = match refusal {
        CallRefusal::Invalid(_) => 400,
        _ => 401,
    };
    ApiError::new(status, refusal.code(), refusal.to_string())
}

/// Takes a nonce once. The same call may come again only when `repeatable`.
fn take_nonce(
    tx: &Tx<'_>,
    signer: &str,
    nonce: &str,
    call: &str,
    until: i64,
    repeatable: bool,
) -> ApiResult<()> {
    let seen: Option<String> = tx
        .conn
        .prepare_cached("SELECT digest FROM nonces WHERE signer = ?1 AND nonce = ?2")?
        .query_row([signer, nonce], |r| r.get(0))
        .optional()?;
    match seen {
        Some(before) if repeatable && before == call => Ok(()),
        Some(_) => Err(ApiError::new(
            401,
            "replayed",
            "this nonce was used before: sign the call again",
        )),
        None => {
            tx.conn
                .prepare_cached(
                    "INSERT INTO nonces (signer, nonce, digest, until) VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(params![signer, nonce, call, until])?;
            Ok(())
        }
    }
}

/// Takes the nonce of a box's signed body once.
///
/// # Errors
///
/// `replayed` for one the hub has seen.
pub fn take_box_nonce(tx: &Tx<'_>, name: &str, nonce: &str, time: i64) -> ApiResult<()> {
    let until = time.saturating_add(cylinder_approval::SKEW_MS);
    take_nonce(tx, &format!("box {name}"), nonce, "", until, false)
}

fn check(hub: &Hub, call: &Call, auth: &CallAuth, key: &str) -> ApiResult<()> {
    let key = PublicKey::parse(key).map_err(|r| refused(&r))?;
    let signed = hubauth::Call {
        method: &call.method,
        target: &call.target,
        body: &call.body,
    };
    let rule = auth
        .check(&signed, &key, hub.now())
        .map_err(|r| call_refused(&r))?;
    let bytes = hubauth::signing_bytes(&signed, auth.time, &auth.nonce, auth.valid_until);
    hub.write(|tx| {
        take_nonce(
            tx,
            &auth.device,
            &auth.nonce,
            &digest(&bytes),
            rule.keep_until,
            rule.repeatable,
        )?;
        tx.conn
            .prepare_cached("UPDATE devices SET last_seen_at = ?2 WHERE id = ?1")?
            .execute(params![auth.device, tx.now])?;
        Ok(())
    })
}

fn headers(call: &Call) -> ApiResult<CallAuth> {
    CallAuth::from_headers(|name| call.header(name)).map_err(|r| call_refused(&r))
}

/// The roster device that signed this call.
///
/// # Errors
///
/// `unauthenticated` for a device the hub never knew, `device_revoked` for one that is gone,
/// else what is wrong with the signature, the time or the nonce.
pub fn client(hub: &Hub, call: &Call) -> ApiResult<Device> {
    let auth = headers(call)?;
    let (key, current) = hub
        .store
        .read(|conn| {
            Ok(conn
                .prepare_cached(
                    "SELECT auth_key, active AND NOT left_self FROM devices WHERE id = ?1",
                )?
                .query_row([&auth.device], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
                })
                .optional()?)
        })?
        .ok_or_else(|| ApiError::unauthenticated("the hub does not know this device"))?;
    check(hub, call, &auth, &key)?;
    if !current {
        return Err(ApiError::revoked());
    }
    let roster = hub.roster()?;
    roster
        .device(&auth.device)
        .cloned()
        .ok_or_else(ApiError::revoked)
}

/// Checks that the device that claimed a pairing signed this call; it is not on a roster yet.
///
/// # Errors
///
/// As [`client`]; `unauthenticated` for another device.
pub fn claimant(hub: &Hub, call: &Call, device: &str, key: &str) -> ApiResult<()> {
    let auth = headers(call)?;
    if auth.device != device {
        return Err(ApiError::unauthenticated(
            "another device claimed this pairing",
        ));
    }
    check(hub, call, &auth, key)
}

/// Whether a device with an open stream may keep it.
///
/// # Errors
///
/// A database error.
pub fn still_paired(conn: &Connection, device: &str) -> ApiResult<bool> {
    Ok(conn
        .prepare_cached("SELECT active AND NOT left_self FROM devices WHERE id = ?1")?
        .query_row([device], |r| r.get(0))
        .optional()?
        .unwrap_or(false))
}

/// The version of the held roster, 0 without one.
///
/// # Errors
///
/// A database error.
pub fn roster_version(conn: &Connection) -> ApiResult<i64> {
    Ok(conn
        .query_row("SELECT version FROM roster WHERE id = 1", [], |r| r.get(0))
        .optional()?
        .unwrap_or(0))
}
