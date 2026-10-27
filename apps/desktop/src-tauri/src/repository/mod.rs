use crate::domain::{
    validate_host_input, validate_profile_input, AppError, AppErrorCode, AuthMethod,
    ConflictPolicy, ConnectionProfileInput, ConnectionProfileSummary, CredentialKind,
    CredentialReference, Environment, Host, HostGroup, HostGroupInput, HostInput, Id,
    LayoutSnapshot, LayoutSnapshotData, LayoutSnapshotInput, Protocol, SessionStatus,
    SessionSummary, Tag, TagInput, TransferDirection, TransferStatus, TransferSummary, Workspace,
    WorkspaceInput,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MIGRATION_0001: &str = include_str!("../../migrations/0001_initial.sql");
const MIGRATION_0002: &str = include_str!("../../migrations/0002_rdp_profiles.sql");
const TARGET_SCHEMA_VERSION: i64 = 2;

#[derive(Debug, Clone)]
pub struct ResolvedProfileDetails {
    pub protocol: Protocol,
    pub profile_id: Id,
    pub host_id: Id,
    pub workspace_id: Id,
    pub host_display_name: String,
    pub address: String,
    pub environment: Environment,
    pub port: u16,
    pub username: String,
    pub auth_method: AuthMethod,
    pub private_key_path: Option<String>,
    pub credential_ref_id: Option<Id>,
    pub keychain_item_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SqliteRepository {
    db_path: PathBuf,
}

impl SqliteRepository {
    pub fn open_and_migrate(db_path: impl Into<PathBuf>) -> Result<Self, AppError> {
        let db_path = db_path.into();
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|_| {
                    AppError::new(
                        AppErrorCode::LocalPermissionDenied,
                        "Could not create application data directory",
                        false,
                    )
                })?;
            }
        }
        let repo = Self { db_path };
        repo.run_migrations_internal(&[])?;
        repo.reconcile_on_startup()?;
        repo.enforce_retention_policy()?;
        Ok(repo)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn connect(&self) -> Result<Connection, AppError> {
        let conn = Connection::open(&self.db_path).map_err(|_| {
            AppError::new(
                AppErrorCode::UnexpectedInternal,
                "Could not open local metadata database",
                true,
            )
        })?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             PRAGMA journal_mode = WAL;",
        )
        .map_err(map_sqlite_err)?;
        Ok(conn)
    }

    /// Runs versioned migrations transactionally with a pre-upgrade backup (NFR-010, TC-017).
    pub fn run_migrations_internal(&self, extra_steps: &[(i64, &str)]) -> Result<(), AppError> {
        let mut conn = self.connect()?;
        let current_version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(map_sqlite_err)?;

        let mut steps: Vec<(i64, &str)> = vec![(1, MIGRATION_0001), (2, MIGRATION_0002)];
        steps.extend_from_slice(extra_steps);

        let max_target = steps
            .iter()
            .map(|(v, _)| *v)
            .max()
            .unwrap_or(TARGET_SCHEMA_VERSION);
        if current_version >= max_target {
            return Ok(());
        }

        // Create restricted backup before upgrading an existing database file.
        if self.db_path.exists()
            && fs::metadata(&self.db_path)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        {
            let backup_path = self
                .db_path
                .with_extension(format!("sqlite.bak-v{current_version}"));
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .map_err(map_sqlite_err)?;
            fs::copy(&self.db_path, &backup_path).map_err(|_| {
                AppError::new(
                    AppErrorCode::LocalPermissionDenied,
                    "Failed to create pre-migration metadata backup",
                    false,
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&backup_path, fs::Permissions::from_mode(0o600));
            }
        }

        for (version, sql) in steps {
            if current_version < version {
                // SQLite table rebuilds must not cascade-delete dependent session/transfer rows.
                if version == 2 {
                    conn.pragma_update(None, "foreign_keys", false)
                        .map_err(map_sqlite_err)?;
                }
                let tx = conn.transaction().map_err(map_sqlite_err)?;
                tx.execute_batch(sql).map_err(map_sqlite_err)?;
                let invalid_fk = tx
                    .prepare("PRAGMA foreign_key_check")
                    .map_err(map_sqlite_err)?
                    .exists([])
                    .map_err(map_sqlite_err)?;
                if invalid_fk {
                    return Err(AppError::new(
                        AppErrorCode::Conflict,
                        "Migration would break foreign keys",
                        false,
                    ));
                }
                tx.pragma_update(None, "user_version", version)
                    .map_err(map_sqlite_err)?;
                tx.commit().map_err(map_sqlite_err)?;
                if version == 2 {
                    conn.pragma_update(None, "foreign_keys", true)
                        .map_err(map_sqlite_err)?;
                }
            }
        }

        conn.pragma_update(None, "foreign_keys", true)
            .map_err(map_sqlite_err)?;
        #[cfg(unix)]
        if self.db_path.exists() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.db_path, fs::Permissions::from_mode(0o600));
        }

        Ok(())
    }

    /// Reconciles leftover non-terminal sessions and transfers after restart (FR-012, TC-011).
    pub fn reconcile_on_startup(&self) -> Result<(), AppError> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE recent_sessions
             SET status = 'interrupted', ended_at = CURRENT_TIMESTAMP
             WHERE status IN ('resolving', 'connecting', 'verifying_host', 'authenticating', 'connected', 'closing')",
            [],
        )
        .map_err(map_sqlite_err)?;

        conn.execute(
            "UPDATE transfer_jobs
             SET status = 'interrupted',
                 error_code = 'TRANSFER_INTERRUPTED',
                 updated_at = CURRENT_TIMESTAMP,
                 ended_at = CURRENT_TIMESTAMP
             WHERE status IN ('created', 'validating', 'running', 'verifying')",
            [],
        )
        .map_err(map_sqlite_err)?;
        Ok(())
    }

    /// Enforces D06 retention windows (7d audit events, 30d transfers, 90d recent sessions).
    pub fn enforce_retention_policy(&self) -> Result<(), AppError> {
        let conn = self.connect()?;
        conn.execute(
            "DELETE FROM audit_events WHERE occurred_at < datetime('now', '-7 days')",
            [],
        )
        .map_err(map_sqlite_err)?;
        conn.execute(
            "DELETE FROM transfer_jobs
             WHERE status IN ('completed', 'failed', 'cancelled', 'interrupted')
               AND updated_at < datetime('now', '-30 days')",
            [],
        )
        .map_err(map_sqlite_err)?;
        conn.execute(
            "DELETE FROM recent_sessions
             WHERE status IN ('closed', 'failed', 'interrupted')
               AND started_at < datetime('now', '-90 days')",
            [],
        )
        .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn record_audit_event(
        &self,
        action: &str,
        entity_type: &str,
        entity_id: Option<&str>,
        outcome: &str,
        error_code: Option<AppErrorCode>,
    ) -> Result<(), AppError> {
        let conn = self.connect()?;
        let id = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO audit_events (id, action, entity_type, entity_id, outcome, error_code)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                action,
                entity_type,
                entity_id,
                outcome,
                error_code.map(|c| c.as_str())
            ],
        )
        .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, color, created_at, updated_at, version
                 FROM workspaces
                 ORDER BY name COLLATE NOCASE ASC, created_at ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Workspace {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                    created_at: r.get(3)?,
                    updated_at: r.get(4)?,
                    version: r.get(5)?,
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    pub fn upsert_workspace(&self, input: WorkspaceInput) -> Result<Workspace, AppError> {
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Workspace name must be between 1 and 80 characters",
                false,
            ));
        }
        let color = input
            .color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let conn = self.connect()?;
        let id = match (input.id, input.expected_version) {
            (None, None) => {
                let id = Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO workspaces (id, name, color) VALUES (?1, ?2, ?3)",
                    params![id, name, color],
                )
                .map_err(map_sqlite_err)?;
                let _ = self.record_audit_event(
                    "workspace.create",
                    "workspace",
                    Some(&id),
                    "success",
                    None,
                );
                id
            }
            (Some(id), Some(expected_version)) => {
                let updated = conn
                    .execute(
                        "UPDATE workspaces
                         SET name = ?1, color = ?2, updated_at = CURRENT_TIMESTAMP, version = version + 1
                         WHERE id = ?3 AND version = ?4",
                        params![name, color, id, expected_version],
                    )
                    .map_err(map_sqlite_err)?;
                if updated == 0 {
                    return Err(version_or_not_found_error(&conn, "workspaces", &id));
                }
                let _ = self.record_audit_event(
                    "workspace.update",
                    "workspace",
                    Some(&id),
                    "success",
                    None,
                );
                id
            }
            _ => {
                return Err(AppError::new(
                    AppErrorCode::InvalidInput,
                    "Upsert requires both id and expectedVersion for updates, or neither for creation",
                    false,
                ));
            }
        };

        conn.query_row(
            "SELECT id, name, color, created_at, updated_at, version FROM workspaces WHERE id = ?1",
            params![id],
            |r| {
                Ok(Workspace {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                    created_at: r.get(3)?,
                    updated_at: r.get(4)?,
                    version: r.get(5)?,
                })
            },
        )
        .map_err(map_sqlite_err)
    }

    pub fn delete_workspace(&self, workspace_id: &str) -> Result<(), AppError> {
        let conn = self.connect()?;
        let deleted = conn
            .execute(
                "DELETE FROM workspaces WHERE id = ?1",
                params![workspace_id],
            )
            .map_err(map_sqlite_err)?;
        if deleted == 0 {
            return Err(AppError::new(
                AppErrorCode::NotFound,
                "Workspace not found",
                false,
            ));
        }
        let _ = self.record_audit_event(
            "workspace.delete",
            "workspace",
            Some(workspace_id),
            "success",
            None,
        );
        Ok(())
    }

    pub fn list_groups(&self, workspace_id: &str) -> Result<Vec<HostGroup>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, workspace_id, name, sort_order, updated_at, version
                 FROM host_groups
                 WHERE workspace_id = ?1
                 ORDER BY sort_order ASC, name COLLATE NOCASE ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![workspace_id], |r| {
                Ok(HostGroup {
                    id: r.get(0)?,
                    workspace_id: r.get(1)?,
                    name: r.get(2)?,
                    sort_order: r.get(3)?,
                    updated_at: r.get(4)?,
                    version: r.get(5)?,
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    pub fn upsert_group(&self, input: HostGroupInput) -> Result<HostGroup, AppError> {
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Host group name must be between 1 and 80 characters",
                false,
            ));
        }
        let sort_order = input.sort_order.unwrap_or(0);
        let conn = self.connect()?;

        let id = match (input.id, input.expected_version) {
            (None, None) => {
                let id = Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO host_groups (id, workspace_id, name, sort_order)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![id, input.workspace_id, name, sort_order],
                )
                .map_err(map_sqlite_err)?;
                id
            }
            (Some(id), Some(expected_version)) => {
                let updated = conn
                    .execute(
                        "UPDATE host_groups
                         SET workspace_id = ?1, name = ?2, sort_order = ?3,
                             updated_at = CURRENT_TIMESTAMP, version = version + 1
                         WHERE id = ?4 AND version = ?5",
                        params![input.workspace_id, name, sort_order, id, expected_version],
                    )
                    .map_err(map_sqlite_err)?;
                if updated == 0 {
                    return Err(version_or_not_found_error(&conn, "host_groups", &id));
                }
                id
            }
            _ => {
                return Err(AppError::new(
                    AppErrorCode::InvalidInput,
                    "Upsert requires both id and expectedVersion for updates, or neither for creation",
                    false,
                ));
            }
        };

        conn.query_row(
            "SELECT id, workspace_id, name, sort_order, updated_at, version FROM host_groups WHERE id = ?1",
            params![id],
            |r| {
                Ok(HostGroup {
                    id: r.get(0)?,
                    workspace_id: r.get(1)?,
                    name: r.get(2)?,
                    sort_order: r.get(3)?,
                    updated_at: r.get(4)?,
                    version: r.get(5)?,
                })
            },
        )
        .map_err(map_sqlite_err)
    }

    pub fn delete_group(&self, group_id: &str) -> Result<(), AppError> {
        let conn = self.connect()?;
        let deleted = conn
            .execute("DELETE FROM host_groups WHERE id = ?1", params![group_id])
            .map_err(map_sqlite_err)?;
        if deleted == 0 {
            return Err(AppError::new(
                AppErrorCode::NotFound,
                "Host group not found",
                false,
            ));
        }
        let _ = self.record_audit_event(
            "group.delete",
            "host_group",
            Some(group_id),
            "success",
            None,
        );
        Ok(())
    }

    pub fn upsert_tag(&self, input: TagInput) -> Result<Tag, AppError> {
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > 40 {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Tag name must be between 1 and 40 characters",
                false,
            ));
        }
        let normalized = name.to_lowercase();
        let conn = self.connect()?;

        let id = match (input.id, input.expected_version) {
            (None, None) => {
                let id = Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO tags (id, name, normalized_name) VALUES (?1, ?2, ?3)",
                    params![id, name, normalized],
                )
                .map_err(map_sqlite_err)?;
                id
            }
            (Some(id), Some(expected_version)) => {
                let updated = conn
                    .execute(
                        "UPDATE tags
                         SET name = ?1, normalized_name = ?2, updated_at = CURRENT_TIMESTAMP, version = version + 1
                         WHERE id = ?3 AND version = ?4",
                        params![name, normalized, id, expected_version],
                    )
                    .map_err(map_sqlite_err)?;
                if updated == 0 {
                    return Err(version_or_not_found_error(&conn, "tags", &id));
                }
                id
            }
            _ => {
                return Err(AppError::new(
                    AppErrorCode::InvalidInput,
                    "Upsert requires both id and expectedVersion for updates, or neither for creation",
                    false,
                ));
            }
        };

        conn.query_row(
            "SELECT id, name, updated_at, version FROM tags WHERE id = ?1",
            params![id],
            |r| {
                Ok(Tag {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    updated_at: r.get(2)?,
                    version: r.get(3)?,
                })
            },
        )
        .map_err(map_sqlite_err)
    }

    pub fn delete_tag(&self, tag_id: &str) -> Result<(), AppError> {
        let conn = self.connect()?;
        let deleted = conn
            .execute("DELETE FROM tags WHERE id = ?1", params![tag_id])
            .map_err(map_sqlite_err)?;
        if deleted == 0 {
            return Err(AppError::new(
                AppErrorCode::NotFound,
                "Tag not found",
                false,
            ));
        }
        Ok(())
    }

    pub fn set_host_tags(&self, host_id: &str, tag_ids: &[Id]) -> Result<(), AppError> {
        let mut conn = self.connect()?;
        let tx = conn.transaction().map_err(map_sqlite_err)?;
        let exists: Option<String> = tx
            .query_row(
                "SELECT id FROM hosts WHERE id = ?1",
                params![host_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if exists.is_none() {
            return Err(AppError::new(
                AppErrorCode::NotFound,
                "Host not found",
                false,
            ));
        }
        tx.execute("DELETE FROM host_tags WHERE host_id = ?1", params![host_id])
            .map_err(map_sqlite_err)?;
        for tag_id in tag_ids {
            tx.execute(
                "INSERT OR IGNORE INTO host_tags (host_id, tag_id) VALUES (?1, ?2)",
                params![host_id, tag_id],
            )
            .map_err(map_sqlite_err)?;
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn upsert_host(&self, input: HostInput) -> Result<Host, AppError> {
        validate_host_input(&input)?;
        let display_name = input.display_name.trim();
        let address = input.address.trim();
        let environment = input.environment.as_str();
        let group_id = input
            .group_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let conn = self.connect()?;
        let id = match (input.id, input.expected_version) {
            (None, None) => {
                let id = Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO hosts (id, workspace_id, group_id, display_name, address, environment)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, input.workspace_id, group_id, display_name, address, environment],
                )
                .map_err(map_sqlite_err)?;
                let _ = self.record_audit_event("host.create", "host", Some(&id), "success", None);
                id
            }
            (Some(id), Some(expected_version)) => {
                let updated = conn
                    .execute(
                        "UPDATE hosts
                         SET workspace_id = ?1, group_id = ?2, display_name = ?3, address = ?4,
                             environment = ?5, updated_at = CURRENT_TIMESTAMP, version = version + 1
                         WHERE id = ?6 AND version = ?7",
                        params![
                            input.workspace_id,
                            group_id,
                            display_name,
                            address,
                            environment,
                            id,
                            expected_version
                        ],
                    )
                    .map_err(map_sqlite_err)?;
                if updated == 0 {
                    return Err(version_or_not_found_error(&conn, "hosts", &id));
                }
                let _ = self.record_audit_event("host.update", "host", Some(&id), "success", None);
                id
            }
            _ => {
                return Err(AppError::new(
                    AppErrorCode::InvalidInput,
                    "Upsert requires both id and expectedVersion for updates, or neither for creation",
                    false,
                ));
            }
        };

        self.get_host(&id)
    }

    pub fn get_host(&self, host_id: &str) -> Result<Host, AppError> {
        let conn = self.connect()?;
        let (id, workspace_id, group_id, display_name, address, env_str, created_at, updated_at, version): (
            String,
            String,
            Option<String>,
            String,
            String,
            String,
            String,
            String,
            i64,
        ) = conn
            .query_row(
                "SELECT id, workspace_id, group_id, display_name, address, environment, created_at, updated_at, version
                 FROM hosts WHERE id = ?1",
                params![host_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or_else(|| AppError::new(AppErrorCode::NotFound, "Host not found", false))?;

        let environment = Environment::from_db(&env_str)?;
        let tags = load_tags_for_host(&conn, &id)?;
        let profiles = load_profiles_for_host(&conn, &id)?;

        Ok(Host {
            id,
            workspace_id,
            group_id,
            display_name,
            address,
            environment,
            tags,
            profiles,
            created_at,
            updated_at,
            version,
        })
    }

    pub fn list_hosts(
        &self,
        workspace_id: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<Host>, AppError> {
        let conn = self.connect()?;
        let normalized_query = query
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(|q| q.to_lowercase());

        let mut stmt = conn
            .prepare(
                "SELECT id, workspace_id, group_id, display_name, address, environment, created_at, updated_at, version
                 FROM hosts
                 WHERE (?1 IS NULL OR workspace_id = ?1)
                 ORDER BY display_name COLLATE NOCASE ASC, created_at ASC",
            )
            .map_err(map_sqlite_err)?;

        let base_rows = stmt
            .query_map(params![workspace_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;

        let mut hosts = Vec::with_capacity(base_rows.len());
        for (
            id,
            ws_id,
            group_id,
            display_name,
            address,
            env_str,
            created_at,
            updated_at,
            version,
        ) in base_rows
        {
            let environment = Environment::from_db(&env_str)?;
            let tags = load_tags_for_host(&conn, &id)?;
            let profiles = load_profiles_for_host(&conn, &id)?;

            if let Some(ref needle) = normalized_query {
                let matches_name = display_name.to_lowercase().contains(needle);
                let matches_addr = address.to_lowercase().contains(needle);
                let matches_env = env_str.to_lowercase().contains(needle);
                let matches_tag = tags.iter().any(|t| t.name.to_lowercase().contains(needle));
                let matches_proto = profiles
                    .iter()
                    .any(|p| p.protocol.as_str().contains(needle));
                if !(matches_name || matches_addr || matches_env || matches_tag || matches_proto) {
                    continue;
                }
            }

            hosts.push(Host {
                id,
                workspace_id: ws_id,
                group_id,
                display_name,
                address,
                environment,
                tags,
                profiles,
                created_at,
                updated_at,
                version,
            });
        }
        Ok(hosts)
    }

    pub fn delete_host(&self, host_id: &str) -> Result<(), AppError> {
        let conn = self.connect()?;
        let deleted = conn
            .execute("DELETE FROM hosts WHERE id = ?1", params![host_id])
            .map_err(map_sqlite_err)?;
        if deleted == 0 {
            return Err(AppError::new(
                AppErrorCode::NotFound,
                "Host not found",
                false,
            ));
        }
        let _ = self.record_audit_event("host.delete", "host", Some(host_id), "success", None);
        Ok(())
    }

    pub fn upsert_profile(
        &self,
        input: ConnectionProfileInput,
        resolved_private_key_path: Option<String>,
    ) -> Result<ConnectionProfileSummary, AppError> {
        let port = validate_profile_input(&input)?;
        let username = input.username.trim();
        let auth_method = input.auth_method.as_str();
        let key_path = if input.auth_method == AuthMethod::PrivateKey {
            Some(resolved_private_key_path.ok_or_else(|| {
                AppError::new(
                    AppErrorCode::InvalidInput,
                    "Private key path is required for private_key authentication",
                    false,
                )
            })?)
        } else {
            None
        };

        let conn = self.connect()?;
        let id = match (input.id, input.expected_version) {
            (None, None) => {
                let id = Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO connection_profiles
                     (id, host_id, protocol, port, username, auth_method, private_key_path, credential_ref_id)
                     VALUES (?1, ?2, ?8, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        id,
                        input.host_id,
                        port,
                        username,
                        auth_method,
                        key_path,
                        input.credential_ref_id,
                        input.protocol.as_str()
                    ],
                )
                .map_err(map_sqlite_err)?;
                let _ = self.record_audit_event(
                    "profile.create",
                    "connection_profile",
                    Some(&id),
                    "success",
                    None,
                );
                id
            }
            (Some(id), Some(expected_version)) => {
                let updated = conn
                    .execute(
                        "UPDATE connection_profiles
                         SET host_id = ?1, port = ?2, username = ?3, auth_method = ?4,
                             private_key_path = ?5, credential_ref_id = ?6, protocol = ?9,
                             updated_at = CURRENT_TIMESTAMP, version = version + 1
                         WHERE id = ?7 AND version = ?8",
                        params![
                            input.host_id,
                            port,
                            username,
                            auth_method,
                            key_path,
                            input.credential_ref_id,
                            id,
                            expected_version,
                            input.protocol.as_str()
                        ],
                    )
                    .map_err(map_sqlite_err)?;
                if updated == 0 {
                    return Err(version_or_not_found_error(
                        &conn,
                        "connection_profiles",
                        &id,
                    ));
                }
                let _ = self.record_audit_event(
                    "profile.update",
                    "connection_profile",
                    Some(&id),
                    "success",
                    None,
                );
                id
            }
            _ => {
                return Err(AppError::new(
                    AppErrorCode::InvalidInput,
                    "Upsert requires both id and expectedVersion for updates, or neither for creation",
                    false,
                ));
            }
        };

        load_profile_by_id(&conn, &id)
    }

    pub fn delete_profile(&self, profile_id: &str) -> Result<(), AppError> {
        let conn = self.connect()?;
        let deleted = conn
            .execute(
                "DELETE FROM connection_profiles WHERE id = ?1",
                params![profile_id],
            )
            .map_err(map_sqlite_err)?;
        if deleted == 0 {
            return Err(AppError::new(
                AppErrorCode::NotFound,
                "Connection profile not found",
                false,
            ));
        }
        let _ = self.record_audit_event(
            "profile.delete",
            "connection_profile",
            Some(profile_id),
            "success",
            None,
        );
        Ok(())
    }

    pub fn get_profile_details(
        &self,
        profile_id: &str,
    ) -> Result<ResolvedProfileDetails, AppError> {
        let conn = self.connect()?;
        let row = conn
            .query_row(
                "SELECT p.id, p.host_id, h.workspace_id, h.display_name, h.address, h.environment,
                        p.port, p.username, p.auth_method, p.private_key_path, p.credential_ref_id,
                        c.keychain_item_id, p.protocol
                 FROM connection_profiles p
                 JOIN hosts h ON h.id = p.host_id
                 LEFT JOIN credential_refs c ON c.id = p.credential_ref_id
                 WHERE p.id = ?1",
                params![profile_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, u16>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, Option<String>>(9)?,
                        r.get::<_, Option<String>>(10)?,
                        r.get::<_, Option<String>>(11)?,
                        r.get::<_, String>(12)?,
                    ))
                },
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or_else(|| {
                AppError::new(
                    AppErrorCode::NotFound,
                    "Connection profile not found",
                    false,
                )
            })?;

        Ok(ResolvedProfileDetails {
            protocol: parse_protocol(&row.12)?,
            profile_id: row.0,
            host_id: row.1,
            workspace_id: row.2,
            host_display_name: row.3,
            address: row.4,
            environment: Environment::from_db(&row.5)?,
            port: row.6,
            username: row.7,
            auth_method: AuthMethod::from_db(&row.8)?,
            private_key_path: row.9,
            credential_ref_id: row.10,
            keychain_item_id: row.11,
        })
    }

    pub fn get_ssh_profile_details(
        &self,
        profile_id: &str,
    ) -> Result<ResolvedProfileDetails, AppError> {
        let details = self.get_profile_details(profile_id)?;
        if details.protocol != Protocol::Ssh {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "SSH/SFTP requires an SSH profile",
                false,
            ));
        }
        Ok(details)
    }

    pub fn list_credentials(&self) -> Result<Vec<CredentialReference>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, label, kind FROM credential_refs ORDER BY label COLLATE NOCASE ASC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |r| {
                let kind_str: String = r.get(2)?;
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, kind_str))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;

        let mut list = Vec::with_capacity(rows.len());
        for (id, label, kind_str) in rows {
            list.push(CredentialReference {
                id,
                label,
                kind: CredentialKind::from_db(&kind_str)?,
            });
        }
        Ok(list)
    }

    pub fn insert_credential_ref(
        &self,
        id: &str,
        label: &str,
        kind: CredentialKind,
        keychain_item_id: &str,
    ) -> Result<CredentialReference, AppError> {
        let trimmed = label.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 80 {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Credential label must be between 1 and 80 characters",
                false,
            ));
        }
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO credential_refs (id, label, kind, keychain_item_id)
             VALUES (?1, ?2, ?3, ?4)",
            params![id, trimmed, kind.as_str(), keychain_item_id],
        )
        .map_err(map_sqlite_err)?;
        let _ = self.record_audit_event(
            "credentials.store",
            "credential_ref",
            Some(id),
            "success",
            None,
        );
        Ok(CredentialReference {
            id: id.to_string(),
            label: trimmed.to_string(),
            kind,
        })
    }

    pub fn get_credential_referencing_profiles(
        &self,
        credential_ref_id: &str,
    ) -> Result<Vec<Id>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare("SELECT id FROM connection_profiles WHERE credential_ref_id = ?1")
            .map_err(map_sqlite_err)?;
        let ids = stmt
            .query_map(params![credential_ref_id], |r| r.get(0))
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<String>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(ids)
    }

    pub fn unlink_credential_profiles(
        &self,
        credential_ref_id: &str,
        profile_ids: &[Id],
    ) -> Result<Vec<Id>, AppError> {
        let mut conn = self.connect()?;
        let tx = conn.transaction().map_err(map_sqlite_err)?;
        let mut unlinked = Vec::new();
        for pid in profile_ids {
            let changed = tx
                .execute(
                    "UPDATE connection_profiles
                     SET credential_ref_id = NULL, updated_at = CURRENT_TIMESTAMP, version = version + 1
                     WHERE id = ?1 AND credential_ref_id = ?2",
                    params![pid, credential_ref_id],
                )
                .map_err(map_sqlite_err)?;
            if changed > 0 {
                unlinked.push(pid.clone());
            }
        }
        tx.commit().map_err(map_sqlite_err)?;
        let _ = self.record_audit_event(
            "credentials.unlink",
            "credential_ref",
            Some(credential_ref_id),
            "success",
            None,
        );
        Ok(unlinked)
    }

    /// Removes credential reference if unreferenced, returning the `keychain_item_id` for Keychain deletion.
    pub fn delete_credential_ref(&self, credential_ref_id: &str) -> Result<String, AppError> {
        let conn = self.connect()?;
        let keychain_item_id: String = conn
            .query_row(
                "SELECT keychain_item_id FROM credential_refs WHERE id = ?1",
                params![credential_ref_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or_else(|| {
                AppError::new(
                    AppErrorCode::NotFound,
                    "Credential reference not found",
                    false,
                )
            })?;

        conn.execute(
            "DELETE FROM credential_refs WHERE id = ?1",
            params![credential_ref_id],
        )
        .map_err(|e| {
            let msg = e.to_string();
            if msg.contains("FOREIGN KEY") || msg.contains("constraint") {
                AppError::new(
                    AppErrorCode::Conflict,
                    "Credential is still referenced by one or more connection profiles; unlink them first",
                    false,
                )
            } else {
                map_sqlite_err(e)
            }
        })?;

        let _ = self.record_audit_event(
            "credentials.remove",
            "credential_ref",
            Some(credential_ref_id),
            "success",
            None,
        );
        Ok(keychain_item_id)
    }

    pub fn get_trusted_host_key(
        &self,
        endpoint: &str,
        port: u16,
        key_algorithm: &str,
    ) -> Result<Option<String>, AppError> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT fingerprint_sha256 FROM trusted_host_keys
             WHERE endpoint = ?1 AND port = ?2 AND key_algorithm = ?3",
            params![endpoint, port, key_algorithm],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_sqlite_err)
    }

    pub fn save_trusted_host_key(
        &self,
        endpoint: &str,
        port: u16,
        key_algorithm: &str,
        fingerprint_sha256: &str,
    ) -> Result<(), AppError> {
        if !fingerprint_sha256.starts_with("SHA256:") {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Host key fingerprint must start with SHA256:",
                false,
            ));
        }
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO trusted_host_keys (endpoint, port, key_algorithm, fingerprint_sha256)
             VALUES (?1, ?2, ?3, ?4)",
            params![endpoint, port, key_algorithm, fingerprint_sha256],
        )
        .map_err(map_sqlite_err)?;
        let _ = self.record_audit_event(
            "ssh.trust_host_key",
            "trusted_host_key",
            Some(&format!("{endpoint}:{port}")),
            "success",
            None,
        );
        Ok(())
    }

    pub fn create_session_record(
        &self,
        session_id: &str,
        profile_id: &str,
        status: SessionStatus,
    ) -> Result<SessionSummary, AppError> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO recent_sessions (id, connection_profile_id, status)
             VALUES (?1, ?2, ?3)",
            params![session_id, profile_id, status.as_str()],
        )
        .map_err(map_sqlite_err)?;
        self.get_session_record(session_id)
    }

    pub fn update_session_status(
        &self,
        session_id: &str,
        status: SessionStatus,
        error_code: Option<AppErrorCode>,
    ) -> Result<(), AppError> {
        let conn = self.connect()?;
        let is_terminal = !status.is_live();
        if is_terminal {
            conn.execute(
                "UPDATE recent_sessions
                 SET status = ?1, error_code = ?2, ended_at = CURRENT_TIMESTAMP
                 WHERE id = ?3",
                params![status.as_str(), error_code.map(|c| c.as_str()), session_id],
            )
            .map_err(map_sqlite_err)?;
        } else {
            conn.execute(
                "UPDATE recent_sessions
                 SET status = ?1, error_code = ?2
                 WHERE id = ?3",
                params![status.as_str(), error_code.map(|c| c.as_str()), session_id],
            )
            .map_err(map_sqlite_err)?;
        }
        Ok(())
    }

    pub fn get_session_record(&self, session_id: &str) -> Result<SessionSummary, AppError> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT id, connection_profile_id, started_at, ended_at, status, error_code
             FROM recent_sessions WHERE id = ?1",
            params![session_id],
            |r| {
                let status_str: String = r.get(4)?;
                let err_str: Option<String> = r.get(5)?;
                Ok(SessionSummary {
                    id: r.get(0)?,
                    connection_profile_id: r.get(1)?,
                    started_at: r.get(2)?,
                    ended_at: r.get(3)?,
                    status: SessionStatus::from_db(&status_str),
                    error_code: err_str.as_deref().and_then(AppErrorCode::from_db),
                })
            },
        )
        .map_err(map_sqlite_err)
    }

    pub fn list_sessions(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<SessionSummary>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT s.id, s.connection_profile_id, s.started_at, s.ended_at, s.status, s.error_code
                 FROM recent_sessions s
                 JOIN connection_profiles p ON p.id = s.connection_profile_id
                 JOIN hosts h ON h.id = p.host_id
                 WHERE (?1 IS NULL OR h.workspace_id = ?1)
                 ORDER BY s.started_at DESC, s.rowid DESC
                 LIMIT 100",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![workspace_id], |r| {
                let status_str: String = r.get(4)?;
                let err_str: Option<String> = r.get(5)?;
                Ok(SessionSummary {
                    id: r.get(0)?,
                    connection_profile_id: r.get(1)?,
                    started_at: r.get(2)?,
                    ended_at: r.get(3)?,
                    status: SessionStatus::from_db(&status_str),
                    error_code: err_str.as_deref().and_then(AppErrorCode::from_db),
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_transfer_job(
        &self,
        job_id: &str,
        profile_id: &str,
        direction: TransferDirection,
        local_path: &str,
        remote_path: &str,
        conflict_policy: ConflictPolicy,
        bytes_total: Option<u64>,
    ) -> Result<TransferSummary, AppError> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO transfer_jobs
             (id, connection_profile_id, direction, local_path, remote_path, conflict_policy, bytes_total, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'created')",
            params![
                job_id,
                profile_id,
                direction.as_str(),
                local_path,
                remote_path,
                conflict_policy.as_str(),
                bytes_total.map(|b| b as i64)
            ],
        )
        .map_err(map_sqlite_err)?;
        self.get_transfer_job(job_id)
    }

    pub fn update_transfer_job(
        &self,
        job_id: &str,
        status: TransferStatus,
        bytes_transferred: u64,
        bytes_total: Option<u64>,
        error_code: Option<AppErrorCode>,
    ) -> Result<(), AppError> {
        let conn = self.connect()?;
        let is_terminal = matches!(
            status,
            TransferStatus::Completed
                | TransferStatus::Failed
                | TransferStatus::Cancelled
                | TransferStatus::Interrupted
        );
        if is_terminal {
            conn.execute(
                "UPDATE transfer_jobs
                 SET status = ?1, bytes_transferred = ?2, bytes_total = COALESCE(?3, bytes_total),
                     error_code = ?4, updated_at = CURRENT_TIMESTAMP, ended_at = CURRENT_TIMESTAMP
                 WHERE id = ?5",
                params![
                    status.as_str(),
                    bytes_transferred as i64,
                    bytes_total.map(|b| b as i64),
                    error_code.map(|c| c.as_str()),
                    job_id
                ],
            )
            .map_err(map_sqlite_err)?;
        } else {
            conn.execute(
                "UPDATE transfer_jobs
                 SET status = ?1, bytes_transferred = ?2, bytes_total = COALESCE(?3, bytes_total),
                     error_code = ?4, updated_at = CURRENT_TIMESTAMP
                 WHERE id = ?5",
                params![
                    status.as_str(),
                    bytes_transferred as i64,
                    bytes_total.map(|b| b as i64),
                    error_code.map(|c| c.as_str()),
                    job_id
                ],
            )
            .map_err(map_sqlite_err)?;
        }
        Ok(())
    }

    pub fn get_transfer_job(&self, job_id: &str) -> Result<TransferSummary, AppError> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT id, connection_profile_id, direction, remote_path, bytes_total, bytes_transferred, status, error_code
             FROM transfer_jobs WHERE id = ?1",
            params![job_id],
            |r| {
                let dir_str: String = r.get(2)?;
                let total_opt: Option<i64> = r.get(4)?;
                let transferred: i64 = r.get(5)?;
                let status_str: String = r.get(6)?;
                let err_str: Option<String> = r.get(7)?;
                Ok(TransferSummary {
                    id: r.get(0)?,
                    connection_profile_id: r.get(1)?,
                    direction: TransferDirection::from_db(&dir_str),
                    remote_path: r.get(3)?,
                    bytes_total: total_opt.map(|n| n.max(0) as u64),
                    bytes_transferred: transferred.max(0) as u64,
                    status: TransferStatus::from_db(&status_str),
                    error_code: err_str.as_deref().and_then(AppErrorCode::from_db),
                })
            },
        )
        .map_err(map_sqlite_err)
    }

    pub fn list_transfers(
        &self,
        profile_id: Option<&str>,
    ) -> Result<Vec<TransferSummary>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_profile_id, direction, remote_path, bytes_total, bytes_transferred, status, error_code
                 FROM transfer_jobs
                 WHERE (?1 IS NULL OR connection_profile_id = ?1)
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 100",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![profile_id], |r| {
                let dir_str: String = r.get(2)?;
                let total_opt: Option<i64> = r.get(4)?;
                let transferred: i64 = r.get(5)?;
                let status_str: String = r.get(6)?;
                let err_str: Option<String> = r.get(7)?;
                Ok(TransferSummary {
                    id: r.get(0)?,
                    connection_profile_id: r.get(1)?,
                    direction: TransferDirection::from_db(&dir_str),
                    remote_path: r.get(3)?,
                    bytes_total: total_opt.map(|n| n.max(0) as u64),
                    bytes_transferred: transferred.max(0) as u64,
                    status: TransferStatus::from_db(&status_str),
                    error_code: err_str.as_deref().and_then(AppErrorCode::from_db),
                })
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;
        Ok(rows)
    }

    pub fn list_layouts(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<LayoutSnapshot>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, workspace_id, name, layout_json, updated_at, version
                 FROM layout_snapshots
                 WHERE (?1 IS NULL OR workspace_id = ?1)
                 ORDER BY updated_at DESC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![workspace_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map_err(map_sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?;

        let mut snapshots = Vec::with_capacity(rows.len());
        for (id, ws_id, name, json_str, updated_at, version) in rows {
            let snapshot: LayoutSnapshotData = serde_json::from_str(&json_str).map_err(|_| {
                AppError::new(
                    AppErrorCode::UnexpectedInternal,
                    "Stored layout snapshot JSON is invalid",
                    false,
                )
            })?;
            snapshots.push(LayoutSnapshot {
                id,
                workspace_id: ws_id,
                name,
                snapshot,
                updated_at,
                version,
            });
        }
        Ok(snapshots)
    }

    pub fn save_layout(&self, input: LayoutSnapshotInput) -> Result<LayoutSnapshot, AppError> {
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Layout snapshot name must be between 1 and 80 characters",
                false,
            ));
        }
        if input.snapshot.version != 1 {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Layout snapshot version must be 1",
                false,
            ));
        }
        let layout_json = serde_json::to_string(&input.snapshot).map_err(|_| {
            AppError::new(
                AppErrorCode::InvalidInput,
                "Could not serialize layout snapshot",
                false,
            )
        })?;

        let conn = self.connect()?;
        let id = match (input.id, input.expected_version) {
            (None, None) => {
                let id = Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO layout_snapshots (id, workspace_id, name, layout_json)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![id, input.workspace_id, name, layout_json],
                )
                .map_err(map_sqlite_err)?;
                id
            }
            (Some(id), Some(expected_version)) => {
                let updated = conn
                    .execute(
                        "UPDATE layout_snapshots
                         SET workspace_id = ?1, name = ?2, layout_json = ?3,
                             updated_at = CURRENT_TIMESTAMP, version = version + 1
                         WHERE id = ?4 AND version = ?5",
                        params![input.workspace_id, name, layout_json, id, expected_version],
                    )
                    .map_err(map_sqlite_err)?;
                if updated == 0 {
                    return Err(version_or_not_found_error(&conn, "layout_snapshots", &id));
                }
                id
            }
            _ => {
                return Err(AppError::new(
                    AppErrorCode::InvalidInput,
                    "Upsert requires both id and expectedVersion for updates, or neither for creation",
                    false,
                ));
            }
        };

        let (id, ws_id, name, json_str, updated_at, version): (
            String,
            Option<String>,
            String,
            String,
            String,
            i64,
        ) = conn
            .query_row(
                "SELECT id, workspace_id, name, layout_json, updated_at, version FROM layout_snapshots WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .map_err(map_sqlite_err)?;
        let snapshot: LayoutSnapshotData = serde_json::from_str(&json_str).map_err(|_| {
            AppError::new(
                AppErrorCode::UnexpectedInternal,
                "Stored layout snapshot JSON is invalid",
                false,
            )
        })?;
        Ok(LayoutSnapshot {
            id,
            workspace_id: ws_id,
            name,
            snapshot,
            updated_at,
            version,
        })
    }
}

