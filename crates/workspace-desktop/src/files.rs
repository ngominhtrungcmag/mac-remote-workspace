mod cwd_sync_ui;
mod local;
mod navigation;
mod review;
mod text_proposal;
mod upload_plan;

use super::session_dock::FilesPin;

use gpui::{
    App, Context, Div, FontWeight, PathPromptOptions, SharedString, Stateful, Window, div,
    prelude::*, px, rgb,
};
use local::{Listing, Request};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use workspace_core::sftp::{
    self, EntryKind, RemoteEntry, SftpClient, TransferQueue, TransferStatus,
    metadata::{ListedEntry, Visit},
};

use super::{
    Desktop, MONO,
    components::{
        ShellIcon, button, button_sm, callout_box, ellipsis_text, empty_state, field_error,
        focus_ring, heading, key_value_row, modal_overlay, page_header, section_tab, state_badge,
        status_pill, text_tooltip,
    },
    home::{Environment, Host, Input, Protocol},
    route,
    theme::{self, StatusTone, t},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct HostTarget {
    name: String,
    address: String,
    port: u16,
    environment: Option<Environment>,
}

impl HostTarget {
    fn from_endpoint(address: &str, port: u16) -> Self {
        let address = address.trim().to_owned();
        Self {
            name: format!("{address}:{port}"),
            address,
            port,
            environment: None,
        }
    }

    fn from_host(host: &Host) -> Self {
        Self {
            name: host.profile.name.clone(),
            address: host.profile.address.clone(),
            port: host.profile.port,
            environment: Some(host.profile.environment),
        }
    }

    fn endpoint(&self) -> String {
        format!("{}:{}", self.address, self.port)
    }

    fn same_endpoint(&self, other: &Self) -> bool {
        self.port == other.port && self.address.eq_ignore_ascii_case(&other.address)
    }

    fn is_production(&self) -> bool {
        self.environment == Some(Environment::Production)
    }

    fn display_label(&self) -> String {
        let endpoint = self.endpoint();
        if self.name.is_empty()
            || self.name.eq_ignore_ascii_case(&endpoint)
            || self.name.eq_ignore_ascii_case(&self.address)
        {
            endpoint
        } else {
            format!("{} ({endpoint})", self.name)
        }
    }

    fn switch_label(&self, user: Option<&str>) -> String {
        match user {
            Some(user) => format!("{user} · {}", self.display_label()),
            None => self.display_label(),
        }
    }
}

fn remote_plan(
    hosts: Result<Vec<Host>, &'static str>,
    id: Option<&str>,
    endpoint: &workspace_core::ssh::Endpoint,
    user: &str,
    pin: Option<&FilesPin>,
) -> Result<route::Plan, &'static str> {
    let hosts = hosts?;
    if let Some(pin) = pin {
        pin.validate(&hosts, id, endpoint.address(), endpoint.port(), user)?;
    }
    route::plan(Ok(hosts), id, id.is_some(), endpoint, user)
}

