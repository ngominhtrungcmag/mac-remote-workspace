//! Secret-free context shared by terminal, files, diagnostics and RDP views.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostContext {
    pub host_id: String,
    pub display_name: String,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub environment: String,
    pub protocol: Protocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Ssh,
    Rdp,
}

impl HostContext {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.host_id.is_empty() || self.host_id.len() > 128 {
            return Err("Host identifier is required and must be at most 128 bytes.");
        }
        if self.display_name.trim().is_empty() || self.display_name.len() > 120 {
            return Err("Host display name is required and must be at most 120 bytes.");
        }
        if self.address.is_empty() || self.address.len() > 253 {
            return Err("Host address is required and must be at most 253 bytes.");
        }
        if self.port == 0 {
            return Err("Host port must be between 1 and 65535.");
        }
        if self.username.is_empty() || self.username.len() > 128 {
            return Err("Host username is required and must be at most 128 bytes.");
        }
        if self.environment.is_empty() || self.environment.len() > 32 {
            return Err("Host environment is required and must be at most 32 bytes.");
        }
        if [
            self.host_id.as_str(),
            self.display_name.as_str(),
            self.address.as_str(),
            self.username.as_str(),
            self.environment.as_str(),
        ]
        .iter()
        .any(|value| value.chars().any(char::is_control))
        {
            return Err("Host context fields cannot contain control characters.");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceSelection {
    pub host: HostContext,
    pub active_remote_path: Option<String>,
}

impl WorkspaceSelection {
    pub fn new(host: HostContext) -> Result<Self, &'static str> {
        host.validate()?;
        Ok(Self {
            host,
            active_remote_path: None,
        })
    }

    pub fn set_remote_path(&mut self, path: Option<String>) -> Result<(), &'static str> {
        if let Some(path) = &path {
            if path.is_empty() || path.len() > 4096 || path.chars().any(char::is_control) {
                return Err("Remote path must be a non-empty value of at most 4096 bytes.");
            }
        }
        self.active_remote_path = path;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> HostContext {
        HostContext {
            host_id: "host-1".into(),
            display_name: "Build server".into(),
            address: "build.example.test".into(),
            port: 22,
            username: "deploy".into(),
            environment: "staging".into(),
            protocol: Protocol::Ssh,
        }
    }

    #[test]
    fn selection_keeps_remote_path_without_secrets() {
        let mut selection = WorkspaceSelection::new(host()).unwrap();
        selection.set_remote_path(Some("/srv/app".into())).unwrap();
        assert_eq!(selection.active_remote_path.as_deref(), Some("/srv/app"));
        assert!(!format!("{selection:?}").contains("password"));
    }

    #[test]
    fn rejects_control_characters_and_invalid_path() {
        let mut invalid = host();
        invalid.display_name = "bad\nname".into();
        assert!(WorkspaceSelection::new(invalid).is_err());

        let mut selection = WorkspaceSelection::new(host()).unwrap();
        assert!(
            selection
                .set_remote_path(Some("/tmp\nfile".into()))
                .is_err()
        );
    }
}
