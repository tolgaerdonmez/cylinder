//! One generic-password item in a file-based keychain (the login keychain or a keychain file),
//! created with an ACL that trusts only the calling program.
//!
//! What the ACL gives (measured on macOS 27 with a throwaway keychain):
//!
//! - only a program whose cdhash is in the item's trusted list reads the data without a prompt;
//!   any other program (an older or newer `cy` included) gets `errSecAuthFailed`, or a
//!   password prompt when user interaction is allowed;
//! - any program of the same user can still **delete** the item or **overwrite** its data, and
//!   changing the ACL always needs the keychain password at a prompt.
//!
//! So the item keeps its data secret but does not keep it intact; callers must treat a payload
//! they cannot recognize as an error. Every call here runs with user interaction off unless
//! [`allow_interaction`] turned it on, so nothing raises a dialog by accident.

use std::ffi::{CString, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType as _};
use core_foundation::string::CFString;
use zeroize::Zeroizing;

use crate::cf::{self, SecKeychainItemRef, SecKeychainRef};

const ERR_ITEM_NOT_FOUND: i32 = -25300;
const ERR_AUTH_FAILED: i32 = -25293;
const ERR_INTERACTION_NOT_ALLOWED: i32 = -25308;
const ERR_DUPLICATE_ITEM: i32 = -25299;
const USER_CANCELED: i32 = -128;

/// A find's status, item and data.
type Found = (i32, Option<CFType>, Option<Zeroizing<Vec<u8>>>);

/// Why a keychain call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::error::Error for Error {}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn fail(what: &str, status: i32) -> Error {
    Error(format!("{what}: {}", cf::message(status)))
}

/// What a read found.
pub enum Lookup {
    /// The item's data.
    Found(Zeroizing<Vec<u8>>),
    /// No such item.
    Missing,
    /// The item exists but this program may not read it (not in its ACL, or the owner denied
    /// the prompt).
    Denied(String),
}

/// Turns keychain user interaction (password prompts) on or off for this process. It starts
/// off: [`Keychain::open`] and [`Keychain::default_keychain`] turn it off.
pub fn allow_interaction(allowed: bool) {
    // SAFETY: a plain process-wide setting.
    unsafe { cf::SecKeychainSetUserInteractionAllowed(u8::from(allowed)) };
}

/// A keychain.
pub struct Keychain {
    raw: SecKeychainRef,
    _owner: CFType,
}

fn c(text: &str) -> Result<CString, Error> {
    CString::new(text).map_err(|_| Error("a NUL byte in a keychain name".to_owned()))
}

fn len(text: &str) -> Result<u32, Error> {
    u32::try_from(text.len()).map_err(|_| Error("a keychain name is too long".to_owned()))
}

impl Keychain {
    fn wrap(raw: SecKeychainRef) -> Self {
        // SAFETY: `raw` is a +1 keychain reference; the CFType releases it.
        let owner = unsafe { CFType::wrap_under_create_rule(raw.cast_const()) };
        Self { raw, _owner: owner }
    }

