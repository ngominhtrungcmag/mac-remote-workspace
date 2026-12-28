//! Allowlisted semantics for the macOS accessibility bridge.

#![allow(clippy::items_after_test_module)]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) enum Control {
    Home,
    Terminal,
    RemoteDesktops,
    Files,
    Network,
    Settings,
    Replay,
    Search,
    AddHost,
    RecentHosts,
}

/// User-facing lifecycle labels used by VoiceOver announcements and status text.
/// These labels intentionally describe presentation state without exposing transport errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TerminalLifecycle {
    Connected,
    Interrupted,
    Reconnecting,
    Closing,
    Closed,
    Failed,
}

impl TerminalLifecycle {
    pub(super) fn announcement(self) -> &'static str {
        match self {
            Self::Connected => "Terminal connected",
            Self::Interrupted => "Terminal interrupted. Input disabled",
            Self::Reconnecting => "Terminal reconnecting. Input disabled",
            Self::Closing => "Terminal closing. Input disabled",
            Self::Closed => "Terminal closed. Reconnect is available",
            Self::Failed => "Terminal connection failed. Reconnect is available",
        }
    }

    pub(super) fn accepts_input(self) -> bool {
        matches!(self, Self::Connected)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Button,
    TextField,
    Heading,
}

#[derive(Clone, Copy)]
pub(super) struct MountedControl {
    pub control: Control,
    pub enabled: bool,
    pub selected: bool,
    pub focused: bool,
}

#[derive(Clone, Copy)]
pub(super) struct LiveControls<'a> {
    pub generation: u64,
    pub modal_open: bool,
    pub mounted: &'a [MountedControl],
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Node {
    pub generation: u64,
    pub control: Control,
    pub role: Role,
    pub name: &'static str,
    pub enabled: bool,
    pub selected: bool,
    pub focused: bool,
}

pub(super) fn snapshot(live: LiveControls<'_>) -> Vec<Node> {
    if live.modal_open {
        return Vec::new();
    }
    live.mounted
        .iter()
        .map(|mounted| {
            let (role, name) = match mounted.control {
                Control::Home => (Role::Button, "All hosts"),
                Control::Terminal => (Role::Button, "Terminal session"),
                Control::RemoteDesktops => (Role::Button, "Remote desktops"),
                Control::Files => (Role::Button, "Files"),
                Control::Network => (Role::Button, "Network"),
                Control::Settings => (Role::Button, "Settings"),
                Control::Replay => (Role::Button, "Offline replay · RDP"),
                Control::Search => (Role::TextField, "Search hosts"),
                Control::AddHost => (Role::Button, "Add host"),
                Control::RecentHosts => (Role::Heading, "Recent hosts"),
            };
            Node {
                generation: live.generation,
                control: mounted.control,
                role,
                name,
                enabled: mounted.enabled,
                selected: mounted.selected,
                focused: mounted.focused,
            }
        })
        .collect()
}

