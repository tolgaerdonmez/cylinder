//! Typed command results, structured errors, exit codes and redacted printing.
//!
//! A command returns a [`Report`] (an [`Outcome`] plus JSON data and its text rendering) or a
//! [`CyError`]. Everything is printed through [`out`] and [`err`], which scrub registered secrets.

use std::io::Write as _;

use serde_json::Value;

use crate::redact;

/// Exit code: success.
pub const EXIT_OK: u8 = 0;
/// Exit code: error.
pub const EXIT_ERROR: u8 = 1;
/// Exit code: usage error (clap's own code).
pub const EXIT_USAGE: u8 = 2;
/// Exit code: pending approval.
pub const EXIT_PENDING: u8 = 3;
/// Exit code: denied.
pub const EXIT_DENIED: u8 = 4;

/// A structured error with a stable code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CyError {
    /// A stable, dotted code such as `grant.not_found`.
    pub code: &'static str,
    /// What went wrong.
    pub message: String,
    /// What to do about it.
    pub hint: Option<String>,
    /// The exit code.
    pub exit: u8,
}

impl CyError {
    /// An error with exit code 1.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            exit: EXIT_ERROR,
        }
    }

    /// Adds a hint.
    #[must_use]
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Changes the exit code.
    #[must_use]
    pub fn exit(mut self, exit: u8) -> Self {
        self.exit = exit;
        self
    }

    /// An internal error (database, filesystem) with code `internal`.
    pub fn internal(e: impl std::fmt::Display) -> Self {
        Self::new("internal", e.to_string())
    }

    /// The JSON rendering.
    #[must_use]
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "error": { "code": self.code, "message": self.message, "hint": self.hint }
        })
    }
}

impl std::fmt::Display for CyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for CyError {}

impl From<cylinder_core::Error> for CyError {
    fn from(e: cylinder_core::Error) -> Self {
        Self::internal(e)
    }
}

/// A shorthand for command results.
pub type CyResult<T> = Result<T, CyError>;

/// How a command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Success.
    Ok,
    /// The command ran but found problems (unhealthy doctor, unclean gc).
    Problems,
    /// Waiting for an approval.
    Pending,
    /// Denied by policy.
    Denied,
}

impl Outcome {
    /// The exit code.
    #[must_use]
    pub fn exit(self) -> u8 {
        match self {
            Self::Ok => EXIT_OK,
            Self::Problems => EXIT_ERROR,
            Self::Pending => EXIT_PENDING,
            Self::Denied => EXIT_DENIED,
        }
    }
}

/// A command's typed result.
#[derive(Debug, Clone)]
pub struct Report {
    /// How it ended.
    pub outcome: Outcome,
    /// The data, printed with `--json`.
    pub json: Value,
    /// The text rendering.
    pub text: String,
}

impl Report {
    /// A successful report.
    #[must_use]
    pub fn ok(json: Value, text: impl Into<String>) -> Self {
        Self {
            outcome: Outcome::Ok,
            json,
            text: text.into(),
        }
    }

    /// A report with `outcome`.
    #[must_use]
    pub fn with(outcome: Outcome, json: Value, text: impl Into<String>) -> Self {
        Self {
            outcome,
            json,
            text: text.into(),
        }
    }
}

/// Writes `text` to stdout, scrubbed.
pub fn out(text: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(redact::scrub(text).as_bytes());
    let _ = stdout.flush();
}

/// Writes `text` to stderr, scrubbed.
pub fn err(text: &str) {
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(redact::scrub(text).as_bytes());
    let _ = stderr.flush();
}

/// Writes a line to stdout, scrubbed.
pub fn outln(text: &str) {
    out(&format!("{text}\n"));
}

/// Writes a line to stderr, scrubbed.
pub fn errln(text: &str) {
    err(&format!("{text}\n"));
}

/// Writes credential protocol output that must contain a secret: only the git credential helper
/// and `cy token --for-shim` use it, and only for the value the caller asked for.
pub fn secret_out(text: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

/// Prints a report and returns its exit code.
#[must_use]
pub fn render(report: &Report, json: bool) -> u8 {
    if json {
        outln(&report.json.to_string());
    } else if !report.text.is_empty() {
        let text = report.text.trim_end_matches('\n');
        outln(text);
    }
    report.outcome.exit()
}

/// Prints an error (stdout for `--json`, stderr for text) and returns its exit code.
#[must_use]
pub fn render_error(e: &CyError, json: bool) -> u8 {
    if json {
        outln(&e.to_json().to_string());
    } else {
        errln(&format!("error: {}", e.message));
        errln(&format!("  code: {}", e.code));
        if let Some(hint) = &e.hint {
            errln(&format!("  hint: {hint}"));
        }
    }
    e.exit
}
