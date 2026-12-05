//! Security.framework declarations not in `core-foundation-sys`, and small helpers.

#![allow(non_upper_case_globals, non_camel_case_types)]

use std::ffi::c_void;

use core_foundation::base::{CFType, TCFType as _};
use core_foundation::string::CFString;
use core_foundation_sys::base::{CFTypeRef, OSStatus};
use core_foundation_sys::dictionary::CFDictionaryRef;
use core_foundation_sys::string::CFStringRef;
use core_foundation_sys::url::CFURLRef;

pub type SecCodeRef = *mut c_void;
pub type SecStaticCodeRef = *mut c_void;
pub type SecRequirementRef = *mut c_void;
pub type SecKeychainRef = *mut c_void;
pub type SecKeychainItemRef = *mut c_void;
pub type SecAccessRef = *mut c_void;
pub type SecTrustedApplicationRef = *mut c_void;
pub type SecCSFlags = u32;

pub const kSecCSDefaultFlags: SecCSFlags = 0;
pub const kSecCSSigningInformation: SecCSFlags = 1 << 1;
pub const kSecCSRequirementInformation: SecCSFlags = 1 << 2;
pub const kSecCSDynamicInformation: SecCSFlags = 1 << 3;

#[repr(C)]
pub struct SecKeychainAttribute {
    pub tag: u32,
    pub length: u32,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct SecKeychainAttributeList {
    pub count: u32,
    pub attr: *mut SecKeychainAttribute,
}

/// `'genp'`.
pub const kSecGenericPasswordItemClass: u32 = u32::from_be_bytes(*b"genp");
/// `'svce'`.
pub const kSecServiceItemAttr: u32 = u32::from_be_bytes(*b"svce");
/// `'acct'`.
pub const kSecAccountItemAttr: u32 = u32::from_be_bytes(*b"acct");
/// `kSecLabelItemAttr` (7, not a four-character code).
pub const kSecLabelItemAttr: u32 = 7;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    pub static kSecGuestAttributePid: CFStringRef;
    pub static kSecCodeInfoUnique: CFStringRef;
    pub static kSecCodeInfoIdentifier: CFStringRef;
    pub static kSecCodeInfoTeamIdentifier: CFStringRef;
    pub static kSecCodeInfoFlags: CFStringRef;
    pub static kSecCodeInfoStatus: CFStringRef;
    pub static kSecCodeInfoEntitlementsDict: CFStringRef;
    pub static kSecCodeInfoMainExecutable: CFStringRef;

    pub fn SecCodeCopySelf(flags: SecCSFlags, out: *mut SecCodeRef) -> OSStatus;
    pub fn SecCodeCopyGuestWithAttributes(
        host: SecCodeRef,
        attributes: CFDictionaryRef,
        flags: SecCSFlags,
        guest: *mut SecCodeRef,
    ) -> OSStatus;
    pub fn SecCodeCheckValidity(
        code: SecCodeRef,
        flags: SecCSFlags,
        requirement: SecRequirementRef,
    ) -> OSStatus;
    pub fn SecStaticCodeCreateWithPath(
        path: CFURLRef,
        flags: SecCSFlags,
        code: *mut SecStaticCodeRef,
    ) -> OSStatus;
    pub fn SecStaticCodeCheckValidity(
        code: SecStaticCodeRef,
        flags: SecCSFlags,
        requirement: SecRequirementRef,
    ) -> OSStatus;
    pub fn SecCodeCopySigningInformation(
        code: SecStaticCodeRef,
        flags: SecCSFlags,
        information: *mut CFDictionaryRef,
    ) -> OSStatus;

    pub fn SecKeychainOpen(path: *const libc::c_char, keychain: *mut SecKeychainRef) -> OSStatus;
    pub fn SecKeychainCopyDefault(keychain: *mut SecKeychainRef) -> OSStatus;
    pub fn SecKeychainGetPath(
        keychain: SecKeychainRef,
        length: *mut u32,
        path: *mut libc::c_char,
    ) -> OSStatus;
    pub fn SecKeychainSetUserInteractionAllowed(allowed: u8) -> OSStatus;
    pub fn SecKeychainFindGenericPassword(
        keychain_or_array: CFTypeRef,
        service_name_length: u32,
        service_name: *const libc::c_char,
        account_name_length: u32,
        account_name: *const libc::c_char,
        password_length: *mut u32,
        password_data: *mut *mut c_void,
        item: *mut SecKeychainItemRef,
    ) -> OSStatus;
    pub fn SecKeychainItemFreeContent(
        attr_list: *mut SecKeychainAttributeList,
        data: *mut c_void,
    ) -> OSStatus;
    pub fn SecKeychainItemDelete(item: SecKeychainItemRef) -> OSStatus;
    pub fn SecKeychainItemModifyAttributesAndData(
        item: SecKeychainItemRef,
        attr_list: *const SecKeychainAttributeList,
        length: u32,
        data: *const c_void,
    ) -> OSStatus;
    pub fn SecKeychainItemCreateFromContent(
        item_class: u32,
        attr_list: *mut SecKeychainAttributeList,
        length: u32,
        data: *const c_void,
        keychain: SecKeychainRef,
        initial_access: SecAccessRef,
        item: *mut SecKeychainItemRef,
    ) -> OSStatus;
    pub fn SecTrustedApplicationCreateFromPath(
        path: *const libc::c_char,
        app: *mut SecTrustedApplicationRef,
    ) -> OSStatus;
    pub fn SecAccessCreate(
        descriptor: CFStringRef,
        trusted_list: core_foundation_sys::array::CFArrayRef,
        access: *mut SecAccessRef,
    ) -> OSStatus;
    pub fn SecCopyErrorMessageString(status: OSStatus, reserved: *mut c_void) -> CFStringRef;
}

/// Apple's message for `status`, with the number.
pub fn message(status: OSStatus) -> String {
    // SAFETY: SecCopyErrorMessageString takes any status and returns a +1 CFString or NULL.
    let text = unsafe { SecCopyErrorMessageString(status, std::ptr::null_mut()) };
    if text.is_null() {
        return format!("OSStatus {status}");
    }
    // SAFETY: `text` is a non-null CFString we own (create rule).
    let text = unsafe { CFString::wrap_under_create_rule(text) };
    format!("{text} (OSStatus {status})")
}

/// Wraps a +1 CF object, or `None` for NULL.
///
/// # Safety
///
/// `ptr` must be NULL or a CF object the caller owns (create or copy rule).
pub unsafe fn owned(ptr: *const c_void) -> Option<CFType> {
    // SAFETY: guaranteed by the caller.
    (!ptr.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(ptr) })
}
