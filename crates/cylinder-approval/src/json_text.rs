//! JSON that is passed on byte for byte.

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::Refusal;

/// JSON whose exact text is kept when it is read and written again: audit details, whose text
/// the audit chain hashes, and a device's claim, which the hub passes on as it arrived.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JsonText(Box<RawValue>);

impl JsonText {
    /// Takes JSON text as it is.
    ///
    /// # Errors
    /// [`Refusal::Malformed`] when it is not one JSON value.
    pub fn new(text: String) -> Result<Self, Refusal> {
        RawValue::from_string(text)
            .map(Self)
            .map_err(|e| Refusal::Malformed(e.to_string()))
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.get()
    }
}

impl PartialEq for JsonText {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for JsonText {}
