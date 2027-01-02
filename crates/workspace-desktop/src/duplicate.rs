use super::{Desktop, home};
use gpui::{Context, Window};

// Only connection metadata can cross into a new session. In particular, a
// named terminal without an SSH target (serial) is never a local shell.
enum Target {
    Local,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Ssh(Box<home::Host>, String),
}

fn target(
    label: Option<&str>,
    host: Option<&home::Host>,
    user: Option<&str>,
    inventory: &[home::Host],
) -> Option<Target> {
    #[cfg(target_os = "windows")]
    let _ = inventory;
    match (label, host, user) {
        (None, None, None) => Some(Target::Local),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        (Some(_), Some(host), Some(user)) => {
            use workspace_core::ssh::{Endpoint, validate_user};
            if host.profile.protocol != home::Protocol::Ssh {
                return None;
            }
            validate_user(user).ok()?;
            host.context_with_username(user).ok()?;
            let endpoint = Endpoint::new(&host.profile.address, host.profile.port).ok()?;
            // Quick Connect can inherit a saved route, even when the original
            // was direct. Refuse drift before opening the form. SSH rechecks
            // against fresh storage after the user explicitly connects.
            let saved = host.revision != 0;
            let options = super::route::options_for(
                inventory,
                saved.then_some(host.id.as_str()),
                saved,
                &endpoint,
            )
            .ok()?;
            (options == host.options).then(|| Target::Ssh(Box::new(host.clone()), user.to_owned()))
        }
        _ => None,
    }
}

fn selected_source<T>(
    tabs: &super::terminal_ui::Tabs<T>,
    id: u64,
    pending_ssh: bool,
) -> Option<&T> {
    if pending_ssh || tabs.selected() != Some(id) {
        return None;
    }
    tabs.get(id)
}

impl Desktop {
    fn duplicate_source(&self, id: u64) -> Option<&super::terminal_ui::Session> {
        let session = selected_source(&self.sessions, id, self.has_ssh_session())?;
        if self.closing
            || self.confirming_close.is_some()
            || self.preedit.is_some()
            || self.terminal_ai.open()
            || !self.accepts_terminal_input()
        {
            return None;
        }
        if session.view.pending.is_some()
            || session.view.rename.is_some()
            || !session.terminal.accepts_input()
        {
            return None;
        }
        match (&session.host, &session.retry_host, &session.ssh_user) {
            (None, None, None) | (Some(_), Some(_), Some(_)) => Some(session),
            _ => None,
        }
    }

    pub(super) fn can_duplicate_terminal(&self, id: u64) -> bool {
        self.duplicate_source(id).is_some()
    }

    pub(super) fn duplicate_terminal(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Recheck on click: selection, worker state and setup can all change
        // after the button was rendered.
        let Some(session) = self.duplicate_source(id) else {
            return;
        };
        match target(
            session.host.as_deref(),
            session.retry_host.as_ref(),
            session.ssh_user.as_deref(),
            self.home.all_hosts_slice(),
        ) {
            None => self.show_toast(
                super::theme::t(
                    "Cannot verify the original SSH account or route. Open the host again.",
                    "Không xác minh được tài khoản hoặc tuyến SSH ban đầu. Hãy mở lại máy chủ.",
                ),
                cx,
            ),
            Some(Target::Local) => self.start(window, cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Some(Target::Ssh(host, user)) => {
                if self.open_ssh(&host, window, cx)
                    && let Some(connection) = &mut self.ssh
                {
                    connection.prefill_duplicate(user, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_click_and_hidden_setup_leave_neighbors_alone() {
        let mut tabs = crate::terminal_ui::Tabs::default();
        let first = tabs.push("first", true);
        let second = tabs.push("second", true);
        assert_eq!(selected_source(&tabs, first, false), None);
        assert_eq!(selected_source(&tabs, second, true), None);
        assert_eq!(selected_source(&tabs, second, false), Some(&"second"));
        assert_eq!(tabs.selected(), Some(second));
        assert_eq!(tabs.get(first), Some(&"first"));
    }

    #[test]
    fn only_unlabelled_local_shells_start_locally() {
        assert!(matches!(target(None, None, None, &[]), Some(Target::Local)));
        assert!(target(Some("Serial · /dev/test"), None, None, &[]).is_none());
        assert!(target(None, None, Some("deploy"), &[]).is_none());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn ssh_preserves_source_account_and_route_or_refuses() {
        let mut host = home::Host {
            id: "db".into(),
            revision: 1,
            favorite: false,
            profile: home::Profile {
                name: "Database".into(),
                address: "db.test".into(),
                port: 2222,
                protocol: home::Protocol::Ssh,
                environment: home::Environment::Production,
                tags: String::new(),
            },
            options: home::ConnectionOptions {
                proxy_jump: Some("bastion".into()),
                identity_path: Some("/keys/deploy".into()),
                keepalive: Default::default(),
            },
        };
        let mut other = host.clone();
        other.id = "other".into();
        other.options = Default::default();
        let inventory = [other, host.clone()];
        let plan = |source: &home::Host, user, hosts: &[home::Host]| {
            target(Some("Database"), Some(source), user, hosts)
        };
        let Some(Target::Ssh(copy, account)) = plan(&host, Some("deploy"), &inventory) else {
            panic!("expected explicit SSH setup")
        };
        assert_eq!(copy.id, host.id);
        assert_eq!(copy.profile.address, "db.test");
        assert_eq!(copy.profile.port, 2222);
        assert_eq!(copy.options, host.options);
        assert_eq!(account, "deploy");
        assert!(plan(&host, None, &inventory).is_none());
        assert!(plan(&host, Some("-bad"), &inventory).is_none());
        assert!(plan(&host, Some("deploy"), &inventory[..1]).is_none());
        host.options = Default::default();
        assert!(plan(&host, Some("deploy"), &inventory).is_none());
        host.revision = 0;
        assert!(plan(&host, Some("deploy"), &inventory[1..]).is_none());
        assert!(plan(&host, Some("deploy"), &inventory).is_none());
        assert!(plan(&host, Some("deploy"), &[]).is_some());
    }
}
