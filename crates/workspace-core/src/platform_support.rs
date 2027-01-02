//! Compiled product workflow availability, not runtime connectivity or release evidence.
//!
//! This contract is deliberately separate from the offline renderer/backend evidence
//! mapping in the macos/linux/windows modules. "Included" does not imply verified
//! OS services, installed executables, permissions, live protocol negotiation,
//! packaging, performance or a supported stable release.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tier {
    PrimaryPreview,
    Experimental,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Workflow {
    Inventory,
    LocalShell,
    Ssh,
    Sftp,
    Tunnel,
    ProxyJump,
    SshTrust,
    SshAgentInspector,
    CredentialVault,
    EmbeddedRdp,
    Serial,
    Diagnostics,
    OfflineReplay,
}

impl Workflow {
    pub const ALL: [Self; 13] = [
        Self::Inventory,
        Self::LocalShell,
        Self::Ssh,
        Self::Sftp,
        Self::Tunnel,
        Self::ProxyJump,
        Self::SshTrust,
        Self::SshAgentInspector,
        Self::CredentialVault,
        Self::EmbeddedRdp,
        Self::Serial,
        Self::Diagnostics,
        Self::OfflineReplay,
    ];
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Other
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::MacOs => "macOS",
            Self::Linux => "Linux",
            Self::Windows => "Windows",
            Self::Other => "Other",
        }
    }

    pub const fn tier(self, architecture: &str) -> Tier {
        // Only architectures covered by the native release workflow qualify.
        // Byte tests avoid string matching in a const function.
        let x64 = matches!(architecture.as_bytes(), b"x86_64");
        let arm64 = matches!(architecture.as_bytes(), b"aarch64");
        match self {
            Self::MacOs if x64 || arm64 => Tier::PrimaryPreview,
            Self::Linux | Self::Windows if x64 => Tier::Experimental,
            _ => Tier::Unsupported,
        }
    }

    pub const fn includes(self, workflow: Workflow) -> bool {
        use Workflow::*;
        match workflow {
            Inventory | LocalShell | OfflineReplay => {
                matches!(self, Self::MacOs | Self::Linux | Self::Windows)
            }
            Ssh | Sftp | Tunnel | ProxyJump | SshTrust | SshAgentInspector | Diagnostics => {
                matches!(self, Self::MacOs | Self::Linux)
            }
            CredentialVault | EmbeddedRdp | Serial => matches!(self, Self::MacOs),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Platform::*, Tier, Workflow::*};

    #[test]
    fn matrix_preserves_real_platform_boundaries() {
        for workflow in super::Workflow::ALL {
            assert!(MacOs.includes(workflow));
            assert!(!Other.includes(workflow));
        }
        for workflow in [Inventory, LocalShell, OfflineReplay] {
            assert!(Linux.includes(workflow));
            assert!(Windows.includes(workflow));
        }
        for workflow in [
            Ssh,
            Sftp,
            Tunnel,
            ProxyJump,
            SshTrust,
            SshAgentInspector,
            Diagnostics,
        ] {
            assert!(Linux.includes(workflow));
            assert!(!Windows.includes(workflow));
        }
        for workflow in [CredentialVault, EmbeddedRdp, Serial] {
            assert!(!Linux.includes(workflow));
            assert!(!Windows.includes(workflow));
        }
    }

    #[test]
    fn release_targets_have_no_implicit_stable_or_additional_architecture() {
        for arch in ["x86_64", "aarch64"] {
            assert_eq!(MacOs.tier(arch), Tier::PrimaryPreview);
        }
        for platform in [Linux, Windows] {
            assert_eq!(platform.tier("x86_64"), Tier::Experimental);
            assert_eq!(platform.tier("aarch64"), Tier::Unsupported);
            assert_eq!(platform.tier("x86"), Tier::Unsupported);
        }
        assert_eq!(MacOs.tier("riscv64"), Tier::Unsupported);
        assert_eq!(Other.tier("x86_64"), Tier::Unsupported);
    }

    #[test]
    fn current_flags_match_compiled_backends_not_runtime_assumptions() {
        let platform = super::Platform::current();
        assert_eq!(
            platform.includes(Ssh),
            cfg!(any(target_os = "macos", target_os = "linux"))
        );
        assert_eq!(
            platform.includes(CredentialVault),
            cfg!(target_os = "macos")
        );
        assert_eq!(platform.includes(EmbeddedRdp), cfg!(target_os = "macos"));
        assert_eq!(platform.includes(Serial), cfg!(target_os = "macos"));
    }
}
