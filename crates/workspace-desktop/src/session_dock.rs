//! Context dock for the currently selected terminal tab. A Files handoff is a
//! user-initiated, separately authenticated setup, not a reused SSH connection.
use super::{
    Desktop, Tab,
    components::{ShellIcon, button, status_pill, text_tooltip},
    home::{Environment, Host, Protocol},
    route,
    terminal_ui::{Session, Tabs},
    theme::{self, t},
};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, rgb};
use workspace_core::{ai::AiTask, ssh, tunnel::ProxyJumpChain};

/// Captured connection identity, not a lookup by the host's display name. The
/// pin lives only in memory and contains no authentication secret.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct FilesPin {
    pub(super) host: Host,
    pub(super) user: String,
}

impl FilesPin {
    pub(super) fn validate(
        &self,
        hosts: &[Host],
        id: Option<&str>,
        address: &str,
        port: u16,
        user: &str,
    ) -> Result<(), &'static str> {
        let changed = t(
            "This session's host, account or route changed. Return to the terminal, or choose an independent Files setup.",
            "Máy chủ, tài khoản hoặc tuyến của phiên đã thay đổi. Quay lại terminal hoặc chọn thiết lập Tệp độc lập.",
        );
        let endpoint_matches = ssh::Endpoint::new(address, port)
            .ok()
            .zip(ssh::Endpoint::new(&self.host.profile.address, self.host.profile.port).ok())
            .is_some_and(|(actual, expected)| actual == expected);
        if id != Some(self.host.id.as_str())
            || user != self.user
            || self.host.revision == 0
            || self.host.profile.protocol != Protocol::Ssh
            || ssh::validate_user(user).is_err()
            || !endpoint_matches
            || !hosts.iter().any(|candidate| {
                candidate.id == self.host.id
                    && candidate.revision == self.host.revision
                    && candidate.profile == self.host.profile
                    && candidate.options == self.host.options
            })
        {
            return Err(changed);
        }
        Ok(())
    }

    pub(super) fn target(&self) -> String {
        route::machine(
            &self.user,
            &self.host.profile.address,
            self.host.profile.port,
        )
    }

    pub(super) fn route_label(&self) -> String {
        route_label(Some(&self.host), Some(&self.user))
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ActiveScope {
    tab: u64,
    selection_epoch: u64,
    pin: FilesPin,
}

impl ActiveScope {
    fn current(tabs: &Tabs<Session>) -> Option<Self> {
        let tab = tabs.selected()?;
        let session = tabs.get(tab)?;
        let host = session.retry_host.as_ref()?.clone();
        let user = session.ssh_user.as_ref()?.clone();
        if host.revision == 0
            || host.profile.protocol != Protocol::Ssh
            || session.environment != Some(host.profile.environment)
            || ssh::validate_user(&user).is_err()
            || session.status != workspace_core::terminal::Status::Running
            || !session.terminal.accepts_input()
            || session.stopping
        {
            return None;
        }
        if host
            .options
            .proxy_jump
            .as_deref()
            .is_some_and(|spec| ProxyJumpChain::parse(spec, &user).is_err())
        {
            return None;
        }
        Some(Self {
            tab,
            selection_epoch: tabs.selection_epoch(),
            pin: FilesPin { host, user },
        })
    }

    fn matches(&self, tabs: &Tabs<Session>) -> bool {
        Self::current(tabs).as_ref() == Some(self)
    }

    fn valid_inventory(&self, hosts: &[Host]) -> bool {
        self.pin
            .validate(
                hosts,
                Some(self.pin.host.id.as_str()),
                &self.pin.host.profile.address,
                self.pin.host.profile.port,
                &self.pin.user,
            )
            .is_ok()
    }
}

fn route_label(host: Option<&Host>, user: Option<&str>) -> String {
    let (Some(host), Some(user)) = (host, user) else {
        return t("Not established", "Chưa xác định").into();
    };
    let destination = route::machine(user, &host.profile.address, host.profile.port);
    match host.options.proxy_jump.as_deref() {
        None => format!("{} · {destination}", t("Direct", "Trực tiếp")),
        Some(spec) => ProxyJumpChain::parse(spec, user).map_or_else(
            |_| t("Route unavailable", "Không xác định được tuyến").into(),
            |chain| {
                chain
                    .hops()
                    .iter()
                    .map(|hop| route::machine(&hop.user, &hop.host, hop.port))
                    .chain(std::iter::once(destination))
                    .collect::<Vec<_>>()
                    .join(" → ")
            },
        ),
    }
}

/// At narrow widths keep the terminal's horizontal space; the dock scrolls as
/// a bounded bottom panel instead of shrinking the terminal and hiding safety context.
pub(super) fn bottom_layout(viewport: f32, sidebar_collapsed: bool) -> bool {
    let sidebar = if sidebar_collapsed {
        theme::SIDEBAR_COLLAPSED_WIDTH
    } else {
        theme::SIDEBAR_WIDTH
    };
    viewport - sidebar < 1000.
}

pub(super) fn toggle(desktop: &Desktop, cx: &mut Context<Desktop>) -> gpui::Stateful<Div> {
    button(
        "session-dock-toggle",
        t("Tools", "Công cụ"),
        desktop.session_side_panel_open,
    )
    .on_click(cx.listener(|this, _, _, cx| {
        this.session_side_panel_open = !this.session_side_panel_open;
        cx.notify();
    }))
}

fn text_row(label: &'static str, value: String) -> Div {
    let tip = value.clone();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgb(theme::muted()))
                .child(label),
        )
        .child(
            div()
                .id(label)
                .text_size(px(13.))
                .min_w_0()
                .tooltip(move |_, cx| text_tooltip(tip.clone(), cx))
                .text_color(rgb(theme::text()))
                .child(value),
        )
}

