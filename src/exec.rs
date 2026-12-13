//! `cy exec <project> <binding>`: runs the one program a binding approves and hands it the
//! bound secrets over a pipe, after checking the running process's code signature.
//!
//! The order is what makes the check hold:
//!
//! 1. read the Keychain root (only this `cy` can) and verify the default branch's signed
//!    manifest with the owner key stored there; find the binding and, when this box pinned it,
//!    require the same cdhash and keys;
//! 2. decrypt the bound keys inside `cy`;
//! 3. start the program **suspended** (`posix_spawn` + `POSIX_SPAWN_START_SUSPENDED`) with a
//!    clean environment and only stdin, stdout, stderr and the secrets pipe open;
//! 4. ask the kernel which code that process runs (`SecCodeCopyGuestWithAttributes` by pid -
//!    the pid cannot be reused, the child is ours and not reaped) and check it: valid, the
//!    approved cdhash, hardened runtime with `CS_HARD`/`CS_KILL`, no `get-task-allow`, not
//!    debugged, no entitlement that re-opens injection;
//! 5. only then write the secrets to the pipe and resume it; otherwise kill it, write nothing.
//!
//! A value never goes to a file, an environment variable, argv, audit or output.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use crate::secrets::manifest::Binding;

/// Entitlements that undo the hardened runtime's protection against code injection.
pub const FORBIDDEN_ENTITLEMENTS: &[&str] = &[
    "com.apple.security.cs.allow-dyld-environment-variables",
    "com.apple.security.cs.disable-library-validation",
    "com.apple.security.get-task-allow",
];

/// The most bytes `cy exec` writes to the pipe (it writes them before the program runs, so they
/// must fit in the pipe's buffer).
pub const MAX_PAYLOAD: usize = 16 * 1024;

/// What a code-signature check looked at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Seen {
    /// The cdhash found (`None` when unsigned).
    pub cdhash: Option<String>,
    /// The dynamic status flags.
    pub status: Option<u32>,
    /// Whether the code is valid.
    pub valid: bool,
    /// The entitlement keys.
    pub entitlements: Vec<String>,
}

/// Checks a running guest against the approved cdhash; `Err` says why it is refused.
///
/// # Errors
///
/// The first reason the process may not receive the secrets.
pub fn check_guest(seen: &Seen, approved: &str) -> Result<(), String> {
    let cdhash = seen.cdhash.as_deref().unwrap_or("none");
    if cdhash != approved {
        return Err(format!(
            "program changed: cdhash {cdhash}, approved {approved}"
        ));
    }
    if !seen.valid {
        return Err(format!(
            "the program's code signature is not valid (cdhash {cdhash})"
        ));
    }
    check_hardened(seen, "the running program")
}

/// Checks that a running process (`who`, for the message) is hardened: valid, the hardened
/// runtime with `CS_HARD`/`CS_KILL`, no `get-task-allow`, not debugged and no entitlement that
/// re-opens injection. `cy` checks itself the same way ([`crate::hardening`]).
///
/// # Errors
///
/// The first reason the process is not hardened.
pub fn check_hardened(seen: &Seen, who: &str) -> Result<(), String> {
    use flags::{CS_DEBUGGED, CS_GET_TASK_ALLOW, CS_HARD, CS_KILL, CS_RUNTIME, CS_VALID};
    if !seen.valid {
        return Err(format!("{who}'s code signature is not valid"));
    }
    let status = seen.status.unwrap_or_default();
    for (bit, name) in [
        (CS_VALID, "CS_VALID"),
        (CS_RUNTIME, "the hardened runtime (CS_RUNTIME)"),
        (CS_HARD, "CS_HARD"),
        (CS_KILL, "CS_KILL"),
    ] {
        if status & bit == 0 {
            return Err(format!("{who} lacks {name} (status {status:#x})"));
        }
    }
    for (bit, name) in [
        (CS_GET_TASK_ALLOW, "get-task-allow (a debugger may attach)"),
        (CS_DEBUGGED, "CS_DEBUGGED (it is or was debugged)"),
    ] {
        if status & bit != 0 {
            return Err(format!("{who} has {name} (status {status:#x})"));
        }
    }
    if let Some(e) = seen
        .entitlements
        .iter()
        .find(|e| FORBIDDEN_ENTITLEMENTS.contains(&e.as_str()))
    {
        return Err(format!("{who} has the entitlement {e}"));
    }
    Ok(())
}

