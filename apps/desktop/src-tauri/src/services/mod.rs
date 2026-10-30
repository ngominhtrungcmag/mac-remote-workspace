use crate::adapters::keychain::SecretStore;
use crate::adapters::rdp::{MacOsRdpLauncher, RdpLauncher};
use crate::adapters::sftp::{list_remote_directory, mutate_remote_path, TransferManager};
use crate::adapters::ssh::SessionRegistry;
use crate::adapters::EventSink;
use crate::domain::{validate_endpoint_address, Protocol, RdpClientStatus, RdpLaunchResponse};
use crate::domain::{
    validate_remote_path, AppError, AppErrorCode, AuthMethod, ConfirmationChallenge,
    ConfirmationPreparationRequest, ConflictPolicy, ConnectSessionResponse, ConnectionProfileInput,
    ConnectionProfileSummary, CredentialKind, CredentialReference, EnqueueTransferResponse,
    Environment, Host, HostGroup, HostGroupInput, HostInput, Id, LayoutSnapshot,
    LayoutSnapshotInput, LocalFileGrant, LocalFilePurpose, OverwriteTransferTarget, RemoteFile,
    SessionSummary, SftpMutationAction, SftpMutationRequest, SftpTransferRequest, Success, Tag,
    TagInput, TransferSummary, TrustDecisionRequest, TunnelStartRequest, TunnelStopRequest,
    TunnelSummary, Workspace, WorkspaceInput,
};
use crate::repository::SqliteRepository;
use crate::security::{ConfirmationTokenStore, LocalFileGrantStore};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

pub struct AppService {
    pub rdp_launcher: Arc<dyn RdpLauncher>,
    pub repo: SqliteRepository,
    pub secret_store: Arc<dyn SecretStore>,
    pub confirmations: ConfirmationTokenStore,
    pub file_grants: LocalFileGrantStore,
    pub sessions: Arc<SessionRegistry>,
    pub transfers: Arc<TransferManager>,
    pub sink: Arc<dyn EventSink>,
}

impl AppService {
    pub fn new(
        repo: SqliteRepository,
        secret_store: Arc<dyn SecretStore>,
        sink: Arc<dyn EventSink>,
    ) -> Self {
        Self {
            rdp_launcher: Arc::new(MacOsRdpLauncher),
            repo,
            secret_store,
            confirmations: ConfirmationTokenStore::new(),
            file_grants: LocalFileGrantStore::new(),
            sessions: Arc::new(SessionRegistry::new()),
            transfers: Arc::new(TransferManager::new()),
            sink,
        }
    }

    pub fn workspace_list(&self) -> Result<Vec<Workspace>, AppError> {
        self.repo.list_workspaces()
    }

    pub fn workspace_upsert(&self, input: WorkspaceInput) -> Result<Workspace, AppError> {
        self.repo.upsert_workspace(input)
    }

    pub fn workspace_delete(
        &self,
        workspace_id: Id,
        confirmation_token: Id,
    ) -> Result<Success, AppError> {
        self.confirmations.consume(
            &confirmation_token,
            &ConfirmationPreparationRequest::WorkspaceDelete {
                workspace_id: workspace_id.clone(),
            },
        )?;
        self.repo.delete_workspace(&workspace_id)?;
        Ok(Success::default())
    }

    pub fn group_list(&self, workspace_id: Id) -> Result<Vec<HostGroup>, AppError> {
        self.repo.list_groups(&workspace_id)
    }

    pub fn group_upsert(&self, input: HostGroupInput) -> Result<HostGroup, AppError> {
        self.repo.upsert_group(input)
    }

    pub fn group_delete(&self, group_id: Id, confirmation_token: Id) -> Result<Success, AppError> {
        self.confirmations.consume(
            &confirmation_token,
            &ConfirmationPreparationRequest::GroupDelete {
                group_id: group_id.clone(),
            },
        )?;
        self.repo.delete_group(&group_id)?;
        Ok(Success::default())
    }

