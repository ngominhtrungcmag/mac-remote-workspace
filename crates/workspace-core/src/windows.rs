//! Offline Windows capability mapping.

use crate::macos::{Backend, Capability, CapabilityStatus};

pub fn capability(capability: Capability) -> CapabilityStatus {
    use Backend::*;
    use Capability::*;
    use CapabilityStatus::*;

    Unverified(match capability {
        Windowing => DirectX,
        LocalPty => ConPty,
        OfflineReplay => ReplayHelper,
        Clipboard => WindowsClipboard,
        ScreenReader => Narrator,
        CredentialVault => return Unsupported,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::CapabilityDenied;

    #[test]
    fn windows_mapping_denies_unverified_conpty_and_has_no_vault() {
        let pty = capability(Capability::LocalPty);
        assert_eq!(pty, CapabilityStatus::Unverified(Backend::ConPty));
        assert_eq!(pty.require_verified(), Err(CapabilityDenied::Unverified));
        assert_eq!(
            capability(Capability::CredentialVault).require_verified(),
            Err(CapabilityDenied::Unsupported)
        );
    }
}