fn load_tags_for_host(conn: &Connection, host_id: &str) -> Result<Vec<Tag>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.name, t.updated_at, t.version
             FROM tags t
             JOIN host_tags ht ON ht.tag_id = t.id
             WHERE ht.host_id = ?1
             ORDER BY t.name COLLATE NOCASE ASC",
        )
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map(params![host_id], |r| {
            Ok(Tag {
                id: r.get(0)?,
                name: r.get(1)?,
                updated_at: r.get(2)?,
                version: r.get(3)?,
            })
        })
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;
    Ok(rows)
}

fn load_profiles_for_host(
    conn: &Connection,
    host_id: &str,
) -> Result<Vec<ConnectionProfileSummary>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, port, username, auth_method, credential_ref_id, private_key_path, version, protocol
             FROM connection_profiles
             WHERE host_id = ?1
             ORDER BY created_at ASC",
        )
        .map_err(map_sqlite_err)?;
    let rows = stmt
        .query_map(params![host_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u16>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(map_sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sqlite_err)?;

    let mut out = Vec::with_capacity(rows.len());
    for (id, port, username, auth_str, cred_ref, key_path, version, protocol) in rows {
        let auth_method = AuthMethod::from_db(&auth_str)?;
        let private_key_file_name = key_path.as_deref().and_then(|p| {
            Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToOwned::to_owned)
        });
        out.push(ConnectionProfileSummary {
            id,
            protocol: parse_protocol(&protocol)?,
            port,
            username,
            auth_method,
            has_credential_ref: cred_ref.is_some(),
            credential_ref_id: cred_ref,
            private_key_file_name,
            version,
        });
    }
    Ok(out)
}