/// Blocking: resolves the saved route, requires every key already trusted, lists.
fn open_remote(
    id: Option<String>,
    endpoint: sftp::Endpoint,
    user: &str,
    path: &str,
    pin: Option<FilesPin>,
) -> Result<(Arc<SftpClient>, Vec<ListedEntry>), String> {
    let fail = |error| route::explain(error).to_owned();
    let store = super::home::ssh_trust_directory().map_err(fail)?;
    let target =
        workspace_core::ssh::Endpoint::new(&endpoint.address, endpoint.port).map_err(fail)?;
    // The worker re-reads the same snapshot it validates and plans against,
    // before any trust probe or SFTP process.
    let plan = remote_plan(
        super::home::saved_hosts(),
        id.as_deref(),
        &target,
        user,
        pin.as_ref(),
    )
    .map_err(fail)?;
    let chain = route::trusted(route::verify(
        &target,
        user,
        plan.chain,
        route::probe(&store, &Default::default()),
    ))?;
    let sftp_error = |error| {
        format!(
            "{}{}",
            format_sftp_error(error),
            route::batch_limits(&plan.options)
        )
    };
    let mut client =
        SftpClient::new(endpoint, user, target.known_hosts_file(&store)).map_err(sftp_error)?;
    if let Some(identity) = &plan.identity {
        client = client.with_identity_file(identity).map_err(sftp_error)?;
    }
    if let Some(chain) = &chain {
        client = client.with_proxy_jumps(&store, chain).map_err(sftp_error)?;
    }
    let entries = client.list_detailed(path).map_err(sftp_error)?;
    Ok((Arc::new(client), entries))
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Pane {
    #[default]
    Local,
    Remote,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum QueueFilter {
    #[default]
    All,
    Active,
    Completed,
    Failed,
}

#[derive(Clone)]
struct TransferContext {
    client: Arc<SftpClient>,
    host: HostTarget,
    kind: sftp::TransferKind,
    source: String,
    destination: String,
    /// Listed size of a regular file being downloaded.
    size: Option<u64>,
}

#[derive(Clone)]
enum OverwriteAction {
    Transfer(TransferContext),
    Rename {
        client: Arc<SftpClient>,
        from: String,
        to: String,
        current_dir: String,
        generation: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverwriteKind {
    Download,
    Upload,
    Rename,
}

impl From<sftp::TransferKind> for OverwriteKind {
    fn from(kind: sftp::TransferKind) -> Self {
        match kind {
            sftp::TransferKind::Download => Self::Download,
            sftp::TransferKind::Upload => Self::Upload,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OverwritePromptCopy {
    warns_production: bool,
    title: String,
    summary: String,
    host_row_label: &'static str,
    ack_label: String,
}

fn overwrite_prompt_copy(
    kind: OverwriteKind,
    name: &str,
    host: &HostTarget,
    vi: bool,
) -> OverwritePromptCopy {
    let host_label = host.display_label();
    let warns_production = kind != OverwriteKind::Download && host.is_production();
    let title = if vi {
        format!("Ghi đè \"{name}\"?")
    } else {
        format!("Overwrite \"{name}\"?")
    };
    let (summary, host_row_label, ack_label) = match kind {
        OverwriteKind::Download => (
            if vi {
                format!(
                    "Tệp cục bộ trên máy Mac này sẽ bị thay bằng bản tải từ {host_label}. Mặc định là giữ tệp cục bộ."
                )
            } else {
                format!(
                    "The local file on this Mac will be replaced with the download from {host_label}. The default is to keep the local file."
                )
            },
            if vi {
                "Máy chủ nguồn"
            } else {
                "Source host"
            },
            if vi {
                "Tôi hiểu tệp cục bộ trên máy Mac này sẽ bị thay thế vĩnh viễn.".to_owned()
            } else {
                "I understand the local file on this Mac will be permanently replaced.".to_owned()
            },
        ),
        OverwriteKind::Upload | OverwriteKind::Rename => (
            if warns_production {
                if vi {
                    format!(
                        "Thao tác này ghi đè vĩnh viễn tệp trên máy chủ Production {host_label}. Mặc định là giữ tệp hiện có."
                    )
                } else {
                    format!(
                        "This permanently overwrites the remote file on Production host {host_label}. The default is to keep the existing file."
                    )
                }
            } else if vi {
                format!(
                    "Tệp đích trên {host_label} đã tồn tại và sẽ bị thay thế. Mặc định là giữ tệp hiện có."
                )
            } else {
                format!(
                    "The destination file on {host_label} already exists and will be replaced. The default is to keep the existing file."
                )
            },
            if vi {
                "Máy chủ đích"
            } else {
                "Target host"
            },
            if warns_production {
                if vi {
                    format!(
                        "Tôi hiểu tệp trên máy chủ Production ({host_label}) sẽ bị ghi đè vĩnh viễn."
                    )
                } else {
                    format!(
                        "I understand the file on Production host ({host_label}) will be permanently overwritten."
                    )
                }
            } else if vi {
                format!("Tôi hiểu tệp hiện có trên {host_label} sẽ bị thay thế vĩnh viễn.")
            } else {
                format!(
                    "I understand the existing file on {host_label} will be permanently replaced."
                )
            },
        ),
    };
    OverwritePromptCopy {
        warns_production,
        title,
        summary,
        host_row_label,
        ack_label,
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum SafetyDialog {
    SwitchHostConfirm {
        current: HostTarget,
        next: HostTarget,
        next_host_id: Option<String>,
        username: Option<String>,
        active_count: usize,
    },
    OverwriteConfirm {
        kind: OverwriteKind,
        source: String,
        destination: String,
        name: String,
        host: HostTarget,
        acknowledged: bool,
    },
    ConfirmDelete {
        review: review::Confirmation,
    },
    Rename {
        review: review::Confirmation,
    },
}

#[derive(Default)]
pub(super) struct Screen {
    pane: Pane,
    transfers: bool,
    queue_filter: QueueFilter,
    local: Option<Listing>,
    loading: bool,
    error: Option<&'static str>,
    retry: Option<Request>,
    sftp_host: Option<gpui::Entity<Input>>,
    sftp_user: Option<gpui::Entity<Input>>,
    sftp_path: Option<gpui::Entity<Input>>,
    sftp_name: Option<gpui::Entity<Input>>,
    rename_input: Option<gpui::Entity<Input>>,
    rename_error: Option<String>,
    delete_cancel_focus: Option<gpui::FocusHandle>,
    mutation_review_revision: u64,
    sftp: Option<Arc<SftpClient>>,
    host_generation: u64,
    active_host: Option<HostTarget>,
    /// The saved host this screen was last opened for; picks its route.
    host_id: Option<String>,
    /// In-memory context for a separate dock-initiated connection.
    dock_pin: Option<FilesPin>,
    session_user: Option<String>,
    transfer_hosts: HashMap<u64, HostTarget>,
    transfer_contexts: HashMap<u64, TransferContext>,
    prompted_collisions: HashSet<u64>,
    pending_overwrite: Option<OverwriteAction>,
    remote_entries: Option<Vec<RemoteEntry>>,
    remote_path: String,
    remote_loading: bool,
    remote_error: Option<String>,
    remote_notice: Option<String>,
    remote_selected: Option<RemoteEntry>,
    safety_dialog: Option<SafetyDialog>,
    transfer_queue: Arc<TransferQueue>,
    upload_plan: upload_plan::State,
    navigation: navigation::State,
    text_proposal: text_proposal::State,
    cwd_sync: cwd_sync_ui::State,
    queue_refreshing: bool,
    local_filter: Option<gpui::Entity<Input>>,
    remote_filter: Option<gpui::Entity<Input>>,
}

impl Screen {
    fn accept_generation(&self, generation: u64) -> bool {
        self.host_generation == generation
    }

    pub(super) fn active_transfer_count(&self) -> usize {
        self.transfer_queue
            .snapshot()
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Queued | TransferStatus::Running))
            .count()
    }

    fn needs_host_switch(&self, next: &HostTarget) -> bool {
        match &self.active_host {
            Some(current) => !current.same_endpoint(next),
            None => self.sftp.is_some() || self.remote_entries.is_some() || self.remote_loading,
        }
    }

    fn needs_host_switch_with_id(&self, next: &HostTarget, next_host_id: Option<&str>) -> bool {
        self.needs_host_switch(next)
            || (self.active_host.is_some() && self.host_id.as_deref() != next_host_id)
            || self.active_host.as_ref().is_some_and(|current| {
                current.environment.is_some()
                    && next.environment.is_some()
                    && current.environment != next.environment
            })
    }

    #[cfg(test)]
    fn request_host_switch_state(
        &mut self,
        target: HostTarget,
        username: Option<String>,
        active_transfers: usize,
    ) -> bool {
        let host_id = self.host_id.clone();
        self.request_host_switch_state_with_id(target, host_id, username, active_transfers)
    }

    fn request_host_switch_state_with_id(
        &mut self,
        target: HostTarget,
        next_host_id: Option<String>,
        username: Option<String>,
        active_transfers: usize,
    ) -> bool {
        let account_changed = self
            .session_user
            .as_ref()
            .zip(username.as_ref())
            .is_some_and(|(current, next)| current != next);
        if account_changed || self.needs_host_switch_with_id(&target, next_host_id.as_deref()) {
            if active_transfers > 0 {
                let current = self
                    .active_host
                    .clone()
                    .unwrap_or_else(|| HostTarget::from_endpoint("unknown", 22));
                self.safety_dialog = Some(SafetyDialog::SwitchHostConfirm {
                    current,
                    next: target,
                    next_host_id,
                    username,
                    active_count: active_transfers,
                });
                self.transfers = false;
                return false;
            }
            self.host_id = next_host_id;
            self.reset_remote_session_for_host(target);
            return true;
        }
        if self.sftp.is_none() && self.remote_entries.is_none() && !self.remote_loading {
            self.host_id = next_host_id;
            self.reset_remote_session_for_host(target);
            return true;
        }
        // Same connected host: preserve browsing state, enrich display metadata if known.
        if let Some(current) = &mut self.active_host {
            if current.environment.is_none() && target.environment.is_some() {
                current.environment = target.environment;
            }
            if current.name == current.endpoint() && target.name != target.endpoint() {
                current.name = target.name;
            }
        }
        self.transfers = false;
        false
    }

    fn reset_remote_session_for_host(&mut self, target: HostTarget) {
        self.dock_pin = None;
        self.session_user = None;
        self.invalidate_upload_scope();
        self.navigation.clear_remote();
        self.text_proposal.dismiss();
        self.cwd_sync.clear();
        self.host_generation = self.host_generation.wrapping_add(1);
        // Drop the browser's SftpClient handle without cancelling it so already-queued
        // transfers for the previous host keep running cleanly against that host.
        self.sftp = None;
        self.remote_entries = None;
        self.remote_path = "/".into();
        self.remote_loading = false;
        self.remote_error = None;
        self.remote_notice = None;
        self.remote_selected = None;
        self.safety_dialog = None;
        self.pending_overwrite = None;
        self.rename_input = None;
        self.rename_error = None;
        self.active_host = Some(target);
        self.transfers = false;
    }

    fn apply_host_switch(
        &mut self,
        target: HostTarget,
        next_host_id: Option<String>,
        username: Option<&str>,
        cx: &mut Context<Desktop>,
    ) {
        let endpoint = target.endpoint();
        self.host_id = next_host_id;
        self.reset_remote_session_for_host(target);
        self.sync_inputs_for_host(&endpoint, username, cx);
        cx.notify();
    }

    fn sync_inputs_for_host(
        &mut self,
        endpoint: &str,
        username: Option<&str>,
        cx: &mut Context<Desktop>,
    ) {
        if let Some(input) = &self.sftp_host {
            input.update(cx, |input, cx| {
                input.prefill(endpoint.to_owned());
                cx.notify();
            });
        }
        if let Some(input) = &self.sftp_user {
            input.update(cx, |input, cx| {
                input.prefill(username.unwrap_or("").to_owned());
                cx.notify();
            });
        }
        if let Some(input) = &self.sftp_path {
            input.update(cx, |input, cx| {
                input.prefill("/".into());
                cx.notify();
            });
        }
        if let Some(input) = &self.sftp_name {
            input.update(cx, |input, cx| {
                input.prefill(String::new());
                cx.notify();
            });
        }
        if let Some(input) = &self.remote_filter {
            input.update(cx, |input, cx| {
                input.prefill(String::new());
                cx.notify();
            });
        }
    }

    fn disconnect_sftp(&mut self, cx: &mut Context<Desktop>) {
        self.session_user = None;
        self.invalidate_upload_scope();
        self.navigation.clear_remote();
        self.text_proposal.dismiss();
        self.cwd_sync.clear();
        self.host_generation = self.host_generation.wrapping_add(1);
        self.sftp = None;
        self.remote_entries = None;
        self.remote_path = "/".into();
        self.remote_loading = false;
        self.remote_error = None;
        self.remote_notice = None;
        self.remote_selected = None;
        self.safety_dialog = None;
        self.pending_overwrite = None;
        self.rename_input = None;
        self.rename_error = None;
        if let Some(input) = &self.sftp_path {
            input.update(cx, |input, cx| {
                input.value = "/".into();
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Never silently reuse or dismantle an existing independent SFTP
    /// connection or transfer. The user can finish/disconnect in Files first.
    pub(super) fn can_prepare_dock(&self) -> bool {
        self.sftp.is_none()
            && self.remote_entries.is_none()
            && !self.remote_loading
            && !self.has_safety_dialog()
            && self.active_transfer_count() == 0
    }

    pub(super) fn prepare_dock(&mut self, pin: FilesPin, cx: &mut Context<Desktop>) -> bool {
        if !self.can_prepare_dock() {
            return false;
        }
        // A successful preflight guarantees no active client or transfer.
        // Apply the exact target directly rather than asking the ordinary
        // prefill path (which may leave an unrelated dialog or target intact).
        let target = HostTarget::from_host(&pin.host);
        self.apply_host_switch(target, Some(pin.host.id.clone()), Some(&pin.user), cx);
        self.dock_pin = Some(pin);
        cx.notify();
        true
    }

    pub(super) fn prefill_from_host(
        &mut self,
        host: &Host,
        username: Option<&str>,
        cx: &mut Context<Desktop>,
    ) {
        let saved = host.revision != 0;
        let target = if saved {
            HostTarget::from_host(host)
        } else {
            HostTarget::from_endpoint(&host.profile.address, host.profile.port)
        };
        let next_host_id = saved.then(|| host.id.clone());
        let endpoint = target.endpoint();
        let user = username.map(str::trim).filter(|u| !u.is_empty());
        let active_transfers = self.active_transfer_count();
        if self.request_host_switch_state_with_id(
            target,
            next_host_id,
            user.map(str::to_owned),
            active_transfers,
        ) {
            self.sync_inputs_for_host(&endpoint, user, cx);
        } else if let Some(user) = user
            && self.safety_dialog.is_none()
            && let Some(input) = &self.sftp_user
        {
            input.update(cx, |input, cx| {
                input.prefill(user.to_owned());
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(super) fn has_safety_dialog(&self) -> bool {
        self.safety_dialog.is_some() || self.upload_plan.open || self.text_proposal.open
    }

    pub(super) fn dismiss_safety_dialog(&mut self, cx: &mut Context<Desktop>) -> bool {
        let dismissed = self.dismiss_safety_dialog_state();
        if dismissed {
            cx.notify();
        }
        dismissed
    }

    fn dismiss_safety_dialog_state(&mut self) -> bool {
        if self.text_proposal.dismiss() {
            return true;
        }
        if self.upload_plan.dismiss(&self.transfer_queue) {
            return true;
        }
        if self.safety_dialog.take().is_some() {
            self.pending_overwrite = None;
            self.rename_input = None;
            self.rename_error = None;
            true
        } else {
            false
        }
    }

    fn open_overwrite_confirm(
        &mut self,
        kind: OverwriteKind,
        source: String,
        destination: String,
        host: HostTarget,
        action: Option<OverwriteAction>,
    ) {
        let name = file_basename(&destination).to_owned();
        self.safety_dialog = Some(SafetyDialog::OverwriteConfirm {
            kind,
            source,
            destination,
            name,
            host,
            acknowledged: false,
        });
        self.pending_overwrite = action;
    }

    fn detect_collision_for_prompt(&mut self, snapshots: &[sftp::TransferSnapshot]) -> bool {
        if self.has_safety_dialog() {
            return false;
        }
        for transfer in snapshots {
            if matches!(
                transfer.status,
                TransferStatus::Failed(sftp::Error::Collision)
            ) && !self.prompted_collisions.contains(&transfer.id)
                && !self.transfer_queue.is_reviewed(transfer.id)
            {
                self.prompted_collisions.insert(transfer.id);
                let context = self.transfer_contexts.get(&transfer.id).cloned();
                let host = context
                    .as_ref()
                    .map(|ctx| ctx.host.clone())
                    .or_else(|| self.transfer_hosts.get(&transfer.id).cloned())
                    .or_else(|| self.active_host.clone())
                    .unwrap_or_else(|| HostTarget::from_endpoint("unknown", 22));
                self.open_overwrite_confirm(
                    OverwriteKind::from(transfer.kind),
                    transfer.source.clone(),
                    transfer.destination.clone(),
                    host,
                    context.map(OverwriteAction::Transfer),
                );
                return true;
            }
        }
        false
    }

    fn reopen_collision_prompt(&mut self, transfer_id: u64, cx: &mut Context<Desktop>) {
        let Some(context) = self.transfer_contexts.get(&transfer_id).cloned() else {
            return;
        };
        self.open_overwrite_confirm(
            OverwriteKind::from(context.kind),
            context.source.clone(),
            context.destination.clone(),
            context.host.clone(),
            Some(OverwriteAction::Transfer(context)),
        );
        cx.notify();
    }

    /// Queue a transfer again with the client, and so the host, route and key,
    /// that it was first queued with, whatever host is being browsed now.
    fn enqueue_context(
        &mut self,
        context: &TransferContext,
        policy: sftp::ConflictPolicy,
    ) -> Result<u64, sftp::Error> {
        let client = context.client.clone();
        let id = match context.kind {
            sftp::TransferKind::Download => self.transfer_queue.enqueue_download(
                client,
                &context.source,
                std::path::Path::new(&context.destination),
                policy,
            ),
            sftp::TransferKind::Upload => self.transfer_queue.enqueue_upload(
                client,
                std::path::Path::new(&context.source),
                &context.destination,
                policy,
            ),
        }?;
        self.transfer_hosts.insert(id, context.host.clone());
        self.transfer_contexts.insert(id, context.clone());
        Ok(id)
    }

    fn can_retry(&self, transfer: &sftp::TransferSnapshot) -> bool {
        matches!(
            transfer.status,
            TransferStatus::Failed(sftp::Error::Timeout | sftp::Error::Remote)
        ) && self.transfer_contexts.contains_key(&transfer.id)
    }

    /// Never overwrites: a destination that now exists asks again.
    fn requeue_failed(
        &mut self,
        failed: &sftp::TransferSnapshot,
    ) -> Option<Result<(u64, HostTarget), sftp::Error>> {
        if !self.can_retry(failed) {
            return None;
        }
        let id = failed.id;
        let context = self.transfer_contexts.get(&id)?.clone();
        let result = self.enqueue_context(&context, sftp::ConflictPolicy::Reject);
        if result.is_ok() {
            // One retry per failed row; the new row carries the context.
            self.transfer_contexts.remove(&id);
        }
        Some(result.map(|new_id| (new_id, context.host)))
    }

    fn retry_transfer(&mut self, id: u64, cx: &mut Context<Desktop>) {
        let rows = self.transfer_queue.snapshot();
        let Some(failed) = rows.iter().find(|row| row.id == id) else {
            return;
        };
        match self.requeue_failed(failed) {
            Some(Ok((new_id, host))) => {
                let label = host.display_label();
                self.remote_error = None;
                self.remote_notice = Some(if theme::is_vi() {
                    format!("Đang thử lại trên {label} ({new_id}).")
                } else {
                    format!("Retrying on {label} ({new_id}).")
                });
                self.schedule_queue_refresh(cx);
            }
            Some(Err(error)) => self.remote_error = Some(format_sftp_error(error).to_owned()),
            None => {}
        }
        cx.notify();
    }

    /// Newest first, with the listed size filled in while a download runs.
    fn queue_rows(&self) -> Vec<sftp::TransferSnapshot> {
        let mut rows = self.transfer_queue.snapshot();
        rows.reverse();
        for row in &mut rows {
            if row.kind == sftp::TransferKind::Download && row.total_bytes.is_none() {
                row.total_bytes = self
                    .transfer_contexts
                    .get(&row.id)
                    .and_then(|context| context.size);
            }
        }
        rows
    }

    fn execute_confirmed_overwrite(&mut self, cx: &mut Context<Desktop>) {
        let confirmed = matches!(
            self.safety_dialog,
            Some(SafetyDialog::OverwriteConfirm {
                acknowledged: true,
                ..
            })
        );
        if !confirmed {
            return;
        }
        self.safety_dialog = None;
        let Some(action) = self.pending_overwrite.take() else {
            cx.notify();
            return;
        };
        match action {
            OverwriteAction::Transfer(ctx) => {
                let result = self.enqueue_context(&ctx, sftp::ConflictPolicy::Replace);
                match result {
                    Ok(id) => {
                        self.remote_error = None;
                        self.remote_notice = Some(if theme::is_vi() {
                            format!(
                                "Đang chạy lại với chế độ ghi đè trên {} ({id}).",
                                ctx.host.display_label()
                            )
                        } else {
                            format!(
                                "Retrying with overwrite on {} ({id}).",
                                ctx.host.display_label()
                            )
                        });
                        self.schedule_queue_refresh(cx);
                    }
                    Err(error) => {
                        self.remote_error = Some(format_sftp_error(error).to_owned());
                    }
                }
            }
            OverwriteAction::Rename {
                client,
                from,
                to,
                current_dir,
                generation,
            } => {
                if !self.accept_generation(generation) {
                    cx.notify();
                    return;
                }
                self.remote_loading = true;
                self.remote_error = None;
                cx.spawn(async move |view, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(
                            async move { client.rename(&from, &to, sftp::ConflictPolicy::Replace) },
                        )
                        .await;
                    let _ = view.update(cx, |desktop, cx| {
                        let files = &mut desktop.files;
                        if !files.accept_generation(generation) {
                            return;
                        }
                        files.remote_loading = false;
                        match result {
                            Ok(()) => {
                                files.remote_notice = Some(
                                    t(
                                        "Remote item renamed (existing target replaced).",
                                        "Đã đổi tên mục từ xa (đã thay thế tệp đích).",
                                    )
                                    .into(),
                                );
                                files.load_remote_path(current_dir, cx);
                            }
                            Err(error) => {
                                files.remote_error = Some(format_sftp_error(error).to_owned());
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    pub(super) fn has_marked_text(&self, cx: &Context<Desktop>) -> bool {
        [
            &self.sftp_host,
            &self.sftp_user,
            &self.sftp_path,
            &self.sftp_name,
            &self.local_filter,
            &self.remote_filter,
            &self.rename_input,
            &self.text_proposal.edit,
        ]
        .into_iter()
        .flatten()
        .any(|input| input.read(cx).has_marked_text())
    }

    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        Self {
            pane: Pane::default(),
            transfers: false,
            queue_filter: QueueFilter::All,
            local: None,
            loading: false,
            error: None,
            retry: None,
            sftp_host: Some(cx.new(|cx| {
                Input::new("host:port", String::new(), 253, cx).with_placeholder_vi("máy-chủ:cổng")
            })),
            sftp_user: Some(cx.new(|cx| {
                Input::new("username", String::new(), 64, cx).with_placeholder_vi("tên đăng nhập")
            })),
            sftp_path: Some(cx.new(|cx| Input::new("/", "/".into(), 4096, cx))),
            sftp_name: Some(cx.new(|cx| {
                Input::new("name", String::new(), 255, cx).with_placeholder_vi("tên mới")
            })),
            rename_input: None,
            rename_error: None,
            delete_cancel_focus: Some(cx.focus_handle().tab_stop(true)),
            mutation_review_revision: 0,
            sftp: None,
            host_generation: 0,
            active_host: None,
            host_id: None,
            dock_pin: None,
            session_user: None,
            transfer_hosts: HashMap::new(),
            transfer_contexts: HashMap::new(),
            prompted_collisions: HashSet::new(),
            pending_overwrite: None,
            remote_entries: None,
            remote_path: "/".into(),
            remote_loading: false,
            remote_error: None,
            remote_notice: None,
            remote_selected: None,
            safety_dialog: None,
            transfer_queue: Arc::new(TransferQueue::new()),
            upload_plan: upload_plan::State::default(),
            navigation: navigation::State::default(),
            text_proposal: text_proposal::State::default(),
            cwd_sync: cwd_sync_ui::State::default(),
            queue_refreshing: false,
            local_filter: {
                let input = cx.new(|cx| {
                    Input::new("Filter local files", String::new(), 120, cx)
                        .with_placeholder_vi("Lọc tệp cục bộ")
                });
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                Some(input)
            },
            remote_filter: {
                let input = cx.new(|cx| {
                    Input::new("Filter remote files", String::new(), 120, cx)
                        .with_placeholder_vi("Lọc tệp từ xa")
                });
                cx.observe(&input, |this, _, cx| {
                    this.files.remote_selected = None;
                    this.files.navigation.deselect();
                    this.files.text_proposal.dismiss();
                    cx.notify();
                })
                .detach();
                Some(input)
            },
        }
    }

    fn connect_sftp(&mut self, inventory: &[Host], cx: &mut Context<Desktop>) {
        if self.remote_loading {
            return;
        }
        let Some((sftp_host, sftp_user, sftp_path)) = self
            .sftp_host
            .as_ref()
            .zip(self.sftp_user.as_ref())
            .zip(self.sftp_path.as_ref())
            .map(|((host, user), path)| (host, user, path))
        else {
            return;
        };
        let host = sftp_host.read(cx).value.trim().to_owned();
        let user = sftp_user.read(cx).value.trim().to_owned();
        // Preserve literal spaces in path operands. Unsafe/ambiguous input
        // never silently becomes a different path.
        let path_input = sftp_path.read(cx);
        if path_input.has_marked_text() {
            return;
        }
        let path = if path_input.value.is_empty() {
            "/"
        } else {
            &path_input.value
        };
        let Some(path) = navigation::safe_path(path) else {
            self.remote_error = Some(
                t(
                    "Enter a valid absolute remote path.",
                    "Nhập đường dẫn từ xa tuyệt đối hợp lệ.",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        let (address, port) = match host.rsplit_once(':') {
            Some((address, port)) if !address.is_empty() => {
                (address.to_owned(), port.parse::<u16>().unwrap_or(0))
            }
            _ => (host, 22),
        };
        let endpoint = match sftp::Endpoint::new(&address, port) {
            Ok(endpoint) => endpoint,
            Err(_) => {
                self.remote_error = Some(
                    t(
                        "Enter a valid host and port.",
                        "Nhập máy chủ và cổng hợp lệ.",
                    )
                    .into(),
                );
                return;
            }
        };
        if workspace_core::ssh::validate_user(&user).is_err() {
            self.remote_error = Some(
                t(
                    "Enter a valid SSH username.",
                    "Nhập tên đăng nhập SSH hợp lệ.",
                )
                .into(),
            );
            return;
        }
        if let Some(pin) = &self.dock_pin
            && let Err(error) = pin.validate(
                inventory,
                self.host_id.as_deref(),
                &endpoint.address,
                endpoint.port,
                &user,
            )
        {
            self.remote_error = Some(error.into());
            cx.notify();
            return;
        }
        if self.active_host.as_ref().is_some_and(|active| {
            !active.same_endpoint(&HostTarget::from_endpoint(&endpoint.address, endpoint.port))
        }) {
            self.host_id = None;
        }
        self.session_user = Some(user.clone());
        let target = self
            .host_id
            .as_deref()
            .and_then(|id| {
                inventory.iter().find(|item| {
                    item.profile.protocol == Protocol::Ssh
                        && item.id == id
                        && item.profile.port == endpoint.port
                        && item.profile.address.eq_ignore_ascii_case(&endpoint.address)
                })
            })
            .or_else(|| {
                inventory.iter().find(|item| {
                    item.profile.protocol == Protocol::Ssh
                        && item.profile.port == endpoint.port
                        && item.profile.address.eq_ignore_ascii_case(&endpoint.address)
                })
            })
            .map(HostTarget::from_host)
            .or_else(|| {
                self.active_host.clone().filter(|cur| {
                    cur.same_endpoint(&HostTarget::from_endpoint(&endpoint.address, endpoint.port))
                })
            })
            .unwrap_or_else(|| HostTarget::from_endpoint(&endpoint.address, endpoint.port));
        self.invalidate_upload_scope();
        self.navigation.clear_remote();
        self.text_proposal.dismiss();
        self.cwd_sync.clear();
        self.host_generation = self.host_generation.wrapping_add(1);
        let generation = self.host_generation;
        self.active_host = Some(target);
        self.sftp = None;
        self.remote_entries = None;
        self.remote_selected = None;
        self.remote_loading = true;
        self.remote_error = None;
        self.remote_notice = None;
        let id = self.host_id.clone();
        let pin = self.dock_pin.clone();
        let requested_path = path.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { open_remote(id, endpoint, &user, &path, pin) })
                .await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                if !files.accept_generation(generation) {
                    return;
                }
                files.remote_loading = false;
                match result {
                    Ok((client, entries)) => {
                        files.sftp = Some(client);
                        files.finish_listing(entries, requested_path.clone(), Visit::New, true);
                        if let Some(input) = &files.sftp_path {
                            input.update(cx, |input, cx| {
                                input.prefill(requested_path);
                                cx.notify();
                            });
                        }
                        files.remote_error = None;
                        files.pane = Pane::Remote;
                    }
                    Err(error) => files.remote_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_sftp(&mut self, cx: &mut Context<Desktop>) {
        self.navigate_remote(self.remote_path.clone(), Visit::New, cx);
    }

    fn load_remote_path(&mut self, path: String, cx: &mut Context<Desktop>) {
        self.navigate_remote(path, Visit::New, cx);
    }

    fn navigate_remote(&mut self, path: String, visit: Visit, cx: &mut Context<Desktop>) {
        if self.remote_loading || self.has_safety_dialog() {
            return;
        }
        let (Some(client), Some(scope)) = (self.sftp.clone(), self.navigation_scope()) else {
            return;
        };
        let Some(path) = navigation::safe_path(&path) else {
            self.remote_error = Some(
                t(
                    "Enter a valid absolute remote path.",
                    "Nhập đường dẫn từ xa tuyệt đối hợp lệ.",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        if self.remote_path != path {
            self.invalidate_upload_scope();
        }
        self.cwd_sync.clear();
        self.remote_loading = true;
        self.remote_error = None;
        self.navigation.retry = None;
        self.navigation.deselect();
        self.remote_selected = None;
        let worker_scope = scope.clone();
        let worker_path = path.clone();
        let lease = self.navigation.begin_loading();
        let task = cx.background_executor().spawn(async move {
            if lease.load(std::sync::atomic::Ordering::Acquire) {
                return Err((false, "Browsing request cancelled.".to_owned()));
            }
            worker_scope
                .validate_route(&client)
                .map_err(|error| (true, error))?;
            client
                .list_detailed_with_cancellation(&worker_path, lease)
                .map_err(|error| (false, format_sftp_error(error).to_owned()))
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                if files.navigation_scope().as_ref() != Some(&scope) {
                    return;
                }
                files.remote_loading = false;
                files.navigation.cancel_loading();
                match result {
                    Ok(entries) => files.finish_listing(entries, path.clone(), visit, false),
                    Err((true, error)) => {
                        // Changed host/route metadata revokes this browsing scope.
                        files.disconnect_sftp(cx);
                        files.remote_error = Some(error);
                        cx.notify();
                        return;
                    }
                    Err((false, error)) => {
                        // Keep the last successful path and entries together;
                        // denied/failed navigation may not re-label old rows.
                        files.remote_error = Some(error);
                        files.navigation.retry = Some((path, visit));
                    }
                }
                let current = files.remote_path.clone();
                if let Some(input) = &files.sftp_path {
                    input.update(cx, |input, cx| {
                        input.prefill(current);
                        cx.notify();
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remote_parent(&mut self, cx: &mut Context<Desktop>) {
        let Some(parent) = remote_parent_path(&self.remote_path) else {
            return;
        };
        self.load_remote_path(parent, cx);
    }

    fn schedule_queue_refresh(&mut self, cx: &mut Context<Desktop>) {
        if self.queue_refreshing {
            return;
        }
        self.queue_refreshing = true;
        cx.spawn(async move |view, cx| {
            // Until nothing is active (or the view is gone): long transfers need progress too.
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let active = view
                    .update(cx, |desktop, cx| {
                        let snapshots = desktop.files.transfer_queue.snapshot();
                        desktop.files.detect_collision_for_prompt(&snapshots);
                        let active = snapshots.iter().any(|transfer| {
                            matches!(
                                transfer.status,
                                TransferStatus::Queued | TransferStatus::Running
                            )
                        });
                        cx.notify();
                        active
                    })
                    .unwrap_or(false);
                if !active {
                    break;
                }
            }
            let _ = view.update(cx, |desktop, cx| {
                desktop.files.queue_refreshing = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_transfer(&mut self, id: u64, cx: &mut Context<Desktop>) {
        if self.transfer_queue.cancel(id) {
            self.remote_notice = Some(cancellation_notice(id, theme::is_vi()));
            self.schedule_queue_refresh(cx);
            cx.notify();
        }
    }

    fn cancel_active_transfers(&self) {
        // A screen can be dropped while a transfer subprocess is still active.
        // Wait for workers to publish a terminal state so the subprocess has a
        // chance to observe cancellation before its owning queue is released.
        let _ = self
            .transfer_queue
            .cancel_all_and_wait(Duration::from_secs(2));
    }

    fn download_remote(&mut self, cx: &mut Context<Desktop>) {
        if self.remote_loading || self.has_safety_dialog() {
            return;
        }
        let (Some(client), Some(entry)) = (self.sftp.clone(), self.remote_selected.clone()) else {
            return;
        };
        if entry.kind == EntryKind::Directory {
            return;
        }
        let generation = self.host_generation;
        let host = self.active_host.clone();
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let response = cx.prompt_for_new_path(&directory, Some(&entry.name));
        self.remote_loading = true;
        self.remote_error = None;
        self.remote_notice = None;
        cx.spawn(async move |view, cx| {
            let picked = response.await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                if !files.accept_generation(generation) {
                    return;
                }
                files.remote_loading = false;
                match picked {
                    Ok(Ok(Some(path))) => match files.transfer_queue.enqueue_download(
                        client.clone(),
                        &entry.path,
                        &path,
                        sftp::ConflictPolicy::Reject,
                    ) {
                        Ok(id) => {
                            if let Some(host) = host {
                                files.transfer_hosts.insert(id, host.clone());
                                files.transfer_contexts.insert(
                                    id,
                                    TransferContext {
                                        client,
                                        host,
                                        kind: sftp::TransferKind::Download,
                                        source: entry.path.clone(),
                                        destination: path.to_string_lossy().into_owned(),
                                        size: (entry.kind == EntryKind::File).then_some(entry.size),
                                    },
                                );
                            }
                            files.remote_notice = Some(if theme::is_vi() {
                                format!("Đã xếp hàng tải xuống ({id}).")
                            } else {
                                format!("Download queued ({id}).")
                            });
                            files.schedule_queue_refresh(cx);
                        }
                        Err(error) => {
                            files.remote_error = Some(format_sftp_error(error).to_owned());
                        }
                    },
                    Ok(Ok(None)) => {}
                    _ => {
                        files.remote_error = Some(format_sftp_error(sftp::Error::Local).to_owned())
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn upload_local(&mut self, cx: &mut Context<Desktop>) {
        if self.remote_loading || self.has_safety_dialog() {
            return;
        }
        let Some(client) = self.sftp.clone() else {
            return;
        };
        let generation = self.host_generation;
        let host = self.active_host.clone();
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a file to upload".into()),
        });
        let remote_dir = self.remote_path.clone();
        self.remote_loading = true;
        self.remote_error = None;
        self.remote_notice = None;
        cx.spawn(async move |view, cx| {
            let picked = response.await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                if !files.accept_generation(generation) {
                    return;
                }
                files.remote_loading = false;
                match picked {
                    Ok(Ok(Some(paths))) if paths.len() == 1 => {
                        let local = paths.into_iter().next().unwrap();
                        let Some(name) = local.file_name().and_then(|name| name.to_str()) else {
                            cx.notify();
                            return;
                        };
                        let remote = if remote_dir == "/" {
                            format!("/{name}")
                        } else {
                            format!("{remote_dir}/{name}")
                        };
                        match files.transfer_queue.enqueue_upload(
                            client.clone(),
                            &local,
                            &remote,
                            sftp::ConflictPolicy::Reject,
                        ) {
                            Ok(id) => {
                                if let Some(host) = host {
                                    files.transfer_hosts.insert(id, host.clone());
                                    files.transfer_contexts.insert(
                                        id,
                                        TransferContext {
                                            client,
                                            host,
                                            kind: sftp::TransferKind::Upload,
                                            source: local.to_string_lossy().into_owned(),
                                            destination: remote,
                                            size: None,
                                        },
                                    );
                                }
                                files.remote_notice = Some(if theme::is_vi() {
                                    format!("Đã xếp hàng tải lên ({id}).")
                                } else {
                                    format!("Upload queued ({id}).")
                                });
                                files.schedule_queue_refresh(cx);
                            }
                            Err(error) => {
                                files.remote_error = Some(format_sftp_error(error).to_owned());
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => {
                        files.remote_error = Some(format_sftp_error(sftp::Error::Local).to_owned())
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remote_name(&self, cx: &mut Context<Desktop>) -> Result<String, sftp::Error> {
        let name = self
            .sftp_name
            .as_ref()
            .map(|input| input.read(cx).value.trim().to_owned())
            .unwrap_or_default();
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
            || name.chars().any(|ch| ch.is_control())
        {
            return Err(sftp::Error::InvalidPath);
        }
        Ok(name)
    }

    /// Freeze the exact live selection, including identity, account and native
    /// connection generation. A stale/out-of-directory row is never actionable.
    fn mutation_target(&self) -> Option<review::Target> {
        if self.remote_loading || self.sftp.is_none() {
            return None;
        }
        let entry = self.remote_selected.as_ref()?;
        if !self.remote_entries.as_ref()?.contains(entry) {
            return None;
        }
        let host = self.active_host.as_ref()?;
        let target = review::Target {
            generation: self.host_generation,
            host_id: self.host_id.clone(),
            host_label: host.display_label(),
            endpoint: host.endpoint(),
            username: self.session_user.clone()?,
            environment: match host.environment {
                Some(Environment::Development) => review::Environment::Development,
                Some(Environment::Staging) => review::Environment::Staging,
                Some(Environment::Production) => review::Environment::Production,
                None => review::Environment::Unclassified,
            },
            directory: sftp::sanitize_remote_path(&self.remote_path).ok()?,
            name: entry.name.clone(),
            path: entry.path.clone(),
            kind: match entry.kind {
                EntryKind::File => review::ItemKind::File,
                EntryKind::Directory => review::ItemKind::Directory,
                EntryKind::Symlink => review::ItemKind::Symlink,
                EntryKind::Other => review::ItemKind::Other,
            },
            size: entry.size,
        };
        (target.is_direct_child() && sftp::sanitize_remote_path(&target.path).is_ok())
            .then_some(target)
    }

    fn mutation_target_matches(&self, target: &review::Target) -> bool {
        target.matches(self.mutation_target().as_ref())
    }

    fn begin_mutation_review(&mut self) -> Option<review::Confirmation> {
        if self.safety_dialog.is_some() {
            return None;
        }
        let target = self.mutation_target()?;
        self.mutation_review_revision = self.mutation_review_revision.wrapping_add(1);
        Some(review::Confirmation {
            revision: self.mutation_review_revision,
            target,
        })
    }

    fn remote_delete(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        let Some(review) = self.begin_mutation_review() else {
            return;
        };
        self.safety_dialog = Some(SafetyDialog::ConfirmDelete { review });
        if let Some(focus) = &self.delete_cancel_focus {
            window.focus(focus);
        }
        cx.notify();
    }

    fn execute_remote_delete(&mut self, reviewed: review::Confirmation, cx: &mut Context<Desktop>) {
        let pending = match &self.safety_dialog {
            Some(SafetyDialog::ConfirmDelete { review }) => Some(review),
            _ => None,
        };
        if !reviewed.permits(pending, self.mutation_target().as_ref()) {
            cx.notify();
            return;
        }
        let target = reviewed.target;
        let Some(client) = self.sftp.clone() else {
            return;
        };
        let generation = target.generation;
        let path = target.path;
        let kind = match target.kind {
            review::ItemKind::File => EntryKind::File,
            review::ItemKind::Directory => EntryKind::Directory,
            review::ItemKind::Symlink => EntryKind::Symlink,
            review::ItemKind::Other => EntryKind::Other,
        };
        let current = target.directory;
        self.safety_dialog = None;
        self.remote_loading = true;
        self.remote_error = None;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.delete(&path, kind) })
                .await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                if !files.accept_generation(generation) {
                    return;
                }
                files.remote_loading = false;
                match result {
                    Ok(()) => {
                        files.remote_selected = None;
                        files.remote_notice =
                            Some(t("Remote item deleted.", "Đã xóa mục từ xa.").into());
                        files.load_remote_path(current, cx);
                    }
                    Err(error) => files.remote_error = Some(format_sftp_error(error).to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remote_rename(&mut self, reviewed: review::Confirmation, cx: &mut Context<Desktop>) {
        let pending = match &self.safety_dialog {
            Some(SafetyDialog::Rename { review }) => Some(review),
            _ => None,
        };
        if !reviewed.target.rename_available()
            || !reviewed.permits(pending, self.mutation_target().as_ref())
        {
            cx.notify();
            return;
        }
        let review = reviewed.target;
        let Some(client) = self.sftp.clone() else {
            return;
        };
        // An IME composition is not a reviewed final name.
        if self
            .rename_input
            .as_ref()
            .is_some_and(|input| input.read(cx).has_marked_text())
        {
            self.rename_error = Some(
                t(
                    "Finish composing the new name first.",
                    "Hãy nhập xong tên mới trước.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let name = self
            .rename_input
            .as_ref()
            .map(|input| input.read(cx).value.clone())
            .unwrap_or_default();
        if name == review.name {
            self.rename_error =
                Some(t("Enter a different name.", "Nhập tên khác tên hiện tại.").into());
            cx.notify();
            return;
        }
        let Some(target) = review
            .rename_destination(&name)
            .filter(|target| sftp::sanitize_remote_path(target).is_ok())
        else {
            self.rename_error =
                Some(t("Enter a valid remote name.", "Nhập tên từ xa hợp lệ.").into());
            cx.notify();
            return;
        };
        let Some(host) = self.active_host.clone() else {
            return;
        };
        let generation = review.generation;
        let current = review.directory;
        let entry_path = review.path;
        self.safety_dialog = None;
        self.rename_input = None;
        self.rename_error = None;
        let retry_client = client.clone();
        let from_path = entry_path.clone();
        let to_path = target.clone();
        self.remote_loading = true;
        self.remote_error = None;
        cx.spawn(async move |view, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        client.rename(&entry_path, &target, sftp::ConflictPolicy::Reject)
                    })
                    .await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                if !files.accept_generation(generation) {
                    return;
                }
                files.remote_loading = false;
                match result {
                    Ok(()) => {
                        files.remote_notice =
                            Some(t("Remote item renamed.", "Đã đổi tên mục từ xa.").into());
                        files.load_remote_path(current, cx);
                    }
                    Err(sftp::Error::Collision) => {
                        files.open_overwrite_confirm(
                            OverwriteKind::Rename,
                            from_path.clone(),
                            to_path.clone(),
                            host,
                            Some(OverwriteAction::Rename {
                                client: retry_client,
                                from: from_path,
                                to: to_path,
                                current_dir: current,
                                generation,
                            }),
                        );
                    }
                    Err(error) => files.remote_error = Some(format_sftp_error(error).to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remote_mkdir(&mut self, cx: &mut Context<Desktop>) {
        if self.remote_loading || self.has_safety_dialog() {
            return;
        }
        let Some(client) = self.sftp.clone() else {
            return;
        };
        let Ok(name) = self.remote_name(cx) else {
            self.remote_error =
                Some(t("Enter a valid folder name.", "Nhập tên thư mục hợp lệ.").into());
            return;
        };
        let generation = self.host_generation;
        let current = self.remote_path.clone();
        let path = if current == "/" {
            format!("/{name}")
        } else {
            format!("{current}/{name}")
        };
        self.remote_loading = true;
        self.remote_error = None;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.mkdir(&path) })
                .await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                if !files.accept_generation(generation) {
                    return;
                }
                files.remote_loading = false;
                match result {
                    Ok(()) => {
                        files.remote_notice =
                            Some(t("Remote folder created.", "Đã tạo thư mục từ xa.").into());
                        files.load_remote_path(current, cx);
                    }
                    Err(error) => files.remote_error = Some(format_sftp_error(error).to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_folder(&mut self, cx: &mut Context<Desktop>) {
        if self.loading || self.transfers {
            return;
        }
        self.loading = true;
        self.error = None;
        self.retry = None;
        cx.notify();
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a local folder".into()),
        });
        cx.spawn(async move |view, cx| {
            let result = response.await;
            let _ = view.update(cx, |this, cx| {
                this.files.loading = false;
                match result {
                    Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                        this.files.load_folder(Request::Choose(paths.remove(0)), cx);
                    }
                    Ok(Ok(None)) => {}
                    _ => this.files.error = Some("Couldn’t open the folder picker."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_folder(&mut self, request: Request, cx: &mut Context<Desktop>) {
        if self.loading {
            return;
        }
        self.select(Pane::Local, None);
        self.loading = true;
        self.error = None;
        self.retry = None;
        cx.notify();
        let read_request = request.clone();
        let load = cx
            .background_executor()
            .spawn(async move { read_request.load() });
        cx.spawn(async move |view, cx| {
            let result = load.await;
            let _ = view.update(cx, |this, cx| {
                let files = &mut this.files;
                files.loading = false;
                match result {
                    Ok(listing) => {
                        files
                            .navigation
                            .local_loaded(&listing, matches!(&request, Request::Choose(_)));
                        files.local = Some(listing);
                    }
                    Err(error) => {
                        files.error = Some(error);
                        files.retry = Some(request);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn activate(&mut self, action: &'static str) {
        match action {
            "files-browser" => self.transfers = false,
            "files-transfers" => self.transfers = true,
            "files-all-transfers" if self.transfers => self.queue_filter = QueueFilter::All,
            "files-active-transfers" if self.transfers => self.queue_filter = QueueFilter::Active,
            "files-completed-transfers" if self.transfers => {
                self.queue_filter = QueueFilter::Completed
            }
            "files-failed-transfers" if self.transfers => self.queue_filter = QueueFilter::Failed,
            _ if self.transfers => {}
            "files-local" => self.select(Pane::Local, None),
            "files-remote" => self.select(Pane::Remote, None),
            _ => {}
        }
    }

    fn select(&mut self, pane: Pane, _entry: Option<&'static str>) {
        self.pane = pane;
    }

    fn is_selected_saved_host(&self, host: &Host) -> bool {
        self.host_id.as_deref() == Some(host.id.as_str())
            || (self.host_id.is_none()
                && self
                    .active_host
                    .as_ref()
                    .is_some_and(|cur| cur.same_endpoint(&HostTarget::from_host(host))))
    }

    pub(super) fn view(&self, hosts: &[Host], cx: &mut Context<Desktop>) -> Div {
        let snapshots = self.transfer_queue.snapshot();
        let active_count = snapshots
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Queued | TransferStatus::Running))
            .count();

        let sftp_pill = if self.sftp.is_some() {
            state_badge(
                ShellIcon::Lock,
                t("SFTP connected", "Đã kết nối SFTP"),
                StatusTone::Success,
            )
        } else {
            state_badge(
                ShellIcon::Lock,
                t("SFTP disconnected", "Chưa kết nối SFTP"),
                StatusTone::Neutral,
            )
        };
        let queue_pill = (active_count > 0).then(|| {
            state_badge(
                ShellIcon::Transfer,
                if theme::is_vi() {
                    format!("{active_count} đang truyền")
                } else {
                    format!("{active_count} active")
                },
                StatusTone::Info,
            )
        });

        let host_pill = self.active_host.as_ref().map(|host| {
            if host.is_production() {
                status_pill(
                    Some(ShellIcon::AlertTriangle),
                    format!("Production · {}", host.display_label()),
                    theme::prod(),
                    theme::warning_bg(),
                    theme::prod(),
                )
            } else {
                status_pill(
                    Some(ShellIcon::Server),
                    host.display_label(),
                    theme::text(),
                    theme::surface_elevated(),
                    theme::border(),
                )
            }
        });

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .text_sm()
            .child(
                div().px_5().pt_5().child(page_header(
                    t("Files", "Tệp"),
                    t(
                        "Local and SFTP dual-pane file manager",
                        "Trình quản lý tệp hai ngăn cục bộ và SFTP",
                    ),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .children(host_pill)
                        .children(queue_pill)
                        .child(sftp_pill),
                )),
            )
            .when_some(self.dock_pin.as_ref(), |page, pin| {
                let rendered_pin = pin.clone();
                page.child(
                    div().px_5().pt_2().child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(callout_box(
                                ShellIcon::Lock,
                                theme::cyan_accent(),
                                theme::info_bg(),
                                theme::border(),
                                format!(
                                    "{} · {}",
                                    t("Pinned SSH target", "Đích SSH đã ghim"),
                                    pin.target()
                                ),
                                pin.route_label(),
                            )))
                            .when(self.can_prepare_dock(), |bar| {
                                bar.child(
                                    button(
                                        "files-independent-setup",
                                        t("Use independent setup", "Dùng thiết lập độc lập"),
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if this.tab == super::Tab::Files
                                                && this.files.can_prepare_dock()
                                                && this.files.dock_pin.as_ref()
                                                    == Some(&rendered_pin)
                                            {
                                                this.files.dock_pin = None;
                                                cx.notify();
                                            }
                                        },
                                    )),
                                )
                            }),
                    ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .px_5()
                    .bg(rgb(theme::surface()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        section_tab(
                            "files-browser",
                            ShellIcon::Folder,
                            t("Browser", "Duyệt tệp"),
                            !self.transfers,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.files.transfers = false;
                            cx.notify();
                        })),
                    )
                    .child(
                        section_tab(
                            "files-transfers",
                            ShellIcon::Transfer,
                            t("Transfer queue", "Hàng đợi truyền"),
                            self.transfers,
                        )
                        .child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(rgb(theme::muted_pill_bg()))
                                .font_family(MONO)
                                .text_size(px(11.))
                                .text_color(rgb(theme::muted()))
                                .child(snapshots.len().to_string()),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.files.transfers = true;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .id(if self.transfers {
                        "files-queue-content"
                    } else {
                        "files-browser-content"
                    })
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .p_5()
                    .child(if self.transfers {
                        self.queue(cx)
                    } else {
                        self.browser(hosts, cx)
                    }),
            )
            .children(self.safety_modal(cx))
            .children(self.upload_plan_modal(cx))
            .children(self.text_proposal_modal(cx))
    }

    fn browser(&self, hosts: &[Host], cx: &mut Context<Desktop>) -> Div {
        let can_upload = self.sftp.is_some() && !self.remote_loading;
        let can_plan_upload = self.can_plan_upload();
        let can_download =
            self.sftp.is_some() && self.remote_selected.is_some() && !self.remote_loading;
        let transfer_actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button(
                            "files-center-upload",
                            t("Upload →", "Tải lên →"),
                            can_upload,
                        )
                        .min_h(px(28.))
                        .py_1()
                        .when(!can_upload, |btn| btn.opacity(0.45).cursor_default())
                        .when(can_upload, |btn| {
                            btn.on_click(cx.listener(|this, _, _, cx| this.files.upload_local(cx)))
                        }),
                    )
                    .child(
                        button(
                            "files-plan-upload",
                            t("Plan uploads…", "Lập kế hoạch tải lên…"),
                            false,
                        )
                        .min_h(px(28.))
                        .py_1()
                        .when(!can_plan_upload, |btn| btn.opacity(0.45).cursor_default())
                        .when(can_plan_upload, |btn| {
                            btn.on_click(
                                cx.listener(|this, _, _, cx| this.files.choose_upload_plan(cx)),
                            )
                        }),
                    )
                    .child(
                        button(
                            "files-center-download",
                            t("← Download", "← Tải xuống"),
                            false,
                        )
                        .min_h(px(28.))
                        .py_1()
                        .when(!can_download, |btn| btn.opacity(0.45).cursor_default())
                        .when(can_download, |btn| {
                            btn.on_click(
                                cx.listener(|this, _, _, cx| this.files.download_remote(cx)),
                            )
                        }),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(if self.sftp.is_some() {
                        t(
                            "Encrypted SFTP · Conflicts require confirmation",
                            "SFTP mã hóa · Xung đột luôn yêu cầu xác nhận",
                        )
                    } else {
                        t(
                            "Verify host key via SSH before connecting SFTP",
                            "Xác minh khóa máy chủ qua SSH trước khi kết nối SFTP",
                        )
                    }),
            );

        let show_local_controls =
            self.local.is_some() || self.loading || self.error.is_some() || self.retry.is_some();

        div()
            .flex_1()
            .min_h_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.remote_controls(hosts, cx))
            .when(show_local_controls, |container| {
                container.child(self.local_controls(cx))
            })
            .child(transfer_actions)
            .child(BrowserPanes {
                active: self.pane,
                switch: div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(control(
                        "files-local",
                        t("Local", "Cục bộ"),
                        self.pane == Pane::Local,
                        cx,
                    ))
                    .child(control(
                        "files-remote",
                        t("Remote", "Từ xa"),
                        self.pane == Pane::Remote,
                        cx,
                    )),
                local: self.local_pane(cx),
                remote: self.remote_pane(cx),
            })
            .child(self.cwd_sync_controls(cx))
    }

    fn remote_controls(&self, hosts: &[Host], cx: &mut Context<Desktop>) -> Div {
        let ssh_hosts = saved_ssh_hosts(hosts);
        let mutation_target = self.mutation_target();
        let can_delete = mutation_target.is_some() && self.safety_dialog.is_none();
        let can_rename = can_delete
            && mutation_target
                .as_ref()
                .is_some_and(review::Target::rename_available);
        let rename_unavailable = if mutation_target
            .as_ref()
            .is_some_and(|item| !item.rename_available())
        {
            t(
                "Only regular files can be renamed without replacing a destination.",
                "Chỉ đổi tên được tệp thường mà không ghi đè đích.",
            )
        } else {
            t(
                "Wait for the current listing and select the remote item again.",
                "Chờ tải danh sách hiện tại rồi chọn lại mục từ xa.",
            )
        };
        let ring = focus_ring();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(!ssh_hosts.is_empty(), |col| {
                col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py(px(6.))
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::surface()))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(saved_host_picker_label(theme::is_vi())),
                        )
                        .child(
                            div()
                                .id("files-saved-ssh-hosts")
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_1()
                                .overflow_x_scroll()
                                .children(ssh_hosts.into_iter().enumerate().map(|(idx, host)| {
                                    let selected = self.is_selected_saved_host(host);
                                    let is_prod =
                                        host.profile.environment == Environment::Production;
                                    let host_clone = (*host).clone();
                                    let tip = format!(
                                        "{} · {}:{}",
                                        host.profile.name, host.profile.address, host.profile.port
                                    );
                                    let chip_ring = ring.clone();
                                    div()
                                        .id(("files-saved-host", idx))
                                        .tab_index(0)
                                        .cursor_pointer()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .px_2()
                                        .py(px(4.))
                                        .rounded(px(theme::RADIUS_MD))
                                        .border_1()
                                        .border_color(rgb(if selected {
                                            if is_prod {
                                                theme::prod()
                                            } else {
                                                theme::accent()
                                            }
                                        } else {
                                            theme::border()
                                        }))
                                        .bg(rgb(if selected {
                                            theme::selected()
                                        } else {
                                            theme::bg()
                                        }))
                                        .hover(|style| style.bg(rgb(theme::surface_elevated())))
                                        .focus(move |style| style.shadow(chip_ring.clone()))
                                        .tooltip(move |_, cx| text_tooltip(tip.clone(), cx))
                                        .child(if is_prod {
                                            ShellIcon::AlertTriangle.sized(12., theme::prod())
                                        } else {
                                            ShellIcon::Server.sized(
                                                12.,
                                                if selected {
                                                    theme::accent()
                                                } else {
                                                    theme::muted()
                                                },
                                            )
                                        })
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(if selected {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(rgb(theme::text()))
                                                .child(host.profile.name.clone()),
                                        )
                                        .when(is_prod, |chip| {
                                            chip.child(
                                                div()
                                                    .px(px(4.))
                                                    .py(px(1.))
                                                    .rounded(px(4.))
                                                    .bg(rgb(theme::warning_bg()))
                                                    .border_1()
                                                    .border_color(rgb(theme::prod()))
                                                    .text_size(px(10.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(theme::prod()))
                                                    .child("PROD"),
                                            )
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_files_for_host(&host_clone, window, cx);
                                        }))
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::surface()))
                    .when(self.sftp.is_none(), |bar| {
                        bar.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_grow()
                                .flex_basis(px(260.))
                                .min_w(px(240.))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(t("Host", "Máy chủ")),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(210.))
                                        .children(self.sftp_host.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(t("User", "Tài khoản")),
                                )
                                .child(div().w(px(116.)).children(self.sftp_user.clone())),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_grow()
                                .flex_basis(px(160.))
                                .min_w(px(140.))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(t("Path", "Đường dẫn")),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(100.))
                                        .children(self.sftp_path.clone()),
                                ),
                        )
                        .child(
                            button(
                                "files-connect-sftp",
                                if self.remote_loading {
                                    t("Connecting…", "Đang kết nối…")
                                } else {
                                    t("Connect SFTP", "Kết nối SFTP")
                                },
                                true,
                            )
                            .flex_shrink_0()
                            .when(!self.remote_loading, |button| {
                                button.on_click(cx.listener(|this, _, _, cx| {
                                    this.files.connect_sftp(this.home.all_hosts_slice(), cx)
                                }))
                            }),
                        )
                    })
                    .when(self.sftp.is_some(), |bar| {
                        bar.child(
                            button(
                                "files-disconnect-sftp",
                                t("Disconnect", "Ngắt kết nối"),
                                false,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.files.disconnect_sftp(cx))),
                        )
                        .child(
                            button(
                                "files-refresh-sftp",
                                t("Refresh remote", "Làm mới từ xa"),
                                false,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.files.refresh_sftp(cx))),
                        )
                        .when(remote_parent_path(&self.remote_path).is_some(), |bar| {
                            bar.child(button("files-parent-sftp", t("Up", "Lên"), false).on_click(
                                cx.listener(|this, _, _, cx| this.files.remote_parent(cx)),
                            ))
                        })
                        .child(
                            div()
                                .w(px(160.))
                                .min_w(px(110.))
                                .children(self.sftp_name.clone()),
                        )
                        .child(
                            button("files-new-folder", t("New folder", "Thư mục mới"), false)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.files.remote_mkdir(cx)),
                                ),
                        )
                        .when(self.remote_selected.is_some(), |bar| {
                            bar.child(
                                button("files-download", t("Download", "Tải xuống"), false)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.files.download_remote(cx)
                                        }),
                                    ),
                            )
                            .child(
                                button("files-rename", t("Rename…", "Đổi tên…"), false)
                                    .when(!can_rename, |btn| {
                                        btn.opacity(0.45).cursor_default()
                                            .tooltip(move |_, cx| text_tooltip(rename_unavailable, cx))
                                    })
                                    .when(can_rename, |btn| {
                                        btn.on_click(cx.listener(|this, _, window, cx| {
                                            if let Some(review) = this.files.begin_mutation_review().filter(|review| review.target.rename_available()) {
                                                let initial_name = review.target.name.clone();
                                                let input = cx.new(|cx| {
                                                    Input::new("New name", initial_name, 255, cx)
                                                        .with_placeholder_vi("Tên mới")
                                                });
                                                window.focus(&input.read(cx).focus);
                                                this.files.rename_input = Some(input);
                                                this.files.rename_error = None;
                                                this.files.safety_dialog =
                                                    Some(SafetyDialog::Rename { review });
                                                cx.notify();
                                            }
                                        }))
                                    }),
                            )
                            .child(
                                button("files-delete", t("Delete…", "Xóa…"), false)
                                    .border_color(rgb(theme::status_danger()))
                                    .text_color(rgb(theme::status_danger()))
                                    .when(!can_delete, |btn| {
                                        let tip = t("Wait for the current listing and select the remote item again.", "Chờ tải danh sách hiện tại rồi chọn lại mục từ xa.");
                                        btn.opacity(0.45).cursor_default()
                                            .tooltip(move |_, cx| text_tooltip(tip, cx))
                                    })
                                    .when(can_delete, |btn| btn.on_click(
                                        cx.listener(|this, _, window, cx| this.files.remote_delete(window, cx)),
                                    )),
                            )
                        })
                        .child(
                            button("files-upload", t("Upload…", "Tải lên…"), false).on_click(
                                cx.listener(|this, _, _, cx| this.files.upload_local(cx)),
                            ),
                        )
                    }),
            )
            .when(self.remote_loading, |col| {
                col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::surface()))
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(ShellIcon::Refresh.sized(13., theme::accent()))
                        .child(t("Loading remote folder…", "Đang tải thư mục từ xa…")),
                )
            })
            .children(self.remote_error.clone().map(|error| {
                callout_box(
                    ShellIcon::AlertTriangle,
                    theme::prod(),
                    theme::warning_bg(),
                    theme::prod(),
                    t("Remote SFTP error", "Lỗi SFTP từ xa"),
                    error,
                )
            }))
            .children(self.remote_notice.clone().map(|notice| {
                callout_box(
                    ShellIcon::Info,
                    theme::accent(),
                    theme::info_bg(),
                    theme::border(),
                    t("Transfer update", "Cập nhật truyền tệp"),
                    notice,
                )
            }))
    }

    fn remote_pane(&self, cx: &mut Context<Desktop>) -> Div {
        let Some(entries) = &self.remote_entries else {
            return self.listing(Pane::Remote, cx);
        };
        let visible = self.filtered_remote_rows(cx);
        let filtered_count = visible.len();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(if self.pane == Pane::Remote {
                theme::accent()
            } else {
                theme::border()
            }))
            .bg(rgb(theme::surface()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px_3()
                    .py_2()
                    .min_w_0()
                    .bg(rgb(theme::surface_elevated()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .flex_1()
                                    .min_w_0()
                                    .child(ShellIcon::Server.sized(15., theme::text()))
                                    .child(div().flex_1().min_w_0().child(ellipsis_text(
                                        match &self.active_host {
                                            Some(host) => {
                                                format!("{} · {}", t("Remote", "Từ xa"), host.name)
                                            }
                                            None => t("Remote", "Từ xa").to_owned(),
                                        },
                                        theme::text(),
                                        13.,
                                        FontWeight::SEMIBOLD,
                                        false,
                                    ))),
                            )
                            .child(
                                div()
                                    .w(px(140.))
                                    .flex_shrink_0()
                                    .children(self.remote_filter.clone()),
                            ),
                    )
                    .child(breadcrumb_bar(
                        "files-remote-breadcrumb",
                        &local::display(&self.remote_path),
                    )),
            )
            .child(self.remote_navigation(cx))
            .child(self.remote_sort_controls(cx))
            .child(
                columns(
                    t("Name ↑", "Tên ↑"),
                    t("Size", "Kích thước"),
                    t("Type", "Loại"),
                )
                .text_color(rgb(theme::muted())),
            )
            .when(entries.is_empty(), |pane| {
                pane.child(
                    div()
                        .px_3()
                        .py_4()
                        .text_color(rgb(theme::muted()))
                        .child(t("This folder is empty.", "Thư mục này trống.")),
                )
            })
            .when(!entries.is_empty() && filtered_count == 0, |pane| {
                pane.child(div().px_3().py_4().text_color(rgb(theme::muted())).child(t(
                    "No remote files match the filter.",
                    "Không có tệp từ xa nào khớp bộ lọc.",
                )))
            })
            .when(filtered_count > 0, |pane| {
                pane.child(self.remote_rows(visible, cx))
            })
            .child(self.remote_inspector(cx))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .child(ellipsis_text(
                        self.remote_selected.as_ref().map_or_else(
                            || {
                                if theme::is_vi() {
                                    format!("{filtered_count} / {} mục", entries.len())
                                } else {
                                    format!("{filtered_count} / {} items", entries.len())
                                }
                            },
                            |e| {
                                if theme::is_vi() {
                                    format!(
                                        "Đã chọn: {} ({})",
                                        local::display(&e.name),
                                        format_size(e.size)
                                    )
                                } else {
                                    format!(
                                        "Selected: {} ({})",
                                        local::display(&e.name),
                                        format_size(e.size)
                                    )
                                }
                            },
                        ),
                        theme::muted(),
                        12.,
                        FontWeight::NORMAL,
                        false,
                    )),
            )
    }

    fn local_controls(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .when(!self.loading, |header| {
                header.child(
                    button(
                        "files-choose-folder",
                        t("Choose folder…", "Chọn thư mục…"),
                        false,
                    )
                    .min_h(px(28.))
                    .py_1()
                    .on_click(cx.listener(|this, _, _, cx| this.files.choose_folder(cx))),
                )
            })
            .when(self.loading, |header| {
                header.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(ShellIcon::Refresh.sized(13., theme::accent()))
                        .child(t("Loading local folder…", "Đang tải thư mục cục bộ…")),
                )
            })
            .when_some(self.error, |header, error| header.child(field_error(error)))
            .when(!self.loading, |header| {
                header.children(self.retry.clone().map(|request| {
                    folder_button("files-retry-folder", t("Retry", "Thử lại"), request, cx)
                }))
            })
            .when_some(
                self.local.as_ref().filter(|_| !self.loading),
                |header, listing| {
                    header
                        .children(listing.parent().map(|parent| {
                            folder_button("files-parent-folder", t("Up", "Lên"), parent, cx)
                        }))
                        .child(folder_button(
                            "files-refresh-folder",
                            t("Refresh local", "Làm mới cục bộ"),
                            listing.request(listing.path.clone()),
                            cx,
                        ))
                },
            )
    }

    fn local_pane(&self, cx: &mut Context<Desktop>) -> Div {
        match &self.local {
            None => self.empty_local_pane(cx),
            Some(listing) => {
                let filtered_count = listing
                    .entries
                    .iter()
                    .filter(|entry| {
                        self.local_filter.as_ref().is_none_or(|filter| {
                            let query = filter.read(cx).value.trim().to_lowercase();
                            query.is_empty() || entry.name.to_lowercase().contains(&query)
                        })
                    })
                    .count();
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .rounded_md()
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(if self.pane == Pane::Local {
                        theme::accent()
                    } else {
                        theme::border()
                    }))
                    .bg(rgb(theme::surface()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .px_3()
                            .py_2()
                            .min_w_0()
                            .bg(rgb(theme::local_pane_header_bg()))
                            .border_b_1()
                            .border_color(rgb(theme::border()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .flex_1()
                                            .min_w_0()
                                            .child(ShellIcon::Pc.sized(15., theme::text()))
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(t("Local", "Cục bộ")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(140.))
                                            .flex_shrink_0()
                                            .children(self.local_filter.clone()),
                                    ),
                            )
                            .child(breadcrumb_bar(
                                "files-local-breadcrumb",
                                &listing.breadcrumb(),
                            )),
                    )
                    .child(self.local_bookmarks(cx))
                    .child(
                        columns(
                            t("Name ↑", "Tên ↑"),
                            t("Size", "Kích thước"),
                            t("Modified", "Sửa đổi"),
                        )
                        .text_color(rgb(theme::muted())),
                    )
                    .when(listing.entries.is_empty(), |pane| {
                        pane.child(
                            div()
                                .px_3()
                                .py_4()
                                .text_color(rgb(theme::muted()))
                                .child(t("This folder is empty.", "Thư mục này trống.")),
                        )
                    })
                    .when(!listing.entries.is_empty() && filtered_count == 0, |pane| {
                        pane.child(div().px_3().py_4().text_color(rgb(theme::muted())).child(t(
                            "No local files match the filter.",
                            "Không có tệp cục bộ nào khớp bộ lọc.",
                        )))
                    })
                    .children(
                        listing
                            .entries
                            .iter()
                            .filter(|entry| {
                                self.local_filter.as_ref().is_none_or(|filter| {
                                    let query = filter.read(cx).value.trim().to_lowercase();
                                    query.is_empty() || entry.name.to_lowercase().contains(&query)
                                })
                            })
                            .enumerate()
                            .map(|(index, entry)| {
                                let icon = if entry.directory.is_some() {
                                    ShellIcon::Folder.sized(14., theme::accent())
                                } else {
                                    ShellIcon::File.sized(14., theme::muted())
                                };
                                let row = columns_with_icon(
                                    icon,
                                    entry.name.clone(),
                                    entry.size.clone(),
                                    entry.modified.clone(),
                                );
                                if let Some(path) = &entry.directory
                                    && !self.loading
                                {
                                    let request = listing.request(path.clone());
                                    let hover_bg = theme::surface_elevated();
                                    let ring = focus_ring();
                                    let row = row
                                        .id(("files-open-subfolder", index))
                                        .tab_index(0)
                                        .cursor_pointer()
                                        .border_1()
                                        .border_color(rgb(theme::surface()))
                                        .hover(move |style| style.bg(rgb(hover_bg)))
                                        .focus(move |style| style.shadow(ring.clone()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.files.load_folder(request.clone(), cx);
                                        }));
                                    div().child(row)
                                } else {
                                    row
                                }
                            }),
                    )
                    .when(listing.truncated, |pane| {
                        pane.child(
                            div()
                                .px_3()
                                .py_2()
                                .text_color(rgb(theme::muted()))
                                .child(t("Showing up to 512 entries.", "Hiển thị tối đa 512 mục.")),
                        )
                    })
            }
        }
    }

    fn empty_local_pane(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(if self.pane == Pane::Local {
                theme::accent()
            } else {
                theme::border()
            }))
            .bg(rgb(theme::surface()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .min_w_0()
                    .bg(rgb(theme::local_pane_header_bg()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(ShellIcon::Pc.sized(15., theme::text()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("Local", "Cục bộ")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme::muted()))
                            .child(t("No folder selected", "Chưa chọn thư mục")),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .p_6()
                    .text_color(rgb(theme::muted()))
                    .child(ShellIcon::Folder.sized(24., theme::muted()))
                    .child(div().text_center().child(t(
                        "Choose a local folder to browse its files.",
                        "Chọn thư mục cục bộ để duyệt tệp.",
                    )))
                    .child(
                        button(
                            "files-choose-folder-empty",
                            t("Choose folder…", "Chọn thư mục…"),
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.files.choose_folder(cx))),
                    ),
            )
    }

    fn listing(&self, pane: Pane, _cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(if self.pane == pane {
                theme::accent()
            } else {
                theme::border()
            }))
            .bg(rgb(theme::surface()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .min_w_0()
                    .bg(rgb(theme::surface_elevated()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(ShellIcon::Server.sized(15., theme::text()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("Remote", "Từ xa")),
                    )
                    .child(div().flex_1().min_w_0().child(ellipsis_text(
                        match &self.active_host {
                            Some(host) => {
                                if theme::is_vi() {
                                    format!("{} · Chưa kết nối", host.display_label())
                                } else {
                                    format!("{} · Disconnected", host.display_label())
                                }
                            }
                            None => t("Disconnected", "Chưa kết nối").to_owned(),
                        },
                        theme::muted(),
                        12.,
                        FontWeight::NORMAL,
                        false,
                    ))),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .p_6()
                    .text_color(rgb(theme::muted()))
                    .child(ShellIcon::Server.sized(24., theme::muted()))
                    .child(
                        div()
                            .text_center()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::text()))
                            .child(t(
                                "No remote folder connected",
                                "Chưa kết nối thư mục từ xa",
                            )),
                    )
                    .child(
                        div().text_center().text_size(px(12.)).child(t(
                            "Enter a verified SSH host and username above, then click Connect SFTP.",
                            "Nhập máy chủ SSH đã xác minh và tên đăng nhập ở trên rồi nhấn Kết nối SFTP.",
                        )),
                    ),
            )
    }

    fn queue(&self, cx: &mut Context<Desktop>) -> Div {
        let snapshots = self.queue_rows();
        let total_count = snapshots.len();
        let active_count = snapshots
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Queued | TransferStatus::Running))
            .count();
        let completed_count = snapshots
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Succeeded))
            .count();
        let failed_count = snapshots
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Failed(_)))
            .count();

        let mut queue = div().flex().flex_col().gap_3().child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(heading(t("Transfer queue", "Hàng đợi truyền tệp")))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(control(
                            "files-all-transfers",
                            format!("{} ({total_count})", t("All", "Tất cả")),
                            self.queue_filter == QueueFilter::All,
                            cx,
                        ))
                        .child(control(
                            "files-active-transfers",
                            format!("{} ({active_count})", t("Active", "Đang chạy")),
                            self.queue_filter == QueueFilter::Active,
                            cx,
                        ))
                        .child(control(
                            "files-completed-transfers",
                            format!("{} ({completed_count})", t("Completed", "Hoàn tất")),
                            self.queue_filter == QueueFilter::Completed,
                            cx,
                        ))
                        .child(control(
                            "files-failed-transfers",
                            format!("{} ({failed_count})", t("Failed", "Thất bại")),
                            self.queue_filter == QueueFilter::Failed,
                            cx,
                        )),
                ),
        );
        queue = queue.children(self.upload_batch_progress(&snapshots, cx));
        let visible = snapshots
            .into_iter()
            .filter(|transfer| match self.queue_filter {
                QueueFilter::All => true,
                QueueFilter::Active => {
                    matches!(
                        transfer.status,
                        TransferStatus::Queued | TransferStatus::Running
                    )
                }
                QueueFilter::Completed => matches!(transfer.status, TransferStatus::Succeeded),
                QueueFilter::Failed => matches!(transfer.status, TransferStatus::Failed(_)),
            });
        let mut count = 0;
        for transfer in visible {
            count += 1;
            let status_pill_el = match transfer.status {
                TransferStatus::Queued => state_badge(
                    ShellIcon::Refresh,
                    t("Queued", "Đang chờ"),
                    StatusTone::Neutral,
                ),
                TransferStatus::Running => state_badge(
                    match transfer.kind {
                        sftp::TransferKind::Upload => ShellIcon::Upload,
                        sftp::TransferKind::Download => ShellIcon::Download,
                    },
                    match transfer.kind {
                        sftp::TransferKind::Upload => t("Active", "Đang chạy"),
                        sftp::TransferKind::Download => t("Downloading", "Đang tải xuống"),
                    },
                    StatusTone::Info,
                ),
                TransferStatus::Succeeded => state_badge(
                    ShellIcon::CheckCircle,
                    t("Completed", "Hoàn tất"),
                    StatusTone::Success,
                ),
                TransferStatus::Cancelled => state_badge(
                    ShellIcon::Close,
                    t("Cancelled", "Đã hủy"),
                    StatusTone::Neutral,
                ),
                TransferStatus::Failed(_) => state_badge(
                    ShellIcon::ShieldAlert,
                    t("Failed", "Thất bại"),
                    StatusTone::Danger,
                ),
            };
            let dir_icon = match transfer.kind {
                sftp::TransferKind::Download => ShellIcon::Download,
                sftp::TransferKind::Upload => ShellIcon::Upload,
            };
            let title = match transfer.kind {
                sftp::TransferKind::Download => t("Download", "Tải xuống"),
                sftp::TransferKind::Upload => t("Upload", "Tải lên"),
            };
            let id = transfer.id;
            let active = matches!(
                transfer.status,
                TransferStatus::Queued | TransferStatus::Running
            );
            let can_retry = self.can_retry(&transfer);
            let filename = file_basename(&transfer.source);
            let progress_text = format_transfer_progress(&transfer, theme::is_vi());
            let progress_pct = transfer_progress_percent(&transfer);
            let host_pill = self.transfer_hosts.get(&id).map(|host| {
                if host.is_production() {
                    status_pill(
                        Some(ShellIcon::AlertTriangle),
                        format!("Prod · {}", host.name),
                        theme::prod(),
                        theme::warning_bg(),
                        theme::prod(),
                    )
                } else {
                    status_pill(
                        Some(ShellIcon::Server),
                        host.name.clone(),
                        theme::muted(),
                        theme::muted_pill_bg(),
                        theme::border(),
                    )
                }
            });
            let mut card = transfer_card()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .flex_1()
                                .child(dir_icon.sized(15., theme::accent()))
                                .child(div().flex_1().min_w_0().child(ellipsis_text(
                                    format!("{title} · {filename}"),
                                    theme::text(),
                                    13.,
                                    FontWeight::SEMIBOLD,
                                    false,
                                )))
                                .children(host_pill)
                                .child(status_pill_el),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_shrink_0()
                                .children(progress_text.map(|label| {
                                    div()
                                        .font_family(MONO)
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(label)
                                }))
                                .when(active, |right| {
                                    right.child(
                                        button("files-cancel-transfer", t("Cancel", "Hủy"), false)
                                            .id(("files-cancel-transfer", id))
                                            .min_h(px(26.))
                                            .py_0()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.files.cancel_transfer(id, cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .when_some(
                    progress_pct.filter(|_| matches!(transfer.status, TransferStatus::Running)),
                    |card, pct| {
                        card.child(
                            div()
                                .w_full()
                                .h(px(4.))
                                .rounded(px(2.))
                                .bg(rgb(theme::muted_pill_bg()))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(f32::from(pct) / 100.0))
                                        .bg(rgb(theme::accent())),
                                ),
                        )
                    },
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .font_family(MONO)
                        .text_size(px(11.))
                        .text_color(rgb(theme::muted()))
                        .child(div().flex_1().min_w_0().child(ellipsis_text(
                            transfer.source,
                            theme::muted(),
                            11.,
                            FontWeight::NORMAL,
                            true,
                        )))
                        .child("→")
                        .child(div().flex_1().min_w_0().child(ellipsis_text(
                            transfer.destination,
                            theme::muted(),
                            11.,
                            FontWeight::NORMAL,
                            true,
                        ))),
                );
            if let TransferStatus::Failed(error) = transfer.status {
                let can_retry_overwrite =
                    error == sftp::Error::Collision && self.transfer_contexts.contains_key(&id);
                card = card.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::prod()))
                                .child(format_sftp_error(error)),
                        )
                        .when(can_retry, |row| {
                            row.child(
                                button("files-retry-transfer", t("Retry", "Thử lại"), false)
                                    .id(("files-retry-transfer", id))
                                    .min_h(px(26.))
                                    .py_0()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.files.retry_transfer(id, cx);
                                    })),
                            )
                        })
                        .when(can_retry_overwrite, |row| {
                            row.child(
                                button(
                                    "files-collision-overwrite",
                                    t("Overwrite…", "Ghi đè…"),
                                    false,
                                )
                                .id(("files-collision-overwrite", id))
                                .min_h(px(26.))
                                .py_0()
                                .border_color(rgb(theme::prod()))
                                .text_color(rgb(theme::prod()))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.files.reopen_collision_prompt(id, cx);
                                    },
                                )),
                            )
                        }),
                );
            }
            queue = queue.child(card);
        }
        if count == 0 {
            let (empty_title, empty_desc) = match self.queue_filter {
                QueueFilter::Active => (
                    t("No active transfers", "Không có tiến trình đang truyền"),
                    t(
                        "Uploads and downloads in progress will appear here.",
                        "Các tệp đang tải lên hoặc tải xuống sẽ xuất hiện tại đây.",
                    ),
                ),
                QueueFilter::Completed => (
                    t("No completed transfers", "Chưa có tiến trình hoàn tất"),
                    t(
                        "Completed transfers are listed here for quick review.",
                        "Các tiến trình truyền hoàn tất sẽ được liệt kê tại đây.",
                    ),
                ),
                QueueFilter::Failed => (
                    t("No failed transfers", "Không có tiến trình thất bại"),
                    t(
                        "Any transfer errors will be reported here with details.",
                        "Mọi lỗi truyền tệp sẽ được báo tại đây kèm chi tiết.",
                    ),
                ),
                QueueFilter::All => (
                    t("No transfers yet", "Chưa có tiến trình truyền nào"),
                    t(
                        "Connect SFTP in the Browser tab to upload or download files.",
                        "Kết nối SFTP ở tab Duyệt tệp để tải lên hoặc tải xuống tệp.",
                    ),
                ),
            };
            queue = queue.child(empty_state(
                ShellIcon::Transfer,
                empty_title,
                empty_desc,
                Some(
                    button(
                        "queue-back-to-browser",
                        t("Open Browser", "Mở trình duyệt tệp"),
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files.transfers = false;
                        cx.notify();
                    })),
                ),
            ));
        }
        queue.child(
            div()
                .pt_2()
                .border_t_1()
                .border_color(rgb(theme::border()))
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(queue_summary(
                    [total_count, completed_count, active_count, failed_count],
                    theme::is_vi(),
                )),
        )
    }

    fn safety_modal(&self, cx: &mut Context<Desktop>) -> Option<Stateful<Div>> {
        let dialog = self.safety_dialog.as_ref()?;
        let card = match dialog {
            SafetyDialog::SwitchHostConfirm {
                current,
                next,
                next_host_id,
                username,
                active_count,
            } => {
                let current_label = current.switch_label(self.session_user.as_deref());
                let next_label = next.switch_label(username.as_deref());
                let next_target = next.clone();
                let next_id = next_host_id.clone();
                let next_user = username.clone();
                let count = *active_count;
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(ShellIcon::AlertTriangle.sized(20., theme::prod()))
                            .child(heading(t(
                                "Switch SFTP host while transfers are active?",
                                "Chuyển máy chủ SFTP khi đang có tiến trình truyền?",
                            ))),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(if theme::is_vi() {
                                format!(
                                    "{current_label} đang có {count} lượt truyền chưa xong. Chuyển sang {next_label} sẽ ngắt ngăn duyệt từ xa của {current_label}; các lượt truyền cũ vẫn tiếp tục gắn với {current_label}."
                                )
                            } else {
                                format!(
                                    "{current_label} still has {count} active transfer(s). Switching to {next_label} will close {current_label}'s remote browser while existing transfers remain attached to {current_label}."
                                )
                            }),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .bg(rgb(theme::bg()))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(key_value_row(
                                t("Current host", "Máy chủ hiện tại"),
                                current_label.clone(),
                                true,
                            ))
                            .child(key_value_row(
                                t("New host", "Máy chủ mới"),
                                next_label.clone(),
                                true,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                button(
                                    "switch-host-cancel",
                                    t("Stay on current host", "Ở lại máy hiện tại"),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.files.dismiss_safety_dialog(cx);
                                })),
                            )
                            .child(
                                button(
                                    "switch-host-confirm",
                                    t("Switch host", "Chuyển máy chủ"),
                                    true,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.files.apply_host_switch(
                                        next_target.clone(),
                                        next_id.clone(),
                                        next_user.as_deref(),
                                        cx,
                                    );
                                })),
                            ),
                    )
            }
            SafetyDialog::OverwriteConfirm {
                kind,
                source,
                destination,
                name,
                host,
                acknowledged,
            } => {
                let ack = *acknowledged;
                let copy = overwrite_prompt_copy(*kind, name, host, theme::is_vi());
                let warns_prod = copy.warns_production;
                let host_label = host.display_label();
                let ring = focus_ring();
                div()
                    .max_h(px(500.))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .pt_4()
                            .pb_3()
                            .min_w_0()
                            .child(ShellIcon::AlertTriangle.sized(
                                18.,
                                if warns_prod {
                                    theme::prod()
                                } else {
                                    theme::accent()
                                },
                            ))
                            .child(div().flex_1().min_w_0().child(ellipsis_text(
                                copy.title,
                                theme::text(),
                                16.,
                                FontWeight::SEMIBOLD,
                                false,
                            ))),
                    )
                    .child(
                        div()
                            .id("overwrite-modal-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_4()
                            .pb_3()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when(warns_prod, |col| {
                                col.child(callout_box(
                                    ShellIcon::AlertTriangle,
                                    theme::prod(),
                                    theme::warning_bg(),
                                    theme::prod(),
                                    t(
                                        "Production host — cannot be undone",
                                        "Máy chủ Production — không thể hoàn tác",
                                    ),
                                    copy.summary.clone(),
                                ))
                            })
                            .when(!warns_prod, |col| {
                                col.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(copy.summary.clone()),
                                )
                            })
                            .child(
                                div()
                                    .p_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(if warns_prod {
                                        theme::prod()
                                    } else {
                                        theme::border()
                                    }))
                                    .bg(rgb(theme::bg()))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(key_value_row(copy.host_row_label, host_label, true))
                                    .child(key_value_row(
                                        t("Source", "Nguồn"),
                                        source.clone(),
                                        true,
                                    ))
                                    .child(key_value_row(
                                        t("Destination", "Đích"),
                                        destination.clone(),
                                        true,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_4()
                            .py_3()
                            .border_t_1()
                            .border_color(rgb(theme::border()))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .id("overwrite-ack-toggle")
                                    .tab_index(0)
                                    .cursor_pointer()
                                    .flex()
                                    .items_start()
                                    .gap_2()
                                    .p_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(if ack {
                                        if warns_prod {
                                            theme::prod()
                                        } else {
                                            theme::accent()
                                        }
                                    } else {
                                        theme::border()
                                    }))
                                    .bg(rgb(theme::bg()))
                                    .focus(move |style| style.shadow(ring.clone()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(SafetyDialog::OverwriteConfirm {
                                            acknowledged,
                                            ..
                                        }) = &mut this.files.safety_dialog
                                        {
                                            *acknowledged = !*acknowledged;
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .mt(px(1.))
                                            .size(px(16.))
                                            .rounded(px(4.))
                                            .border_1()
                                            .border_color(rgb(if ack {
                                                if warns_prod {
                                                    theme::prod()
                                                } else {
                                                    theme::accent()
                                                }
                                            } else {
                                                theme::muted()
                                            }))
                                            .bg(rgb(if ack {
                                                if warns_prod {
                                                    theme::prod()
                                                } else {
                                                    theme::accent()
                                                }
                                            } else {
                                                theme::surface()
                                            }))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.))
                                            .text_color(rgb(theme::button_selected_fg()))
                                            .child(if ack { "✓" } else { "" }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(12.))
                                            .child(copy.ack_label),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        button(
                                            "overwrite-cancel",
                                            t("Keep existing", "Giữ tệp hiện có"),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.files.safety_dialog = None;
                                                this.files.pending_overwrite = None;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        button(
                                            "overwrite-confirm",
                                            t("Overwrite", "Ghi đè"),
                                            false,
                                        )
                                        .when(warns_prod && ack, |btn| {
                                            btn.bg(rgb(theme::warning_bg()))
                                                .border_color(rgb(theme::prod()))
                                                .text_color(rgb(theme::prod()))
                                        })
                                        .when(!warns_prod && ack, |btn| {
                                            btn.border_color(rgb(theme::accent()))
                                                .text_color(rgb(theme::accent()))
                                        })
                                        .when(!ack, |btn| btn.opacity(0.45).cursor_default())
                                        .when(ack, |btn| {
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                this.files.execute_confirmed_overwrite(cx);
                                            }))
                                        }),
                                    ),
                            ),
                    )
            }
            SafetyDialog::ConfirmDelete { review } => {
                let reviewed = review.clone();
                let target = &review.target;
                let current = self.mutation_target_matches(target);
                let vi = theme::is_vi();
                let is_prod = target.environment.is_production();
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .min_w_0()
                    .child(heading(target.kind.delete_title(vi)))
                    .when(is_prod, |col| {
                        col.child(callout_box(
                            ShellIcon::AlertTriangle,
                            theme::prod(),
                            theme::warning_bg(),
                            theme::prod(),
                            t(
                                "Production host — cannot be undone",
                                "Máy chủ Production — không thể hoàn tác",
                            ),
                            target.kind.delete_effect(vi),
                        ))
                    })
                    .when(!is_prod, |col| {
                        col.child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::text()))
                                .child(target.kind.delete_effect(vi)),
                        )
                    })
                    .child(mutation_review_details(target))
                    .when(!current, |col| col.child(stale_mutation_message()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .child(
                                button("delete-cancel", t("Keep existing", "Giữ nguyên"), true)
                                    .when_some(self.delete_cancel_focus.clone(), |btn, focus| {
                                        btn.track_focus(&focus)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.files.dismiss_safety_dialog(cx);
                                    })),
                            )
                            .child(
                                button("delete-confirm", t("Delete", "Xóa"), false)
                                    .bg(rgb(theme::danger_bg()))
                                    .border_color(rgb(theme::status_danger()))
                                    .text_color(rgb(theme::status_danger()))
                                    .when(!current, |btn| btn.opacity(0.45).cursor_default())
                                    .when(current, |btn| {
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.files.execute_remote_delete(reviewed.clone(), cx);
                                        }))
                                    }),
                            ),
                    )
            }
            SafetyDialog::Rename { review } => {
                let reviewed = review.clone();
                let target = &review.target;
                let current = self.mutation_target_matches(target) && target.rename_available();
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .min_w_0()
                    .child(heading(t("Rename remote file", "Đổi tên tệp từ xa")))
                    .child(mutation_review_details(target))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("New name", "Tên mới")),
                    )
                    .children(self.rename_input.clone())
                    .when_some(self.rename_error.clone(), |col, message| {
                        col.child(field_error(message))
                    })
                    .when(!current, |col| col.child(stale_mutation_message()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .child(button("rename-cancel", t("Cancel", "Hủy"), false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.files.dismiss_safety_dialog(cx);
                                }),
                            ))
                            .child(
                                button("rename-confirm", t("Rename", "Đổi tên"), true)
                                    .when(!current, |btn| btn.opacity(0.45).cursor_default())
                                    .when(current, |btn| {
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.files.remote_rename(reviewed.clone(), cx);
                                        }))
                                    }),
                            ),
                    )
            }
        };
        Some(
            modal_overlay("files-safety-modal", 520., card).on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.files.dismiss_safety_dialog(cx);
                }),
            ),
        )
    }
}

fn mutation_review_details(target: &review::Target) -> Div {
    div()
        .p_2()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(rgb(if target.environment.is_production() {
            theme::prod()
        } else {
            theme::border()
        }))
        .bg(rgb(theme::bg()))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(key_value_row(
            t("Target host", "Máy chủ đích"),
            target.host_label.clone(),
            true,
        ))
        .child(key_value_row(
            t("Account", "Tài khoản"),
            target.username.clone(),
            true,
        ))
        .child(key_value_row(
            t("Environment", "Môi trường"),
            target.environment.label(theme::is_vi()),
            false,
        ))
        .child(key_value_row(
            t("Remote path", "Đường dẫn từ xa"),
            target.path.clone(),
            true,
        ))
        .child(key_value_row(
            t("Item type", "Loại mục"),
            target.kind.label(theme::is_vi()),
            false,
        ))
}

fn stale_mutation_message() -> Div {
    field_error(t(
        "The remote selection or connection changed. Cancel and select the item again before continuing.",
        "Lựa chọn hoặc kết nối từ xa đã thay đổi. Hãy hủy và chọn lại mục trước khi tiếp tục.",
    ))
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.invalidate_upload_scope();
        self.cancel_active_transfers();
    }
}

#[derive(IntoElement)]
struct BrowserPanes {
    switch: Div,
    active: Pane,
    local: Div,
    remote: Div,
}

impl RenderOnce for BrowserPanes {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let row = div().flex().gap_3().min_w_0();
        if window.viewport_size().width >= px(820.) {
            row.flex_1()
                .min_h(px(300.))
                .child(self.local)
                .child(self.remote)
        } else {
            row.flex_1().flex_col().child(self.switch).child(
                div()
                    .flex_1()
                    .min_h(px(260.))
                    .flex()
                    .min_w_0()
                    .child(match self.active {
                        Pane::Local => self.local,
                        Pane::Remote => self.remote,
                    }),
            )
        }
    }
}

fn saved_ssh_hosts(hosts: &[Host]) -> Vec<&Host> {
    hosts
        .iter()
        .filter(|host| host.profile.protocol == Protocol::Ssh)
        .collect()
}

fn saved_host_picker_label(vi: bool) -> &'static str {
    if vi {
        "Máy chủ SSH đã lưu"
    } else {
        "Saved SSH hosts"
    }
}

fn control(
    id: &'static str,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    button_sm(id, label, selected).on_click(cx.listener(move |this, _, _, cx| {
        this.files.activate(id);
        cx.notify();
    }))
}

fn format_breadcrumb_path(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return "/".to_owned();
    }
    const MAX_TAIL_SEGMENTS: usize = 3;
    let mut parts = vec!["/"];
    if segments.len() > MAX_TAIL_SEGMENTS {
        parts.push("…");
        parts.extend(&segments[segments.len() - MAX_TAIL_SEGMENTS..]);
    } else {
        parts.extend(segments);
    }
    parts.join(" › ")
}

fn breadcrumb_bar(id: &'static str, path: &str) -> Stateful<Div> {
    let full_path = if path.trim().is_empty() {
        "/".to_owned()
    } else {
        path.to_owned()
    };
    let display = format_breadcrumb_path(&full_path);
    div()
        .id(id)
        .w_full()
        .min_w_0()
        .px_2()
        .py(px(3.))
        .rounded(px(4.))
        .bg(rgb(theme::bg()))
        .border_1()
        .border_color(rgb(theme::border()))
        .tooltip(move |_, cx| text_tooltip(full_path.clone(), cx))
        .child(ellipsis_text(
            display,
            theme::muted(),
            12.,
            FontWeight::NORMAL,
            true,
        ))
}

fn columns_with_icon(
    icon: impl IntoElement,
    name: impl Into<SharedString>,
    size: impl Into<SharedString>,
    modified: impl Into<SharedString>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(32.))
        .px_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(icon)
                .child(div().flex_1().min_w_0().child(ellipsis_text(
                    name,
                    theme::text(),
                    13.,
                    FontWeight::NORMAL,
                    false,
                ))),
        )
        .child(
            div()
                .w(px(68.))
                .flex_shrink_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(size.into()),
        )
        .child(
            div()
                .w(px(84.))
                .flex_shrink_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(modified.into()),
        )
}

