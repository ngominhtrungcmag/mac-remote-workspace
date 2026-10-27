use crate::domain::{
    AppError, AppErrorCode, ConfirmationChallenge, ConfirmationPreparationRequest, Id,
    LocalFileGrant, LocalFilePurpose,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const CONFIRMATION_TTL_SECS: u64 = 300;
const GRANT_TTL_SECS: u64 = 1800;

struct StoredConfirmation {
    request: ConfirmationPreparationRequest,
    expires_at_epoch: u64,
}

pub struct ConfirmationTokenStore {
    tokens: Mutex<HashMap<Id, StoredConfirmation>>,
}

impl Default for ConfirmationTokenStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfirmationTokenStore {
    pub fn new() -> Self {
        Self {
            tokens: Mutex::new(HashMap::new()),
        }
    }

    pub fn prepare(
        &self,
        request: ConfirmationPreparationRequest,
        summary: String,
    ) -> ConfirmationChallenge {
        let now = now_epoch_secs();
        let expires_at_epoch = now + CONFIRMATION_TTL_SECS;
        let token = Uuid::new_v4().to_string();
        let action = request.action();

        let mut guard = self.tokens.lock().expect("confirmation store poisoned");
        guard.retain(|_, v| v.expires_at_epoch > now);
        guard.insert(
            token.clone(),
            StoredConfirmation {
                request,
                expires_at_epoch,
            },
        );

        ConfirmationChallenge {
            confirmation_token: token,
            action,
            summary,
            expires_at: format!("{expires_at_epoch}Z"),
        }
    }

    pub fn consume(
        &self,
        token: &str,
        expected: &ConfirmationPreparationRequest,
    ) -> Result<(), AppError> {
        let now = now_epoch_secs();
        let mut guard = self.tokens.lock().expect("confirmation store poisoned");
        guard.retain(|_, v| v.expires_at_epoch > now);

        let Some(stored) = guard.remove(token) else {
            return Err(AppError::new(
                AppErrorCode::PermissionDenied,
                "Confirmation token is missing, expired, or already used",
                false,
            ));
        };

        if &stored.request != expected {
            return Err(AppError::new(
                AppErrorCode::PermissionDenied,
                "Confirmation token does not match the requested target or action",
                false,
            ));
        }

        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedFileGrant {
    pub id: Id,
    pub purpose: LocalFilePurpose,
    pub display_name: String,
    pub path: PathBuf,
    pub expires_at_epoch: u64,
}

pub struct LocalFileGrantStore {
    grants: Mutex<HashMap<Id, ResolvedFileGrant>>,
}

impl Default for LocalFileGrantStore {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalFileGrantStore {
    pub fn new() -> Self {
        Self {
            grants: Mutex::new(HashMap::new()),
        }
    }

    pub fn register_path(
        &self,
        purpose: LocalFilePurpose,
        path: PathBuf,
    ) -> Result<LocalFileGrant, AppError> {
        let display_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("selected")
            .to_string();
        let id = Uuid::new_v4().to_string();
        let now = now_epoch_secs();
        let resolved = ResolvedFileGrant {
            id: id.clone(),
            purpose,
            display_name: display_name.clone(),
            path,
            expires_at_epoch: now + GRANT_TTL_SECS,
        };
        let mut guard = self.grants.lock().expect("file grant store poisoned");
        guard.retain(|_, v| v.expires_at_epoch > now);
        guard.insert(id.clone(), resolved);
        Ok(LocalFileGrant {
            id,
            purpose,
            display_name,
        })
    }

    pub fn resolve(
        &self,
        grant_id: &str,
        expected_purpose: LocalFilePurpose,
    ) -> Result<ResolvedFileGrant, AppError> {
        let now = now_epoch_secs();
        let mut guard = self.grants.lock().expect("file grant store poisoned");
        guard.retain(|_, v| v.expires_at_epoch > now);
        let Some(grant) = guard.get(grant_id).cloned() else {
            return Err(AppError::new(
                AppErrorCode::LocalPermissionDenied,
                "Local file grant is missing or expired; please re-select the path",
                false,
            ));
        };
        if grant.purpose != expected_purpose {
            return Err(AppError::new(
                AppErrorCode::LocalPermissionDenied,
                "Local file grant purpose does not match requested operation",
                false,
            ));
        }
        Ok(grant)
    }
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

/// Redacts any suspicious secret/key/password fields from diagnostic details or messages (FR-013, TC-018).
pub fn redact_sensitive_text(input: &str) -> String {
    if input.contains("-----BEGIN ") || input.contains("PRIVATE KEY-----") {
        return "[REDACTED_PRIVATE_KEY]".to_string();
    }
    let mut redacted = String::with_capacity(input.len());
    for token in input.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        if lower.starts_with("password=")
            || lower.starts_with("passphrase=")
            || lower.starts_with("secret=")
            || lower.starts_with("token=")
        {
            let prefix = token.split('=').next().unwrap_or("secret");
            redacted.push_str(prefix);
            redacted.push_str("=[REDACTED] ");
        } else {
            redacted.push_str(token);
            redacted.push(' ');
        }
    }
    redacted.trim_end().to_string()
}