    /// The keychain file at `path` (it must already exist to be useful).
    ///
    /// # Errors
    ///
    /// `SecKeychainOpen` fails.
    pub fn open(path: &Path) -> Result<Self, Error> {
        allow_interaction(false);
        let p = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| Error("a NUL byte in the keychain path".to_owned()))?;
        let mut raw: SecKeychainRef = std::ptr::null_mut();
        // SAFETY: `p` is NUL-terminated; `raw` receives a +1 reference.
        let status = unsafe { cf::SecKeychainOpen(p.as_ptr(), &raw mut raw) };
        if status != 0 || raw.is_null() {
            return Err(fail(&format!("cannot open {}", path.display()), status));
        }
        Ok(Self::wrap(raw))
    }

    /// The user's default keychain (normally the login keychain).
    ///
    /// # Errors
    ///
    /// There is none.
    pub fn default_keychain() -> Result<Self, Error> {
        allow_interaction(false);
        let mut raw: SecKeychainRef = std::ptr::null_mut();
        // SAFETY: `raw` receives a +1 reference.
        let status = unsafe { cf::SecKeychainCopyDefault(&raw mut raw) };
        if status != 0 || raw.is_null() {
            return Err(fail("no default keychain", status));
        }
        Ok(Self::wrap(raw))
    }

    /// The keychain's file.
    #[must_use]
    pub fn path(&self) -> Option<PathBuf> {
        let mut buf = vec![0 as libc::c_char; 4096];
        let mut n = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: `buf` holds `n` bytes.
        let status = unsafe { cf::SecKeychainGetPath(self.raw, &raw mut n, buf.as_mut_ptr()) };
        if status != 0 {
            return None;
        }
        // SAFETY: on success the buffer holds a NUL-terminated path.
        let text = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) };
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(text.to_bytes())))
    }

    fn find(&self, service: &str, account: &str, with_data: bool) -> Result<Found, Error> {
        let (s, a) = (c(service)?, c(account)?);
        let mut item: SecKeychainItemRef = std::ptr::null_mut();
        let mut n: u32 = 0;
        let mut data: *mut c_void = std::ptr::null_mut();
        // SAFETY: the names are NUL-terminated with the given lengths; the out pointers are
        // valid; asking for no data passes NULL for both data outputs.
        let status = unsafe {
            cf::SecKeychainFindGenericPassword(
                self.raw.cast_const(),
                len(service)?,
                s.as_ptr(),
                len(account)?,
                a.as_ptr(),
                if with_data {
                    &raw mut n
                } else {
                    std::ptr::null_mut()
                },
                if with_data {
                    &raw mut data
                } else {
                    std::ptr::null_mut()
                },
                &raw mut item,
            )
        };
        // SAFETY: `item` is NULL or a +1 item reference.
        let item = unsafe { cf::owned(item.cast_const()) };
        let bytes = if status == 0 && with_data && !data.is_null() {
            // SAFETY: on success `data` points at `n` bytes owned by Security.
            let copy = Zeroizing::new(
                unsafe { std::slice::from_raw_parts(data.cast::<u8>(), n as usize) }.to_vec(),
            );
            // SAFETY: `data` came from SecKeychainFindGenericPassword.
            unsafe { cf::SecKeychainItemFreeContent(std::ptr::null_mut(), data) };
            Some(copy)
        } else {
            None
        };
        Ok((status, item, bytes))
    }

    /// Reads the item's data.
    ///
    /// # Errors
    ///
    /// Any failure other than a missing item or a denied read.
    pub fn read(&self, service: &str, account: &str) -> Result<Lookup, Error> {
        let (status, _item, bytes) = self.find(service, account, true)?;
        match status {
            0 => Ok(Lookup::Found(bytes.unwrap_or_default())),
            ERR_ITEM_NOT_FOUND => Ok(Lookup::Missing),
            ERR_AUTH_FAILED | ERR_INTERACTION_NOT_ALLOWED | USER_CANCELED => {
                Ok(Lookup::Denied(cf::message(status)))
            }
            other => Err(fail("cannot read the keychain item", other)),
        }
    }

    /// Whether the item exists (its attributes are readable by anyone; its data is not).
    ///
    /// # Errors
    ///
    /// Any failure other than a missing item.
    pub fn exists(&self, service: &str, account: &str) -> Result<bool, Error> {
        let (status, _item, _) = self.find(service, account, false)?;
        match status {
            0 => Ok(true),
            ERR_ITEM_NOT_FOUND => Ok(false),
            other => Err(fail("cannot look up the keychain item", other)),
        }
    }

    /// Creates the item with `data` and an ACL whose trusted-application list is exactly the
    /// calling program (by its designated requirement, `cdhash H"…"` for an ad-hoc signature).
    ///
    /// # Errors
    ///
    /// The item already exists, or a Security call fails.
    pub fn create(
        &self,
        service: &str,
        account: &str,
        label: &str,
        data: &[u8],
    ) -> Result<(), Error> {
        let mut me: cf::SecTrustedApplicationRef = std::ptr::null_mut();
        // SAFETY: NULL means the calling program; `me` receives a +1 reference.
        let status =
            unsafe { cf::SecTrustedApplicationCreateFromPath(std::ptr::null(), &raw mut me) };
        if status != 0 || me.is_null() {
            return Err(fail(
                "cannot describe this program for the keychain ACL",
                status,
            ));
        }
        // SAFETY: `me` is +1.
        let me = unsafe { CFType::wrap_under_create_rule(me.cast_const()) };
        let list = CFArray::from_CFTypes(&[me]);
        let descriptor = CFString::new(label);
        let mut access: cf::SecAccessRef = std::ptr::null_mut();
        // SAFETY: all inputs are live; `access` receives a +1 reference.
        let status = unsafe {
            cf::SecAccessCreate(
                descriptor.as_concrete_TypeRef(),
                list.as_concrete_TypeRef(),
                &raw mut access,
            )
        };
        if status != 0 || access.is_null() {
            return Err(fail("cannot create the keychain ACL", status));
        }
        // SAFETY: `access` is +1.
        let _access = unsafe { CFType::wrap_under_create_rule(access.cast_const()) };
        let (s, a, l) = (c(service)?, c(account)?, c(label)?);
        let mut attrs = [
            cf::SecKeychainAttribute {
                tag: cf::kSecServiceItemAttr,
                length: len(service)?,
                data: s.as_ptr().cast_mut().cast(),
            },
            cf::SecKeychainAttribute {
                tag: cf::kSecAccountItemAttr,
                length: len(account)?,
                data: a.as_ptr().cast_mut().cast(),
            },
            cf::SecKeychainAttribute {
                tag: cf::kSecLabelItemAttr,
                length: len(label)?,
                data: l.as_ptr().cast_mut().cast(),
            },
        ];
        let mut list = cf::SecKeychainAttributeList {
            count: 3,
            attr: attrs.as_mut_ptr(),
        };
        let mut item: SecKeychainItemRef = std::ptr::null_mut();
        let n = u32::try_from(data.len()).map_err(|_| Error("the data is too large".to_owned()))?;
        // SAFETY: the attribute list points at live buffers; `item` receives a +1 reference.
        let status = unsafe {
            cf::SecKeychainItemCreateFromContent(
                cf::kSecGenericPasswordItemClass,
                &raw mut list,
                n,
                data.as_ptr().cast(),
                self.raw,
                access,
                &raw mut item,
            )
        };
        // SAFETY: `item` is NULL or +1.
        let _item = unsafe { cf::owned(item.cast_const()) };
        match status {
            0 => Ok(()),
            ERR_DUPLICATE_ITEM => Err(Error(format!(
                "the keychain already has an item for {service} / {account}"
            ))),
            other => Err(fail("cannot create the keychain item", other)),
        }
    }

    /// Replaces the item's data (allowed for any program of the same user; the ACL is kept).
    ///
    /// # Errors
    ///
    /// The item is missing or the call fails.
    pub fn replace(&self, service: &str, account: &str, data: &[u8]) -> Result<(), Error> {
        let (status, item, _) = self.find(service, account, false)?;
        let item = match (status, item) {
            (0, Some(item)) => item,
            (other, _) => return Err(fail("cannot find the keychain item", other)),
        };
        let n = u32::try_from(data.len()).map_err(|_| Error("the data is too large".to_owned()))?;
        // SAFETY: `item` is live; `data` holds `n` bytes.
        let status = unsafe {
            cf::SecKeychainItemModifyAttributesAndData(
                item.as_CFTypeRef().cast_mut(),
                std::ptr::null(),
                n,
                data.as_ptr().cast(),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(fail("cannot update the keychain item", status))
        }
    }

    /// Deletes the item; `false` when there was none.
    ///
    /// # Errors
    ///
    /// The call fails.
    pub fn delete(&self, service: &str, account: &str) -> Result<bool, Error> {
        let (status, item, _) = self.find(service, account, false)?;
        let item = match (status, item) {
            (0, Some(item)) => item,
            (ERR_ITEM_NOT_FOUND, _) => return Ok(false),
            (other, _) => return Err(fail("cannot find the keychain item", other)),
        };
        // SAFETY: `item` is live.
        let status = unsafe { cf::SecKeychainItemDelete(item.as_CFTypeRef().cast_mut()) };
        if status == 0 {
            Ok(true)
        } else {
            Err(fail("cannot delete the keychain item", status))
        }
    }
}
