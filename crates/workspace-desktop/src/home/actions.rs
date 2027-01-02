use std::{collections::HashSet, net::IpAddr};

use super::{Environment, Host, Load, Profile, Protocol};
use crate::{components::ShellIcon, session_persistence::SessionMetadata};

/// Normalize a host address for exact endpoint matching.
pub(super) fn normalize_endpoint_address(address: &str) -> String {
    let trimmed = address.trim();
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        ip.to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

/// Deduplicated index of recent SSH endpoints from `Desktop.restored_sessions`
/// metadata, ordered most-recent-first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct RecentSshIndex {
    endpoints: Vec<(String, u16)>,
}

impl RecentSshIndex {
    /// Build a deduplicated index from `SessionMetadata` ordered oldest-to-newest.
    pub(super) fn from_sessions<'a>(
        sessions: impl DoubleEndedIterator<Item = &'a SessionMetadata>,
    ) -> Self {
        let mut seen = HashSet::new();
        let mut endpoints = Vec::new();
        for session in sessions.rev() {
            let address = normalize_endpoint_address(&session.address);
            if address.is_empty() || session.port == 0 {
                continue;
            }
            let key = (address, session.port);
            if seen.insert(key.clone()) {
                endpoints.push(key);
            }
        }
        Self { endpoints }
    }

    /// Return the 0-based recency rank if `host` is an SSH host matching an exact
    /// saved endpoint (`(normalized_address, port)`).
    pub(super) fn recency_rank(&self, host: &Host) -> Option<usize> {
        if host.profile.protocol != Protocol::Ssh {
            return None;
        }
        let target = (
            normalize_endpoint_address(&host.profile.address),
            host.profile.port,
        );
        self.endpoints
            .iter()
            .position(|endpoint| *endpoint == target)
    }

    /// Whether `host` is a saved SSH host matching a recent SSH endpoint.
    pub(super) fn matches(&self, host: &Host) -> bool {
        self.recency_rank(host).is_some()
    }

    /// Count how many saved hosts match a recent SSH endpoint.
    pub(super) fn matching_count(&self, hosts: &[Host]) -> usize {
        hosts.iter().filter(|host| self.matches(host)).count()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HostAction {
    Connect,
    ConnectionOptions,
    OpenFilesSftp,
    AddTunnel,
    CopyRdpEndpoint,
    QuickDetails,
    ToggleFavorite,
    Note,
    Edit,
    Delete,
}

impl HostAction {
    pub(super) fn is_management(self) -> bool {
        matches!(
            self,
            Self::ToggleFavorite | Self::Note | Self::Edit | Self::Delete
        )
    }

    pub(super) fn is_destructive(self) -> bool {
        self == Self::Delete
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Connect => "host-action-connect",
            Self::ConnectionOptions => "host-action-login-options",
            Self::OpenFilesSftp => "host-action-sftp",
            Self::AddTunnel => "host-action-tunnel",
            Self::CopyRdpEndpoint => "host-action-copy-rdp",
            Self::QuickDetails => "host-action-quick-details",
            Self::ToggleFavorite => "host-action-favorite",
            Self::Note => "host-action-note",
            Self::Edit => "host-action-edit",
            Self::Delete => "host-action-delete",
        }
    }
}

/// Unified contextual actions available for a host in row/card menus.
pub(super) fn contextual_host_actions(
    host: &Host,
    inventory_busy: bool,
    load_ready: bool,
) -> Vec<HostAction> {
    let mut actions = Vec::with_capacity(8);
    if load_ready {
        actions.push(HostAction::QuickDetails);
        if host.profile.protocol == Protocol::Rdp {
            actions.push(HostAction::CopyRdpEndpoint);
        }
    }
    if host.profile.protocol == Protocol::Ssh {
        actions.push(HostAction::ConnectionOptions);
        actions.push(HostAction::OpenFilesSftp);
        actions.push(HostAction::AddTunnel);
    }
    if !inventory_busy {
        actions.push(HostAction::ToggleFavorite);
        actions.push(HostAction::Note);
        actions.push(HostAction::Edit);
        actions.push(HostAction::Delete);
    }
    actions
}