/// The code-signature flag bits `cy` checks (the kernel's `CS_*` values).
pub mod flags {
    /// `CS_VALID`.
    pub const CS_VALID: u32 = 0x0000_0001;
    /// `CS_GET_TASK_ALLOW`.
    pub const CS_GET_TASK_ALLOW: u32 = 0x0000_0004;
    /// `CS_HARD`.
    pub const CS_HARD: u32 = 0x0000_0100;
    /// `CS_KILL`.
    pub const CS_KILL: u32 = 0x0000_0200;
    /// `CS_RUNTIME`.
    pub const CS_RUNTIME: u32 = 0x0001_0000;
    /// `CS_DEBUGGED`.
    pub const CS_DEBUGGED: u32 = 0x1000_0000;
}

/// What `cy bind add` shows the owner about a program before they approve it.
#[derive(Debug, Clone, Serialize)]
pub struct Inspection {
    /// The path as given.
    pub given: String,
    /// The resolved path that is bound.
    pub program: String,
    /// The nix store path containing it, if any.
    pub store_path: Option<String>,
    /// The cdhash.
    pub cdhash: String,
    /// The signing identifier.
    pub identifier: Option<String>,
    /// The team identifier, if not ad-hoc.
    pub team: Option<String>,
    /// Hardened runtime.
    pub hardened: bool,
    /// `get-task-allow` (flag or entitlement).
    pub get_task_allow: bool,
    /// The entitlement keys.
    pub entitlements: Vec<String>,
}

/// The nix store path (`/nix/store/<hash>-<name>`) containing `path`, if any.
#[must_use]
pub fn store_path(path: &Path) -> Option<String> {
    let mut parts = path.components();
    for want in ["/", "nix", "store"] {
        if parts.next()?.as_os_str() != want {
            return None;
        }
    }
    Some(format!(
        "/nix/store/{}",
        parts.next()?.as_os_str().to_string_lossy()
    ))
}

impl Inspection {
    /// Why this program can never pass `cy exec`'s check, if so.
    #[must_use]
    pub fn refusal(&self) -> Option<String> {
        if !self.hardened {
            return Some(
                "the program is not signed with the hardened runtime; sign it with \
                 `codesign -f -s - -o runtime <program>` (or in its build)"
                    .to_owned(),
            );
        }
        if self.get_task_allow {
            return Some("the program carries get-task-allow (debuggable)".to_owned());
        }
        self.entitlements
            .iter()
            .find(|e| FORBIDDEN_ENTITLEMENTS.contains(&e.as_str()))
            .map(|e| format!("the program has the entitlement {e}"))
    }

