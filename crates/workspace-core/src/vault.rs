//! Opaque credentials backed by the macOS Keychain.
//!
//! The public API never writes a secret to SQLite, logs, argv, or an environment variable.

#![allow(unsafe_code, reason = "Keychain FFI and existing secret zeroization")]

use std::fmt;

const MAX_REFERENCE: usize = 256;
const MAX_SECRET: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unsupported,
    InvalidService,
    InvalidReference,
    InvalidSecret,
    NotFound,
    AlreadyExists,
    AccessDenied,
    Locked,
    Cancelled,
    Keychain(i32),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "The system credential store is unavailable on this platform.",
            Self::InvalidService => "The credential service name is invalid.",
            Self::InvalidReference => "The credential reference is invalid.",
            Self::InvalidSecret => "The credential value is invalid.",
            Self::NotFound => "The credential was not found.",
            Self::AlreadyExists => "The credential reference already exists.",
            Self::AccessDenied => "The credential store denied access.",
            Self::Locked => "The credential store is locked.",
            Self::Cancelled => "The credential request was cancelled.",
            Self::Keychain(_) => "The credential store returned an error.",
        })
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Secret(Vec<u8>);

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(REDACTED)")
    }
}

impl Secret {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // Volatile writes prevent an optimizer from removing secret clearing.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CredentialStore {
    service: String,
}

impl CredentialStore {
    pub fn new(service: &str) -> Result<Self, Error> {
        validate_text(service, MAX_REFERENCE).map_err(|_| Error::InvalidService)?;
        Ok(Self {
            service: service.to_owned(),
        })
    }

    pub fn save(&self, reference: &str, secret: &[u8]) -> Result<(), Error> {
        validate_reference(reference)?;
        validate_secret(secret)?;
        platform::save(&self.service, reference, secret)
    }

    /// Creates an item or replaces its data in place, preserving its access controls.
    pub fn upsert(&self, reference: &str, secret: &[u8]) -> Result<(), Error> {
        validate_reference(reference)?;
        validate_secret(secret)?;
        platform::upsert(&self.service, reference, secret)
    }

    pub fn read(&self, reference: &str) -> Result<Secret, Error> {
        validate_reference(reference)?;
        platform::read(&self.service, reference)
    }

    /// Check for a matching item without requesting password data.
    pub fn contains(&self, reference: &str) -> Result<bool, Error> {
        validate_reference(reference)?;
        platform::contains(&self.service, reference)
    }

    pub fn delete(&self, reference: &str) -> Result<(), Error> {
        validate_reference(reference)?;
        platform::delete(&self.service, reference)
    }
}

fn validate_reference(reference: &str) -> Result<(), Error> {
    validate_text(reference, MAX_REFERENCE).map_err(|_| Error::InvalidReference)
}

fn validate_secret(secret: &[u8]) -> Result<(), Error> {
    if secret.is_empty() || secret.len() > MAX_SECRET {
        return Err(Error::InvalidSecret);
    }
    Ok(())
}

