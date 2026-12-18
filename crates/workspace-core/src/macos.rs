//! Offline platform capability contract and macOS mapping.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    Windowing,
    LocalPty,
    OfflineReplay,
    Clipboard,
    ScreenReader,
    CredentialVault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Metal,
    DirectX,
    X11,
    Wayland,
    UnixPty,
    ConPty,
    ReplayHelper,
    AppKitClipboard,
    WindowsClipboard,
    X11Clipboard,
    WaylandClipboard,
    VoiceOver,
    Narrator,
    Orca,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilityStatus {
    Unsupported,
    Unverified(Backend),
    Verified(Backend),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilityDenied {
    Unsupported,
    Unverified,
}

impl CapabilityStatus {
    pub fn require_verified(self) -> Result<Backend, CapabilityDenied> {
        match self {
            Self::Unsupported => Err(CapabilityDenied::Unsupported),
            Self::Unverified(_) => Err(CapabilityDenied::Unverified),
            Self::Verified(backend) => Ok(backend),
        }
    }
}

pub fn capability(capability: Capability) -> CapabilityStatus {
    use Backend::*;
    use Capability::*;
    use CapabilityStatus::*;

    Unverified(match capability {
        Windowing => Metal,
        LocalPty => UnixPty,
        OfflineReplay => ReplayHelper,
        Clipboard => AppKitClipboard,
        ScreenReader => VoiceOver,
        CredentialVault => return Unsupported,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_verified_returns_the_verified_backend() {
        assert_eq!(
            CapabilityStatus::Verified(Backend::Metal).require_verified(),
            Ok(Backend::Metal)
        );
    }

    #[test]
    fn macos_mapping_denies_unverified_metal_and_has_no_vault() {
        let windowing = capability(Capability::Windowing);
        assert_eq!(windowing, CapabilityStatus::Unverified(Backend::Metal));
        assert_eq!(
            windowing.require_verified(),
            Err(CapabilityDenied::Unverified)
        );
        assert_eq!(
            capability(Capability::CredentialVault).require_verified(),
            Err(CapabilityDenied::Unsupported)
        );
    }
}