    /// The approval text.
    #[must_use]
    pub fn render(
        &self,
        project: &str,
        name: &str,
        args: &[String],
        secrets: &[String],
        delivery: &str,
    ) -> String {
        use std::fmt::Write as _;
        let yes = |b: bool| if b { "yes" } else { "no" };
        let none = |v: &[String], sep: &str| {
            if v.is_empty() {
                "none".to_owned()
            } else {
                v.join(sep)
            }
        };
        let mut out = format!(
            "Binding `{name}` for {project}\n  program:        {}\n",
            self.program
        );
        if self.given != self.program {
            let _ = writeln!(out, "  given as:       {}", self.given);
        }
        let _ = writeln!(
            out,
            "  nix store path: {}",
            self.store_path.as_deref().unwrap_or("none")
        );
        let _ = writeln!(out, "  cdhash:         {}", self.cdhash);
        let _ = writeln!(
            out,
            "  identifier:     {}",
            self.identifier.as_deref().unwrap_or("none")
        );
        let _ = writeln!(
            out,
            "  team:           {}",
            self.team.as_deref().unwrap_or("none (ad-hoc)")
        );
        let _ = writeln!(out, "  hardened:       {}", yes(self.hardened));
        let _ = writeln!(out, "  get-task-allow: {}", yes(self.get_task_allow));
        let _ = writeln!(out, "  entitlements:   {}", none(&self.entitlements, ", "));
        let _ = writeln!(out, "  args:           {}", none(args, " "));
        let _ = writeln!(
            out,
            "  secrets:        {} (delivered on {delivery})",
            secrets.join(", ")
        );
        out
    }
}

/// Reads the signature of the program at `given` for `cy bind add`.
///
/// # Errors
///
/// Not macOS, the path does not resolve, or the file is not validly signed code.
pub fn inspect(given: &Path) -> Result<Inspection, String> {
    let program = std::fs::canonicalize(given).map_err(|e| format!("{}: {e}", given.display()))?;
    platform::inspect(given, &program)
}

/// The bound secrets as the JSON object the program reads: `{"<file>/<key>": "<value>"}`.
///
/// # Errors
///
/// The payload is larger than [`MAX_PAYLOAD`].
pub fn payload(
    values: &BTreeMap<String, crate::secrets::Value>,
) -> Result<zeroize::Zeroizing<String>, String> {
    let map: BTreeMap<&str, &str> = values
        .iter()
        .map(|(k, v)| (k.as_str(), v.expose()))
        .collect();
    let text = zeroize::Zeroizing::new(serde_json::to_string(&map).map_err(|e| e.to_string())?);
    if text.len() > MAX_PAYLOAD {
        return Err(format!(
            "the bound secrets are {} bytes; cy exec delivers at most {MAX_PAYLOAD}",
            text.len()
        ));
    }
    Ok(text)
}

/// The program's argv for `binding`.
#[must_use]
pub fn argv(binding: &Binding) -> Vec<String> {
    std::iter::once(binding.program.clone())
        .chain(binding.args.iter().cloned())
        .collect()
}

/// The program's whole environment: `PATH=/usr/bin:/bin`, `HOME` when it is set to an absolute
/// path, and `CYLINDER_SECRETS_FD` naming where the secrets arrive.
#[must_use]
pub fn environment(binding: &Binding) -> Vec<(String, String)> {
    let mut env = vec![("PATH".to_owned(), "/usr/bin:/bin".to_owned())];
    if let Some(home) = std::env::var_os("HOME").filter(|h| Path::new(h).is_absolute()) {
        env.push(("HOME".to_owned(), home.to_string_lossy().into_owned()));
    }
    let fd = match binding.delivery {
        crate::secrets::manifest::Delivery::Fd3 => "3",
        crate::secrets::manifest::Delivery::Stdin => "0",
    };
    env.push(("CYLINDER_SECRETS_FD".to_owned(), fd.to_owned()));
    env
}

/// What a run of the program ended with.
pub enum Ran {
    /// The program ran: its exit code (128 + signal when killed) and the cdhash it ran with.
    Exited(u8, String),
    /// The program was refused and killed before it ran: why, and the cdhash seen.
    Refused(String, Option<String>),
}

#[cfg(target_os = "macos")]
mod platform {
    use std::io::Write as _;
    use std::path::Path;

    use cylinder_sys::codesign;
    use cylinder_sys::spawn::{self, Exit, Spec, Stdin};

    use super::{Inspection, Ran, Seen, check_guest, store_path};
    use crate::secrets::manifest::{Binding, Delivery};

