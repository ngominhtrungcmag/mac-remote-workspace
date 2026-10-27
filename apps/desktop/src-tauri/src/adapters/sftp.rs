use crate::adapters::keychain::SecretStore;
use crate::adapters::ssh::{
    authenticate_session, extract_host_key, resolve_endpoint, SessionRegistry,
};
use crate::adapters::EventSink;
use crate::domain::{
    sanitize_display_filename, validate_remote_path, AppError, AppErrorCode, ConflictPolicy,
    EnqueueTransferResponse, Id, LocalFilePurpose, RemoteFile, RemoteFileKind, SftpMutationAction,
    SftpTransferRequest, TransferDirection, TransferProgressEvent, TransferStatus,
    TransferStatusChangedEvent,
};
use crate::repository::{ResolvedProfileDetails, SqliteRepository};
use crate::security::ResolvedFileGrant;
use ssh2::{OpenFlags, OpenType, RenameFlags, Session, Sftp};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const MAX_CONCURRENT_TRANSFERS: usize = 2;
const CHUNK_SIZE: usize = 64 * 1024;
const NATIVE_IO_TIMEOUT_MS: u32 = 500;

struct ActiveTransferHandle {
    pub cancelled: Arc<AtomicBool>,
    pub worker: Option<JoinHandle<()>>,
}

pub struct TransferManager {
    active: Mutex<HashMap<Id, ActiveTransferHandle>>,
}

impl Default for TransferManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferManager {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(HashMap::new()),
        }
    }

    pub fn active_count(&self) -> usize {
        let mut guard = self.active.lock().unwrap();
        guard.retain(|_, h| h.worker.as_ref().map(|w| !w.is_finished()).unwrap_or(false));
        guard.len()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue(
        self: &Arc<Self>,
        repo: SqliteRepository,
        secret_store: Arc<dyn SecretStore>,
        session_registry: Arc<SessionRegistry>,
        sink: Arc<dyn EventSink>,
        request: SftpTransferRequest,
        local_grant: ResolvedFileGrant,
    ) -> Result<EnqueueTransferResponse, AppError> {
        let clean_remote_path = validate_remote_path(&request.remote_path)?;
        let details = repo.get_ssh_profile_details(&request.profile_id)?;

        let expected_purpose = match request.direction {
            TransferDirection::Upload => LocalFilePurpose::UploadFile,
            TransferDirection::Download => LocalFilePurpose::DownloadDirectory,
        };
        if local_grant.purpose != expected_purpose {
            return Err(AppError::new(
                AppErrorCode::LocalPermissionDenied,
                "Local file grant purpose does not match transfer direction",
                false,
            ));
        }

        let initial_total = if request.direction == TransferDirection::Upload {
            let meta = fs::metadata(&local_grant.path).map_err(|_| {
                AppError::new(
                    AppErrorCode::LocalPermissionDenied,
                    "Local upload file does not exist or cannot be read",
                    false,
                )
            })?;
            if !meta.is_file() {
                return Err(AppError::new(
                    AppErrorCode::InvalidInput,
                    "Upload source must be a regular file",
                    false,
                ));
            }
            Some(meta.len())
        } else {
            None
        };

        let job_id = Uuid::new_v4().to_string();
        let operation_id = Uuid::new_v4().to_string();
        repo.create_transfer_job(
            &job_id,
            &request.profile_id,
            request.direction,
            &local_grant.path.to_string_lossy(),
            &clean_remote_path,
            request.conflict_policy,
            initial_total,
        )?;

        let cancelled = Arc::new(AtomicBool::new(false));
        let cancelled_clone = Arc::clone(&cancelled);
        let manager_clone = Arc::clone(self);
        let job_id_clone = job_id.clone();

        let worker = thread::spawn(move || {
            // Respect concurrency cap of 2 active transfers (D05, D07).
            while manager_clone.active_running_except(&job_id_clone) >= MAX_CONCURRENT_TRANSFERS {
                if cancelled_clone.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }

            run_transfer_worker(
                repo,
                secret_store,
                session_registry,
                sink,
                job_id_clone.clone(),
                details,
                request.direction,
                local_grant.path,
                clean_remote_path,
                request.conflict_policy,
                cancelled_clone,
            );
        });

        self.active.lock().unwrap().insert(
            job_id.clone(),
            ActiveTransferHandle {
                cancelled,
                worker: Some(worker),
            },
        );

        Ok(EnqueueTransferResponse {
            job_id,
            operation_id,
            status: TransferStatus::Created,
        })
    }

    fn active_running_except(&self, job_id: &str) -> usize {
        let guard = self.active.lock().unwrap();
        guard
            .iter()
            .filter(|(id, h)| {
                id.as_str() != job_id
                    && h.worker.as_ref().map(|w| !w.is_finished()).unwrap_or(false)
            })
            .count()
    }

    /// Idempotent transfer cancellation (D08, FR-010).
    pub fn cancel(&self, repo: &SqliteRepository, job_id: &str) -> Result<(), AppError> {
        let handle_opt = {
            let mut guard = self.active.lock().unwrap();
            guard.remove(job_id)
        };
        if let Some(mut handle) = handle_opt {
            handle.cancelled.store(true, Ordering::Release);
            if let Some(worker) = handle.worker.take() {
                let _ = worker.join();
            }
        } else if let Ok(job) = repo.get_transfer_job(job_id) {
            if matches!(
                job.status,
                TransferStatus::Created
                    | TransferStatus::Validating
                    | TransferStatus::Running
                    | TransferStatus::Verifying
            ) {
                let _ = repo.update_transfer_job(
                    job_id,
                    TransferStatus::Cancelled,
                    job.bytes_transferred,
                    job.bytes_total,
                    Some(AppErrorCode::Cancelled),
                );
            }
        }
        Ok(())
    }

    pub fn cancel_all(&self, repo: &SqliteRepository) {
        let handles: Vec<(Id, ActiveTransferHandle)> = {
            let mut guard = self.active.lock().unwrap();
            guard.drain().collect()
        };
        for (job_id, mut handle) in handles {
            handle.cancelled.store(true, Ordering::Release);
            if let Some(worker) = handle.worker.take() {
                let _ = worker.join();
            }
            if let Ok(job) = repo.get_transfer_job(&job_id) {
                if !matches!(
                    job.status,
                    TransferStatus::Completed | TransferStatus::Failed | TransferStatus::Cancelled
                ) {
                    let _ = repo.update_transfer_job(
                        &job_id,
                        TransferStatus::Cancelled,
                        job.bytes_transferred,
                        job.bytes_total,
                        Some(AppErrorCode::Cancelled),
                    );
                }
            }
        }
    }
}

