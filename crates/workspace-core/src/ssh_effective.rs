//! Effective policy for a destination SSH terminal.
//!
//! This is a description of the application's generated options, not an
//! OpenSSH configuration resolver: no file reads, subprocesses, secrets,
//! DNS or connections. The transport consumes the very same directives.

use crate::ssh_keepalive::Keepalive;
use std::path::Path;

/// A selected private key does not fall back to a password or unrelated
/// agent identities. The one-shot value is then its passphrase, not OTP.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Authentication {
    Agent,
    AgentThenPassword,
    SelectedKey,
    SelectedKeyPassphrase,
}

impl Authentication {
    pub const fn from_selection(selected_key: bool, one_shot: bool) -> Self {
        match (selected_key, one_shot) {
            (false, false) => Self::Agent,
            (false, true) => Self::AgentThenPassword,
            (true, false) => Self::SelectedKey,
            (true, true) => Self::SelectedKeyPassphrase,
        }
    }

    pub const fn uses_askpass(self) -> bool {
        matches!(self, Self::AgentThenPassword | Self::SelectedKeyPassphrase)
    }

    const fn selected_key(self) -> bool {
        matches!(self, Self::SelectedKey | Self::SelectedKeyPassphrase)
    }
}

/// Only typed choices, not arbitrary configuration text or command lines.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalPolicy {
    pub authentication: Authentication,
    pub keepalive: Keepalive,
}

impl TerminalPolicy {
    pub const fn new(selected_key: bool, one_shot: bool, keepalive: Keepalive) -> Self {
        Self {
            authentication: Authentication::from_selection(selected_key, one_shot),
            keepalive,
        }
    }

    /// Each entry is one literal -o argument for the destination. A selected
    /// identity path is supplied separately as one -i argument; ProxyJump,
    /// if configured, uses a private, generated, strictly pinned configuration.
    pub fn directives(self) -> impl IntoIterator<Item = &'static str> {
        let auth = self.authentication;
        [
            if auth.uses_askpass() {
                "BatchMode=no"
            } else {
                "BatchMode=yes"
            },
            "CanonicalizeHostname=no",
            "CheckHostIP=no",
            "ClearAllForwardings=yes",
            "ConnectionAttempts=1",
            "ConnectTimeout=6",
            "ControlMaster=no",
            "ControlPath=none",
            "ForwardAgent=no",
            "ForwardX11=no",
            "GlobalKnownHostsFile=none",
            "GSSAPIAuthentication=no",
            "HostKeyAlgorithms=ssh-ed25519",
            "HostbasedAuthentication=no",
            if auth.selected_key() {
                "IdentitiesOnly=yes"
            } else {
                "IdentitiesOnly=no"
            },
            "IdentityAgent=SSH_AUTH_SOCK",
            "IdentityFile=none",
            "KbdInteractiveAuthentication=no",
            "NumberOfPasswordPrompts=1",
            if auth == Authentication::AgentThenPassword {
                "PasswordAuthentication=yes"
            } else {
                "PasswordAuthentication=no"
            },
            "PermitLocalCommand=no",
            if auth == Authentication::AgentThenPassword {
                "PreferredAuthentications=publickey,password"
            } else {
                "PreferredAuthentications=publickey"
            },
            "PubkeyAuthentication=yes",
            "ServerAliveCountMax=2",
            self.keepalive.openssh_interval(),
            "StrictHostKeyChecking=yes",
            "UpdateHostKeys=no",
            "UserKnownHostsFile=./known_hosts",
            "VerifyHostKeyDNS=no",
        ]
    }
}

/// Only lexical validation for displaying the saved path. No file is opened.
/// The transport validates existence, type, mode and the canonical path again
/// just before connecting. Do not display invalid stored metadata.
pub fn identity_path_for_preview(path: &Path) -> Result<&str, &'static str> {
    path.to_str()
        .filter(|value| {
            path.is_absolute()
                && value.len() <= 4096
                && !value.contains(['%', '$'])
                && !value.chars().any(char::is_control)
        })
        .ok_or("The saved identity path is not a supported absolute path.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_is_strict_in_every_authentication_and_keepalive_mode() {
        for (identity, one_shot, mode) in [
            (false, false, Authentication::Agent),
            (false, true, Authentication::AgentThenPassword),
            (true, false, Authentication::SelectedKey),
            (true, true, Authentication::SelectedKeyPassphrase),
        ] {
            for keepalive in Keepalive::ALL {
                let policy = TerminalPolicy::new(identity, one_shot, keepalive);
                assert_eq!(policy.authentication, mode);
                let flags = policy.directives().into_iter().collect::<Vec<_>>();
                for flag in [
                    "StrictHostKeyChecking=yes",
                    "UserKnownHostsFile=./known_hosts",
                    "GlobalKnownHostsFile=none",
                    "ForwardAgent=no",
                    "ForwardX11=no",
                    "ClearAllForwardings=yes",
                    "PermitLocalCommand=no",
                    "IdentityFile=none",
                    "KbdInteractiveAuthentication=no",
                    "NumberOfPasswordPrompts=1",
                    "ConnectionAttempts=1",
                    keepalive.openssh_interval(),
                ] {
                    assert!(flags.contains(&flag), "{flag}");
                }
                assert_eq!(flags.contains(&"IdentitiesOnly=yes"), identity);
                assert_eq!(flags.contains(&"BatchMode=no"), one_shot);
                assert_eq!(
                    flags.contains(&"PasswordAuthentication=yes"),
                    one_shot && !identity
                );
                assert_eq!(
                    flags.contains(&"PreferredAuthentications=publickey,password"),
                    one_shot && !identity
                );
            }
        }
    }

    #[test]
    fn preview_does_not_read_keys_or_expand_paths() {
        let synthetic = Path::new("/unavailable/preview-fixture key");
        assert_eq!(
            identity_path_for_preview(synthetic),
            Ok("/unavailable/preview-fixture key")
        );
        for invalid in [
            "relative",
            "~/.ssh/example",
            "/a/%h",
            "/a/$HOME",
            "/a/\nnext",
        ] {
            assert!(identity_path_for_preview(Path::new(invalid)).is_err());
        }
    }
}