fn load_profile_by_id(
    conn: &Connection,
    profile_id: &str,
) -> Result<ConnectionProfileSummary, AppError> {
    let (id, port, username, auth_str, cred_ref, key_path, version, protocol): (
        String,
        u16,
        String,
        String,
        Option<String>,
        Option<String>,
        i64,
        String,
    ) = conn
        .query_row(
            "SELECT id, port, username, auth_method, credential_ref_id, private_key_path, version, protocol
             FROM connection_profiles WHERE id = ?1",
            params![profile_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .map_err(map_sqlite_err)?;

    let auth_method = AuthMethod::from_db(&auth_str)?;
    let private_key_file_name = key_path.as_deref().and_then(|p| {
        Path::new(p)
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned)
    });
    Ok(ConnectionProfileSummary {
        id,
        protocol: parse_protocol(&protocol)?,
        port,
        username,
        auth_method,
        has_credential_ref: cred_ref.is_some(),
        credential_ref_id: cred_ref,
        private_key_file_name,
        version,
    })
}

fn version_or_not_found_error(conn: &Connection, table: &str, id: &str) -> AppError {
    let query = format!("SELECT 1 FROM {table} WHERE id = ?1");
    let exists = conn
        .query_row(&query, params![id], |r| r.get::<_, i32>(0))
        .optional()
        .ok()
        .flatten()
        .is_some();
    if exists {
        AppError::new(
            AppErrorCode::Conflict,
            "Record was modified by another operation (optimistic version mismatch)",
            true,
        )
    } else {
        AppError::new(AppErrorCode::NotFound, "Record not found", false)
    }
}

pub fn map_sqlite_err(err: rusqlite::Error) -> AppError {
    let msg = err.to_string();
    if msg.contains("has a live session") || msg.contains("has an active transfer") {
        return AppError::new(
            AppErrorCode::Conflict,
            "Cannot delete host or profile while a live SSH session or active SFTP transfer exists",
            false,
        );
    }
    if msg.contains("UNIQUE") || msg.contains("FOREIGN KEY") || msg.contains("ABORT") {
        return AppError::new(
            AppErrorCode::Conflict,
            "Database constraint conflict (duplicate name or referenced record)",
            false,
        );
    }
    if msg.contains("CHECK") {
        return AppError::new(
            AppErrorCode::InvalidInput,
            "Input violated database validation constraint",
            false,
        );
    }
    AppError::new(
        AppErrorCode::UnexpectedInternal,
        "Database operation failed",
        false,
    )
}

fn parse_protocol(value: &str) -> Result<Protocol, AppError> {
    match value {
        "ssh" => Ok(Protocol::Ssh),
        "rdp" => Ok(Protocol::Rdp),
        _ => Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Unknown profile protocol",
            false,
        )),
    }
}
