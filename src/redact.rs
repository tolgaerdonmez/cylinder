//! Secret values and the output redactor.
//!
//! Every [`Secret`] registers its value with a process-wide redactor when it is created, and
//! [`scrub`] replaces every registered value in a string. All of `cy`'s output goes through
//! [`crate::output`], which scrubs before writing, so a token the process handled cannot reach
//! stdout or stderr by accident. A panic hook prints scrubbed panic messages only.

use std::sync::Mutex;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

/// What a redacted value is replaced with.
pub const MASK: &str = "[redacted]";

/// Values shorter than this are not registered: they would mask ordinary words.
const MIN_LEN: usize = 8;

static REGISTRY: Mutex<Vec<Zeroizing<String>>> = Mutex::new(Vec::new());

fn registry() -> std::sync::MutexGuard<'static, Vec<Zeroizing<String>>> {
    REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Registers `value` so [`scrub`] masks it from now on.
pub fn register(value: &str) {
    if value.len() < MIN_LEN {
        return;
    }
    let mut values = registry();
    if !values.iter().any(|v| v.as_str() == value) {
        values.push(Zeroizing::new(value.to_owned()));
        // Longest first, so a value that contains another is masked whole.
        values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    }
}

/// `text` with every registered secret replaced by [`MASK`].
#[must_use]
pub fn scrub(text: &str) -> String {
    let values = registry();
    let mut out = text.to_owned();
    for value in values.iter() {
        if out.contains(value.as_str()) {
            out = out.replace(value.as_str(), MASK);
        }
    }
    out
}

/// A secret value. It implements neither `Debug` nor `Display`, is wiped from memory when
/// dropped, and is registered with the redactor when created.
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// Wraps and registers `value`.
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into();
        register(&value);
        Self(Zeroizing::new(value))
    }

    /// The value. Callers hand it only to the program that needs it (git, `gh`, GitHub).
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Clone for Secret {
    fn clone(&self) -> Self {
        Self(Zeroizing::new(self.0.as_str().to_owned()))
    }
}

impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Zeroizing::new(String::deserialize(d)?);
        Ok(Self::new(value.as_str()))
    }
}

/// Replaces the panic hook with one that prints only a scrubbed message and location.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".to_owned());
        let location = info
            .location()
            .map(|l| format!(" at {}:{}", l.file(), l.line()))
            .unwrap_or_default();
        eprintln!("cy: internal error: {}{location}", scrub(&message));
    }));
}

/// Sets `RLIMIT_CORE` to 0 for this process and its children, so root material and tokens never
/// land in a core file.
pub fn disable_core_dumps() {
    let none = rustix::process::Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    let _ = rustix::process::setrlimit(rustix::process::Resource::Core, none);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_scrubbed_longest_first() {
        let short = Secret::new("abcdefgh-short");
        let long = Secret::new("abcdefgh-short-and-longer");
        let text = format!("a {} b {}", long.expose(), short.expose());
        assert_eq!(scrub(&text), format!("a {MASK} b {MASK}"));
    }

    #[test]
    fn short_values_are_not_registered() {
        let _ = Secret::new("abc");
        assert_eq!(scrub("abc"), "abc");
    }

    #[test]
    fn deserialized_secrets_are_registered() {
        let s: Secret = serde_json::from_str("\"zzzz-deserialized-value\"").unwrap();
        assert_eq!(scrub(s.expose()), MASK);
    }
}
