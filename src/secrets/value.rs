//! Secret values in memory.

use zeroize::Zeroizing;

/// A secret value. It implements neither `Debug`, `Display` nor `Serialize`, so it cannot reach
/// output or logs by accident, and its memory is wiped when it is dropped.
pub struct Value(Zeroizing<String>);

impl Value {
    /// Wraps `value`.
    #[must_use]
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    /// The value, for handing to a child process.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}
