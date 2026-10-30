use crate::adapters::EventSink;
use crate::domain::{
    AppError, AppErrorCode, ConfirmationChallenge, ConfirmationPreparationRequest,
    ConnectSessionResponse, ConnectionProfileInput, ConnectionProfileSummary, CredentialKind,
    CredentialReference, EnqueueTransferResponse, Host, HostGroup, HostGroupInput, HostInput,
    HostListRequest, Id, LayoutSnapshot, LayoutSnapshotInput, LocalFileGrant, LocalFilePurpose,
    NotificationEvent, RemoteFile, SessionStatusChangedEvent, SessionSummary, SftpMutationRequest,
    SftpTransferRequest, SshOutputEvent, Success, Tag, TagInput, TransferProgressEvent,
    TransferStatusChangedEvent, TransferSummary, TrustChallengeEvent, TrustDecisionRequest,
    TunnelStartRequest, TunnelStopRequest, TunnelSummary, Workspace, WorkspaceInput,
};
use crate::services::AppService;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Runtime, State};

pub struct TauriEventSink<R: Runtime> {
    pub app: AppHandle<R>,
}

impl<R: Runtime> EventSink for TauriEventSink<R> {
    fn emit_session_status(&self, event: SessionStatusChangedEvent) {
        let _ = self.app.emit("session:statusChanged", event);
    }

    fn emit_trust_challenge(&self, event: TrustChallengeEvent) {
        let _ = self.app.emit("ssh:hostTrustRequired", event);
    }

    fn emit_ssh_output(&self, event: SshOutputEvent) {
        let _ = self.app.emit("ssh:output", event);
    }

    fn emit_transfer_progress(&self, event: TransferProgressEvent) {
        let _ = self.app.emit("transfer:progress", event);
    }

    fn emit_transfer_status(&self, event: TransferStatusChangedEvent) {
        let _ = self.app.emit("transfer:statusChanged", event);
    }