    pub fn host_list(
        &self,
        workspace_id: Option<Id>,
        query: Option<String>,
    ) -> Result<Vec<Host>, AppError> {
        self.repo
            .list_hosts(workspace_id.as_deref(), query.as_deref())
    }

    pub fn host_upsert(&self, input: HostInput) -> Result<Host, AppError> {
        self.repo.upsert_host(input)
    }

    pub fn host_delete(&self, host_id: Id, confirmation_token: Id) -> Result<Success, AppError> {
        self.confirmations.consume(
            &confirmation_token,
            &ConfirmationPreparationRequest::HostDelete {
                host_id: host_id.clone(),
            },
        )?;
        self.repo.delete_host(&host_id)?;
        Ok(Success::default())
    }

    pub fn profile_upsert(
        &self,
        input: ConnectionProfileInput,
    ) -> Result<ConnectionProfileSummary, AppError> {
        let resolved_key_path = if input.auth_method == AuthMethod::PrivateKey {
            let grant_id = input.private_key_grant_id.as_deref().ok_or_else(|| {
                AppError::new(
                    AppErrorCode::InvalidInput,
                    "Private key authentication requires privateKeyGrantId",
                    false,
                )
            })?;
            let grant = self
                .file_grants
                .resolve(grant_id, LocalFilePurpose::SshPrivateKey)?;
            Some(grant.path.to_string_lossy().to_string())
        } else {
            None
        };
        self.repo.upsert_profile(input, resolved_key_path)
    }

    pub fn profile_delete(
        &self,
        profile_id: Id,
        confirmation_token: Id,
    ) -> Result<Success, AppError> {
        self.confirmations.consume(
            &confirmation_token,
            &ConfirmationPreparationRequest::ProfileDelete {
                profile_id: profile_id.clone(),
            },
        )?;
        self.repo.delete_profile(&profile_id)?;
        Ok(Success::default())
    }

    pub fn tag_upsert(&self, input: TagInput) -> Result<Tag, AppError> {
        self.repo.upsert_tag(input)
    }

    pub fn tag_delete(&self, tag_id: Id, confirmation_token: Id) -> Result<Success, AppError> {
        self.confirmations.consume(
            &confirmation_token,
            &ConfirmationPreparationRequest::TagDelete {
                tag_id: tag_id.clone(),
            },
        )?;
        self.repo.delete_tag(&tag_id)?;
        Ok(Success::default())
    }

    pub fn host_tags_set(&self, host_id: Id, tag_ids: Vec<Id>) -> Result<Success, AppError> {
        self.repo.set_host_tags(&host_id, &tag_ids)?;
        Ok(Success::default())
    }

    pub fn credentials_list(&self) -> Result<Vec<CredentialReference>, AppError> {
        self.repo.list_credentials()
    }

    pub fn credentials_store(
        &self,
        kind: CredentialKind,
        label: String,
        value: String,
    ) -> Result<CredentialReference, AppError> {
        let cred_id = Uuid::new_v4().to_string();
        let keychain_item_id = format!("mrw.cred.{}", Uuid::new_v4());
        self.secret_store
            .store_secret(&keychain_item_id, value.as_bytes())?;
        match self
            .repo
            .insert_credential_ref(&cred_id, &label, kind, &keychain_item_id)
        {
            Ok(reference) => Ok(reference),
            Err(err) => {
                let _ = self.secret_store.delete_secret(&keychain_item_id);
                Err(err)
            }
        }
    }

    pub fn credentials_unlink(
        &self,
        credential_ref_id: Id,
        connection_profile_ids: Vec<Id>,
        confirmation_token: Id,
    ) -> Result<Vec<Id>, AppError> {
        self.confirmations.consume(
            &confirmation_token,
            &ConfirmationPreparationRequest::CredentialsUnlink {
                credential_ref_id: credential_ref_id.clone(),
                connection_profile_ids: connection_profile_ids.clone(),
            },
        )?;
        self.repo
            .unlink_credential_profiles(&credential_ref_id, &connection_profile_ids)
    }

