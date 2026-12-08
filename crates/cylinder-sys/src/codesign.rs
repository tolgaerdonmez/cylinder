//! Code signatures of files and running processes.
//!
//! [`of_pid`] asks the kernel (through `SecCodeCopyGuestWithAttributes` with
//! `kSecGuestAttributePid`) for the code a running process actually executes, so the answer is
//! about the process and not about whatever file sits at its path now.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use core_foundation::base::{CFType, TCFType as _};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation::url::CFURL;
use core_foundation_sys::dictionary::{
    CFDictionaryGetCount, CFDictionaryGetKeysAndValues, CFDictionaryGetValue, CFDictionaryRef,
};

use crate::cf::{self, SecCodeRef, SecStaticCodeRef};

/// `CS_VALID`: the code's pages have been valid so far.
pub const CS_VALID: u32 = 0x0000_0001;
/// `CS_ADHOC`: ad-hoc signed (no certificate).
pub const CS_ADHOC: u32 = 0x0000_0002;
/// `CS_GET_TASK_ALLOW`: a debugger may attach (the `get-task-allow` entitlement).
pub const CS_GET_TASK_ALLOW: u32 = 0x0000_0004;
/// `CS_HARD`: do not load invalid pages.
pub const CS_HARD: u32 = 0x0000_0100;
/// `CS_KILL`: kill the process when it becomes invalid.
pub const CS_KILL: u32 = 0x0000_0200;
/// `CS_RUNTIME`: the hardened runtime.
pub const CS_RUNTIME: u32 = 0x0001_0000;
/// `CS_LINKER_SIGNED`: the signature the linker wrote.
pub const CS_LINKER_SIGNED: u32 = 0x0002_0000;
/// `CS_DEBUGGED`: a debugger attached or the process was allowed to run invalid pages.
pub const CS_DEBUGGED: u32 = 0x1000_0000;

/// What a signature says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// The code directory hash (`kSecCodeInfoUnique`), lowercase hex.
    pub cdhash: Option<String>,
    /// The signing identifier.
    pub identifier: Option<String>,
    /// The team identifier (none for ad-hoc signatures).
    pub team: Option<String>,
    /// The static code-signature flags (`kSecCodeInfoFlags`).
    pub flags: u32,
    /// The dynamic status of a running process (`kSecCodeInfoStatus`); `None` for a file.
    pub status: Option<u32>,
    /// The entitlement keys whose value is not `false`, sorted.
    pub entitlements: Vec<String>,
    /// The main executable.
    pub path: Option<PathBuf>,
    /// `Ok` when `SecCodeCheckValidity` (or the static check for a file) passed, else Apple's
    /// message.
    pub validity: Result<(), String>,
}

impl Signature {
    /// Whether the static flags carry the hardened runtime.
    #[must_use]
    pub fn hardened(&self) -> bool {
        self.flags & CS_RUNTIME != 0
    }
}

/// Why a signature could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::error::Error for Error {}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// A value of `dict` (borrowed, get rule) as a `CFType`.
fn get(dict: CFDictionaryRef, key: core_foundation_sys::string::CFStringRef) -> Option<CFType> {
    // SAFETY: `dict` is a live dictionary and `key` a live CFString constant.
    let value = unsafe { CFDictionaryGetValue(dict, key.cast()) };
    // SAFETY: the value is owned by the dictionary; wrapping under the get rule retains it.
    (!value.is_null()).then(|| unsafe { CFType::wrap_under_get_rule(value) })
}