    fn emit_notification(&self, event: NotificationEvent) {
        let _ = self.app.emit("notification", event);
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDeleteReq {
    pub workspace_id: Id,
    pub confirmation_token: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupListReq {
    pub workspace_id: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupDeleteReq {
    pub group_id: Id,
    pub confirmation_token: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDeleteReq {
    pub host_id: Id,
    pub confirmation_token: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDeleteReq {
    pub profile_id: Id,
    pub confirmation_token: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagDeleteReq {
    pub tag_id: Id,
    pub confirmation_token: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTagsSetReq {
    pub host_id: Id,
    pub tag_ids: Vec<Id>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialsStoreReq {
    pub kind: CredentialKind,
    pub label: String,
    pub value: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialsRemoveReq {
    pub credential_ref_id: Id,
    pub confirmation_token: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialsUnlinkReq {
    pub credential_ref_id: Id,
    pub connection_profile_ids: Vec<Id>,
    pub confirmation_token: Id,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialsUnlinkRes {
    pub unlinked_profile_ids: Vec<Id>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalFilesPickReq {
    pub purpose: LocalFilePurpose,
    pub multiple: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFilterReq {
    pub workspace_id: Option<Id>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConnectReq {
    pub profile_id: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshWriteReq {
    pub session_id: Id,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshWriteRes {
    pub accepted_bytes: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshResizeReq {
    pub session_id: Id,
    pub columns: u32,
    pub rows: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshDisconnectReq {
    pub session_id: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpListReq {
    pub session_id: Id,
    pub path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpCancelReq {
    pub job_id: Id,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferListReq {
    pub profile_id: Option<Id>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpMutateRes {
    pub operation_id: Id,
}

#[tauri::command]
pub fn workspace_list(service: State<'_, Arc<AppService>>) -> Result<Vec<Workspace>, AppError> {
    service.workspace_list()
}

#[tauri::command]
pub fn workspace_upsert(
    service: State<'_, Arc<AppService>>,
    request: WorkspaceInput,
) -> Result<Workspace, AppError> {
    service.workspace_upsert(request)
}

#[tauri::command]
pub fn workspace_delete(
    service: State<'_, Arc<AppService>>,
    request: WorkspaceDeleteReq,
) -> Result<Success, AppError> {
    service.workspace_delete(request.workspace_id, request.confirmation_token)
}

#[tauri::command]
pub fn group_list(
    service: State<'_, Arc<AppService>>,
    request: GroupListReq,
) -> Result<Vec<HostGroup>, AppError> {
    service.group_list(request.workspace_id)
}

#[tauri::command]
pub fn group_upsert(
    service: State<'_, Arc<AppService>>,
    request: HostGroupInput,
) -> Result<HostGroup, AppError> {
    service.group_upsert(request)
}

#[tauri::command]
pub fn group_delete(
    service: State<'_, Arc<AppService>>,
    request: GroupDeleteReq,
) -> Result<Success, AppError> {
    service.group_delete(request.group_id, request.confirmation_token)
}

#[tauri::command]
pub fn host_list(
    service: State<'_, Arc<AppService>>,
    request: HostListRequest,
) -> Result<Vec<Host>, AppError> {
    service.host_list(request.workspace_id, request.query)
}

#[tauri::command]
pub fn host_upsert(
    service: State<'_, Arc<AppService>>,
    request: HostInput,
) -> Result<Host, AppError> {
    service.host_upsert(request)
}

#[tauri::command]
pub fn host_delete(
    service: State<'_, Arc<AppService>>,
    request: HostDeleteReq,
) -> Result<Success, AppError> {
    service.host_delete(request.host_id, request.confirmation_token)
}

#[tauri::command]
pub fn profile_upsert(
    service: State<'_, Arc<AppService>>,
    request: ConnectionProfileInput,
) -> Result<ConnectionProfileSummary, AppError> {
    service.profile_upsert(request)
}

#[tauri::command]
pub fn profile_delete(
    service: State<'_, Arc<AppService>>,
    request: ProfileDeleteReq,
) -> Result<Success, AppError> {
    service.profile_delete(request.profile_id, request.confirmation_token)
}

#[tauri::command]
pub fn tag_upsert(service: State<'_, Arc<AppService>>, request: TagInput) -> Result<Tag, AppError> {
    service.tag_upsert(request)
}

#[tauri::command]
pub fn tag_delete(
    service: State<'_, Arc<AppService>>,
    request: TagDeleteReq,
) -> Result<Success, AppError> {
    service.tag_delete(request.tag_id, request.confirmation_token)
}

#[tauri::command]
pub fn host_tags_set(
    service: State<'_, Arc<AppService>>,
    request: HostTagsSetReq,
) -> Result<Success, AppError> {
    service.host_tags_set(request.host_id, request.tag_ids)
}

#[tauri::command]
pub fn credentials_list(
    service: State<'_, Arc<AppService>>,
) -> Result<Vec<CredentialReference>, AppError> {
    service.credentials_list()
}

#[tauri::command]
pub fn credentials_store(
    service: State<'_, Arc<AppService>>,
    request: CredentialsStoreReq,
) -> Result<CredentialReference, AppError> {
    service.credentials_store(request.kind, request.label, request.value)
}

#[tauri::command]
pub fn credentials_remove(
    service: State<'_, Arc<AppService>>,
    request: CredentialsRemoveReq,
) -> Result<Success, AppError> {
    service.credentials_remove(request.credential_ref_id, request.confirmation_token)
}

#[tauri::command]
pub fn credentials_unlink(
    service: State<'_, Arc<AppService>>,
    request: CredentialsUnlinkReq,
) -> Result<CredentialsUnlinkRes, AppError> {
    let unlinked_profile_ids = service.credentials_unlink(
        request.credential_ref_id,
        request.connection_profile_ids,
        request.confirmation_token,
    )?;
    Ok(CredentialsUnlinkRes {
        unlinked_profile_ids,
    })
}

#[tauri::command]
pub fn confirmation_prepare(
    service: State<'_, Arc<AppService>>,
    request: ConfirmationPreparationRequest,
) -> Result<ConfirmationChallenge, AppError> {
    service.confirmation_prepare(request)
}

#[tauri::command]
pub fn local_files_pick(
    service: State<'_, Arc<AppService>>,
    request: LocalFilesPickReq,
) -> Result<Vec<LocalFileGrant>, AppError> {
    let script = match request.purpose {
        LocalFilePurpose::DownloadDirectory => {
            "POSIX path of (choose folder with prompt \"Select download destination directory\")"
        }
        LocalFilePurpose::UploadFile => {
            "POSIX path of (choose file with prompt \"Select local file to upload\")"
        }
        LocalFilePurpose::SshPrivateKey => {
            "POSIX path of (choose file with prompt \"Select SSH private key file\" with showing package contents)"
        }
    };

    let output = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .output()
        .map_err(|_| {
            AppError::new(
                AppErrorCode::LocalPermissionDenied,
                "Could not launch macOS file picker dialog",
                false,
            )
        })?;

    if !output.status.success() {
        return Ok(Vec::new());
    }

    let selected = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if selected.is_empty() {
        return Ok(Vec::new());
    }

    let grant = service.register_local_file_grant(request.purpose, PathBuf::from(selected))?;
    Ok(vec![grant])
}

#[tauri::command]
pub fn layout_list(
    service: State<'_, Arc<AppService>>,
    request: WorkspaceFilterReq,
) -> Result<Vec<LayoutSnapshot>, AppError> {
    service.layout_list(request.workspace_id)
}

#[tauri::command]
pub fn layout_save(
    service: State<'_, Arc<AppService>>,
    request: LayoutSnapshotInput,
) -> Result<LayoutSnapshot, AppError> {
    service.layout_save(request)
}

#[tauri::command]
pub fn session_list(
    service: State<'_, Arc<AppService>>,
    request: WorkspaceFilterReq,
) -> Result<Vec<SessionSummary>, AppError> {
    service.session_list(request.workspace_id)
}

#[tauri::command]
pub fn ssh_connect(
    service: State<'_, Arc<AppService>>,
    request: SshConnectReq,
) -> Result<ConnectSessionResponse, AppError> {
    service.ssh_connect(request.profile_id)
}

#[tauri::command]
pub fn ssh_trust_decision(
    service: State<'_, Arc<AppService>>,
    request: TrustDecisionRequest,
) -> Result<Success, AppError> {
    service.ssh_trust_decision(request)
}

#[tauri::command]
pub fn ssh_write(
    service: State<'_, Arc<AppService>>,
    request: SshWriteReq,
) -> Result<SshWriteRes, AppError> {
    let accepted_bytes = service.ssh_write(request.session_id, request.bytes)?;
    Ok(SshWriteRes { accepted_bytes })
}

#[tauri::command]
pub fn ssh_resize(
    service: State<'_, Arc<AppService>>,
    request: SshResizeReq,
) -> Result<Success, AppError> {
    service.ssh_resize(request.session_id, request.columns, request.rows)
}

#[tauri::command]
pub async fn ssh_disconnect(
    service: State<'_, Arc<AppService>>,
    request: SshDisconnectReq,
) -> Result<Success, AppError> {
    let service = Arc::clone(&service);
    tauri::async_runtime::spawn_blocking(move || service.ssh_disconnect(request.session_id))
        .await
        .map_err(|_| {
            AppError::new(
                AppErrorCode::UnexpectedInternal,
                "Disconnect worker failed",
                false,
            )
        })?
}

#[tauri::command]
pub async fn ssh_tunnel_start(
    service: State<'_, Arc<AppService>>,
    request: TunnelStartRequest,
) -> Result<TunnelSummary, AppError> {
    let service = Arc::clone(&service);
    tauri::async_runtime::spawn_blocking(move || service.ssh_tunnel_start(request))
        .await
        .map_err(|_| {
            AppError::new(
                AppErrorCode::UnexpectedInternal,
                "Tunnel start worker failed",
                false,
            )
        })?
}

#[tauri::command]
pub async fn ssh_tunnel_stop(
    service: State<'_, Arc<AppService>>,
    request: TunnelStopRequest,
) -> Result<Success, AppError> {
    let service = Arc::clone(&service);
    tauri::async_runtime::spawn_blocking(move || service.ssh_tunnel_stop(request))
        .await
        .map_err(|_| {
            AppError::new(
                AppErrorCode::UnexpectedInternal,
                "Tunnel stop worker failed",
                false,
            )
        })?
}

#[tauri::command]
pub fn sftp_list(
    service: State<'_, Arc<AppService>>,
    request: SftpListReq,
) -> Result<Vec<RemoteFile>, AppError> {
    service.sftp_list(request.session_id, request.path)
}

#[tauri::command]
pub fn sftp_enqueue_transfer(
    service: State<'_, Arc<AppService>>,
    request: SftpTransferRequest,
) -> Result<EnqueueTransferResponse, AppError> {
    service.sftp_enqueue_transfer(request)
}

#[tauri::command]
pub fn sftp_cancel_transfer(
    service: State<'_, Arc<AppService>>,
    request: SftpCancelReq,
) -> Result<Success, AppError> {
    service.sftp_cancel_transfer(request.job_id)
}

#[tauri::command]
pub fn transfer_list(
    service: State<'_, Arc<AppService>>,
    request: TransferListReq,
) -> Result<Vec<TransferSummary>, AppError> {
    service.transfer_list(request.profile_id)
}

#[tauri::command]
pub fn sftp_mutate(
    service: State<'_, Arc<AppService>>,
    request: SftpMutationRequest,
) -> Result<SftpMutateRes, AppError> {
    let operation_id = service.sftp_mutate(request)?;
    Ok(SftpMutateRes { operation_id })
}

#[tauri::command]
pub async fn rdp_client_status(
    state: State<'_, Arc<AppService>>,
) -> Result<crate::domain::RdpClientStatus, AppError> {
    let service = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || service.rdp_client_status())
        .await
        .map_err(|_| {
            AppError::new(
                AppErrorCode::UnexpectedInternal,
                "RDP client detection failed",
                true,
            )
        })
}

#[tauri::command]
pub async fn rdp_launch_external(
    state: State<'_, Arc<AppService>>,
    request: SshConnectReq,
) -> Result<crate::domain::RdpLaunchResponse, AppError> {
    let service = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || service.rdp_launch_external(request.profile_id))
        .await
        .map_err(|_| AppError::new(AppErrorCode::RdpLaunchFailed, "RDP launch failed", true))?
}