    pub fn credentials_remove(
        &self,
        credential_ref_id: Id,
        confirmation_token: Id,
    ) -> Result<Success, AppError> {
        self.confirmations.consume(
            &confirmation_token,
            &ConfirmationPreparationRequest::CredentialsRemove {
                credential_ref_id: credential_ref_id.clone(),
            },
        )?;
        let keychain_item_id = self.repo.delete_credential_ref(&credential_ref_id)?;
        self.secret_store.delete_secret(&keychain_item_id)?;
        Ok(Success::default())
    }

    pub fn confirmation_prepare(
        &self,
        request: ConfirmationPreparationRequest,
    ) -> Result<ConfirmationChallenge, AppError> {
        let summary = match &request {
            ConfirmationPreparationRequest::WorkspaceDelete { workspace_id } => {
                format!(
                    "Delete workspace {workspace_id} and all its groups, hosts, and saved layouts (shared Keychain credentials will be preserved)."
                )
            }
            ConfirmationPreparationRequest::GroupDelete { group_id } => {
                format!(
                    "Delete host group {group_id}. Hosts in this group will be detached, not deleted."
                )
            }
            ConfirmationPreparationRequest::HostDelete { host_id } => {
                let host = self.repo.get_host(host_id)?;
                let env_badge = if host.environment == Environment::Production {
                    "[PRODUCTION WARNING] "
                } else {
                    ""
                };
                format!(
                    "{env_badge}Delete host '{}' ({})? Shared Keychain credentials will remain intact.",
                    host.display_name, host.address
                )
            }
            ConfirmationPreparationRequest::ProfileDelete { profile_id } => {
                let details = self.repo.get_profile_details(profile_id)?;
                format!(
                    "Delete SSH profile {}@{}:{} on host '{}'?",
                    details.username, details.address, details.port, details.host_display_name
                )
            }
            ConfirmationPreparationRequest::TagDelete { tag_id } => {
                format!("Delete tag {tag_id} and remove it from all hosts?")
            }
            ConfirmationPreparationRequest::CredentialsUnlink {
                credential_ref_id,
                connection_profile_ids,
            } => {
                format!(
                    "Unlink credential {credential_ref_id} from {} connection profile(s)?",
                    connection_profile_ids.len()
                )
            }
            ConfirmationPreparationRequest::CredentialsRemove { credential_ref_id } => {
                let refs = self
                    .repo
                    .get_credential_referencing_profiles(credential_ref_id)?;
                if !refs.is_empty() {
                    return Err(AppError::new(
                        AppErrorCode::Conflict,
                        format!(
                            "Credential is still used by {} profile(s); unlink all consumers before deleting",
                            refs.len()
                        ),
                        false,
                    ));
                }
                format!(
                    "Permanently delete orphan credential {credential_ref_id} from SQLite and macOS Keychain?"
                )
            }
            ConfirmationPreparationRequest::SftpRename {
                session_id,
                path,
                target_path,
            } => {
                let clean_src = validate_remote_path(path)?;
                let clean_dst = validate_remote_path(target_path)?;
                let (profile_id, _) = self
                    .sessions
                    .get_session_profile_and_fingerprint(session_id)?;
                let details = self.repo.get_profile_details(&profile_id)?;
                let prod_prefix = if details.environment == Environment::Production {
                    "[PRODUCTION] "
                } else {
                    ""
                };
                format!(
                    "{prod_prefix}Rename remote path '{}' to '{}' on {}:{}?",
                    clean_src, clean_dst, details.address, details.port
                )
            }
            ConfirmationPreparationRequest::SftpDelete { session_id, path } => {
                let clean = validate_remote_path(path)?;
                let (profile_id, _) = self
                    .sessions
                    .get_session_profile_and_fingerprint(session_id)?;
                let details = self.repo.get_profile_details(&profile_id)?;
                let prod_prefix = if details.environment == Environment::Production {
                    "[PRODUCTION ELEVATED WARNING] "
                } else {
                    ""
                };
                format!(
                    "{prod_prefix}Permanently delete '{}' on {}:{} ({})?",
                    clean, details.address, details.port, details.host_display_name
                )
            }
            ConfirmationPreparationRequest::SftpOverwrite { transfer } => {
                let clean = validate_remote_path(&transfer.remote_path)?;
                let details = self.repo.get_profile_details(&transfer.profile_id)?;
                let prod_prefix = if details.environment == Environment::Production {
                    "[PRODUCTION ELEVATED WARNING] "
                } else {
                    ""
                };
                format!(
                    "{prod_prefix}Confirm overwrite for {:?} involving '{}' on {}:{} ({})?",
                    transfer.direction,
                    clean,
                    details.address,
                    details.port,
                    details.host_display_name
                )
            }
        };

        Ok(self.confirmations.prepare(request, summary))
    }

