//! Whether this `cy` runs with the hardened runtime (macOS), and the refusal of the commands
//! that rely on it.
//!
//! The Keychain root's ACL trusts `cy` by cdhash: what code `cy` is, not what else runs inside
//! the process. Without the hardened runtime any program of the same user can start that `cy`
//! with `DYLD_INSERT_LIBRARIES` and read the root from inside it. The nix build signs `cy` with
//! the hardened runtime; a `cy` built with plain `cargo` is not hardened until
//! [`SIGN_SCRIPT`] signs it the same way.
//!
//! So the commands that make the Keychain trust this `cy` or hand it bound secrets
//! (`cy keychain init|migrate|trust`, `cy bind add|remove`, `cy exec`) refuse on a `cy` that is not
//! hardened, and `cy doctor` reports it. The refusal keeps the owner from trusting or relying on
//! a `cy` that can be injected; it does not itself stop an injection (injected code runs before
//! `cy` checks anything): the signature does.

use serde::Serialize;

/// The script that signs a cargo-built `cy` (from the repository root).
pub const SIGN_SCRIPT: &str = "scripts/sign-macos.sh";

/// Lets an unhardened `cy` run the refused commands, in debug builds only (the test suite runs
/// `cy` as cargo links it). Release builds never read it.
pub const ALLOW_VAR: &str = "CYLINDER_TEST_ALLOW_UNHARDENED";

/// What `cy` found about its own signature (`cy doctor`'s `cy` field).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SelfCheck {
    /// This `cy`'s executable.
    pub path: Option<String>,
    /// Its cdhash.
    pub cdhash: Option<String>,
    /// Whether it runs hardened; `None` off macOS, where there is no code signature to check.
    pub hardened: Option<bool>,
    /// Why it is not hardened.
    pub problem: Option<String>,
}

impl SelfCheck {
    /// Why `action` refuses to run on this `cy`, if it does (debug builds may lift it, see
    /// [`ALLOW_VAR`]).
    #[must_use]
    pub fn refusal(&self, action: &str) -> Option<String> {
        if self.hardened != Some(false) {
            return None;
        }
        Some(format!(
            "refusing `{action}`: this cy ({}) is not hardened: {}. Any program running as you \
             could inject code into it and read the Keychain root. Use a cy built with nix \
             (`nix build`), or sign this build with `{SIGN_SCRIPT}` from the cylinder \
             repository and run the signed cy",
            self.path.as_deref().unwrap_or("path unknown"),
            self.problem.as_deref().unwrap_or("unknown reason"),
        ))
    }
}

/// Checks this `cy`'s own running code: the same checks `cy exec` makes of a bound program,
/// without the cdhash.
#[must_use]
pub fn check() -> SelfCheck {
    platform::check()
}

/// Refuses `action` on a `cy` that is not hardened (macOS only).
///
/// # Errors
///
/// The refusal message, naming the reason and [`SIGN_SCRIPT`].
pub fn require(action: &str) -> Result<(), String> {
    match check().refusal(action) {
        Some(why) if !allowed_for_tests() => Err(why),
        _ => Ok(()),
    }
}

#[cfg(debug_assertions)]
fn allowed_for_tests() -> bool {
    std::env::var_os(ALLOW_VAR).is_some_and(|v| !v.is_empty())
}

#[cfg(not(debug_assertions))]
fn allowed_for_tests() -> bool {
    false
}

fn current_exe() -> Option<String> {
    std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
}

#[cfg(target_os = "macos")]
mod platform {
    use super::SelfCheck;
    use crate::exec::{Seen, check_hardened};

    pub fn check() -> SelfCheck {
        match cylinder_sys::codesign::of_self() {
            Ok(sig) => {
                let path = sig
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .or_else(super::current_exe);
                let seen = Seen {
                    cdhash: sig.cdhash.clone(),
                    status: sig.status,
                    valid: sig.validity.is_ok(),
                    entitlements: sig.entitlements,
                };
                let problem = check_hardened(&seen, "this cy").err();
                SelfCheck {
                    path,
                    cdhash: sig.cdhash,
                    hardened: Some(problem.is_none()),
                    problem,
                }
            }
            Err(e) => SelfCheck {
                path: super::current_exe(),
                cdhash: None,
                hardened: Some(false),
                problem: Some(e.to_string()),
            },
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::SelfCheck;

    pub fn check() -> SelfCheck {
        SelfCheck {
            path: super::current_exe(),
            cdhash: None,
            hardened: None,
            problem: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhardened() -> SelfCheck {
        SelfCheck {
            path: Some("/x/target/release/cy".to_owned()),
            cdhash: Some("a".repeat(40)),
            hardened: Some(false),
            problem: Some("this cy lacks the hardened runtime (CS_RUNTIME)".to_owned()),
        }
    }

    #[test]
    fn only_an_unhardened_cy_is_refused() {
        let why = unhardened().refusal("cy keychain migrate").unwrap();
        assert!(why.starts_with("refusing `cy keychain migrate`: this cy (/x/target/release/cy)"));
        assert!(why.contains("lacks the hardened runtime"), "{why}");
        assert!(why.contains(SIGN_SCRIPT), "{why}");
        let hardened = SelfCheck {
            hardened: Some(true),
            problem: None,
            ..unhardened()
        };
        assert_eq!(hardened.refusal("cy exec"), None);
        let elsewhere = SelfCheck {
            hardened: None,
            ..unhardened()
        };
        assert_eq!(elsewhere.refusal("cy exec"), None);
    }

    /// The test binary is linked by cargo, so on macOS it is not hardened.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_cargo_linked_binary_is_not_hardened() {
        let me = check();
        assert_eq!(me.hardened, Some(false), "{me:?}");
        assert!(me.problem.unwrap().contains("CS_RUNTIME"));
        assert_eq!(me.cdhash.map(|c| c.len()), Some(40));
    }
}
