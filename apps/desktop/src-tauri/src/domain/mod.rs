use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type Id = String;

pub const MAX_SSH_USERNAME_BYTES: usize = 256;
pub const MAX_SSH_PASSWORD_BYTES: usize = 1024;
pub const MAX_HOSTNAME_BYTES: usize = 253;
pub const MAX_DISPLAY_NAME_CHARS: usize = 120;
pub const MAX_REMOTE_PATH_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Ssh,
    Rdp,
}

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Rdp => "rdp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Environment {
    Development,
    Staging,
    Production,
}

impl Environment {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::Staging => "staging",
            Self::Production => "production",
        }
    }

    pub fn from_db(value: &str) -> Result<Self, AppError> {
        match value {
            "development" => Ok(Self::Development),
            "staging" => Ok(Self::Staging),
            "production" => Ok(Self::Production),
            _ => Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Invalid environment value in database",
                false,
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    Password,
    KeyPassphrase,
}

impl CredentialKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::KeyPassphrase => "key_passphrase",
        }
    }

    pub fn from_db(value: &str) -> Result<Self, AppError> {
        match value {
            "password" => Ok(Self::Password),
            "key_passphrase" => Ok(Self::KeyPassphrase),
            _ => Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Invalid credential kind",
                false,
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    External,
    Password,
    PrivateKey,
    SshAgent,
}

impl AuthMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::PrivateKey => "private_key",
            Self::SshAgent => "ssh_agent",
            Self::External => "external",
        }
    }

    pub fn from_db(value: &str) -> Result<Self, AppError> {
        match value {
            "password" => Ok(Self::Password),
            "private_key" => Ok(Self::PrivateKey),
            "ssh_agent" => Ok(Self::SshAgent),
            "external" => Ok(Self::External),
            _ => Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Invalid authentication method",
                false,
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Resolving,
    Connecting,
    VerifyingHost,
    Authenticating,
    Connected,
    Interrupted,
    Closing,
    Closed,
    Failed,
}

impl SessionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Resolving => "resolving",
            Self::Connecting => "connecting",
            Self::VerifyingHost => "verifying_host",
            Self::Authenticating => "authenticating",
            Self::Connected => "connected",
            Self::Interrupted => "interrupted",
            Self::Closing => "closing",
            Self::Closed => "closed",
            Self::Failed => "failed",
        }
    }

    pub fn from_db(value: &str) -> Self {
        match value {
            "resolving" => Self::Resolving,
            "connecting" => Self::Connecting,
            "verifying_host" => Self::VerifyingHost,
            "authenticating" => Self::Authenticating,
            "connected" => Self::Connected,
            "interrupted" => Self::Interrupted,
            "closing" => Self::Closing,
            "closed" => Self::Closed,
            _ => Self::Failed,
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(
            self,
            Self::Resolving
                | Self::Connecting
                | Self::VerifyingHost
                | Self::Authenticating
                | Self::Connected
                | Self::Interrupted
                | Self::Closing
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Created,
    Validating,
    Running,
    Verifying,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl TransferStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Validating => "validating",
            Self::Running => "running",
            Self::Verifying => "verifying",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn from_db(value: &str) -> Self {
        match value {
            "created" => Self::Created,
            "validating" => Self::Validating,
            "running" => Self::Running,
            "verifying" => Self::Verifying,
            "completed" => Self::Completed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AppErrorCode {
    InvalidInput,
    NotFound,
    Conflict,
    PermissionDenied,
    DnsResolutionFailed,
    TcpTimeout,
    TcpRefused,
    HostKeyUnknown,
    HostKeyMismatch,
    SshNegotiationFailed,
    AuthFailed,
    CredentialUnavailable,
    CredentialAccessDenied,
    SessionNotFound,
    RdpClientMissing,
    RdpLaunchFailed,
    SftpPermissionDenied,
    TransferInterrupted,
    TransferConflict,
    LocalPermissionDenied,
    Cancelled,
    UnexpectedInternal,
}

impl AppErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InvalidInput => "INVALID_INPUT",
            Self::NotFound => "NOT_FOUND",
            Self::Conflict => "CONFLICT",
            Self::PermissionDenied => "PERMISSION_DENIED",
            Self::DnsResolutionFailed => "DNS_RESOLUTION_FAILED",
            Self::TcpTimeout => "TCP_TIMEOUT",
            Self::TcpRefused => "TCP_REFUSED",
            Self::HostKeyUnknown => "HOST_KEY_UNKNOWN",
            Self::HostKeyMismatch => "HOST_KEY_MISMATCH",
            Self::SshNegotiationFailed => "SSH_NEGOTIATION_FAILED",
            Self::AuthFailed => "AUTH_FAILED",
            Self::CredentialUnavailable => "CREDENTIAL_UNAVAILABLE",
            Self::CredentialAccessDenied => "CREDENTIAL_ACCESS_DENIED",
            Self::SessionNotFound => "SESSION_NOT_FOUND",
            Self::RdpClientMissing => "RDP_CLIENT_MISSING",
            Self::RdpLaunchFailed => "RDP_LAUNCH_FAILED",
            Self::SftpPermissionDenied => "SFTP_PERMISSION_DENIED",
            Self::TransferInterrupted => "TRANSFER_INTERRUPTED",
            Self::TransferConflict => "TRANSFER_CONFLICT",
            Self::LocalPermissionDenied => "LOCAL_PERMISSION_DENIED",
            Self::Cancelled => "CANCELLED",
            Self::UnexpectedInternal => "UNEXPECTED_INTERNAL",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "INVALID_INPUT" => Some(Self::InvalidInput),
            "NOT_FOUND" => Some(Self::NotFound),
            "CONFLICT" => Some(Self::Conflict),
            "PERMISSION_DENIED" => Some(Self::PermissionDenied),
            "DNS_RESOLUTION_FAILED" => Some(Self::DnsResolutionFailed),
            "TCP_TIMEOUT" => Some(Self::TcpTimeout),
            "TCP_REFUSED" => Some(Self::TcpRefused),
            "HOST_KEY_UNKNOWN" => Some(Self::HostKeyUnknown),
            "HOST_KEY_MISMATCH" => Some(Self::HostKeyMismatch),
            "SSH_NEGOTIATION_FAILED" => Some(Self::SshNegotiationFailed),
            "AUTH_FAILED" => Some(Self::AuthFailed),
            "CREDENTIAL_UNAVAILABLE" => Some(Self::CredentialUnavailable),
            "CREDENTIAL_ACCESS_DENIED" => Some(Self::CredentialAccessDenied),
            "SESSION_NOT_FOUND" => Some(Self::SessionNotFound),
            "SFTP_PERMISSION_DENIED" => Some(Self::SftpPermissionDenied),
            "TRANSFER_INTERRUPTED" => Some(Self::TransferInterrupted),
            "TRANSFER_CONFLICT" => Some(Self::TransferConflict),
            "LOCAL_PERMISSION_DENIED" => Some(Self::LocalPermissionDenied),
            "CANCELLED" => Some(Self::Cancelled),
            "UNEXPECTED_INTERNAL" => Some(Self::UnexpectedInternal),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: AppErrorCode,
    pub message: String,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<HashMap<String, serde_json::Value>>,
}

impl AppError {
    pub fn new(code: AppErrorCode, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code,
            message: message.into(),
            retryable,
            operation_id: None,
            details: None,
        }
    }

    pub fn with_operation(mut self, operation_id: impl Into<String>) -> Self {
        self.operation_id = Some(operation_id.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Success {
    pub ok: bool,
}

impl Default for Success {
    fn default() -> Self {
        Self { ok: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: Id,
    pub name: String,
    pub color: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInput {
    pub id: Option<Id>,
    pub expected_version: Option<i64>,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostGroup {
    pub id: Id,
    pub workspace_id: Id,
    pub name: String,
    pub sort_order: i64,
    pub updated_at: String,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostGroupInput {
    pub id: Option<Id>,
    pub expected_version: Option<i64>,
    pub workspace_id: Id,
    pub name: String,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: Id,
    pub name: String,
    pub updated_at: String,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagInput {
    pub id: Option<Id>,
    pub expected_version: Option<i64>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfileSummary {
    pub id: Id,
    pub protocol: Protocol,
    pub port: u16,
    pub username: String,
    pub auth_method: AuthMethod,
    pub has_credential_ref: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_ref_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_key_file_name: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfileInput {
    pub id: Option<Id>,
    pub expected_version: Option<i64>,
    pub host_id: Id,
    pub protocol: Protocol,
    pub port: i64,
    pub username: String,
    pub auth_method: AuthMethod,
    pub credential_ref_id: Option<Id>,
    pub private_key_grant_id: Option<Id>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RdpClientStatus {
    pub available: bool,
    pub client_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RdpLaunchResponse {
    pub operation_id: Id,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub id: Id,
    pub workspace_id: Id,
    pub group_id: Option<Id>,
    pub display_name: String,
    pub address: String,
    pub environment: Environment,
    pub tags: Vec<Tag>,
    pub profiles: Vec<ConnectionProfileSummary>,
    pub created_at: String,
    pub updated_at: String,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInput {
    pub id: Option<Id>,
    pub expected_version: Option<i64>,
    pub workspace_id: Id,
    pub group_id: Option<Id>,
    pub display_name: String,
    pub address: String,
    pub environment: Environment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostListRequest {
    pub workspace_id: Option<Id>,
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialReference {
    pub id: Id,
    pub label: String,
    pub kind: CredentialKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalFilePurpose {
    UploadFile,
    DownloadDirectory,
    SshPrivateKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalFileGrant {
    pub id: Id,
    pub purpose: LocalFilePurpose,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub id: Id,
    pub connection_profile_id: Id,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub status: SessionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<AppErrorCode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Upload,
    Download,
}

impl TransferDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
        }
    }

    pub fn from_db(value: &str) -> Self {
        match value {
            "download" => Self::Download,
            _ => Self::Upload,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    Skip,
    Rename,
    Overwrite,
}

impl ConflictPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Rename => "rename",
            Self::Overwrite => "overwrite",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferSummary {
    pub id: Id,
    pub connection_profile_id: Id,
    pub direction: TransferDirection,
    pub remote_path: String,
    pub bytes_total: Option<u64>,
    pub bytes_transferred: u64,
    pub status: TransferStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<AppErrorCode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfirmationAction {
    #[serde(rename = "workspace.delete")]
    WorkspaceDelete,
    #[serde(rename = "group.delete")]
    GroupDelete,
    #[serde(rename = "host.delete")]
    HostDelete,
    #[serde(rename = "profile.delete")]
    ProfileDelete,
    #[serde(rename = "tag.delete")]
    TagDelete,
    #[serde(rename = "credentials.unlink")]
    CredentialsUnlink,
    #[serde(rename = "credentials.remove")]
    CredentialsRemove,
    #[serde(rename = "sftp.rename")]
    SftpRename,
    #[serde(rename = "sftp.delete")]
    SftpDelete,
    #[serde(rename = "sftp.overwrite")]
    SftpOverwrite,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverwriteTransferTarget {
    pub profile_id: Id,
    pub direction: TransferDirection,
    pub local_grant_id: Id,
    pub remote_path: String,
    pub conflict_policy: ConflictPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action")]
pub enum ConfirmationPreparationRequest {
    #[serde(rename = "workspace.delete", rename_all = "camelCase")]
    WorkspaceDelete { workspace_id: Id },
    #[serde(rename = "group.delete", rename_all = "camelCase")]
    GroupDelete { group_id: Id },
    #[serde(rename = "host.delete", rename_all = "camelCase")]
    HostDelete { host_id: Id },
    #[serde(rename = "profile.delete", rename_all = "camelCase")]
    ProfileDelete { profile_id: Id },
    #[serde(rename = "tag.delete", rename_all = "camelCase")]
    TagDelete { tag_id: Id },
    #[serde(rename = "credentials.unlink", rename_all = "camelCase")]
    CredentialsUnlink {
        credential_ref_id: Id,
        connection_profile_ids: Vec<Id>,
    },
    #[serde(rename = "credentials.remove", rename_all = "camelCase")]
    CredentialsRemove { credential_ref_id: Id },
    #[serde(rename = "sftp.rename", rename_all = "camelCase")]
    SftpRename {
        session_id: Id,
        path: String,
        target_path: String,
    },
    #[serde(rename = "sftp.delete", rename_all = "camelCase")]
    SftpDelete { session_id: Id, path: String },
    #[serde(rename = "sftp.overwrite", rename_all = "camelCase")]
    SftpOverwrite { transfer: OverwriteTransferTarget },
}

impl ConfirmationPreparationRequest {
    pub fn action(&self) -> ConfirmationAction {
        match self {
            Self::WorkspaceDelete { .. } => ConfirmationAction::WorkspaceDelete,
            Self::GroupDelete { .. } => ConfirmationAction::GroupDelete,
            Self::HostDelete { .. } => ConfirmationAction::HostDelete,
            Self::ProfileDelete { .. } => ConfirmationAction::ProfileDelete,
            Self::TagDelete { .. } => ConfirmationAction::TagDelete,
            Self::CredentialsUnlink { .. } => ConfirmationAction::CredentialsUnlink,
            Self::CredentialsRemove { .. } => ConfirmationAction::CredentialsRemove,
            Self::SftpRename { .. } => ConfirmationAction::SftpRename,
            Self::SftpDelete { .. } => ConfirmationAction::SftpDelete,
            Self::SftpOverwrite { .. } => ConfirmationAction::SftpOverwrite,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmationChallenge {
    pub confirmation_token: Id,
    pub action: ConfirmationAction,
    pub summary: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutTabKind {
    Terminal,
    Sftp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutTab {
    pub id: Id,
    pub kind: LayoutTabKind,
    pub profile_id: Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutSnapshotData {
    pub version: u8,
    pub tabs: Vec<LayoutTab>,
    pub active_tab_id: Option<Id>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutSnapshot {
    pub id: Id,
    pub workspace_id: Option<Id>,
    pub name: String,
    pub snapshot: LayoutSnapshotData,
    pub updated_at: String,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutSnapshotInput {
    pub id: Option<Id>,
    pub expected_version: Option<i64>,
    pub workspace_id: Option<Id>,
    pub name: String,
    pub snapshot: LayoutSnapshotData,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustChallengeEvent {
    pub request_id: Id,
    pub session_id: Id,
    pub profile_id: Id,
    pub endpoint: String,
    pub port: u16,
    pub key_algorithm: String,
    pub fingerprint_sha256: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustDecisionChoice {
    Reject,
    TrustOnce,
    TrustAndSave,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustDecisionRequest {
    pub request_id: Id,
    pub decision: TrustDecisionChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteFileKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFile {
    pub name: String,
    pub path: String,
    pub kind: RemoteFileKind,
    pub size: Option<u64>,
    pub modified_at: Option<String>,
    pub permissions: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatusChangedEvent {
    pub session_id: Id,
    pub status: SessionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<AppError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshOutputEvent {
    pub session_id: Id,
    pub sequence: u64,
    pub base64_chunk: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgressEvent {
    pub job_id: Id,
    pub transferred_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferStatusChangedEvent {
    pub job_id: Id,
    pub status: TransferStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<AppError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationEvent {
    pub severity: NotificationSeverity,
    pub code: AppErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<Id>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action")]
pub enum SftpMutationAction {
    #[serde(rename = "mkdir", rename_all = "camelCase")]
    Mkdir { path: String },
    #[serde(rename = "rename", rename_all = "camelCase")]
    Rename {
        path: String,
        target_path: String,
        confirmation_token: Id,
    },
    #[serde(rename = "delete", rename_all = "camelCase")]
    Delete {
        path: String,
        confirmation_token: Id,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpMutationRequest {
    pub session_id: Id,
    pub mutation: SftpMutationAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpTransferRequest {
    pub profile_id: Id,
    pub direction: TransferDirection,
    pub local_grant_id: Id,
    pub remote_path: String,
    pub conflict_policy: ConflictPolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirmation_token: Option<Id>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectSessionResponse {
    pub session_id: Id,
    pub operation_id: Id,
    pub status: SessionStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelStartRequest {
    pub session_id: Id,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelStopRequest {
    pub session_id: Id,
    pub tunnel_id: Id,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelStatus {
    Listening,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelSummary {
    pub id: Id,
    pub session_id: Id,
    pub local_address: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
    pub status: TunnelStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnqueueTransferResponse {
    pub job_id: Id,
    pub operation_id: Id,
    pub status: TransferStatus,
}

/// Validates host address (hostname or IPv4/IPv6 literal) and display name (FR-001, SEC-T01).
pub fn validate_host_input(input: &HostInput) -> Result<(), AppError> {
    let display_name = input.display_name.trim();
    if display_name.is_empty() || display_name.chars().count() > MAX_DISPLAY_NAME_CHARS {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Host display name must be between 1 and 120 characters",
            false,
        ));
    }
    if display_name.chars().any(|c| c.is_control()) {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Host display name must not contain control characters",
            false,
        ));
    }

    validate_endpoint_address(&input.address)?;
    Ok(())
}

pub fn validate_endpoint_address(address: &str) -> Result<(), AppError> {
    let trimmed = address.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_HOSTNAME_BYTES {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Host address must be between 1 and 253 bytes",
            false,
        ));
    }
    if trimmed.starts_with('-') || trimmed.starts_with('.') || trimmed.ends_with('.') {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Host address cannot start or end with a leading dash or dot",
            false,
        ));
    }
    for ch in trimmed.chars() {
        let valid = ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == ':' || ch == '_';
        if !valid {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Host address contains disallowed characters",
                false,
            ));
        }
    }
    Ok(())
}

pub fn validate_tunnel_start_request(request: &TunnelStartRequest) -> Result<(), AppError> {
    if request.local_port == 0 || request.remote_port == 0 {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Tunnel ports must be between 1 and 65535",
            false,
        ));
    }
    validate_endpoint_address(&request.remote_host)
}

/// Validates connection profile fields (FR-001, FR-005, libssh2 FFI boundary).
pub fn validate_profile_input(input: &ConnectionProfileInput) -> Result<u16, AppError> {
    if !(1..=65535).contains(&input.port) {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Connection port must be between 1 and 65535",
            false,
        ));
    }
    let username = input.username.trim();
    if username.is_empty() || input.username.len() > MAX_SSH_USERNAME_BYTES {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "SSH username must be between 1 and 256 bytes",
            false,
        ));
    }
    if input
        .username
        .bytes()
        .any(|b| b == 0 || b.is_ascii_control())
    {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "SSH username must not contain control or NUL bytes",
            false,
        ));
    }
    if (input.protocol == Protocol::Rdp
        && (input.auth_method != AuthMethod::External
            || input.credential_ref_id.is_some()
            || input.private_key_grant_id.is_some()))
        || (input.protocol == Protocol::Ssh && input.auth_method == AuthMethod::External)
    {
        return Err(AppError::new(AppErrorCode::InvalidInput,
            "RDP requires external authentication without credentials; SSH requires an SSH auth method", false));
    }
    if input.auth_method == AuthMethod::PrivateKey && input.private_key_grant_id.is_none() {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Private key authentication requires a user-selected key file grant",
            false,
        ));
    }
    Ok(input.port as u16)
}

/// Enforces Rust-boundary limits before libssh2 userauth_password FFI (SEC-T01, ADR-G1).
pub fn validate_ssh_credentials(username: &str, secret: &[u8]) -> Result<(), AppError> {
    if username.trim().is_empty() || username.len() > MAX_SSH_USERNAME_BYTES {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "SSH username is empty or exceeds maximum safe FFI byte length (256)",
            false,
        ));
    }
    if username.bytes().any(|b| b == 0 || b.is_ascii_control()) {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "SSH username contains disallowed control or NUL bytes",
            false,
        ));
    }
    if secret.is_empty() || secret.len() > MAX_SSH_PASSWORD_BYTES {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Secret value is empty or exceeds maximum safe FFI byte length (1024)",
            false,
        ));
    }
    if secret.contains(&0) {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Secret value contains disallowed NUL byte",
            false,
        ));
    }
    Ok(())
}

/// Validates POSIX remote SFTP paths without shell interpolation (FR-009, FR-011, SEC-T04).
pub fn validate_remote_path(path: &str) -> Result<String, AppError> {
    if path.is_empty() || path.len() > MAX_REMOTE_PATH_BYTES {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Remote path must be between 1 and 4096 bytes",
            false,
        ));
    }
    if path.bytes().any(|b| b == 0) {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Remote path cannot contain NUL bytes",
            false,
        ));
    }
    if !path.starts_with('/') {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Remote path must be an explicit absolute POSIX path starting with '/'",
            false,
        ));
    }
    // Reject '..' path traversal components in mutation/transfer targets.
    for segment in path.split('/') {
        if segment == ".." {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Remote path must not contain '..' traversal segments",
                false,
            ));
        }
    }
    Ok(path.to_string())
}

/// Sanitizes remote filenames for safe UI display without altering protocol byte identity (SEC-T04).
pub fn sanitize_display_filename(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c == '\n' || c == '\r' || c.is_control() {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}

/// Validates external URLs against strict allowlist (`https://` only) (FR-026, SEC-T01, TC-019).
pub fn validate_external_url(url: &str) -> Result<&str, AppError> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") {
        return Err(AppError::new(
            AppErrorCode::PermissionDenied,
            "Only https:// URLs are permitted by the external link security policy",
            false,
        ));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "External URL contains control characters or whitespace",
            false,
        ));
    }
    Ok(trimmed)
}

/// Strips dangerous OSC 52 clipboard read/write escape sequences from terminal output (SEC-T09, TC-019).
pub fn sanitize_terminal_output(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        // Detect ESC ] 52 ; ... (BEL or ESC \)
        if i + 4 < bytes.len()
            && bytes[i] == 0x1b
            && bytes[i + 1] == b']'
            && bytes[i + 2] == b'5'
            && bytes[i + 3] == b'2'
            && bytes[i + 4] == b';'
        {
            i += 5;
            while i < bytes.len() {
                if bytes[i] == 0x07 {
                    i += 1;
                    break;
                }
                if i + 1 < bytes.len() && bytes[i] == 0x1b && bytes[i + 1] == b'\\' {
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}
