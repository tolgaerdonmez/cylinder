//! Strict JSON reading.
//!
//! serde alone is lenient in ways that matter for signed bytes: a struct also reads from an
//! array (`[1, "ar_…"]`) and an enum from `{"approve": null}`. An app that shows the bytes
//! would see something else than the box. So what was read must also be what was written.

use std::fmt;

use serde::de::{DeserializeOwned, Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::keys::is_plain_line;
use crate::{Refusal, VERSION};

/// Reads `bytes` as a `T` whose `v` is [`VERSION`]. `known` looks at the raw object first, so
/// that a newer kind is reported as such and not as malformed. With `plain_text` every string
/// and every field name in the body, unknown ones included, must be one plain line.
pub(crate) fn from_slice<T: Serialize + DeserializeOwned>(
    bytes: &[u8],
    plain_text: bool,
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
    if plain_text {
        serde_json::from_slice::<PlainText>(bytes).map_err(malformed)?;
    }
    let read: T = serde_json::from_slice(bytes).map_err(malformed)?;
    let written = serde_json::to_value(&read).map_err(malformed)?;
    if says_the_same(&raw, &written) {
        Ok(read)
    } else {
        Err(Refusal::malformed("a value has the wrong JSON type"))
    }
}

#[expect(clippy::needless_pass_by_value, reason = "for `map_err`")]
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

/// JSON in which every string and field name is one plain line. It walks the text itself and
/// not a [`Value`], which would keep only the last of several fields with one name.
struct PlainText;

impl PlainText {
    fn check<E: Error>(text: &str) -> Result<Self, E> {
        if is_plain_line(text) {
            Ok(Self)
        } else {
            Err(E::custom(
                "a string or field name has a control, line or direction character",
            ))
        }
    }
}

impl<'de> Deserialize<'de> for PlainText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(PlainTextVisitor)
    }
}

struct PlainTextVisitor;

impl<'de> Visitor<'de> for PlainTextVisitor {
    type Value = PlainText;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON with plain text")
    }

    fn visit_bool<E: Error>(self, _: bool) -> Result<PlainText, E> {
        Ok(PlainText)
    }

    fn visit_i64<E: Error>(self, _: i64) -> Result<PlainText, E> {
        Ok(PlainText)
    }

    fn visit_u64<E: Error>(self, _: u64) -> Result<PlainText, E> {
        Ok(PlainText)
    }

    fn visit_f64<E: Error>(self, _: f64) -> Result<PlainText, E> {
        Ok(PlainText)
    }

    fn visit_unit<E: Error>(self) -> Result<PlainText, E> {
        Ok(PlainText)
    }

    fn visit_str<E: Error>(self, text: &str) -> Result<PlainText, E> {
        PlainText::check(text)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<PlainText, A::Error> {
        while items.next_element::<PlainText>()?.is_some() {}
        Ok(PlainText)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<PlainText, A::Error> {
        // Names go through `visit_str` as well.
        while fields.next_entry::<PlainText, PlainText>()?.is_some() {}
        Ok(PlainText)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_covers_every_string_and_name() {
        let check = |text: &str| serde_json::from_str::<PlainText>(text).is_ok();
        assert!(check(
            r#"{"a":[1,-1,1.5,true,null,{"b":"\u05e9 ok"}],"c":{}}"#
        ));
        for bad in [
            r#"{"a":"x\u202ey"}"#,
            "{\"a\":\"x\u{202e}y\"}",
            r#"{"a\u2066":1}"#,
            r#"{"a":[[{"b":["\n"]}]]}"#,
            r#"{"a":{"b\t":1}}"#,
            r#"{"a":"\u2028"}"#,
            // A repeated name must not hide its first value.
            r#"{"a":"\u200f","a":"ok"}"#,
        ] {
            assert!(!check(bad), "{bad}");
        }
    }
}