    pub fn inspect(given: &Path, program: &Path) -> Result<Inspection, String> {
        let sig = codesign::of_file(program).map_err(|e| e.to_string())?;
        sig.validity.clone().map_err(|e| {
            format!(
                "{}: the code signature is not valid: {e}",
                program.display()
            )
        })?;
        let cdhash = sig
            .cdhash
            .clone()
            .ok_or_else(|| format!("{} has no cdhash", program.display()))?;
        Ok(Inspection {
            given: given.display().to_string(),
            program: program.display().to_string(),
            store_path: store_path(program),
            cdhash,
            identifier: sig.identifier.clone(),
            team: sig.team.clone(),
            hardened: sig.hardened(),
            get_task_allow: sig.flags & codesign::CS_GET_TASK_ALLOW != 0
                || sig
                    .entitlements
                    .iter()
                    .any(|e| e == "com.apple.security.get-task-allow"),
            entitlements: sig.entitlements,
        })
    }

    fn seen(pid: i32) -> Seen {
        match codesign::of_pid(pid) {
            Ok(sig) => Seen {
                cdhash: sig.cdhash,
                status: sig.status,
                valid: sig.validity.is_ok(),
                entitlements: sig.entitlements,
            },
            Err(_) => Seen {
                cdhash: None,
                status: None,
                valid: false,
                entitlements: Vec::new(),
            },
        }
    }