    pub fn register_local_file_grant(
        &self,
        purpose: LocalFilePurpose,
        path: PathBuf,
    ) -> Result<LocalFileGrant, AppError> {
        self.file_grants.register_path(purpose, path)
    }

    pub fn layout_list(&self, workspace_id: Option<Id>) -> Result<Vec<LayoutSnapshot>, AppError> {
        self.repo.list_layouts(workspace_id.as_deref())
    }

    pub fn layout_save(&self, input: LayoutSnapshotInput) -> Result<LayoutSnapshot, AppError> {
        self.repo.save_layout(input)
    }

    pub fn session_list(&self, workspace_id: Option<Id>) -> Result<Vec<SessionSummary>, AppError> {
        self.repo.list_sessions(workspace_id.as_deref())
    }

    pub fn rdp_client_status(&self) -> RdpClientStatus {
        RdpClientStatus {
            available: self.rdp_launcher.available(),
            client_name: "Windows App".into(),
        }
    }

    pub fn rdp_launch_external(&self, profile_id: Id) -> Result<RdpLaunchResponse, AppError> {
        let profile = self.repo.get_profile_details(&profile_id)?;
        if profile.protocol != Protocol::Rdp || profile.auth_method != AuthMethod::External {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Select an RDP profile",
                false,
            ));
        }
        validate_endpoint_address(&profile.address)?;
        if !self.rdp_launcher.available() {
            return Err(AppError::new(AppErrorCode::RdpClientMissing, "Install Windows App in Applications, or copy the endpoint and open your RDP client manually.", true));
        }
        let endpoint = if profile.address.contains(':') {
            format!("[{}]:{}", profile.address, profile.port)
        } else {
            format!("{}:{}", profile.address, profile.port)
        };
        self.rdp_launcher.launch(&endpoint)?;
        Ok(RdpLaunchResponse {
            operation_id: Uuid::new_v4().to_string(),
            status: "launched".into(),
        })
    }

    pub fn ssh_connect(&self, profile_id: Id) -> Result<ConnectSessionResponse, AppError> {
        self.sessions.connect(
            self.repo.clone(),
            Arc::clone(&self.secret_store),
            Arc::clone(&self.sink),
            &profile_id,
        )
    }

    pub fn ssh_trust_decision(&self, request: TrustDecisionRequest) -> Result<Success, AppError> {
        self.sessions.resolve_trust_decision(&self.repo, request)?;
        Ok(Success::default())
    }

    pub fn ssh_write(&self, session_id: Id, bytes: Vec<u8>) -> Result<usize, AppError> {
        self.sessions.write(&session_id, bytes)
    }

    pub fn ssh_resize(&self, session_id: Id, columns: u32, rows: u32) -> Result<Success, AppError> {
        self.sessions.resize(&session_id, columns, rows)?;
        Ok(Success::default())
    }

    pub fn ssh_disconnect(&self, session_id: Id) -> Result<Success, AppError> {
        self.sessions.disconnect(&self.repo, &session_id)?;
        Ok(Success::default())
    }

    pub fn ssh_tunnel_start(&self, request: TunnelStartRequest) -> Result<TunnelSummary, AppError> {
        self.sessions
            .start_tunnel(&self.repo, self.secret_store.as_ref(), request)
    }

    pub fn ssh_tunnel_stop(&self, request: TunnelStopRequest) -> Result<Success, AppError> {
        self.sessions.stop_tunnel(request)?;
        Ok(Success::default())
    }

    pub fn sftp_list(&self, session_id: Id, path: String) -> Result<Vec<RemoteFile>, AppError> {
        list_remote_directory(
            &self.repo,
            self.secret_store.as_ref(),
            &self.sessions,
            &session_id,
            &path,
        )
    }

    pub fn sftp_mutate(&self, request: SftpMutationRequest) -> Result<Id, AppError> {
        match &request.mutation {
            SftpMutationAction::Mkdir { .. } => {}
            SftpMutationAction::Rename {
                path,
                target_path,
                confirmation_token,
            } => {
                self.confirmations.consume(
                    confirmation_token,
                    &ConfirmationPreparationRequest::SftpRename {
                        session_id: request.session_id.clone(),
                        path: path.clone(),
                        target_path: target_path.clone(),
                    },
                )?;
            }
            SftpMutationAction::Delete {
                path,
                confirmation_token,
            } => {
                self.confirmations.consume(
                    confirmation_token,
                    &ConfirmationPreparationRequest::SftpDelete {
                        session_id: request.session_id.clone(),
                        path: path.clone(),
                    },
                )?;
            }
        }

        mutate_remote_path(
            &self.repo,
            self.secret_store.as_ref(),
            &self.sessions,
            &request.session_id,
            &request.mutation,
        )
    }

    pub fn sftp_enqueue_transfer(
        &self,
        request: SftpTransferRequest,
    ) -> Result<EnqueueTransferResponse, AppError> {
        if request.conflict_policy == ConflictPolicy::Overwrite {
            let token = request.confirmation_token.as_deref().ok_or_else(|| {
                AppError::new(
                    AppErrorCode::PermissionDenied,
                    "Overwrite transfer requires an explicit confirmationToken",
                    false,
                )
            })?;
            self.confirmations.consume(
                token,
                &ConfirmationPreparationRequest::SftpOverwrite {
                    transfer: OverwriteTransferTarget {
                        profile_id: request.profile_id.clone(),
                        direction: request.direction,
                        local_grant_id: request.local_grant_id.clone(),
                        remote_path: request.remote_path.clone(),
                        conflict_policy: ConflictPolicy::Overwrite,
                    },
                },
            )?;
        }

        let expected_purpose = match request.direction {
            crate::domain::TransferDirection::Upload => LocalFilePurpose::UploadFile,
            crate::domain::TransferDirection::Download => LocalFilePurpose::DownloadDirectory,
        };
        let grant = self
            .file_grants
            .resolve(&request.local_grant_id, expected_purpose)?;

        self.transfers.enqueue(
            self.repo.clone(),
            Arc::clone(&self.secret_store),
            Arc::clone(&self.sessions),
            Arc::clone(&self.sink),
            request,
            grant,
        )
    }

    pub fn sftp_cancel_transfer(&self, job_id: Id) -> Result<Success, AppError> {
        self.transfers.cancel(&self.repo, &job_id)?;
        Ok(Success::default())
    }

    pub fn transfer_list(&self, profile_id: Option<Id>) -> Result<Vec<TransferSummary>, AppError> {
        self.repo.list_transfers(profile_id.as_deref())
    }

    /// Graceful teardown of all active transfers and SSH sessions on app exit (FR-028, TC-016).
    pub fn shutdown(&self) {
        self.transfers.cancel_all(&self.repo);
        self.sessions.shutdown_all(&self.repo);
    }
}