fn entitlement_keys(value: &CFType) -> Vec<String> {
    let Some(dict) = value.downcast::<CFDictionary>() else {
        return Vec::new();
    };
    let raw = dict.as_concrete_TypeRef();
    // SAFETY: `raw` is a live dictionary.
    let count = usize::try_from(unsafe { CFDictionaryGetCount(raw) }).unwrap_or(0);
    let mut keys: Vec<*const c_void> = vec![std::ptr::null(); count];
    let mut values: Vec<*const c_void> = vec![std::ptr::null(); count];
    // SAFETY: both buffers hold `count` pointers, the dictionary's size.
    unsafe { CFDictionaryGetKeysAndValues(raw, keys.as_mut_ptr(), values.as_mut_ptr()) };
    let mut out: Vec<String> = keys
        .iter()
        .zip(&values)
        .filter_map(|(k, v)| {
            // SAFETY: keys and values are live objects owned by the dictionary.
            let key = unsafe { CFType::wrap_under_get_rule(*k) };
            // SAFETY: as above.
            let value = unsafe { CFType::wrap_under_get_rule(*v) };
            let key = key.downcast::<CFString>()?.to_string();
            let disabled = value
                .downcast::<CFBoolean>()
                .is_some_and(|b| !bool::from(b));
            (!disabled).then_some(key)
        })
        .collect();
    out.sort();
    out
}

fn number(value: Option<CFType>) -> Option<u32> {
    value
        .and_then(|v| v.downcast::<CFNumber>())
        .and_then(|n| n.to_i64())
        // The flags are a 32-bit field; CFNumber may hold them sign-extended.
        .map(|n| u32::try_from(n & 0xffff_ffff).unwrap_or_default())
}

fn signing_information(
    code: SecStaticCodeRef,
    dynamic: bool,
    validity: Result<(), String>,
) -> Result<Signature, Error> {
    let mut flags = cf::kSecCSSigningInformation | cf::kSecCSRequirementInformation;
    if dynamic {
        flags |= cf::kSecCSDynamicInformation;
    }
    let mut info: CFDictionaryRef = std::ptr::null();
    // SAFETY: `code` is a live code object; `info` receives a +1 dictionary.
    let status = unsafe { cf::SecCodeCopySigningInformation(code, flags, &raw mut info) };
    if status != 0 || info.is_null() {
        return Err(Error(format!(
            "cannot read the signing information: {}",
            cf::message(status)
        )));
    }
    // SAFETY: `info` is a +1 dictionary; this takes ownership.
    let owned = unsafe { CFType::wrap_under_create_rule(info.cast()) };
    // SAFETY: the statics are framework constants.
    let (unique, ident, team, sflags, dstatus, ents, main) = unsafe {
        (
            cf::kSecCodeInfoUnique,
            cf::kSecCodeInfoIdentifier,
            cf::kSecCodeInfoTeamIdentifier,
            cf::kSecCodeInfoFlags,
            cf::kSecCodeInfoStatus,
            cf::kSecCodeInfoEntitlementsDict,
            cf::kSecCodeInfoMainExecutable,
        )
    };
    let cdhash = get(info, unique)
        .and_then(|v| v.downcast::<CFData>())
        .map(|d| hex(d.bytes()));
    let text = |key| {
        get(info, key)
            .and_then(|v| v.downcast::<CFString>())
            .map(|s| s.to_string())
    };
    let out = Signature {
        cdhash,
        identifier: text(ident),
        team: text(team),
        flags: number(get(info, sflags)).unwrap_or_default(),
        status: if dynamic {
            number(get(info, dstatus))
        } else {
            None
        },
        entitlements: get(info, ents)
            .map(|v| entitlement_keys(&v))
            .unwrap_or_default(),
        path: get(info, main)
            .and_then(|v| v.downcast::<CFURL>())
            .and_then(|u| u.to_path()),
        validity,
    };
    drop(owned);
    Ok(out)
}

fn check(status: i32) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(cf::message(status))
    }
}