fn folder_button(
    id: &'static str,
    label: &'static str,
    request: Request,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    button(id, label, false).on_click(cx.listener(move |this, _, _, cx| {
        this.files.load_folder(request.clone(), cx);
    }))
}

fn columns(
    name: impl Into<SharedString>,
    size: impl Into<SharedString>,
    modified: impl Into<SharedString>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(32.))
        .px_3()
        .text_size(px(12.))
        .border_b_1()
        .border_color(rgb(theme::border()))
        // Clip the painted name at its cell boundary after GPUI measures the text.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(name.into()),
        )
        .child(
            div()
                .w(px(68.))
                .flex_shrink_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .child(size.into()),
        )
        .child(
            div()
                .w(px(84.))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .child(modified.into()),
        )
}

fn transfer_card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::border()))
        .bg(rgb(theme::surface()))
}

fn cancellation_notice(id: u64, vi: bool) -> String {
    if vi {
        format!("Đã yêu cầu hủy tiến trình {id}.")
    } else {
        format!("Cancellation requested for transfer {id}.")
    }
}

fn queue_summary([total, completed, active, failed]: [usize; 4], vi: bool) -> String {
    if vi {
        format!(
            "{total} tiến trình · {completed} hoàn tất · {active} đang chạy · {failed} thất bại"
        )
    } else {
        let noun = if total == 1 { "transfer" } else { "transfers" };
        format!("{total} {noun} · {completed} completed · {active} active · {failed} failed")
    }
}

