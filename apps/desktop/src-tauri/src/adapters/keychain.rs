use crate::domain::{validate_ssh_credentials, AppError, AppErrorCode};
use std::collections::HashMap;
use std::sync::Mutex;

pub const KEYCHAIN_SERVICE_NAME: &str = "org.macremoteworkspace.vault";

pub const ERR_SEC_USER_CANCELED: i32 = -128;
pub const ERR_SEC_NOT_AVAILABLE: i32 = -25_291;
pub const ERR_SEC_AUTH_FAILED: i32 = -25_293;
pub const ERR_SEC_ITEM_NOT_FOUND: i32 = -25_300;
pub const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25_308;

#[derive(Clone, PartialEq, Eq)]
pub struct SecretBytes(Vec<u8>);

impl SecretBytes {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    pub fn as_str(&self) -> Result<&str, AppError> {
        std::str::from_utf8(&self.0).map_err(|_| {
            AppError::new(
                AppErrorCode::InvalidInput,
                "Stored secret is not valid UTF-8",
                false,
            )
        })
    }
}

impl std::fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretBytes([REDACTED])")
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

pub fn map_keychain_os_status(status: i32) -> AppError {
    match status {
        ERR_SEC_ITEM_NOT_FOUND => AppError::new(
            AppErrorCode::CredentialUnavailable,
            "Credential item was not found in macOS Keychain; please rebind the credential",
            false,
        ),
        ERR_SEC_USER_CANCELED | ERR_SEC_AUTH_FAILED => AppError::new(
            AppErrorCode::CredentialAccessDenied,
            "macOS Keychain access was denied or cancelled by the user",
            true,
        ),
        ERR_SEC_INTERACTION_NOT_ALLOWED | ERR_SEC_NOT_AVAILABLE => AppError::new(
            AppErrorCode::CredentialUnavailable,
            "macOS Keychain is locked or interaction is currently disallowed",
            true,
        ),
        _ => AppError::new(
            AppErrorCode::CredentialUnavailable,
            "macOS Keychain operation failed",
            true,
        ),
    }
}

pub trait SecretStore: Send + Sync {
    fn store_secret(&self, keychain_item_id: &str, value: &[u8]) -> Result<(), AppError>;
    fn get_secret(&self, keychain_item_id: &str) -> Result<SecretBytes, AppError>;
    fn delete_secret(&self, keychain_item_id: &str) -> Result<(), AppError>;
}

pub struct MacOsKeychainStore {
    service_name: String,
}

impl Default for MacOsKeychainStore {
    fn default() -> Self {
        Self::new(KEYCHAIN_SERVICE_NAME)
    }
}

impl MacOsKeychainStore {
    pub fn new(service_name: impl Into<String>) -> Self {
        Self {
            service_name: service_name.into(),
        }
    }
}

impl SecretStore for MacOsKeychainStore {
    fn store_secret(&self, keychain_item_id: &str, value: &[u8]) -> Result<(), AppError> {
        validate_ssh_credentials("vault-owner", value)?;
        #[cfg(target_os = "macos")]
        {
            security_framework::passwords::set_generic_password(
                &self.service_name,
                keychain_item_id,
                value,
            )
            .map_err(|e| map_keychain_os_status(e.code()))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = keychain_item_id;
            Err(AppError::new(
                AppErrorCode::CredentialUnavailable,
                "macOS Keychain is only supported on macOS",
                false,
            ))
        }
    }

    fn get_secret(&self, keychain_item_id: &str) -> Result<SecretBytes, AppError> {
        #[cfg(target_os = "macos")]
        {
            let bytes = security_framework::passwords::generic_password(
                security_framework::passwords::PasswordOptions::new_generic_password(
                    &self.service_name,
                    keychain_item_id,
                ),
            )
            .map_err(|e| map_keychain_os_status(e.code()))?;
            Ok(SecretBytes::new(bytes))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = keychain_item_id;
            Err(AppError::new(
                AppErrorCode::CredentialUnavailable,
                "macOS Keychain is only supported on macOS",
                false,
            ))
        }
    }

    fn delete_secret(&self, keychain_item_id: &str) -> Result<(), AppError> {
        #[cfg(target_os = "macos")]
        {
            match security_framework::passwords::delete_generic_password(
                &self.service_name,
                keychain_item_id,
            ) {
                Ok(()) => Ok(()),
                Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
                Err(e) => Err(map_keychain_os_status(e.code())),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = keychain_item_id;
            Ok(())
        }
    }
}

#[derive(Default)]
pub struct InMemorySecretStore {
    items: Mutex<HashMap<String, Vec<u8>>>,
    forced_os_status: Mutex<Option<i32>>,
}

impl InMemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_forced_os_status(&self, status: Option<i32>) {
        *self.forced_os_status.lock().unwrap() = status;
    }
}

impl SecretStore for InMemorySecretStore {
    fn store_secret(&self, keychain_item_id: &str, value: &[u8]) -> Result<(), AppError> {
        validate_ssh_credentials("vault-owner", value)?;
        if let Some(code) = *self.forced_os_status.lock().unwrap() {
            return Err(map_keychain_os_status(code));
        }
        self.items
            .lock()
            .unwrap()
            .insert(keychain_item_id.to_string(), value.to_vec());
        Ok(())
    }

    fn get_secret(&self, keychain_item_id: &str) -> Result<SecretBytes, AppError> {
        if let Some(code) = *self.forced_os_status.lock().unwrap() {
            return Err(map_keychain_os_status(code));
        }
        let guard = self.items.lock().unwrap();
        let Some(bytes) = guard.get(keychain_item_id) else {
            return Err(map_keychain_os_status(ERR_SEC_ITEM_NOT_FOUND));
        };
        Ok(SecretBytes::new(bytes.clone()))
    }

    fn delete_secret(&self, keychain_item_id: &str) -> Result<(), AppError> {
        if let Some(code) = *self.forced_os_status.lock().unwrap() {
            return Err(map_keychain_os_status(code));
        }
        self.items.lock().unwrap().remove(keychain_item_id);
        Ok(())
    }
}