/// The signature of the file at `path`, with the static validity check.
///
/// # Errors
///
/// The file cannot be opened as code or its signing information cannot be read.
pub fn of_file(path: &Path) -> Result<Signature, Error> {
    let url = CFURL::from_path(path, false)
        .ok_or_else(|| Error(format!("{} is not a valid path", path.display())))?;
    let mut code: SecStaticCodeRef = std::ptr::null_mut();
    // SAFETY: `url` is live; `code` receives a +1 static code object.
    let status = unsafe {
        cf::SecStaticCodeCreateWithPath(
            url.as_concrete_TypeRef(),
            cf::kSecCSDefaultFlags,
            &raw mut code,
        )
    };
    if status != 0 || code.is_null() {
        return Err(Error(format!(
            "{} is not signed code: {}",
            path.display(),
            cf::message(status)
        )));
    }
    // SAFETY: `code` is +1; the wrapper releases it.
    let _guard = unsafe { cf::owned(code.cast_const()) };
    // SAFETY: `code` is live; no requirement.
    let validity = check(unsafe {
        cf::SecStaticCodeCheckValidity(code, cf::kSecCSDefaultFlags, std::ptr::null_mut())
    });
    signing_information(code, false, validity)
}

/// The signature of the code running as process `pid`, with the dynamic validity check and
/// its dynamic status flags.
///
/// # Errors
///
/// No such process, or its signing information cannot be read.
pub fn of_pid(pid: i32) -> Result<Signature, Error> {
    let key = {
        // SAFETY: a framework constant.
        let raw = unsafe { cf::kSecGuestAttributePid };
        // SAFETY: `raw` is a live constant CFString; the get rule retains it.
        unsafe { CFString::wrap_under_get_rule(raw) }
    };
    let attrs = CFDictionary::from_CFType_pairs(&[(key, CFNumber::from(pid))]);
    let mut code: SecCodeRef = std::ptr::null_mut();
    // SAFETY: `attrs` is live; `code` receives a +1 code object.
    let status = unsafe {
        cf::SecCodeCopyGuestWithAttributes(
            std::ptr::null_mut(),
            attrs.as_concrete_TypeRef(),
            cf::kSecCSDefaultFlags,
            &raw mut code,
        )
    };
    if status != 0 || code.is_null() {
        return Err(Error(format!(
            "cannot find the code of process {pid}: {}",
            cf::message(status)
        )));
    }
    // SAFETY: `code` is +1; the wrapper releases it.
    let _guard = unsafe { cf::owned(code.cast_const()) };
    // SAFETY: `code` is live; no requirement.
    let validity = check(unsafe {
        cf::SecCodeCheckValidity(code, cf::kSecCSDefaultFlags, std::ptr::null_mut())
    });
    signing_information(code, true, validity)
}

/// The signature of the calling process.
///
/// # Errors
///
/// The signing information cannot be read.
pub fn of_self() -> Result<Signature, Error> {
    let mut code: SecCodeRef = std::ptr::null_mut();
    // SAFETY: `code` receives a +1 code object.
    let status = unsafe { cf::SecCodeCopySelf(cf::kSecCSDefaultFlags, &raw mut code) };
    if status != 0 || code.is_null() {
        return Err(Error(format!(
            "cannot read this program's own signature: {}",
            cf::message(status)
        )));
    }
    // SAFETY: `code` is +1; the wrapper releases it.
    let _guard = unsafe { cf::owned(code.cast_const()) };
    // SAFETY: `code` is live; no requirement.
    let validity = check(unsafe {
        cf::SecCodeCheckValidity(code, cf::kSecCSDefaultFlags, std::ptr::null_mut())
    });
    signing_information(code, true, validity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_system_binary_and_itself() {
        let ls = of_file(Path::new("/bin/ls")).unwrap();
        assert!(ls.validity.is_ok(), "{:?}", ls.validity);
        assert_eq!(ls.cdhash.as_deref().map(str::len), Some(40));
        assert_eq!(ls.identifier.as_deref(), Some("com.apple.ls"));
        let me = of_self().unwrap();
        assert!(me.status.is_some_and(|s| s & CS_VALID != 0));
        let pid = i32::try_from(std::process::id()).unwrap();
        assert_eq!(of_pid(pid).unwrap().cdhash, me.cdhash);
        assert!(of_file(Path::new("/nonexistent/x")).is_err());
    }
}
