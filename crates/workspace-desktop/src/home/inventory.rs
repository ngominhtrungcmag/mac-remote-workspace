//! Inventory presentation only: layout budgeting and deterministic ordering.
use super::{Environment, Host, RecentSshIndex, theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Sort {
    #[default]
    Name,
    Environment,
    RecentSsh,
}

impl Sort {
    pub(super) fn order(self, indices: &mut [usize], hosts: &[Host], recent: &RecentSshIndex) {
        // Compute each folded name and each recency rank only once per host.
        indices.sort_by_cached_key(|&index| {
            let host = &hosts[index];
            let rank = match self {
                Self::Name => 0,
                Self::Environment => match host.profile.environment {
                    Environment::Development => 0,
                    Environment::Staging => 1,
                    Environment::Production => 2,
                },
                Self::RecentSsh => recent.recency_rank(host).unwrap_or(usize::MAX),
            };
            (rank, host.profile.name.to_lowercase(), host.id.as_str())
        });
    }
}

/// A port must remain unambiguous even when the saved address is IPv6.
pub(super) fn endpoint_label(address: &str, port: u16) -> String {
    if address.contains(':') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    }
}

pub(super) const ROW_ACTION_WIDTH: f32 = 148.;
pub(super) const ENV_COLUMN_WIDTH: f32 = 116.;
pub(super) const PROTOCOL_COLUMN_WIDTH: f32 = 64.;
pub(super) const STAR_WIDTH: f32 = 24.;
pub(super) const ROW_GAP: f32 = 8.;
pub(super) const ROW_PADDING: f32 = 8.;
const WIDE_LIST_MIN: f32 = 640.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub(super) inspector: bool,
    pub(super) condensed: bool,
    pub(super) inspector_width: f32,
}

impl Layout {
    pub(super) fn for_viewport(width: f32, collapsed_sidebar: bool, selected: bool) -> Self {
        let sidebar = if collapsed_sidebar {
            theme::SIDEBAR_COLLAPSED_WIDTH
        } else {
            theme::SIDEBAR_WIDTH
        };
        let inspector_width = if collapsed_sidebar { 260. } else { 300. };
        // Parent p_5() means 20 px on both edges; gap_4() = 16 px.
        let without_inspector = (width - sidebar - 40.).max(0.);
        let with_inspector = without_inspector - 16. - inspector_width;
        let inspector = selected && with_inspector >= WIDE_LIST_MIN;
        let list_width = if inspector {
            with_inspector
        } else {
            without_inspector
        };
        Self {
            inspector,
            inspector_width,
            condensed: list_width < WIDE_LIST_MIN,
        }
    }