fn validate_text(value: &str, max: usize) -> Result<(), ()> {
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        Err(())
    } else {
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::{Error, Secret};

    pub(super) fn save(_: &str, _: &str, _: &[u8]) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub(super) fn upsert(_: &str, _: &str, _: &[u8]) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    pub(super) fn read(_: &str, _: &str) -> Result<Secret, Error> {
        Err(Error::Unsupported)
    }
    pub(super) fn contains(_: &str, _: &str) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }
    pub(super) fn delete(_: &str, _: &str) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    #![allow(
        unsafe_op_in_unsafe_fn,
        reason = "Existing macOS Security and Core Foundation FFI adapter"
    )]
    use super::{Error, Secret};
    use std::{ffi::c_void, ptr};

    type CFIndex = isize;
    type CFTypeRef = *const c_void;
    type CFStringRef = CFTypeRef;
    type CFDataRef = CFTypeRef;
    type CFDictionaryRef = CFTypeRef;
    type CFMutableDictionaryRef = *mut c_void;
    type CFAllocatorRef = CFTypeRef;
    type OSStatus = i32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const ERR_SEC_DUPLICATE_ITEM: OSStatus = -25299;
    const ERR_SEC_ITEM_NOT_FOUND: OSStatus = -25300;
    const ERR_SEC_AUTH_FAILED: OSStatus = -25293;
    const ERR_SEC_INTERACTION_NOT_ALLOWED: OSStatus = -25308;
    const ERR_SEC_USER_CANCELED: OSStatus = -128;
    const ERR_SEC_AUTH_INVALID: OSStatus = -25291;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFAllocatorDefault: CFAllocatorRef;
        static kCFAllocatorNull: CFAllocatorRef;
        static kCFBooleanTrue: CFTypeRef;
        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            num_bytes: CFIndex,
            encoding: u32,
            is_external_representation: bool,
        ) -> CFStringRef;
        fn CFDataCreateWithBytesNoCopy(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            length: CFIndex,
            bytes_deallocator: CFAllocatorRef,
        ) -> CFDataRef;
        fn CFDataGetLength(data: CFDataRef) -> CFIndex;
        fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
        fn CFDictionaryCreateMutable(
            alloc: CFAllocatorRef,
            capacity: CFIndex,
            key_callbacks: CFTypeRef,
            value_callbacks: CFTypeRef,
        ) -> CFMutableDictionaryRef;
        fn CFDictionarySetValue(
            dictionary: CFMutableDictionaryRef,
            key: CFTypeRef,
            value: CFTypeRef,
        );
        fn CFDictionaryRemoveValue(dictionary: CFMutableDictionaryRef, key: CFTypeRef);
        fn CFRelease(object: CFTypeRef);
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CFStringRef;
        static kSecClassGenericPassword: CFStringRef;
        static kSecAttrService: CFStringRef;
        static kSecAttrAccount: CFStringRef;
        static kSecValueData: CFStringRef;
        static kSecReturnData: CFStringRef;
        fn SecItemAdd(query: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemUpdate(query: CFDictionaryRef, attributes: CFDictionaryRef) -> OSStatus;
        fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemDelete(query: CFDictionaryRef) -> OSStatus;
    }

    pub(super) fn save(service: &str, reference: &str, secret: &[u8]) -> Result<(), Error> {
        write(service, reference, secret, false)
    }

    pub(super) fn upsert(service: &str, reference: &str, secret: &[u8]) -> Result<(), Error> {
        write(service, reference, secret, true)
    }

    fn write(service: &str, reference: &str, secret: &[u8], replace: bool) -> Result<(), Error> {
        unsafe {
            let service = cf_string(service)?;
            let account = cf_account(service, reference)?;
            // The caller's buffer outlives the synchronous Security framework call.
            let data = CFDataCreateWithBytesNoCopy(
                kCFAllocatorDefault,
                secret.as_ptr(),
                secret.len() as CFIndex,
                kCFAllocatorNull,
            );
            if data.is_null() {
                CFRelease(service);
                CFRelease(account);
                return Err(Error::Keychain(-1));
            }
            let item = query(service, account, false);
            let status = if item.is_null() {
                -1
            } else if replace {
                upsert_item(item, data)
            } else {
                CFDictionarySetValue(item, kSecValueData, data);
                SecItemAdd(item as CFDictionaryRef, ptr::null_mut())
            };
            release_all(item, service, account, data);
            if !replace && status == ERR_SEC_ITEM_NOT_FOUND {
                return Err(Error::AlreadyExists);
            }
            map_status(status)
        }
    }

    unsafe fn upsert_item(item: CFMutableDictionaryRef, data: CFDataRef) -> OSStatus {
        let attributes =
            CFDictionaryCreateMutable(kCFAllocatorDefault, 1, ptr::null(), ptr::null());
        if attributes.is_null() {
            return -1;
        }
        CFDictionarySetValue(attributes, kSecValueData, data);
        let mut status = SecItemUpdate(item, attributes);
        if status == ERR_SEC_ITEM_NOT_FOUND {
            CFDictionarySetValue(item, kSecValueData, data);
            status = SecItemAdd(item, ptr::null_mut());
            if status == ERR_SEC_DUPLICATE_ITEM {
                CFDictionaryRemoveValue(item, kSecValueData);
                status = SecItemUpdate(item, attributes);
            }
        }
        CFRelease(attributes);
        status
    }

    pub(super) fn read(service: &str, reference: &str) -> Result<Secret, Error> {
        unsafe {
            let service = cf_string(service)?;
            let account = cf_account(service, reference)?;
            let query = query(service, account, true);
            let mut result: CFTypeRef = ptr::null();
            let status = if query.is_null() {
                -1
            } else {
                SecItemCopyMatching(query as CFDictionaryRef, &mut result)
            };
            release_all(query, service, account, ptr::null());
            if status != 0 {
                if !result.is_null() {
                    CFRelease(result);
                }
                return Err(map_status_code(status));
            }
            if result.is_null() {
                return Err(Error::NotFound);
            }
            let data = result as CFDataRef;
            let length = CFDataGetLength(data);
            let bytes = CFDataGetBytePtr(data);
            let value = if length < 1 || length as usize > super::MAX_SECRET || bytes.is_null() {
                Err(Error::InvalidSecret)
            } else {
                Ok(Secret(
                    std::slice::from_raw_parts(bytes, length as usize).to_vec(),
                ))
            };
            CFRelease(result);
            value
        }
    }

    pub(super) fn contains(service: &str, reference: &str) -> Result<bool, Error> {
        unsafe {
            let service = cf_string(service)?;
            let account = cf_account(service, reference)?;
            let query = query(service, account, false);
            let status = if query.is_null() {
                -1
            } else {
                SecItemCopyMatching(query, ptr::null_mut())
            };
            release_all(query, service, account, ptr::null());
            match status {
                ERR_SEC_ITEM_NOT_FOUND => Ok(false),
                _ => map_status(status).map(|()| true),
            }
        }
    }

    pub(super) fn delete(service: &str, reference: &str) -> Result<(), Error> {
        unsafe {
            let service = cf_string(service)?;
            let account = cf_account(service, reference)?;
            let query = query(service, account, false);
            let status = if query.is_null() {
                -1
            } else {
                SecItemDelete(query as CFDictionaryRef)
            };
            release_all(query, service, account, ptr::null());
            map_status(status)
        }
    }

    unsafe fn cf_account(service: CFStringRef, reference: &str) -> Result<CFStringRef, Error> {
        cf_string(reference).inspect_err(|_| CFRelease(service))
    }

    unsafe fn cf_string(value: &str) -> Result<CFStringRef, Error> {
        let string = CFStringCreateWithBytes(
            kCFAllocatorDefault,
            value.as_ptr(),
            value.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
            false,
        );
        (!string.is_null())
            .then_some(string)
            .ok_or(Error::Keychain(-1))
    }

    unsafe fn query(
        service: CFStringRef,
        account: CFStringRef,
        return_data: bool,
    ) -> CFMutableDictionaryRef {
        let dictionary =
            CFDictionaryCreateMutable(kCFAllocatorDefault, 5, ptr::null(), ptr::null());
        if dictionary.is_null() {
            return dictionary;
        }
        CFDictionarySetValue(dictionary, kSecClass, kSecClassGenericPassword);
        CFDictionarySetValue(dictionary, kSecAttrService, service);
        CFDictionarySetValue(dictionary, kSecAttrAccount, account);
        if return_data {
            CFDictionarySetValue(dictionary, kSecReturnData, kCFBooleanTrue);
        }
        dictionary
    }

    unsafe fn release_all(
        dictionary: CFMutableDictionaryRef,
        service: CFStringRef,
        account: CFStringRef,
        data: CFDataRef,
    ) {
        if !dictionary.is_null() {
            CFRelease(dictionary as CFTypeRef);
        }
        CFRelease(service);
        CFRelease(account);
        if !data.is_null() {
            CFRelease(data);
        }
    }

    fn map_status(status: OSStatus) -> Result<(), Error> {
        if status == 0 {
            Ok(())
        } else {
            Err(map_status_code(status))
        }
    }

    fn map_status_code(status: OSStatus) -> Error {
        match status {
            ERR_SEC_DUPLICATE_ITEM => Error::AlreadyExists,
            ERR_SEC_ITEM_NOT_FOUND => Error::NotFound,
            ERR_SEC_INTERACTION_NOT_ALLOWED | ERR_SEC_AUTH_INVALID => Error::Locked,
            ERR_SEC_AUTH_FAILED => Error::AccessDenied,
            ERR_SEC_USER_CANCELED => Error::Cancelled,
            _ => Error::Keychain(status),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_service_reference_and_secret_without_touching_keychain() {
        assert!(CredentialStore::new("org.example.workspace").is_ok());
        assert_eq!(
            CredentialStore::new("bad\nservice"),
            Err(Error::InvalidService)
        );
        let store = CredentialStore::new("org.example.workspace").unwrap();
        assert_eq!(store.contains("bad\0ref"), Err(Error::InvalidReference));
        assert_eq!(
            store.save("bad\0ref", b"secret"),
            Err(Error::InvalidReference)
        );
        assert_eq!(store.save("ref", b""), Err(Error::InvalidSecret));
        assert_eq!(
            store.upsert("bad\0ref", b"secret"),
            Err(Error::InvalidReference)
        );
        assert_eq!(store.upsert("ref", b""), Err(Error::InvalidSecret));
        assert_eq!(
            store.save("ref", &vec![b'x'; MAX_SECRET + 1]),
            Err(Error::InvalidSecret)
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn unsupported_system_vault_has_no_plaintext_fallback() {
        // Valid fixture input reaches the platform stub and fails closed.
        let store = CredentialStore::new("org.example.workspace.fixture").unwrap();
        let reference = "fixture-only";
        assert_eq!(store.save(reference, b"fixture"), Err(Error::Unsupported));
        assert_eq!(store.upsert(reference, b"fixture"), Err(Error::Unsupported));
        assert_eq!(store.read(reference), Err(Error::Unsupported));
        assert_eq!(store.contains(reference), Err(Error::Unsupported));
        assert_eq!(store.delete(reference), Err(Error::Unsupported));
    }

    #[test]
    fn secret_clears_on_drop_and_exposes_only_bytes() {
        let secret = Secret(vec![1, 2, 3]);
        assert_eq!(secret.as_bytes(), &[1, 2, 3]);
        assert_eq!(format!("{secret:?}"), "Secret(REDACTED)");
        assert!(!format!("{secret:?}").contains('1'));
    }
}