pub(super) fn view(desktop: &Desktop, bottom: bool, cx: &mut Context<Desktop>) -> Div {
    let session = desktop.sessions.current();
    let host = session.and_then(|session| session.retry_host.as_ref());
    let account = session.and_then(|session| session.ssh_user.as_deref());
    let env = session.and_then(|session| session.environment);
    let remote =
        session.is_some_and(|session| session.host.is_some() || session.retry_host.is_some());
    let scope = ActiveScope::current(&desktop.sessions);
    let files_available = desktop.files.can_prepare_dock();
    let files_scope = scope.as_ref().filter(|scope| {
        desktop.home.load_state() == super::home::Load::Ready
            && scope.valid_inventory(desktop.home.all_hosts_slice())
            && files_available
    });
    let ai_scope = scope
        .as_ref()
        .filter(|_| desktop.ai_eligible() && !desktop.terminal_ai.open());

    let mut body = div().flex().flex_col().gap_2().min_w_0();
    if remote {
        body = body
            .child(text_row(
                t("Host", "Máy chủ"),
                session.map(Session::name).unwrap_or_default(),
            ))
            .child(text_row(
                t("Endpoint", "Địa chỉ"),
                host.map_or_else(
                    || t("Unknown", "Chưa xác định").into(),
                    |host| {
                        if host.profile.address.contains(':') {
                            format!("[{}]:{}", host.profile.address, host.profile.port)
                        } else {
                            format!("{}:{}", host.profile.address, host.profile.port)
                        }
                    },
                ),
            ))
            .child(text_row(
                t("SSH account", "Tài khoản SSH"),
                account.unwrap_or(t("Unknown", "Chưa xác định")).into(),
            ))
            .child(text_row(
                t("Connection route", "Tuyến kết nối"),
                route_label(host, account),
            ));
    } else {
        body = body.child(div().text_sm().child(if session.is_some() {
            t(
                "Local terminal. No remote host is attached.",
                "Terminal cục bộ. Không có máy chủ từ xa.",
            )
        } else {
            t("Select a terminal session.", "Chọn một phiên terminal.")
        }));
    }
    if let Some(scope) = files_scope.cloned() {
        body = body
            .child(
                button(
                    "dock-files",
                    t("Prepare Files (SFTP)", "Thiết lập Tệp (SFTP)"),
                    false,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !this.terminal_can_take_focus()
                        || this.closing
                        || !this.session_side_panel_open
                        || !scope.matches(&this.sessions)
                        || this.home.load_state() != super::home::Load::Ready
                        || !scope.valid_inventory(this.home.all_hosts_slice())
                        || !this.files.prepare_dock(scope.pin.clone(), cx)
                    {
                        this.show_toast(
                            t(
                                "Session or Files context changed. Review it again.",
                                "Phiên hoặc ngữ cảnh Tệp đã đổi. Hãy kiểm tra lại.",
                            ),
                            cx,
                        );
                        return;
                    }
                    this.select(Tab::Files, window, cx);
                })),
            )
            .child(div().text_xs().text_color(rgb(theme::muted())).child(t(
                "Opens a separate sign-in with this exact saved route. No connection starts yet.",
                "Mở thiết lập đăng nhập riêng với đúng tuyến đã lưu. Chưa bắt đầu kết nối.",
            )));
    } else if remote {
        body = body.child(div().text_xs().text_color(rgb(theme::muted())).child(
            if !files_available {
                t("Files already has a connection, review or transfer. Finish or disconnect it first.",
                  "Tệp đang có kết nối, xác nhận hoặc tiến trình truyền. Hãy hoàn tất hoặc ngắt kết nối trước.")
            } else {
                t("Files setup is unavailable: no current matching saved host, account and route.",
                  "Không thể thiết lập Tệp: chưa có máy chủ, tài khoản và tuyến đã lưu phù hợp.")
            }));
    }
    if let Some(scope) = ai_scope.cloned() {
        body = body.child(
            button(
                "dock-ai",
                t("Draft command with AI", "Soạn lệnh với AI"),
                false,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.session_side_panel_open
                    && scope.matches(&this.sessions)
                    && this.ai_eligible()
                    && !this.terminal_ai.open()
                {
                    // Only opens the existing form. User must submit separately.
                    this.ask_ai(AiTask::DraftCommand, String::new(), window, cx);
                }
            })),
        );
    }
    if remote {
        body = body.child(div().text_xs().text_color(rgb(theme::muted())).child(t(
            "Tunnels and diagnostics remain separate until they can pin this exact account and route.",
            "Đường hầm và chẩn đoán vẫn tách riêng cho đến khi có thể giữ đúng tài khoản và tuyến này.",
        )));
    }

    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .bg(rgb(theme::surface()))
        .when(bottom, |el| {
            el.w_full().h(px(234.)).flex_shrink_0().border_t_1()
        })
        .when(!bottom, |el| {
            el.w(px(284.)).h_full().flex_shrink_0().border_l_1()
        })
        .border_color(rgb(theme::border()))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .flex_shrink_0()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("Session tools", "Công cụ phiên")),
                )
                .when(remote, |header| {
                    let prod = env == Some(Environment::Production);
                    header.child(status_pill(
                        prod.then_some(ShellIcon::AlertTriangle),
                        env.map_or(
                            t("Environment unknown", "Chưa rõ môi trường"),
                            Environment::display_label,
                        ),
                        if prod { theme::prod() } else { theme::muted() },
                        if prod {
                            theme::warning_bg()
                        } else {
                            theme::muted_pill_bg()
                        },
                        if prod { theme::prod() } else { theme::border() },
                    ))
                })
                .child(
                    button("session-dock-close", t("Close", "Đóng"), false).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.session_side_panel_open = false;
                            if this.accepts_terminal_input() {
                                window.focus(&this.terminal_focus);
                            } else {
                                window.focus(&this.route_focus[Tab::Terminal as usize]);
                            }
                            cx.notify();
                        },
                    )),
                ),
        )
        .child(
            div()
                .id("session-dock-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(body),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::{ConnectionOptions, Profile};
    use workspace_core::terminal::{Status, Terminal};

    fn host(id: &str, route: &str, environment: Environment) -> Host {
        let mut host = Host {
            id: id.into(),
            favorite: false,
            revision: 3,
            profile: Profile {
                name: "same-name".into(),
                address: "db.example.test".into(),
                port: 2222,
                environment,
                protocol: Protocol::Ssh,
                tags: String::new(),
            },
            options: ConnectionOptions::default(),
        };
        host.options.proxy_jump = Some(route.into());
        host
    }

    fn session(host: Host, user: &str) -> Session {
        // Disposable local PTY only. No SSH host is contacted.
        let terminal = Terminal::start().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !terminal.accepts_input() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(terminal.accepts_input());
        let mut session = Session::new(terminal, Some(host.profile.name.clone()));
        session.environment = Some(host.profile.environment);
        session.retry_host = Some(host);
        session.ssh_user = Some(user.into());
        session.status = Status::Running;
        session
    }

    #[test]
    fn route_pin_rejects_same_name_different_account_id_route_environment_or_revision() {
        let original = host("one", "jump-a.example.test", Environment::Production);
        let pin = FilesPin {
            host: original.clone(),
            user: "deploy".into(),
        };
        let other = host("two", "ops@jump-b.example.test:2200", Environment::Staging);
        assert!(
            pin.validate(
                &[original.clone(), other.clone()],
                Some("one"),
                "db.example.test",
                2222,
                "deploy"
            )
            .is_ok()
        );
        assert!(
            pin.validate(
                &[original.clone(), other.clone()],
                Some("two"),
                "db.example.test",
                2222,
                "deploy"
            )
            .is_err()
        );
        assert!(
            pin.validate(
                std::slice::from_ref(&original),
                Some("one"),
                "db.example.test",
                2222,
                "ops"
            )
            .is_err()
        );
        assert!(
            pin.validate(
                std::slice::from_ref(&original),
                Some("one"),
                "db.example.test",
                22,
                "deploy"
            )
            .is_err()
        );
        assert!(
            pin.validate(
                std::slice::from_ref(&other),
                Some("one"),
                "db.example.test",
                2222,
                "deploy"
            )
            .is_err()
        );
        let mut changed = original.clone();
        changed.options.proxy_jump = Some("jump-b.example.test".into());
        assert!(
            pin.validate(&[changed], Some("one"), "db.example.test", 2222, "deploy")
                .is_err()
        );
        let mut changed = original.clone();
        changed.profile.environment = Environment::Development;
        assert!(
            pin.validate(&[changed], Some("one"), "db.example.test", 2222, "deploy")
                .is_err()
        );
        let mut changed = original;
        changed.revision += 1;
        assert!(
            pin.validate(&[changed], Some("one"), "db.example.test", 2222, "deploy")
                .is_err()
        );
        assert_eq!(
            pin.route_label(),
            "deploy@jump-a.example.test:22 → deploy@db.example.test:2222"
        );
    }

    #[test]
    fn active_scope_rejects_stale_click_even_after_returning_to_same_session() {
        let first_host = host("one", "jump-a.example.test", Environment::Production);
        let second_host = host("two", "ops@jump-b.example.test:2200", Environment::Staging);
        let mut tabs = Tabs::default();
        let first = tabs.push(session(first_host, "deploy"), true);
        let second = tabs.push(session(second_host, "admin"), false);
        let captured = ActiveScope::current(&tabs).unwrap();
        assert!(captured.matches(&tabs));
        assert!(tabs.select(second));
        assert!(!captured.matches(&tabs));
        let current = ActiveScope::current(&tabs).unwrap();
        assert_eq!(current.pin.host.id, "two");
        assert_eq!(current.pin.user, "admin");
        assert_eq!(
            current.pin.route_label(),
            "ops@jump-b.example.test:2200 → admin@db.example.test:2222"
        );
        assert!(tabs.select(first));
        assert!(!captured.matches(&tabs));
        assert!(ActiveScope::current(&tabs).is_some());
        tabs.current_mut().unwrap().stopping = true;
        assert!(ActiveScope::current(&tabs).is_none());
        for (_, session) in tabs.iter() {
            session.terminal.stop();
        }
    }

    #[test]
    fn missing_account_unverified_environment_and_ad_hoc_hosts_cannot_prepare() {
        let host = host("one", "jump-a.example.test", Environment::Production);
        let mut tabs = Tabs::default();
        tabs.push(session(host, "deploy"), true);
        tabs.current_mut().unwrap().ssh_user = None;
        assert!(ActiveScope::current(&tabs).is_none());
        tabs.current_mut().unwrap().ssh_user = Some("deploy".into());
        tabs.current_mut().unwrap().environment = None;
        assert!(ActiveScope::current(&tabs).is_none());
        tabs.current_mut().unwrap().environment = Some(Environment::Production);
        tabs.current_mut()
            .unwrap()
            .retry_host
            .as_mut()
            .unwrap()
            .revision = 0;
        assert!(ActiveScope::current(&tabs).is_none());
        tabs.current().unwrap().terminal.stop();
    }

    #[test]
    fn compact_width_keeps_the_horizontal_terminal_region() {
        for width in [720., 960.] {
            assert!(bottom_layout(width, false));
            assert!(bottom_layout(width, true));
        }
        assert!(!bottom_layout(1280., false));
        assert!(!bottom_layout(1280., true));
        assert!(!bottom_layout(1440., false));
    }
}