    pub(super) fn row_height(self) -> f32 {
        if self.condensed { 80. } else { 44. }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_never_steals_room_for_list_identity() {
        for (width, collapsed, show_inspector, condensed) in [
            (720., true, false, true),
            (720., false, false, true),
            (960., false, false, false),
            (960., true, false, false),
            (1280., false, true, false),
            (1440., false, true, false),
        ] {
            let layout = Layout::for_viewport(width, collapsed, true);
            assert_eq!(
                layout.inspector, show_inspector,
                "width {width}, collapsed {collapsed}"
            );
            assert_eq!(
                layout.condensed, condensed,
                "width {width}, collapsed {collapsed}"
            );
            assert_eq!(layout.row_height(), if condensed { 80. } else { 44. });
        }
    }

    #[test]
    fn width_budget_reserves_identity_and_actions_in_both_row_modes() {
        for (width, collapsed) in [
            (720., false),
            (720., true),
            (960., false),
            (960., true),
            (1280., false),
            (1440., false),
        ] {
            for selected in [false, true] {
                let layout = Layout::for_viewport(width, collapsed, selected);
                let sidebar = if collapsed {
                    theme::SIDEBAR_COLLAPSED_WIDTH
                } else {
                    theme::SIDEBAR_WIDTH
                };
                // Two border pixels from the list container as well as outer padding.
                let available = width
                    - sidebar
                    - 40.
                    - 2.
                    - if layout.inspector {
                        layout.inspector_width + 16.
                    } else {
                        0.
                    };
                let fixed =
                    ENV_COLUMN_WIDTH + PROTOCOL_COLUMN_WIDTH + ROW_ACTION_WIDTH + 2. * ROW_PADDING;
                if layout.condensed {
                    assert!(available >= fixed + 3. * ROW_GAP, "bottom strip fits");
                    assert!(
                        available - STAR_WIDTH - ROW_GAP - 2. * ROW_PADDING >= 380.,
                        "full-width host identity gets usable space"
                    );
                } else {
                    let identity_width = (available - fixed - STAR_WIDTH - 5. * ROW_GAP) / 2.;
                    assert!(
                        identity_width >= 115.,
                        "name/address each get at least 115 px"
                    );
                }
            }
        }
    }

    #[test]
    fn ipv6_endpoint_keeps_port_distinct() {
        assert_eq!(endpoint_label("2001:db8::22", 2222), "[2001:db8::22]:2222");
        assert_eq!(
            endpoint_label("lab.example.test", 22),
            "lab.example.test:22"
        );
    }

    #[test]
    fn recency_is_exact_endpoint_history_not_rdp_or_other_ports() {
        use crate::{
            home::{Profile, Protocol},
            session_persistence::SessionMetadata,
        };
        let host = |id: &'static str, protocol, port| Host {
            id: id.into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: id.into(),
                address: "lab.example.test".into(),
                port,
                protocol,
                environment: Environment::Development,
                tags: String::new(),
            },
            options: Default::default(),
        };
        let hosts = [
            host("a-other-port", Protocol::Ssh, 2200),
            host("b-rdp", Protocol::Rdp, 22),
            host("z-recent", Protocol::Ssh, 22),
        ];
        let sessions = [SessionMetadata {
            label: "previous use".into(),
            address: "LAB.EXAMPLE.TEST".into(),
            port: 22,
            user: "placeholder".into(),
        }];
        let recent = RecentSshIndex::from_sessions(sessions.iter());
        let mut indices = [0, 1, 2];
        Sort::RecentSsh.order(&mut indices, &hosts, &recent);
        assert_eq!(indices, [2, 0, 1]);
        assert_eq!(recent.recency_rank(&hosts[0]), None);
        assert_eq!(recent.recency_rank(&hosts[1]), None);
    }

    #[test]
    fn stable_order_at_1000_and_10000_hosts() {
        for count in [1000, 10_000] {
            let hosts: Vec<Host> = (0..count)
                .rev()
                .map(|i| Host {
                    id: format!("host-{i:05}"),
                    revision: 1,
                    favorite: false,
                    profile: super::super::Profile {
                        name: format!("Máy chủ thử nghiệm rất dài {i:05}"),
                        address: format!("lab-{i:05}.example.test"),
                        port: 22,
                        protocol: super::super::Protocol::Ssh,
                        environment: if i % 2 == 0 {
                            Environment::Development
                        } else {
                            Environment::Production
                        },
                        tags: String::new(),
                    },
                    options: Default::default(),
                })
                .collect();
            let mut indices: Vec<_> = (0..count).collect();
            Sort::Name.order(&mut indices, &hosts, &RecentSshIndex::default());
            assert_eq!(hosts[indices[0]].id, "host-00000");
            assert_eq!(
                hosts[*indices.last().unwrap()].id,
                format!("host-{:05}", count - 1)
            );
            Sort::Environment.order(&mut indices, &hosts, &RecentSshIndex::default());
            assert!(
                indices[..count / 2]
                    .iter()
                    .all(|&i| hosts[i].profile.environment == Environment::Development)
            );
            assert!(
                indices[count / 2..]
                    .iter()
                    .all(|&i| hosts[i].profile.environment == Environment::Production)
            );
            // No history -> stable name ordering, not an inferred live status.
            Sort::RecentSsh.order(&mut indices, &hosts, &RecentSshIndex::default());
            assert_eq!(hosts[indices[0]].id, "host-00000");
        }
    }
}