// W03 supplies live state and the same guarded handler used by clicks on the AppKit main thread.
pub(super) fn press(
    live: LiveControls<'_>,
    generation: u64,
    control: Control,
    activate: impl FnOnce(Control) -> bool,
) -> bool {
    !live.modal_open
        && generation == live.generation
        && control != Control::RecentHosts
        && live
            .mounted
            .iter()
            .any(|mounted| mounted.control == control && mounted.enabled)
        && activate(control)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mounted(control: Control) -> MountedControl {
        MountedControl {
            control,
            enabled: true,
            selected: false,
            focused: false,
        }
    }

    #[test]
    fn snapshot_tracks_mounts_and_hides_background_during_modal() {
        let controls = [mounted(Control::Home), mounted(Control::RecentHosts)];
        let live = LiveControls {
            generation: 7,
            modal_open: false,
            mounted: &controls,
        };
        assert_eq!(snapshot(live)[1].role, Role::Heading);
        let sidebar = snapshot(LiveControls {
            mounted: &controls[..1],
            ..live
        });
        assert_eq!(sidebar.len(), 1);
        assert_eq!(sidebar[0].control, Control::Home);
        let modal = LiveControls {
            modal_open: true,
            ..live
        };
        assert!(snapshot(modal).is_empty());
        assert!(!press(modal, 7, Control::Home, |_| panic!()));
    }

    #[test]
    fn press_rechecks_generation_mount_and_enabled_state() {
        let controls = [
            MountedControl {
                enabled: false,
                ..mounted(Control::Settings)
            },
            mounted(Control::Files),
            mounted(Control::RecentHosts),
        ];
        let live = LiveControls {
            generation: 8,
            modal_open: false,
            mounted: &controls,
        };
        assert!(!press(live, 7, Control::Files, |_| panic!()));
        for control in [Control::RecentHosts, Control::Home, Control::Settings] {
            assert!(!press(live, 8, control, |_| panic!()));
        }
    }

    #[test]
    fn press_propagates_shared_handler_result_for_files_and_settings() {
        let controls = [mounted(Control::Files), mounted(Control::Settings)];
        let live = LiveControls {
            generation: 8,
            modal_open: false,
            mounted: &controls,
        };
        let mut invoked = Vec::new();
        for control in [Control::Files, Control::Settings] {
            assert!(!press(live, 8, control, |action| {
                invoked.push(action);
                false
            }));
            assert!(press(live, 8, control, |action| action == control));
        }
        assert_eq!(invoked, [Control::Files, Control::Settings]);
    }

    #[test]
    fn snapshot_names_come_only_from_the_allowlist() {
        let inventory = ["host-private-canary", "terminal-private-canary"];
        let controls = [
            mounted(Control::Home),
            mounted(Control::RemoteDesktops),
            mounted(Control::Files),
            mounted(Control::Settings),
            mounted(Control::RecentHosts),
        ];
        let nodes = snapshot(LiveControls {
            generation: 1,
            modal_open: false,
            mounted: &controls,
        });
        assert_eq!(
            nodes.iter().map(|node| node.name).collect::<Vec<_>>(),
            [
                "All hosts",
                "Remote desktops",
                "Files",
                "Settings",
                "Recent hosts"
            ]
        );
        let serialized = format!("{nodes:?}");
        assert!(inventory.iter().all(|canary| !serialized.contains(canary)));
    }

    #[test]
    fn snapshot_preserves_state_and_assigns_text_field_role() {
        let controls = [MountedControl {
            control: Control::Search,
            enabled: false,
            selected: true,
            focused: true,
        }];
        let nodes = snapshot(LiveControls {
            generation: 4,
            modal_open: false,
            mounted: &controls,
        });
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].role, Role::TextField);
        assert_eq!(nodes[0].name, "Search hosts");
        assert!(!nodes[0].enabled);
        assert!(nodes[0].selected);
        assert!(nodes[0].focused);
        assert_eq!(nodes[0].generation, 4);
    }

    #[test]
    fn terminal_lifecycle_announcements_are_truthful_and_disable_input_when_needed() {
        assert_eq!(
            TerminalLifecycle::Connected.announcement(),
            "Terminal connected"
        );
        for state in [
            TerminalLifecycle::Interrupted,
            TerminalLifecycle::Reconnecting,
            TerminalLifecycle::Closing,
            TerminalLifecycle::Closed,
            TerminalLifecycle::Failed,
        ] {
            assert!(!state.accepts_input());
            assert!(
                state.announcement().contains("Input disabled")
                    || state == TerminalLifecycle::Closed
                    || state == TerminalLifecycle::Failed
            );
        }
        assert!(TerminalLifecycle::Connected.accepts_input());
    }

    #[test]
    fn tab_order_is_stable_and_excludes_disabled_controls_and_headings() {
        let controls = [
            mounted(Control::Home),
            mounted(Control::Search),
            MountedControl {
                enabled: false,
                ..mounted(Control::AddHost)
            },
            mounted(Control::RemoteDesktops),
            mounted(Control::RecentHosts),
            mounted(Control::Network),
        ];
        let live = LiveControls {
            generation: 3,
            modal_open: false,
            mounted: &controls,
        };
        assert_eq!(
            tab_order(live),
            [
                Control::Home,
                Control::Search,
                Control::RemoteDesktops,
                Control::Network
            ]
        );
        assert_eq!(next_focus(live, None), Some(Control::Home));
        assert_eq!(
            next_focus(live, Some(Control::Search)),
            Some(Control::RemoteDesktops)
        );
        assert_eq!(
            next_focus(live, Some(Control::Network)),
            Some(Control::Home)
        );
    }

    #[test]
    fn modal_removes_all_accessible_controls_and_focus_targets() {
        let controls = [mounted(Control::Home), mounted(Control::Search)];
        let live = LiveControls {
            generation: 1,
            modal_open: true,
            mounted: &controls,
        };
        assert!(snapshot(live).is_empty());
        assert!(tab_order(live).is_empty());
        assert_eq!(next_focus(live, None), None);
    }
}

/// Returns the deterministic keyboard order for the current shell surface.
pub(super) fn tab_order(live: LiveControls<'_>) -> Vec<Control> {
    if live.modal_open {
        return Vec::new();
    }
    live.mounted
        .iter()
        .filter(|mounted| mounted.enabled && !matches!(mounted.control, Control::RecentHosts))
        .map(|mounted| mounted.control)
        .collect()
}

pub(super) fn next_focus(live: LiveControls<'_>, current: Option<Control>) -> Option<Control> {
    let order = tab_order(live);
    if order.is_empty() {
        return None;
    }
    current
        .and_then(|current| order.iter().position(|control| *control == current))
        .map_or(Some(order[0]), |index| {
            Some(order[(index + 1) % order.len()])
        })
}
