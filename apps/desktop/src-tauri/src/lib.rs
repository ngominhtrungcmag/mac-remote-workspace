pub mod adapters;
pub mod commands;
pub mod domain;
pub mod repository;
pub mod security;
pub mod services;

use crate::adapters::keychain::MacOsKeychainStore;
use crate::commands::TauriEventSink;
use crate::repository::SqliteRepository;
use crate::services::AppService;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Manager, RunEvent};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| PathBuf::from(".mrw-data"));
            let db_path = app_data_dir.join("metadata.sqlite");
            let repo = SqliteRepository::open_and_migrate(db_path)
                .expect("failed to initialize and migrate SQLite metadata database");
            let secret_store = Arc::new(MacOsKeychainStore::default());
            let sink = Arc::new(TauriEventSink {
                app: app.handle().clone(),
            });
            let service = Arc::new(AppService::new(repo, secret_store, sink));
            app.manage(service);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::workspace_list,
            commands::workspace_upsert,
            commands::workspace_delete,
            commands::group_list,
            commands::group_upsert,
            commands::group_delete,
            commands::host_list,
            commands::host_upsert,
            commands::host_delete,
            commands::profile_upsert,
            commands::profile_delete,
            commands::tag_upsert,
            commands::tag_delete,
            commands::host_tags_set,
            commands::credentials_list,
            commands::credentials_store,
            commands::credentials_remove,
            commands::credentials_unlink,
            commands::confirmation_prepare,
            commands::local_files_pick,
            commands::layout_list,
            commands::layout_save,
            commands::session_list,
            commands::ssh_connect,
            commands::rdp_client_status,
            commands::rdp_launch_external,
            commands::ssh_trust_decision,
            commands::ssh_write,
            commands::ssh_resize,
            commands::ssh_disconnect,
            commands::ssh_tunnel_start,
            commands::ssh_tunnel_stop,
            commands::sftp_list,
            commands::sftp_enqueue_transfer,
            commands::sftp_cancel_transfer,
            commands::transfer_list,
            commands::sftp_mutate,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Tauri application")
        .run(|app_handle, event| {
            if let RunEvent::Exit = event {
                if let Some(service) = app_handle.try_state::<Arc<AppService>>() {
                    service.shutdown();
                }
            }
        });
}
