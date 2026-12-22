//! Strict JSON reading.
//!
//! serde alone is lenient in ways that matter for signed bytes: a struct also reads from an
//! array (`[1, "ar_…"]`) and an enum from `{"approve": null}`. An app that shows the bytes
//! would see something else than the box. So what was read must also be what was written.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{Refusal, VERSION};

/// Reads `bytes` as a `T` whose `v` is [`VERSION`]. `known` looks at the raw object first, so
/// that a newer kind is reported as such and not as malformed.
pub(crate) fn from_slice<T: Serialize + DeserializeOwned>(
    bytes: &[u8],
    known: impl Fn(&Value) -> Result<(), Refusal>,
) -> Result<T, Refusal> {
    let raw: Value = serde_json::from_slice(bytes).map_err(malformed)?;
    if !raw.is_object() {
        return Err(Refusal::malformed("not a JSON object"));
    }
    match raw.get("v") {
        Some(Value::Number(v)) if v.as_u64() == Some(VERSION) => {}
        Some(Value::Number(v)) => return Err(Refusal::Unsupported(format!("version {v}"))),
        _ => return Err(Refusal::malformed("`v` is missing or not a number")),
    }
    known(&raw)?;
    let read: T = serde_json::from_slice(bytes).map_err(malformed)?;
    let written = serde_json::to_value(&read).map_err(malformed)?;
    if says_the_same(&raw, &written) {
        Ok(read)
    } else {
        Err(Refusal::malformed("a value has the wrong JSON type"))
    }
}

#[allow(clippy::needless_pass_by_value)] // for `map_err`
fn malformed(error: serde_json::Error) -> Refusal {
    Refusal::Malformed(error.to_string())
}

/// Whether everything in `read` stands in `raw` in the same shape. Fields only in `raw` are
/// unknown ones, which the type itself refuses where it must; a `null` may be left out.
fn says_the_same(raw: &Value, read: &Value) -> bool {
    match (raw, read) {
        (Value::Object(raw), Value::Object(read)) => {
            read.iter().all(|(name, value)| match raw.get(name) {
                Some(written) => says_the_same(written, value),
                None => value.is_null(),
            })
        }
        (Value::Array(raw), Value::Array(read)) => {
            raw.len() == read.len() && raw.iter().zip(read).all(|(a, b)| says_the_same(a, b))
        }
        (raw, read) => raw == read,
    }
}