pub fn list_remote_directory(
    repo: &SqliteRepository,
    secret_store: &dyn SecretStore,
    session_registry: &SessionRegistry,
    session_id: &str,
    remote_path: &str,
) -> Result<Vec<RemoteFile>, AppError> {
    let clean_path = validate_remote_path(remote_path)?;
    let (profile_id, session_fp) =
        session_registry.get_session_profile_and_fingerprint(session_id)?;
    let details = repo.get_ssh_profile_details(&profile_id)?;
    let (_session, sftp) = open_verified_sftp_session(repo, secret_store, &details, session_fp)?;

    // Also opportunistically reconcile any stale `.upload-*.part` files is NOT done automatically on list
    // unless requested, so listing remains strictly read-only.
    let entries = sftp.readdir(Path::new(&clean_path)).map_err(map_sftp_err)?;

    let mut files = Vec::with_capacity(entries.len());
    for (entry_path, stat) in entries {
        let Some(raw_name) = entry_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if raw_name == "." || raw_name == ".." {
            continue;
        }
        let full_path = if clean_path == "/" {
            format!("/{raw_name}")
        } else {
            format!("{}/{raw_name}", clean_path.trim_end_matches('/'))
        };

        let is_symlink = sftp
            .lstat(Path::new(&full_path))
            .map(|ls| ls.perm.map(|p| (p & 0o170000) == 0o120000).unwrap_or(false))
            .unwrap_or(false);

        let kind = if is_symlink {
            RemoteFileKind::Symlink
        } else if stat.is_dir() {
            RemoteFileKind::Directory
        } else if stat.is_file() {
            RemoteFileKind::File
        } else {
            RemoteFileKind::Other
        };

        let permissions = stat.perm.map(|p| format!("{:04o}", p & 0o7777));
        let modified_at = stat.mtime.map(|m| format!("{m}"));

        files.push(RemoteFile {
            name: sanitize_display_filename(raw_name),
            path: full_path,
            kind,
            size: stat.size,
            modified_at,
            permissions,
        });
    }

    files.sort_by(|a, b| {
        let a_dir = a.kind == RemoteFileKind::Directory;
        let b_dir = b.kind == RemoteFileKind::Directory;
        b_dir
            .cmp(&a_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(files)
}

pub fn mutate_remote_path(
    repo: &SqliteRepository,
    secret_store: &dyn SecretStore,
    session_registry: &SessionRegistry,
    session_id: &str,
    mutation: &SftpMutationAction,
) -> Result<Id, AppError> {
    let (profile_id, session_fp) =
        session_registry.get_session_profile_and_fingerprint(session_id)?;
    let details = repo.get_ssh_profile_details(&profile_id)?;
    let (_session, sftp) = open_verified_sftp_session(repo, secret_store, &details, session_fp)?;
    let operation_id = Uuid::new_v4().to_string();

    match mutation {
        SftpMutationAction::Mkdir { path } => {
            let clean = validate_remote_path(path)?;
            sftp.mkdir(Path::new(&clean), 0o755).map_err(map_sftp_err)?;
            let _ =
                repo.record_audit_event("sftp.mkdir", "remote_path", Some(&clean), "success", None);
        }
        SftpMutationAction::Rename {
            path, target_path, ..
        } => {
            let clean_src = validate_remote_path(path)?;
            let clean_dst = validate_remote_path(target_path)?;
            if sftp.lstat(Path::new(&clean_dst)).is_ok() {
                return Err(AppError::new(
                    AppErrorCode::TransferConflict,
                    "Target remote path already exists; refusing to overwrite during rename",
                    false,
                ));
            }
            sftp.rename(
                Path::new(&clean_src),
                Path::new(&clean_dst),
                Some(RenameFlags::ATOMIC),
            )
            .or_else(|_| sftp.rename(Path::new(&clean_src), Path::new(&clean_dst), None))
            .map_err(map_sftp_err)?;
            let _ = repo.record_audit_event(
                "sftp.rename",
                "remote_path",
                Some(&clean_dst),
                "success",
                None,
            );
        }
        SftpMutationAction::Delete { path, .. } => {
            let clean = validate_remote_path(path)?;
            if clean == "/" {
                return Err(AppError::new(
                    AppErrorCode::PermissionDenied,
                    "Refusing to delete root directory '/'",
                    false,
                ));
            }
            let lstat = sftp.lstat(Path::new(&clean)).map_err(map_sftp_err)?;
            let is_symlink = lstat
                .perm
                .map(|p| (p & 0o170000) == 0o120000)
                .unwrap_or(false);
            if !is_symlink && lstat.is_dir() {
                sftp.rmdir(Path::new(&clean)).map_err(map_sftp_err)?;
            } else {
                sftp.unlink(Path::new(&clean)).map_err(map_sftp_err)?;
            }
            let _ = repo.record_audit_event(
                "sftp.delete",
                "remote_path",
                Some(&clean),
                "success",
                None,
            );
        }
    }

    Ok(operation_id)
}

#[allow(clippy::too_many_arguments)]
fn run_transfer_worker(
    repo: SqliteRepository,
    secret_store: Arc<dyn SecretStore>,
    session_registry: Arc<SessionRegistry>,
    sink: Arc<dyn EventSink>,
    job_id: Id,
    details: ResolvedProfileDetails,
    direction: TransferDirection,
    local_path: PathBuf,
    remote_path: String,
    conflict_policy: ConflictPolicy,
    cancelled: Arc<AtomicBool>,
) {
    let mut transferred: u64 = 0;

    let report_status =
        |status: TransferStatus, bytes: u64, total: Option<u64>, err: Option<AppError>| {
            let code = err.as_ref().map(|e| e.code);
            let _ = repo.update_transfer_job(&job_id, status, bytes, total, code);
            sink.emit_transfer_status(TransferStatusChangedEvent {
                job_id: job_id.clone(),
                status,
                error: err,
            });
        };

    report_status(TransferStatus::Validating, 0, None, None);

    if cancelled.load(Ordering::Acquire) {
        report_status(
            TransferStatus::Cancelled,
            0,
            None,
            Some(AppError::new(
                AppErrorCode::Cancelled,
                "Transfer cancelled before connection",
                false,
            )),
        );
        return;
    }

    let session_fp = session_registry.get_verified_fingerprint_for_profile(&details.profile_id);
    let (session, sftp) =
        match open_verified_sftp_session(&repo, secret_store.as_ref(), &details, session_fp) {
            Ok(pair) => pair,
            Err(err) => {
                report_status(TransferStatus::Failed, 0, None, Some(err));
                return;
            }
        };

    session.set_timeout(NATIVE_IO_TIMEOUT_MS);

    match direction {
        TransferDirection::Upload => {
            let mut local_file = match File::open(&local_path) {
                Ok(f) => f,
                Err(_) => {
                    report_status(
                        TransferStatus::Failed,
                        0,
                        None,
                        Some(AppError::new(
                            AppErrorCode::LocalPermissionDenied,
                            "Could not open local source file for upload",
                            false,
                        )),
                    );
                    return;
                }
            };
            let file_len = local_file.metadata().map(|m| m.len()).unwrap_or(0);
            let total_bytes = Some(file_len);

            let remote_target_buf = PathBuf::from(&remote_path);
            let target_exists = sftp.stat(&remote_target_buf).is_ok();
            let final_remote_path = if target_exists {
                match conflict_policy {
                    ConflictPolicy::Skip => {
                        report_status(
                            TransferStatus::Failed,
                            0,
                            total_bytes,
                            Some(AppError::new(
                                AppErrorCode::TransferConflict,
                                "Remote file already exists and conflict policy is skip",
                                false,
                            )),
                        );
                        return;
                    }
                    ConflictPolicy::Rename => {
                        let parent = remote_target_buf.parent().unwrap_or_else(|| Path::new("/"));
                        let stem = remote_target_buf
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("upload");
                        let ext = remote_target_buf.extension().and_then(|s| s.to_str());
                        let suffix = &job_id[..8.min(job_id.len())];
                        let new_name = match ext {
                            Some(e) => format!("{stem}-{suffix}.{e}"),
                            None => format!("{stem}-{suffix}"),
                        };
                        parent.join(new_name)
                    }
                    ConflictPolicy::Overwrite => remote_target_buf.clone(),
                }
            } else {
                remote_target_buf.clone()
            };

            let parent_dir = final_remote_path
                .parent()
                .unwrap_or_else(|| Path::new("/"))
                .to_path_buf();
            let temp_remote_path = parent_dir.join(format!(".upload-{job_id}.part"));

            let mut remote_temp = match sftp.open_mode(
                &temp_remote_path,
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
                0o600,
                OpenType::File,
            ) {
                Ok(f) => f,
                Err(e) => {
                    report_status(
                        TransferStatus::Failed,
                        0,
                        total_bytes,
                        Some(map_sftp_err(e)),
                    );
                    return;
                }
            };

            report_status(TransferStatus::Running, 0, total_bytes, None);
            let mut buf = vec![0u8; CHUNK_SIZE];
            let mut last_progress = Instant::now();

            loop {
                if cancelled.load(Ordering::Acquire) {
                    drop(remote_temp);
                    let _ = sftp.unlink(&temp_remote_path);
                    report_status(
                        TransferStatus::Cancelled,
                        transferred,
                        total_bytes,
                        Some(AppError::new(
                            AppErrorCode::Cancelled,
                            "Upload cancelled by user; temporary remote file removed",
                            false,
                        )),
                    );
                    return;
                }

                let read_n = match local_file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => {
                        drop(remote_temp);
                        let _ = sftp.unlink(&temp_remote_path);
                        report_status(
                            TransferStatus::Failed,
                            transferred,
                            total_bytes,
                            Some(AppError::new(
                                AppErrorCode::LocalPermissionDenied,
                                "Failed reading local source file during upload",
                                false,
                            )),
                        );
                        return;
                    }
                };

                let write_res = remote_temp.write_all(&buf[..read_n]);
                if cancelled.load(Ordering::Acquire) {
                    drop(remote_temp);
                    let _ = sftp.unlink(&temp_remote_path);
                    report_status(
                        TransferStatus::Cancelled,
                        transferred,
                        total_bytes,
                        Some(AppError::new(
                            AppErrorCode::Cancelled,
                            "Upload cancelled during write; temporary remote file removed",
                            false,
                        )),
                    );
                    return;
                }

                if write_res.is_err() {
                    drop(remote_temp);
                    let _ = sftp.unlink(&temp_remote_path);
                    report_status(
                        TransferStatus::Interrupted,
                        transferred,
                        total_bytes,
                        Some(AppError::new(
                            AppErrorCode::TransferInterrupted,
                            "Remote SFTP write was interrupted; target file was not modified",
                            true,
                        )),
                    );
                    return;
                }

                transferred += read_n as u64;
                if last_progress.elapsed() >= Duration::from_millis(100) || transferred == file_len
                {
                    let _ = repo.update_transfer_job(
                        &job_id,
                        TransferStatus::Running,
                        transferred,
                        total_bytes,
                        None,
                    );
                    sink.emit_transfer_progress(TransferProgressEvent {
                        job_id: job_id.clone(),
                        transferred_bytes: transferred,
                        total_bytes,
                    });
                    last_progress = Instant::now();
                }
            }

            drop(remote_temp);
            report_status(TransferStatus::Verifying, transferred, total_bytes, None);

            // Verify remote temp size matches uploaded bytes before rename (D05, D07, SEC-T05).
            let remote_size = sftp
                .stat(&temp_remote_path)
                .ok()
                .and_then(|st| st.size)
                .unwrap_or(u64::MAX);
            if remote_size != file_len {
                let _ = sftp.unlink(&temp_remote_path);
                report_status(
                    TransferStatus::Failed,
                    transferred,
                    total_bytes,
                    Some(AppError::new(
                        AppErrorCode::TransferInterrupted,
                        "Remote temporary file size verification failed",
                        true,
                    )),
                );
                return;
            }

            // Re-stat destination before replace to prevent unexpected collision (D09 section 7).
            if conflict_policy != ConflictPolicy::Overwrite && sftp.stat(&final_remote_path).is_ok()
            {
                let _ = sftp.unlink(&temp_remote_path);
                report_status(
                    TransferStatus::Failed,
                    transferred,
                    total_bytes,
                    Some(AppError::new(
                        AppErrorCode::TransferConflict,
                        "Remote destination appeared during upload; refusing unconfirmed overwrite",
                        false,
                    )),
                );
                return;
            }

            let rename_res = if conflict_policy == ConflictPolicy::Overwrite {
                sftp.rename(
                    &temp_remote_path,
                    &final_remote_path,
                    Some(RenameFlags::OVERWRITE | RenameFlags::ATOMIC),
                )
                .or_else(|_| {
                    let _ = sftp.unlink(&final_remote_path);
                    sftp.rename(&temp_remote_path, &final_remote_path, None)
                })
            } else {
                sftp.rename(&temp_remote_path, &final_remote_path, None)
            };

            if let Err(e) = rename_res {
                let _ = sftp.unlink(&temp_remote_path);
                report_status(
                    TransferStatus::Failed,
                    transferred,
                    total_bytes,
                    Some(map_sftp_err(e)),
                );
                return;
            }

            let _ = repo.record_audit_event(
                "sftp.upload_completed",
                "transfer_job",
                Some(&job_id),
                "success",
                None,
            );
            report_status(TransferStatus::Completed, transferred, total_bytes, None);
        }
        TransferDirection::Download => {
            let remote_src = Path::new(&remote_path);
            let stat = match sftp.stat(remote_src) {
                Ok(s) => s,
                Err(e) => {
                    report_status(TransferStatus::Failed, 0, None, Some(map_sftp_err(e)));
                    return;
                }
            };
            let file_len = stat.size.unwrap_or(0);
            let total_bytes = Some(file_len);

            let file_name = remote_src
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("downloaded.bin");
            let base_dest = local_path.join(file_name);
            let final_local_dest = if base_dest.exists() {
                match conflict_policy {
                    ConflictPolicy::Skip => {
                        report_status(
                            TransferStatus::Failed,
                            0,
                            total_bytes,
                            Some(AppError::new(
                                AppErrorCode::TransferConflict,
                                "Local destination file already exists and conflict policy is skip",
                                false,
                            )),
                        );
                        return;
                    }
                    ConflictPolicy::Rename => {
                        let suffix = &job_id[..8.min(job_id.len())];
                        local_path.join(format!("{suffix}-{file_name}"))
                    }
                    ConflictPolicy::Overwrite => base_dest,
                }
            } else {
                base_dest
            };

            let temp_local_path = local_path.join(format!(".download-{job_id}-{file_name}.part"));
            let mut remote_file = match sftp.open(remote_src) {
                Ok(f) => f,
                Err(e) => {
                    report_status(
                        TransferStatus::Failed,
                        0,
                        total_bytes,
                        Some(map_sftp_err(e)),
                    );
                    return;
                }
            };
            let mut local_temp = match File::create(&temp_local_path) {
                Ok(f) => f,
                Err(_) => {
                    report_status(
                        TransferStatus::Failed,
                        0,
                        total_bytes,
                        Some(AppError::new(
                            AppErrorCode::LocalPermissionDenied,
                            "Could not create temporary download file in selected directory",
                            false,
                        )),
                    );
                    return;
                }
            };

            report_status(TransferStatus::Running, 0, total_bytes, None);
            let mut buf = vec![0u8; CHUNK_SIZE];
            let mut last_progress = Instant::now();

            loop {
                if cancelled.load(Ordering::Acquire) {
                    drop(local_temp);
                    let _ = fs::remove_file(&temp_local_path);
                    report_status(
                        TransferStatus::Cancelled,
                        transferred,
                        total_bytes,
                        Some(AppError::new(
                            AppErrorCode::Cancelled,
                            "Download cancelled by user; .part file removed",
                            false,
                        )),
                    );
                    return;
                }

                let read_n = match remote_file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => {
                        drop(local_temp);
                        let _ = fs::remove_file(&temp_local_path);
                        if cancelled.load(Ordering::Acquire) {
                            report_status(
                                TransferStatus::Cancelled,
                                transferred,
                                total_bytes,
                                Some(AppError::new(
                                    AppErrorCode::Cancelled,
                                    "Download cancelled during read",
                                    false,
                                )),
                            );
                        } else {
                            report_status(
                                TransferStatus::Interrupted,
                                transferred,
                                total_bytes,
                                Some(AppError::new(
                                    AppErrorCode::TransferInterrupted,
                                    "Remote SFTP read interrupted during download",
                                    true,
                                )),
                            );
                        }
                        return;
                    }
                };

                if local_temp.write_all(&buf[..read_n]).is_err() {
                    drop(local_temp);
                    let _ = fs::remove_file(&temp_local_path);
                    report_status(
                        TransferStatus::Failed,
                        transferred,
                        total_bytes,
                        Some(AppError::new(
                            AppErrorCode::LocalPermissionDenied,
                            "Failed writing to local .part file (check disk space)",
                            false,
                        )),
                    );
                    return;
                }

                transferred += read_n as u64;
                if last_progress.elapsed() >= Duration::from_millis(100) || transferred == file_len
                {
                    let _ = repo.update_transfer_job(
                        &job_id,
                        TransferStatus::Running,
                        transferred,
                        total_bytes,
                        None,
                    );
                    sink.emit_transfer_progress(TransferProgressEvent {
                        job_id: job_id.clone(),
                        transferred_bytes: transferred,
                        total_bytes,
                    });
                    last_progress = Instant::now();
                }
            }

            let _ = local_temp.flush();
            let _ = local_temp.sync_all();
            drop(local_temp);

            report_status(TransferStatus::Verifying, transferred, total_bytes, None);
            if stat.size.is_some() && transferred != file_len {
                let _ = fs::remove_file(&temp_local_path);
                report_status(
                    TransferStatus::Failed,
                    transferred,
                    total_bytes,
                    Some(AppError::new(
                        AppErrorCode::TransferInterrupted,
                        "Downloaded byte count did not match remote file size",
                        true,
                    )),
                );
                return;
            }

            if fs::rename(&temp_local_path, final_local_path_check(&final_local_dest)).is_err() {
                let _ = fs::remove_file(&temp_local_path);
                report_status(
                    TransferStatus::Failed,
                    transferred,
                    total_bytes,
                    Some(AppError::new(
                        AppErrorCode::LocalPermissionDenied,
                        "Could not finalize downloaded file into target directory",
                        false,
                    )),
                );
                return;
            }

            let _ = repo.record_audit_event(
                "sftp.download_completed",
                "transfer_job",
                Some(&job_id),
                "success",
                None,
            );
            report_status(TransferStatus::Completed, transferred, total_bytes, None);
        }
    }
}

fn final_local_path_check(path: &Path) -> &Path {
    path
}

fn open_verified_sftp_session(
    repo: &SqliteRepository,
    secret_store: &dyn SecretStore,
    details: &ResolvedProfileDetails,
    active_session_fp: Option<(String, String)>,
) -> Result<(Session, Sftp), AppError> {
    let socket_addr = resolve_endpoint(&details.address, details.port)?;
    let stream = TcpStream::connect_timeout(&socket_addr, Duration::from_secs(5)).map_err(|e| {
        let code = if e.kind() == std::io::ErrorKind::TimedOut {
            AppErrorCode::TcpTimeout
        } else {
            AppErrorCode::TcpRefused
        };
        AppError::new(code, "Could not connect to SFTP host", true)
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut session = Session::new().map_err(|_| {
        AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "Could not initialize SSH session for SFTP",
            false,
        )
    })?;
    session.set_timeout(5_000);
    session.set_tcp_stream(stream);
    session.handshake().map_err(|_| {
        AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "SSH handshake failed for SFTP connection",
            true,
        )
    })?;

    // Strict host key verification BEFORE authentication (FR-006, SEC-T03)
    let (alg, fp) = extract_host_key(&session).ok_or_else(|| {
        AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "SFTP server did not present a host key",
            false,
        )
    })?;

    if let Some(expected_db) = repo.get_trusted_host_key(&details.address, details.port, &alg)? {
        if expected_db != fp {
            return Err(AppError::new(
                AppErrorCode::HostKeyMismatch,
                "Host key mismatch detected before SFTP authentication; connection blocked",
                false,
            ));
        }
    } else if let Some((active_alg, active_fp)) = active_session_fp {
        if active_alg != alg || active_fp != fp {
            return Err(AppError::new(
                AppErrorCode::HostKeyMismatch,
                "SFTP host key did not match active session fingerprint; connection blocked",
                false,
            ));
        }
    } else {
        return Err(AppError::new(
            AppErrorCode::HostKeyUnknown,
            "Host key is not yet trusted; connect SSH first to verify and approve the server fingerprint",
            false,
        ));
    }

    authenticate_session(&session, details, secret_store)?;
    let sftp = session.sftp().map_err(|_| {
        AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "Remote SSH server did not allow opening the SFTP subsystem",
            false,
        )
    })?;

    Ok((session, sftp))
}

fn map_sftp_err(err: ssh2::Error) -> AppError {
    let msg = err.message().to_lowercase();
    if msg.contains("permission") || msg.contains("denied") {
        AppError::new(
            AppErrorCode::SftpPermissionDenied,
            "Remote SFTP server denied permission for the requested path",
            false,
        )
    } else if msg.contains("no such file") || msg.contains("not found") {
        AppError::new(
            AppErrorCode::NotFound,
            "Requested remote SFTP path does not exist",
            false,
        )
    } else {
        AppError::new(
            AppErrorCode::TransferInterrupted,
            format!("SFTP operation failed: {}", err.message()),
            true,
        )
    }
}
