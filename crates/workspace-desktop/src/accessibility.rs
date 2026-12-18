//! Allowlisted semantics for the macOS accessibility bridge.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Home,
    RemoteDesktops,
    Files,
    Settings,
    RecentHosts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Button,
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
                Control::RemoteDesktops => (Role::Button, "Remote desktops"),
                Control::Files => (Role::Button, "Files"),
                Control::Settings => (Role::Button, "Settings"),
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
}