pub(super) fn host_action_label(action: HostAction, host: &Host, vi: bool) -> &'static str {
    match action {
        HostAction::ConnectionOptions => {
            if vi {
                "Tùy chọn đăng nhập…"
            } else {
                "Sign-in options…"
            }
        }
        HostAction::Connect => match (host.profile.protocol, vi) {
            (Protocol::Ssh, true) => "Kết nối SSH",
            (Protocol::Ssh, false) => "Connect SSH",
            (Protocol::Rdp, true) => "Mở RDP",
            (Protocol::Rdp, false) => "Open RDP",
        },
        HostAction::OpenFilesSftp => {
            if vi {
                "Mở trong Tệp (SFTP)"
            } else {
                "Open in Files (SFTP)"
            }
        }
        HostAction::AddTunnel => {
            if vi {
                "Tạo đường hầm"
            } else {
                "Add Tunnel"
            }
        }
        HostAction::CopyRdpEndpoint => {
            if vi {
                "Sao chép địa chỉ RDP"
            } else {
                "Copy RDP endpoint"
            }
        }
        HostAction::QuickDetails => {
            if vi {
                "Xem nhanh chi tiết"
            } else {
                "Quick details"
            }
        }
        HostAction::ToggleFavorite => match (host.favorite, vi) {
            (true, true) => "Bỏ sao",
            (true, false) => "Remove star",
            (false, true) => "Gắn sao",
            (false, false) => "Star host",
        },
        HostAction::Note => {
            if vi {
                "Ghi chú máy chủ"
            } else {
                "Host note"
            }
        }
        HostAction::Edit => {
            if vi {
                "Sửa máy chủ"
            } else {
                "Edit host"
            }
        }
        HostAction::Delete => {
            if vi {
                "Xóa máy chủ"
            } else {
                "Delete host"
            }
        }
    }
}

pub(super) fn host_action_icon(action: HostAction, host: &Host) -> ShellIcon {
    match action {
        HostAction::ConnectionOptions => ShellIcon::Lock,
        HostAction::Connect => match host.profile.protocol {
            Protocol::Ssh => ShellIcon::Terminal,
            Protocol::Rdp => ShellIcon::Pc,
        },
        HostAction::OpenFilesSftp => ShellIcon::Folder,
        HostAction::AddTunnel => ShellIcon::Network,
        HostAction::CopyRdpEndpoint => ShellIcon::Copy,
        HostAction::QuickDetails => ShellIcon::Info,
        HostAction::ToggleFavorite => ShellIcon::Star,
        HostAction::Note => ShellIcon::File,
        HostAction::Edit => ShellIcon::Settings,
        HostAction::Delete => ShellIcon::Close,
    }
}

/// Only saved inventory fields are available to the details view.
pub(super) fn quick_detail_rows(profile: &Profile, vi: bool) -> [(&'static str, String, bool); 5] {
    let environment = match (profile.environment, vi) {
        (Environment::Development, true) => "Phát triển",
        (Environment::Staging, true) => "Tiền sản xuất",
        (Environment::Production, true) => "Sản xuất",
        (environment, false) => environment.label(),
    };
    let tags = if profile.tags.is_empty() {
        if vi { "Không có" } else { "None" }
    } else {
        &profile.tags
    };
    [
        (
            if vi { "Địa chỉ" } else { "Address" },
            profile.address.clone(),
            true,
        ),
        (
            if vi { "Cổng" } else { "Port" },
            profile.port.to_string(),
            true,
        ),
        (
            if vi { "Giao thức" } else { "Protocol" },
            profile.protocol.label().to_owned(),
            false,
        ),
        (
            if vi { "Môi trường" } else { "Environment" },
            environment.to_owned(),
            false,
        ),
        (if vi { "Thẻ" } else { "Tags" }, tags.to_owned(), false),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolbarMenuAction {
    Reload,
    ImportSshConfig,
    ImportJson,
    ExportJson,
}

impl ToolbarMenuAction {
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Reload => "reload-hosts",
            Self::ImportSshConfig => "import-ssh-config",
            Self::ImportJson => "import-hosts",
            Self::ExportJson => "export-hosts",
        }
    }

    pub(super) fn icon(self) -> ShellIcon {
        match self {
            Self::Reload => ShellIcon::Refresh,
            Self::ImportSshConfig => ShellIcon::Terminal,
            Self::ImportJson => ShellIcon::Upload,
            Self::ExportJson => ShellIcon::Download,
        }
    }

    pub(super) fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Reload, true) => "Tải lại danh sách",
            (Self::Reload, false) => "Reload inventory",
            (Self::ImportSshConfig, true) => "Nhập ~/.ssh/config…",
            (Self::ImportSshConfig, false) => "Import ~/.ssh/config…",
            (Self::ImportJson, true) => "Nhập JSON…",
            (Self::ImportJson, false) => "Import JSON…",
            (Self::ExportJson, true) => "Xuất JSON…",
            (Self::ExportJson, false) => "Export JSON…",
        }
    }
}

