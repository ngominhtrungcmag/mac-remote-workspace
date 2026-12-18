//! Offline Linux capability mapping for an explicitly selected display backend.

use crate::macos::{Backend, Capability, CapabilityStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayBackend {
    X11,
    Wayland,
    Unknown,
}

pub fn capability(display: DisplayBackend, capability: Capability) -> CapabilityStatus {
    use Backend::*;
    use Capability::*;
    use CapabilityStatus::*;

    Unverified(match (display, capability) {
        (_, CredentialVault) | (DisplayBackend::Unknown, _) => return Unsupported,
        (DisplayBackend::X11, Windowing) => X11,
        (DisplayBackend::Wayland, Windowing) => Wayland,
        (DisplayBackend::X11, Clipboard) => X11Clipboard,
        (DisplayBackend::Wayland, Clipboard) => WaylandClipboard,
        (_, LocalPty) => UnixPty,
        (_, OfflineReplay) => ReplayHelper,
        (_, ScreenReader) => Orca,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::CapabilityDenied;

    #[test]
    fn unknown_display_and_vault_are_denied() {
        for feature in [
            Capability::Windowing,
            Capability::LocalPty,
            Capability::OfflineReplay,
            Capability::Clipboard,
            Capability::ScreenReader,
            Capability::CredentialVault,
        ] {
            assert_eq!(
                capability(DisplayBackend::Unknown, feature).require_verified(),
                Err(CapabilityDenied::Unsupported)
            );
        }
        for display in [DisplayBackend::X11, DisplayBackend::Wayland] {
            assert_eq!(
                capability(display, Capability::CredentialVault).require_verified(),
                Err(CapabilityDenied::Unsupported)
            );
        }
    }

    #[test]
    fn requested_display_and_clipboard_never_fall_back() {
        for (display, window, clipboard) in [
            (DisplayBackend::X11, Backend::X11, Backend::X11Clipboard),
            (
                DisplayBackend::Wayland,
                Backend::Wayland,
                Backend::WaylandClipboard,
            ),
        ] {
            for (feature, expected) in [
                (Capability::Windowing, window),
                (Capability::Clipboard, clipboard),
            ] {
                let status = capability(display, feature);
                assert_eq!(status, CapabilityStatus::Unverified(expected));
                assert_eq!(status.require_verified(), Err(CapabilityDenied::Unverified));
            }
        }
    }
}