    /// Starts `binding`'s program suspended, checks it, and only then delivers `payload` and
    /// resumes it. `before_resume` runs after the check passed and before anything is written
    /// (the audit row); its error kills the program.
    ///
    /// # Errors
    ///
    /// The program cannot be started or resumed, `before_resume` fails, or the secrets cannot
    /// be written; the program is killed in each case.
    pub fn run(
        binding: &Binding,
        payload: &[u8],
        before_resume: impl FnOnce(&Seen) -> Result<(), String>,
    ) -> Result<Ran, String> {
        let (read, write) = spawn::pipe().map_err(|e| e.to_string())?;
        let argv = super::argv(binding);
        let env = super::environment(binding);
        let (stdin, fd3) = match binding.delivery {
            Delivery::Fd3 => (Stdin::Inherit, Some(read)),
            Delivery::Stdin => (Stdin::Pipe(read), None),
        };
        let child = spawn::spawn(Spec {
            program: Path::new(&binding.program),
            argv: &argv,
            env: &env,
            stdin,
            fd3,
            suspended: true,
        })
        .map_err(|e| e.to_string())?;
        let seen = seen(child.pid());
        if let Err(why) = check_guest(&seen, &binding.cdhash) {
            child.kill();
            return Ok(Ran::Refused(why, seen.cdhash));
        }
        if let Err(e) = before_resume(&seen) {
            child.kill();
            return Err(e);
        }
        spawn::set_nonblocking(&write).map_err(|e| e.to_string())?;
        let mut pipe = std::fs::File::from(write);
        if let Err(e) = pipe.write_all(payload) {
            child.kill();
            return Err(format!("cannot hand the secrets over: {e}"));
        }
        drop(pipe);
        if let Err(e) = child.resume() {
            child.kill();
            return Err(format!("cannot resume the program: {e}"));
        }
        let cdhash = seen.cdhash.unwrap_or_default();
        match child.wait().map_err(|e| e.to_string())? {
            Exit::Code(c) => Ok(Ran::Exited(u8::try_from(c & 0xff).unwrap_or(1), cdhash)),
            Exit::Signal(s) => Ok(Ran::Exited(
                u8::try_from(128 + (s & 0x7f)).unwrap_or(1),
                cdhash,
            )),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::path::Path;

    use super::{Inspection, Ran, Seen};
    use crate::secrets::manifest::Binding;

    pub fn inspect(_: &Path, _: &Path) -> Result<Inspection, String> {
        Err("cy bind needs macOS (code signatures)".to_owned())
    }

    /// Not supported here.
    ///
    /// # Errors
    ///
    /// Always.
    pub fn run(
        _: &Binding,
        _: &[u8],
        _: impl FnOnce(&Seen) -> Result<(), String>,
    ) -> Result<Ran, String> {
        Err("cy exec needs macOS".to_owned())
    }
}

pub use platform::run;

#[cfg(test)]
mod tests {
    use super::flags::*;
    use super::*;

    fn good() -> Seen {
        Seen {
            cdhash: Some("a".repeat(40)),
            status: Some(CS_VALID | CS_RUNTIME | CS_HARD | CS_KILL | 0x2200_1000),
            valid: true,
            entitlements: vec!["com.apple.security.network.client".to_owned()],
        }
    }

    #[test]
    fn guest_checks() {
        let approved = "a".repeat(40);
        assert_eq!(check_guest(&good(), &approved), Ok(()));
        let other = Seen {
            cdhash: Some("b".repeat(40)),
            ..good()
        };
        assert_eq!(
            check_guest(&other, &approved).unwrap_err(),
            format!(
                "program changed: cdhash {}, approved {approved}",
                "b".repeat(40)
            )
        );
        let invalid = Seen {
            valid: false,
            ..good()
        };
        assert!(check_guest(&invalid, &approved).is_err());
        for missing in [CS_VALID, CS_RUNTIME, CS_HARD, CS_KILL] {
            let s = Seen {
                status: Some(good().status.unwrap() & !missing),
                ..good()
            };
            assert!(check_guest(&s, &approved).is_err(), "{missing:#x}");
        }
        for extra in [CS_GET_TASK_ALLOW, CS_DEBUGGED] {
            let s = Seen {
                status: Some(good().status.unwrap() | extra),
                ..good()
            };
            assert!(check_guest(&s, &approved).is_err(), "{extra:#x}");
        }
        for e in FORBIDDEN_ENTITLEMENTS {
            let s = Seen {
                entitlements: vec![(*e).to_owned()],
                ..good()
            };
            assert!(check_guest(&s, &approved).is_err(), "{e}");
        }
        let unsigned = Seen {
            cdhash: None,
            ..good()
        };
        assert!(check_guest(&unsigned, &approved).is_err());
    }

    #[test]
    fn hardened_checks_ignore_the_cdhash() {
        let any = Seen {
            cdhash: None,
            ..good()
        };
        assert_eq!(check_hardened(&any, "this cy"), Ok(()));
        // What a plain `cargo build` gives: valid, linker-signed ad hoc, no hardened runtime.
        let linker_signed = Seen {
            status: Some(CS_VALID | 0x0002_0002),
            ..good()
        };
        assert_eq!(
            check_hardened(&linker_signed, "this cy").unwrap_err(),
            "this cy lacks the hardened runtime (CS_RUNTIME) (status 0x20003)"
        );
        let debuggable = Seen {
            entitlements: vec!["com.apple.security.get-task-allow".to_owned()],
            ..good()
        };
        assert_eq!(
            check_hardened(&debuggable, "this cy").unwrap_err(),
            "this cy has the entitlement com.apple.security.get-task-allow"
        );
    }

    #[test]
    fn store_paths_and_payload() {
        assert_eq!(
            store_path(Path::new("/nix/store/abc-helper-1/bin/helper")).as_deref(),
            Some("/nix/store/abc-helper-1")
        );
        assert_eq!(store_path(Path::new("/usr/bin/true")), None);
        let mut v = BTreeMap::new();
        v.insert(
            "f/k".to_owned(),
            crate::secrets::Value::new("x\"y".to_owned()),
        );
        assert_eq!(payload(&v).unwrap().as_str(), r#"{"f/k":"x\"y"}"#);
        v.insert(
            "f/big".to_owned(),
            crate::secrets::Value::new("x".repeat(MAX_PAYLOAD)),
        );
        assert!(payload(&v).is_err());
    }
}