/// Secondary inventory toolbar actions grouped under the More menu.
pub(super) fn toolbar_menu_actions(
    load: Load,
    saving: bool,
    metadata_review_open: bool,
    editing: bool,
) -> Vec<ToolbarMenuAction> {
    if saving || metadata_review_open || editing || load == Load::Loading {
        return Vec::new();
    }
    let mut actions = vec![ToolbarMenuAction::Reload];
    if load == Load::Ready {
        actions.push(ToolbarMenuAction::ImportSshConfig);
        actions.push(ToolbarMenuAction::ImportJson);
        actions.push(ToolbarMenuAction::ExportJson);
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::{ConnectionOptions, Environment, Profile};

    fn mk_host(id: &str, name: &str, address: &str, port: u16, protocol: Protocol) -> Host {
        Host {
            id: id.into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: name.into(),
                address: address.into(),
                port,
                protocol,
                environment: Environment::Production,
                tags: String::new(),
            },
            options: ConnectionOptions::default(),
        }
    }

    fn mk_session(label: &str, address: &str, port: u16, user: &str) -> SessionMetadata {
        SessionMetadata {
            label: label.into(),
            address: address.into(),
            port,
            user: user.into(),
        }
    }

    #[test]
    fn recent_ssh_index_matches_exact_saved_ssh_endpoints_only() {
        let sessions = [
            mk_session("oldest-ssh", "OLD.EXAMPLE.TEST", 22, "alice"),
            mk_session("unsaved-adhoc", "adhoc.example.test", 22, "bob"),
            mk_session("ipv6-session", "2001:0db8::0001", 2222, "ops"),
            mk_session("newest-ssh", "old.example.test", 22, "carol"),
        ];
        let index = RecentSshIndex::from_sessions(sessions.iter());

        // Deduplicated and ordered most-recent-first: old.example.test:22, 2001:db8::1:2222, adhoc.example.test:22
        let old_host = mk_host("1", "Old SSH", "old.example.test", 22, Protocol::Ssh);
        let ipv6_host = mk_host("2", "IPv6 SSH", "2001:db8::1", 2222, Protocol::Ssh);
        let wrong_port = mk_host("3", "Wrong Port", "old.example.test", 2200, Protocol::Ssh);
        let rdp_same_endpoint = mk_host("4", "RDP Box", "old.example.test", 22, Protocol::Rdp);
        let same_label_only = mk_host(
            "5",
            "unsaved-adhoc",
            "other.example.test",
            22,
            Protocol::Ssh,
        );

        assert_eq!(index.recency_rank(&old_host), Some(0));
        assert_eq!(index.recency_rank(&ipv6_host), Some(1));
        assert!(!index.matches(&wrong_port));
        assert!(!index.matches(&rdp_same_endpoint));
        assert!(!index.matches(&same_label_only));

        // matching_count only counts known saved SSH hosts, never unsaved restored sessions or RDP.
        let hosts = vec![
            old_host,
            ipv6_host,
            wrong_port,
            rdp_same_endpoint,
            same_label_only,
        ];
        assert_eq!(index.matching_count(&hosts), 2);
    }

    #[test]
    fn contextual_host_actions_cover_ssh_rdp_and_busy_states() {
        let mut ssh_host = mk_host("1", "prod-api", "api.example.test", 22, Protocol::Ssh);
        let rdp_host = mk_host("2", "win-box", "win.example.test", 3389, Protocol::Rdp);

        assert_eq!(
            contextual_host_actions(&ssh_host, false, true),
            vec![
                HostAction::QuickDetails,
                HostAction::ConnectionOptions,
                HostAction::OpenFilesSftp,
                HostAction::AddTunnel,
                HostAction::ToggleFavorite,
                HostAction::Note,
                HostAction::Edit,
                HostAction::Delete,
            ]
        );
        assert_eq!(
            contextual_host_actions(&rdp_host, false, true),
            vec![
                HostAction::QuickDetails,
                HostAction::CopyRdpEndpoint,
                HostAction::ToggleFavorite,
                HostAction::Note,
                HostAction::Edit,
                HostAction::Delete,
            ]
        );
        assert!(contextual_host_actions(&ssh_host, true, true).contains(&HostAction::QuickDetails));
        assert!(
            !contextual_host_actions(&ssh_host, true, false).contains(&HostAction::QuickDetails)
        );
        assert!(contextual_host_actions(&rdp_host, true, false).is_empty());

        assert_eq!(
            host_action_label(HostAction::ToggleFavorite, &ssh_host, false),
            "Star host"
        );
        assert_eq!(
            host_action_label(HostAction::ToggleFavorite, &ssh_host, true),
            "Gắn sao"
        );
        ssh_host.favorite = true;
        assert_eq!(
            host_action_label(HostAction::ToggleFavorite, &ssh_host, false),
            "Remove star"
        );
        assert_eq!(
            host_action_label(HostAction::ToggleFavorite, &ssh_host, true),
            "Bỏ sao"
        );
        assert!(HostAction::Delete.is_destructive());
        assert!(!HostAction::Edit.is_destructive());
    }

    #[test]
    fn quick_details_localize_saved_fields_and_omit_connection_options() {
        let mut host = mk_host("1", "prod-api", "2001:db8::1", 2222, Protocol::Ssh);
        host.options.identity_path = Some("/private/ssh-key".into());
        host.options.proxy_jump = Some("user@private-jump".into());

        assert_eq!(
            host_action_label(HostAction::QuickDetails, &host, false),
            "Quick details"
        );
        assert_eq!(
            host_action_label(HostAction::QuickDetails, &host, true),
            "Xem nhanh chi tiết"
        );
        assert_eq!(
            quick_detail_rows(&host.profile, false),
            [
                ("Address", "2001:db8::1".to_owned(), true),
                ("Port", "2222".to_owned(), true),
                ("Protocol", "SSH".to_owned(), false),
                ("Environment", "Production".to_owned(), false),
                ("Tags", "None".to_owned(), false),
            ]
        );
        assert_eq!(
            quick_detail_rows(&host.profile, true),
            [
                ("Địa chỉ", "2001:db8::1".to_owned(), true),
                ("Cổng", "2222".to_owned(), true),
                ("Giao thức", "SSH".to_owned(), false),
                ("Môi trường", "Sản xuất".to_owned(), false),
                ("Thẻ", "Không có".to_owned(), false),
            ]
        );
        host.profile.tags = "Miền Bắc, QA".into();
        assert_eq!(quick_detail_rows(&host.profile, true)[4].1, "Miền Bắc, QA");
    }

    #[test]
    fn toolbar_menu_actions_respect_load_saving_and_editing_states() {
        assert_eq!(
            toolbar_menu_actions(Load::Loading, false, false, false),
            Vec::<ToolbarMenuAction>::new()
        );
        assert_eq!(
            toolbar_menu_actions(Load::Ready, true, false, false),
            Vec::<ToolbarMenuAction>::new()
        );
        assert_eq!(
            toolbar_menu_actions(Load::Ready, false, true, false),
            Vec::<ToolbarMenuAction>::new()
        );
        assert_eq!(
            toolbar_menu_actions(Load::Ready, false, false, true),
            Vec::<ToolbarMenuAction>::new()
        );
        assert_eq!(
            toolbar_menu_actions(Load::Failed, false, false, false),
            vec![ToolbarMenuAction::Reload]
        );
        assert_eq!(
            toolbar_menu_actions(Load::Ready, false, false, false),
            vec![
                ToolbarMenuAction::Reload,
                ToolbarMenuAction::ImportSshConfig,
                ToolbarMenuAction::ImportJson,
                ToolbarMenuAction::ExportJson,
            ]
        );
    }
}