fn file_basename(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

fn transfer_progress_percent(transfer: &sftp::TransferSnapshot) -> Option<u8> {
    if transfer.kind == sftp::TransferKind::Upload
        && !matches!(transfer.status, TransferStatus::Succeeded)
    {
        return None;
    }
    match transfer.status {
        TransferStatus::Running => match (transfer.bytes_transferred, transfer.total_bytes) {
            (Some(done), Some(total)) if total > 0 => {
                Some(((u128::from(done.min(total)) * 100) / u128::from(total)) as u8)
            }
            _ => None,
        },
        TransferStatus::Succeeded => match (transfer.bytes_transferred, transfer.total_bytes) {
            (Some(_), Some(_)) => Some(100),
            _ => None,
        },
        _ => None,
    }
}

fn format_transfer_progress(transfer: &sftp::TransferSnapshot, vi: bool) -> Option<String> {
    match transfer.status {
        TransferStatus::Running => match transfer.kind {
            sftp::TransferKind::Upload => Some(match transfer.total_bytes {
                Some(total) => format!(
                    "{} · {}",
                    if vi { "Đang tải lên" } else { "Uploading" },
                    format_size(total)
                ),
                None => (if vi { "Đang tải lên" } else { "Uploading" }).to_owned(),
            }),
            sftp::TransferKind::Download => {
                match (transfer.bytes_transferred, transfer.total_bytes) {
                    (Some(done), Some(total)) if total > 0 => {
                        let pct = ((u128::from(done.min(total)) * 100) / u128::from(total)) as u8;
                        Some(format!(
                            "{pct}% · {} / {}",
                            format_size(done),
                            format_size(total)
                        ))
                    }
                    (Some(done), _) => Some(format_size(done)),
                    (None, Some(total)) => Some(format_size(total)),
                    (None, None) => None,
                }
            }
        },
        TransferStatus::Succeeded => transfer
            .total_bytes
            .or(transfer.bytes_transferred)
            .map(format_size),
        TransferStatus::Queued => transfer.total_bytes.map(format_size),
        TransferStatus::Failed(_) | TransferStatus::Cancelled => None,
    }
}

fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

fn format_sftp_error(error: sftp::Error) -> &'static str {
    match error {
        sftp::Error::InvalidEndpoint => t(
            "Invalid SFTP host or port.",
            "Máy chủ hoặc cổng SFTP không hợp lệ.",
        ),
        sftp::Error::InvalidUser => t("Invalid SSH username.", "Tên đăng nhập SSH không hợp lệ."),
        sftp::Error::InvalidPath => t(
            "Invalid path. Names containing * ? [ ] \\ are not supported.",
            "Đường dẫn không hợp lệ. Không hỗ trợ tên chứa * ? [ ] \\.",
        ),
        sftp::Error::InvalidListing => t(
            "Could not parse remote folder listing.",
            "Không thể đọc danh sách thư mục từ xa.",
        ),
        sftp::Error::Collision => t("Destination already exists.", "Tệp đích đã tồn tại."),
        sftp::Error::Cancelled => t("Transfer was cancelled.", "Tiến trình truyền đã bị hủy."),
        sftp::Error::Timeout => t(
            "SFTP operation timed out.",
            "Thao tác SFTP đã quá thời gian chờ.",
        ),
        sftp::Error::OutputLimit => t(
            "Remote response exceeded size limit.",
            "Phản hồi từ máy chủ vượt giới hạn cho phép.",
        ),
        sftp::Error::Process => t(
            "Could not run the system sftp client.",
            "Không thể khởi chạy tiến trình sftp hệ thống.",
        ),
        sftp::Error::Remote => t(
            "Remote server rejected the SFTP request.",
            "Máy chủ từ xa đã từ chối yêu cầu SFTP.",
        ),
        sftp::Error::Local => t(
            "Could not access the local file or folder.",
            "Không thể truy cập tệp hoặc thư mục cục bộ.",
        ),
        sftp::Error::Cleanup => t(
            "Could not remove the temporary upload. Refresh and check for a .mrw-upload file.",
            "Không thể xóa tệp tải lên tạm. Hãy làm mới và kiểm tra tệp .mrw-upload.",
        ),
        sftp::Error::UnsupportedRename => t(
            "Only regular files can be renamed safely on this server.",
            "Chỉ có thể đổi tên an toàn cho tệp thường trên máy chủ này.",
        ),
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn transfer_status_label(status: TransferStatus) -> &'static str {
    match status {
        TransferStatus::Queued => "Queued",
        TransferStatus::Running => "Running",
        TransferStatus::Succeeded => "Succeeded",
        TransferStatus::Cancelled => "Cancelled",
        TransferStatus::Failed(_) => "Failed",
    }
}

fn remote_parent_path(path: &str) -> Option<String> {
    if path.is_empty() || path == "/" {
        return None;
    }
    let parent = path.rsplit_once('/').map_or(
        "/",
        |(parent, _)| {
            if parent.is_empty() { "/" } else { parent }
        },
    );
    Some(parent.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_worker_rejects_changed_saved_route_before_transport_plan() {
        use super::super::home::{ConnectionOptions, Profile};
        let mut host = Host {
            id: "fixture".into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: "fixture".into(),
                address: "db.example.test".into(),
                port: 2222,
                protocol: Protocol::Ssh,
                environment: Environment::Production,
                tags: String::new(),
            },
            options: ConnectionOptions::default(),
        };
        host.options.proxy_jump = Some("jump-a.example.test".into());
        let endpoint = workspace_core::ssh::Endpoint::new("db.example.test", 2222).unwrap();
        let pin = FilesPin {
            host: host.clone(),
            user: "deploy".into(),
        };
        assert!(
            remote_plan(
                Ok(vec![host.clone()]),
                Some("fixture"),
                &endpoint,
                "deploy",
                Some(&pin)
            )
            .is_ok()
        );
        let mut changed = host;
        changed.options.proxy_jump = Some("jump-b.example.test".into());
        // Independent user-configured Files setup could still resolve the changed route.
        assert!(
            remote_plan(
                Ok(vec![changed.clone()]),
                Some("fixture"),
                &endpoint,
                "deploy",
                None
            )
            .is_ok()
        );
        // A pinned dock never silently adopts it.
        assert!(
            remote_plan(
                Ok(vec![changed.clone()]),
                Some("fixture"),
                &endpoint,
                "deploy",
                Some(&pin)
            )
            .is_err()
        );
        assert!(
            remote_plan(
                Ok(vec![changed]),
                Some("fixture"),
                &endpoint,
                "ops",
                Some(&pin)
            )
            .is_err()
        );
    }

    #[test]
    fn dock_cannot_replace_an_existing_remote_listing_or_pending_load() {
        let mut screen = Screen::default();
        assert!(screen.can_prepare_dock());
        screen.remote_loading = true;
        assert!(!screen.can_prepare_dock());
        screen.remote_loading = false;
        screen.remote_entries = Some(Vec::new());
        assert!(!screen.can_prepare_dock());
        screen.remote_entries = None;
        assert!(screen.can_prepare_dock());
        // Metadata-only client: no process or remote request.
        screen.sftp = Some(Arc::new(
            SftpClient::new(
                sftp::Endpoint::new("other.example.test", 22).unwrap(),
                "other-account",
                "/nonexistent/fixture-known-hosts",
            )
            .unwrap(),
        ));
        assert!(!screen.can_prepare_dock());
        screen.sftp = None;
        assert!(screen.can_prepare_dock());
    }

    #[test]
    fn switching_panes_changes_active_pane() {
        let mut screen = Screen::default();
        screen.activate("files-local");
        assert_eq!(screen.pane, Pane::Local);

        screen.activate("files-remote");
        assert_eq!(screen.pane, Pane::Remote);
    }

    #[test]
    fn transfer_filter_and_unknown_actions_are_inert() {
        let mut screen = Screen::default();
        screen.activate("files-remote");
        screen.activate("files-transfers");
        assert!(screen.transfers);
        screen.activate("files-active-transfers");
        assert_eq!(screen.queue_filter, QueueFilter::Active);
        screen.activate("files-completed-transfers");
        assert_eq!(screen.queue_filter, QueueFilter::Completed);
        screen.activate("files-failed-transfers");
        assert_eq!(screen.queue_filter, QueueFilter::Failed);
        screen.activate("files-local");
        for action in ["retry", "cancel", "keep-both", "replace"] {
            screen.activate(action);
            assert!(screen.transfers);
            assert_eq!(screen.queue_filter, QueueFilter::Failed);
        }
        screen.activate("files-all-transfers");
        assert_eq!(screen.queue_filter, QueueFilter::All);
        screen.activate("files-browser");
        assert!(!screen.transfers);
        assert_eq!(screen.pane, Pane::Remote);
    }

    #[test]
    fn remote_mutation_review_rejects_changed_selection_session_and_directory() {
        let host = HostTarget {
            name: "fixture-prod".into(),
            address: "fixture.example.test".into(),
            port: 22,
            environment: Some(Environment::Production),
        };
        let entry = RemoteEntry {
            name: "original.txt".into(),
            path: "/srv/fixture/original.txt".into(),
            kind: EntryKind::File,
            size: 32,
        };
        let other = RemoteEntry {
            name: "other.txt".into(),
            path: "/srv/fixture/other.txt".into(),
            kind: EntryKind::File,
            size: 64,
        };
        let mut screen = Screen::default();
        screen.active_host = Some(host.clone());
        screen.host_id = Some("fixture-host".into());
        screen.session_user = Some("fixture-user".into());
        screen.remote_path = "/srv/fixture/".into();
        screen.remote_entries = Some(vec![entry.clone(), other.clone()]);
        screen.remote_selected = Some(entry.clone());
        // SftpClient::new validates metadata only. No operation/process is started.
        screen.sftp = Some(Arc::new(
            SftpClient::new(
                sftp::Endpoint::new(&host.address, host.port).unwrap(),
                "fixture-user",
                "/nonexistent/fixture-known-hosts",
            )
            .unwrap(),
        ));
        let confirmation = screen.begin_mutation_review().unwrap();
        let target = confirmation.target.clone();
        assert_eq!(target.directory, "/srv/fixture");
        assert_eq!(target.username, "fixture-user");
        assert!(target.environment.is_production());
        screen.safety_dialog = Some(SafetyDialog::ConfirmDelete {
            review: confirmation.clone(),
        });
        assert!(screen.mutation_target_matches(&target));

        screen.remote_selected = Some(other);
        assert!(!screen.mutation_target_matches(&target));
        screen.remote_selected = Some(entry.clone());
        screen.remote_loading = true;
        assert!(!screen.mutation_target_matches(&target));
        screen.remote_loading = false;
        screen.remote_path = "/srv/stale".into();
        assert!(screen.mutation_target().is_none());
        screen.remote_path = "/srv/fixture".into();
        screen.session_user = Some("different-user".into());
        assert!(!screen.mutation_target_matches(&target));
        screen.session_user = Some("fixture-user".into());
        screen.host_generation += 1;
        assert!(!screen.mutation_target_matches(&target));

        assert!(screen.dismiss_safety_dialog_state());
        assert!(screen.safety_dialog.is_none());
        assert_eq!(screen.remote_selected.as_ref(), Some(&entry));
        assert!(screen.sftp.is_some());
        assert!(!screen.dismiss_safety_dialog_state());
        // Cancel also discards a rename's invalid-input message, without touching the browser.
        let current = screen.begin_mutation_review().unwrap();
        assert_ne!(current.revision, confirmation.revision);
        assert!(!confirmation.permits(Some(&current), Some(&current.target)));
        screen.safety_dialog = Some(SafetyDialog::Rename { review: current });
        screen.rename_error = Some("invalid name".into());
        assert!(screen.dismiss_safety_dialog_state());
        assert!(screen.rename_error.is_none());
        assert_eq!(screen.remote_selected.as_ref(), Some(&entry));
    }

    #[test]
    fn overwrite_confirm_requires_explicit_acknowledgment_and_cancel_clears_dialog() {
        let prod_host = HostTarget {
            name: "prod-api-01".into(),
            address: "api-01.prod.mrw.test".into(),
            port: 22,
            environment: Some(Environment::Production),
        };
        let mut screen = Screen::default();
        screen.transfer_hosts.insert(7, prod_host.clone());
        let snapshots = vec![sftp::TransferSnapshot {
            id: 7,
            kind: sftp::TransferKind::Upload,
            source: "/local/app.tar.gz".into(),
            destination: "/srv/releases/app.tar.gz".into(),
            status: TransferStatus::Failed(sftp::Error::Collision),
            bytes_transferred: None,
            total_bytes: Some(2048),
        }];
        assert!(screen.detect_collision_for_prompt(&snapshots));
        assert!(matches!(
            screen.safety_dialog,
            Some(SafetyDialog::OverwriteConfirm {
                kind: OverwriteKind::Upload,
                ref name,
                ref host,
                acknowledged: false,
                ..
            }) if name == "app.tar.gz" && host == &prod_host && host.is_production()
        ));
        // Second poll of the same failed transfer ID must not re-open automatically.
        screen.safety_dialog = None;
        assert!(!screen.detect_collision_for_prompt(&snapshots));

        // Explicit acknowledgment flips acknowledged from false -> true; cancel clears dialog.
        screen.open_overwrite_confirm(
            OverwriteKind::Upload,
            "/local/app.tar.gz".into(),
            "/srv/releases/app.tar.gz".into(),
            prod_host.clone(),
            None,
        );
        if let Some(SafetyDialog::OverwriteConfirm { acknowledged, .. }) = &mut screen.safety_dialog
        {
            *acknowledged = true;
        }
        assert!(matches!(
            screen.safety_dialog,
            Some(SafetyDialog::OverwriteConfirm {
                acknowledged: true,
                ..
            })
        ));
        screen.safety_dialog = None;
        assert!(screen.safety_dialog.is_none());

        // Download collision replaces a local file on this Mac: host is source only, never Production warning.
        let dl_en = overwrite_prompt_copy(OverwriteKind::Download, "app.tar.gz", &prod_host, false);
        let dl_vi = overwrite_prompt_copy(OverwriteKind::Download, "app.tar.gz", &prod_host, true);
        assert!(!dl_en.warns_production);
        assert!(!dl_vi.warns_production);
        assert_eq!(dl_en.host_row_label, "Source host");
        assert_eq!(dl_vi.host_row_label, "Máy chủ nguồn");
        assert!(dl_en.summary.contains("local file on this Mac"));
        assert!(dl_en.ack_label.contains("local file on this Mac"));
        assert!(dl_vi.summary.contains("Tệp cục bộ trên máy Mac này"));
        assert!(!dl_en.summary.contains("Production"));
        assert!(!dl_vi.summary.contains("Production"));

        // Upload collision on Production warns Production and marks host as Target host.
        let ul_en = overwrite_prompt_copy(OverwriteKind::Upload, "app.tar.gz", &prod_host, false);
        let ul_vi = overwrite_prompt_copy(OverwriteKind::Upload, "app.tar.gz", &prod_host, true);
        assert!(ul_en.warns_production);
        assert!(ul_vi.warns_production);
        assert_eq!(ul_en.host_row_label, "Target host");
        assert_eq!(ul_vi.host_row_label, "Máy chủ đích");
        assert!(ul_en.summary.contains("Production"));
        assert!(ul_vi.summary.contains("Production"));

        // Rename collision on Production also warns Production and marks host as Target host.
        let rn_en = overwrite_prompt_copy(OverwriteKind::Rename, "app.tar.gz", &prod_host, false);
        let rn_vi = overwrite_prompt_copy(OverwriteKind::Rename, "app.tar.gz", &prod_host, true);
        assert!(rn_en.warns_production);
        assert!(rn_vi.warns_production);
        assert_eq!(rn_en.host_row_label, "Target host");
        assert_eq!(rn_vi.host_row_label, "Máy chủ đích");

        // Non-production upload/rename does not show Production warning.
        let dev_host = HostTarget {
            name: "dev-sandbox-01".into(),
            address: "sandbox-01.dev.mrw.test".into(),
            port: 22,
            environment: Some(Environment::Development),
        };
        assert!(
            !overwrite_prompt_copy(OverwriteKind::Upload, "app.tar.gz", &dev_host, false)
                .warns_production
        );
        assert!(
            !overwrite_prompt_copy(OverwriteKind::Rename, "app.tar.gz", &dev_host, false)
                .warns_production
        );
    }

    #[test]
    fn transfer_status_labels_cover_terminal_and_active_states() {
        assert_eq!(transfer_status_label(TransferStatus::Queued), "Queued");
        assert_eq!(transfer_status_label(TransferStatus::Running), "Running");
        assert_eq!(
            transfer_status_label(TransferStatus::Succeeded),
            "Succeeded"
        );
        assert_eq!(
            transfer_status_label(TransferStatus::Cancelled),
            "Cancelled"
        );
        assert_eq!(
            transfer_status_label(TransferStatus::Failed(sftp::Error::Timeout)),
            "Failed"
        );
    }

    #[test]
    fn remote_parent_path_keeps_root_bounded() {
        assert_eq!(remote_parent_path("/"), None);
        assert_eq!(remote_parent_path("/srv"), Some("/".into()));
        assert_eq!(remote_parent_path("/srv/www/site"), Some("/srv/www".into()));
        assert_eq!(remote_parent_path(""), None);
    }

    #[test]
    fn file_basename_and_size_formatting_handle_edge_cases() {
        assert_eq!(file_basename("/srv/releases/app.tar.gz"), "app.tar.gz");
        assert_eq!(file_basename("/srv/releases/"), "releases");
        assert_eq!(file_basename("/"), "/");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(3 * 1024 * 1024), "3.0 MB");
        assert!(!format_sftp_error(sftp::Error::Timeout).is_empty());
        assert!(!format_sftp_error(sftp::Error::Collision).is_empty());
    }

    #[test]
    fn switching_sftp_host_clears_previous_host_state_and_rejects_stale_generation() {
        let host_a = HostTarget {
            name: "prod-api-01".into(),
            address: "api-01.prod.mrw.test".into(),
            port: 22,
            environment: Some(Environment::Production),
        };
        let host_b = HostTarget {
            name: "dev-sandbox-01".into(),
            address: "sandbox-01.dev.mrw.test".into(),
            port: 2222,
            environment: Some(Environment::Development),
        };
        let mut screen = Screen::default();
        let entry_a = RemoteEntry {
            name: "secrets.env".into(),
            path: "/srv/prod/secrets.env".into(),
            kind: EntryKind::File,
            size: 128,
        };
        screen.active_host = Some(host_a.clone());
        screen.remote_path = "/srv/prod".into();
        screen.remote_entries = Some(vec![entry_a.clone()]);
        screen.remote_selected = Some(entry_a);
        screen.remote_loading = true;
        screen.remote_error = Some("old error".into());
        screen.remote_notice = Some("old notice".into());
        let gen_a = screen.host_generation;

        assert!(screen.request_host_switch_state(host_b.clone(), None, 0));
        assert_eq!(screen.active_host, Some(host_b));
        assert!(screen.sftp.is_none());
        assert!(screen.remote_entries.is_none());
        assert!(screen.remote_selected.is_none());
        assert_eq!(screen.remote_path, "/");
        assert!(!screen.remote_loading);
        assert!(screen.remote_error.is_none());
        assert!(screen.remote_notice.is_none());
        assert!(screen.safety_dialog.is_none());
        // Stale async callbacks from host A must be discarded.
        assert!(!screen.accept_generation(gen_a));
        assert!(screen.accept_generation(screen.host_generation));
    }

    #[test]
    fn switching_host_with_active_transfers_prompts_and_keeps_transfer_tagged_to_old_host() {
        let host_a = HostTarget {
            name: "prod-api-01".into(),
            address: "api-01.prod.mrw.test".into(),
            port: 22,
            environment: Some(Environment::Production),
        };
        let host_b = HostTarget {
            name: "stg-web-01".into(),
            address: "web-01.staging.mrw.test".into(),
            port: 22,
            environment: Some(Environment::Staging),
        };
        let mut screen = Screen::default();
        screen.active_host = Some(host_a.clone());
        screen.remote_path = "/srv/releases".into();
        screen.transfer_hosts.insert(42, host_a.clone());
        let gen_a = screen.host_generation;

        // While host A has an active transfer, switching prompts instead of silently replacing A.
        assert!(!screen.request_host_switch_state(host_b.clone(), Some("deploy".into()), 1));
        assert_eq!(screen.active_host, Some(host_a.clone()));
        assert_eq!(screen.host_generation, gen_a);
        assert!(matches!(
            screen.safety_dialog,
            Some(SafetyDialog::SwitchHostConfirm {
                ref current,
                ref next,
                active_count: 1,
                ..
            }) if current == &host_a && next == &host_b
        ));

        // After user confirms switch, browser resets to host B while transfer #42 remains tagged to host A.
        screen.reset_remote_session_for_host(host_b.clone());
        assert_eq!(screen.active_host, Some(host_b));
        assert_ne!(screen.host_generation, gen_a);
        assert_eq!(screen.transfer_hosts.get(&42), Some(&host_a));
    }

    #[test]
    fn transfer_progress_shows_percent_only_when_both_download_sizes_known_and_never_fakes_upload_percent()
     {
        let dl_known = sftp::TransferSnapshot {
            id: 1,
            kind: sftp::TransferKind::Download,
            source: "/srv/file.bin".into(),
            destination: "/tmp/file.bin".into(),
            status: TransferStatus::Running,
            bytes_transferred: Some(5 * 1024 * 1024),
            total_bytes: Some(10 * 1024 * 1024),
        };
        assert_eq!(transfer_progress_percent(&dl_known), Some(50));
        assert_eq!(
            format_transfer_progress(&dl_known, false).as_deref(),
            Some("50% · 5.0 MB / 10.0 MB")
        );

        let dl_unknown_total = sftp::TransferSnapshot {
            total_bytes: None,
            ..dl_known.clone()
        };
        assert_eq!(transfer_progress_percent(&dl_unknown_total), None);
        let text = format_transfer_progress(&dl_unknown_total, false).unwrap();
        assert!(!text.contains('%'));
        assert!(text.contains("5.0 MB"));

        let ul_running = sftp::TransferSnapshot {
            id: 2,
            kind: sftp::TransferKind::Upload,
            source: "/tmp/release.tar.gz".into(),
            destination: "/srv/release.tar.gz".into(),
            status: TransferStatus::Running,
            bytes_transferred: None,
            total_bytes: Some(4 * 1024 * 1024),
        };
        assert_eq!(transfer_progress_percent(&ul_running), None);
        let en = format_transfer_progress(&ul_running, false).unwrap();
        let vi = format_transfer_progress(&ul_running, true).unwrap();
        assert!(!en.contains('%') && en.contains("Uploading") && en.contains("4.0 MB"));
        assert!(!vi.contains('%') && vi.contains("Đang tải lên") && vi.contains("4.0 MB"));

        let failed = sftp::TransferSnapshot {
            status: TransferStatus::Failed(sftp::Error::Timeout),
            ..ul_running.clone()
        };
        let cancelled = sftp::TransferSnapshot {
            status: TransferStatus::Cancelled,
            ..ul_running
        };
        assert_eq!(format_transfer_progress(&failed, false), None);
        assert_eq!(format_transfer_progress(&cancelled, false), None);
    }

    #[test]
    fn breadcrumb_path_preserves_shallow_segments_and_elides_deep_middle() {
        assert_eq!(format_breadcrumb_path("/"), "/");
        assert_eq!(format_breadcrumb_path(""), "/");
        assert_eq!(
            format_breadcrumb_path("/deploy/release-2026-12"),
            "/ › deploy › release-2026-12"
        );
        assert_eq!(
            format_breadcrumb_path("/srv/releases/current"),
            "/ › srv › releases › current"
        );
        assert_eq!(
            format_breadcrumb_path("/Users/ops/projects/mrw/deploy/release-2026-12"),
            "/ › … › mrw › deploy › release-2026-12"
        );
    }

    #[test]
    fn retry_stays_on_the_original_host_and_rows_are_newest_first() {
        let client = Arc::new(
            SftpClient::new(
                sftp::Endpoint::new("example.test", 22).unwrap(),
                "agent",
                "/nonexistent/known_hosts",
            )
            .unwrap(),
        );
        let original = HostTarget::from_endpoint("10.0.0.1", 22);
        let context = TransferContext {
            client,
            host: original.clone(),
            kind: sftp::TransferKind::Upload,
            // A missing local file fails before any process or connection.
            source: "/nonexistent/source".into(),
            destination: "/srv/a  b ".into(),
            size: None,
        };
        let mut screen = Screen::default();
        let first = screen
            .enqueue_context(&context, sftp::ConflictPolicy::Replace)
            .unwrap();
        screen.active_host = Some(HostTarget::from_endpoint("10.0.0.2", 22));
        assert!(
            screen
                .transfer_queue
                .cancel_all_and_wait(Duration::from_secs(5))
        );
        // Only network-like failures offer a retry: this one failed locally.
        let mut row = screen.queue_rows().remove(0);
        assert!(screen.requeue_failed(&row).is_none());

        row.status = TransferStatus::Failed(sftp::Error::Timeout);
        let (second, host) = screen.requeue_failed(&row).unwrap().unwrap();
        assert_eq!(host, original);
        assert_eq!(screen.transfer_hosts[&second], original);
        // The old row gives up its context, so it cannot be retried twice.
        assert!(screen.requeue_failed(&row).is_none());
        let rows = screen.queue_rows();
        assert_eq!((rows[0].id, rows[1].id), (second, first));
        assert_eq!(rows[0].destination, "/srv/a  b ");
    }

    #[test]
    fn download_rows_take_the_listed_size() {
        let client = SftpClient::new(
            sftp::Endpoint::new("example.test", 22).unwrap(),
            "agent",
            "/nonexistent/known_hosts",
        )
        .unwrap();
        let context = TransferContext {
            client: Arc::new(client),
            host: HostTarget::from_endpoint("10.0.0.1", 22),
            kind: sftp::TransferKind::Download,
            // The existing destination collides before any process starts.
            source: "/srv/file".into(),
            destination: env!("CARGO_MANIFEST_DIR").into(),
            size: Some(2048),
        };
        let mut screen = Screen::default();
        screen
            .enqueue_context(&context, sftp::ConflictPolicy::Reject)
            .unwrap();
        assert_eq!(screen.queue_rows()[0].total_bytes, Some(2048));
    }

    #[test]
    fn queue_wording_and_parent_paths() {
        let summary = queue_summary([1, 0, 1, 0], false);
        assert!(summary.starts_with("1 transfer ·"), "{summary}");
        assert!(cancellation_notice(3, true).contains("hủy"));
        assert_eq!(remote_parent_path("/a /b ").as_deref(), Some("/a "));
    }

    fn sample_host(id: &str, protocol: Protocol, revision: i64, env: Environment) -> Host {
        Host {
            options: Default::default(),
            id: id.into(),
            revision,
            favorite: false,
            profile: super::super::home::Profile {
                name: format!("host-{id}"),
                address: format!("{id}.example.test"),
                port: 22,
                protocol,
                environment: env,
                tags: String::new(),
            },
        }
    }

    #[test]
    fn saved_ssh_hosts_filters_out_rdp_and_localizes_picker_label() {
        let hosts = vec![
            sample_host("ssh-1", Protocol::Ssh, 1, Environment::Production),
            sample_host("rdp-1", Protocol::Rdp, 1, Environment::Development),
            sample_host("ssh-2", Protocol::Ssh, 2, Environment::Staging),
        ];
        let ssh = saved_ssh_hosts(&hosts);
        assert_eq!(ssh.len(), 2);
        assert_eq!(ssh[0].id, "ssh-1");
        assert_eq!(ssh[1].id, "ssh-2");
        assert_eq!(saved_host_picker_label(false), "Saved SSH hosts");
        assert_eq!(saved_host_picker_label(true), "Máy chủ SSH đã lưu");
    }

    #[test]
    fn cancelling_same_endpoint_account_switch_keeps_browser_and_transfer_client() {
        let host = sample_host("shared", Protocol::Ssh, 1, Environment::Development);
        let target = HostTarget::from_host(&host);
        let client = Arc::new(
            SftpClient::new(
                sftp::Endpoint::new(&target.address, target.port).unwrap(),
                "ops",
                "/nonexistent/known_hosts",
            )
            .unwrap(),
        );
        let entry = RemoteEntry {
            name: "report".into(),
            path: "/home/ops/report".into(),
            kind: EntryKind::File,
            size: 100,
        };
        let mut screen = Screen::default();
        screen.host_id = Some(host.id.clone());
        screen.active_host = Some(target.clone());
        screen.session_user = Some("ops".into());
        screen.sftp = Some(client.clone());
        screen.remote_path = "/home/ops".into();
        screen.remote_entries = Some(vec![entry.clone()]);
        screen.remote_selected = Some(entry.clone());
        screen.transfer_contexts.insert(
            7,
            TransferContext {
                client: client.clone(),
                host: target.clone(),
                kind: sftp::TransferKind::Download,
                source: entry.path.clone(),
                destination: "/nonexistent/report".into(),
                size: Some(entry.size),
            },
        );
        let generation = screen.host_generation;
        let request = |screen: &mut Screen, user: &str, count| {
            screen.request_host_switch_state_with_id(
                target.clone(),
                Some(host.id.clone()),
                Some(user.into()),
                count,
            )
        };
        assert!(!request(&mut screen, "ops", 1));
        assert!(!screen.has_safety_dialog());
        assert!(!request(&mut screen, "deploy", 1));
        let Some(SafetyDialog::SwitchHostConfirm {
            current,
            next,
            username,
            next_host_id,
            active_count: 1,
        }) = &screen.safety_dialog
        else {
            panic!("changing accounts must prompt before switching");
        };
        assert_eq!(current, next);
        assert_eq!(next_host_id, &screen.host_id);
        assert_eq!(username.as_deref(), Some("deploy"));
        assert!(
            current
                .switch_label(screen.session_user.as_deref())
                .starts_with("ops · ")
        );
        assert!(
            next.switch_label(username.as_deref())
                .starts_with("deploy · ")
        );
        assert!(screen.dismiss_safety_dialog_state());
        assert!(!screen.has_safety_dialog());
        assert!(screen.accept_generation(generation));
        assert_eq!(screen.host_id.as_ref(), Some(&host.id));
        assert_eq!(screen.active_host.as_ref(), Some(&target));
        assert_eq!(screen.session_user.as_deref(), Some("ops"));
        assert_eq!(screen.remote_path, "/home/ops");
        assert_eq!(screen.remote_entries.as_ref().unwrap()[0].path, entry.path);
        assert_eq!(screen.remote_selected.as_ref().unwrap().path, entry.path);
        assert!(Arc::ptr_eq(screen.sftp.as_ref().unwrap(), &client));
        assert!(Arc::ptr_eq(&screen.transfer_contexts[&7].client, &client));

        // Once the transfer finishes, the other account gets a fresh browser.
        assert!(request(&mut screen, "deploy", 0));
        assert!(!screen.accept_generation(generation));
        assert!(screen.sftp.is_none() && screen.session_user.is_none());
        assert!(screen.remote_entries.is_none() && screen.remote_selected.is_none());
        assert_eq!(screen.remote_path, "/");
        assert!(Arc::ptr_eq(&screen.transfer_contexts[&7].client, &client));
    }

    #[test]
    fn request_host_switch_state_with_id_preserves_saved_identity_and_guards_active_transfers() {
        let mut screen = Screen::default();
        let saved_prod = sample_host("prod-1", Protocol::Ssh, 3, Environment::Production);
        let saved_same_ep = Host {
            id: "prod-2".into(),
            revision: 4,
            ..saved_prod.clone()
        };
        let unsaved = sample_host("quick", Protocol::Ssh, 0, Environment::Development);

        assert!(screen.request_host_switch_state_with_id(
            HostTarget::from_host(&saved_prod),
            Some(saved_prod.id.clone()),
            Some("ops".into()),
            0,
        ));
        assert_eq!(screen.host_id.as_deref(), Some("prod-1"));
        assert!(
            screen
                .active_host
                .as_ref()
                .is_some_and(HostTarget::is_production)
        );
        assert!(screen.is_selected_saved_host(&saved_prod));
        assert!(!screen.is_selected_saved_host(&saved_same_ep));

        screen.session_user = Some("ops".into());
        assert!(!screen.request_host_switch_state_with_id(
            HostTarget::from_host(&saved_prod),
            Some(saved_prod.id.clone()),
            Some("other".into()),
            1
        ));
        assert!(matches!(
            screen.safety_dialog,
            Some(SafetyDialog::SwitchHostConfirm { .. })
        ));
        assert_eq!(screen.session_user.as_deref(), Some("ops"));
        screen.safety_dialog = None;
        // Active transfer on prod-1: switching to another host prompts without mutating host_id.
        assert!(!screen.request_host_switch_state_with_id(
            HostTarget::from_host(&saved_same_ep),
            Some(saved_same_ep.id.clone()),
            None,
            1,
        ));
        assert_eq!(screen.host_id.as_deref(), Some("prod-1"));
        assert!(matches!(
            screen.safety_dialog,
            Some(SafetyDialog::SwitchHostConfirm {
                next_host_id: Some(ref next_id),
                active_count: 1,
                ..
            }) if next_id == "prod-2"
        ));

        // Unsaved host clears host_id when switched without active transfers.
        screen.safety_dialog = None;
        assert!(screen.request_host_switch_state_with_id(
            HostTarget::from_endpoint(&unsaved.profile.address, unsaved.profile.port),
            None,
            None,
            0,
        ));
        assert_eq!(screen.host_id, None);
    }
}
