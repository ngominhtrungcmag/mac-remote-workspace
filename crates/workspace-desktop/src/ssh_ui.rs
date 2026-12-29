use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::{Context, Div, Entity, FocusHandle, FontWeight, Task, Window, div, prelude::*, px, rgb};
use workspace_core::{
    ssh::{self, Endpoint, HostKey, HostTrust},
    terminal::Terminal,
    tunnel::ProxyJumpChain,
};

use super::{
    Desktop, Tab,
    components::{ShellIcon, button, callout_box, heading, key_value_row, status_pill},
    home::{Host, Input, ssh_trust_directory},
    terminal_ui::Session,
    theme,
};

enum Phase {
    Ready,
    Checking,
    Review(HostKey, Option<ProxyJumpChain>),
    Changed { expected: String, observed: String },
    Saving,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AuthMode {
    Agent,
    Password,
}

enum Checked {
    Review(HostKey, Option<ProxyJumpChain>),
    Changed { expected: String, observed: String },
    Started(Terminal),
}

pub(super) struct Connection {
    label: String,
    retry_host: Host,
    route: Option<ProxyJumpChain>,
    environment: Option<super::home::Environment>,
    address: String,
    endpoint: Endpoint,
    pub(super) username: Entity<Input>,
    password: Entity<Input>,
    auth_mode: AuthMode,
    cancel_focus: FocusHandle,
    phase: Phase,
    message: Option<(&'static str, bool)>,
    cancelled: Option<Arc<AtomicBool>>,
    task: Option<Task<()>>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.cancelled {
            cancelled.store(true, Ordering::Release);
        }
    }
}

impl Desktop {
    /// False when no new setup was created, so callers must not prefill the pending one.
    pub(super) fn open_ssh(
        &mut self,
        host: &Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.select(Tab::Terminal, window, cx);
        if self.ssh.is_some() {
            self.show_ssh_setup(window, cx);
            self.show_toast(
                self.localized(
                    "Finish or cancel the pending SSH connection first",
                    "Hãy hoàn tất hoặc hủy kết nối SSH đang chờ trước",
                ),
                cx,
            );
            return false;
        }
        let profile = &host.profile;
        let endpoint = match Endpoint::new(&profile.address, profile.port) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                self.error = Some(error);
                return false;
            }
        };
        let address = if profile.address.contains(':') {
            format!("[{}]:{}", profile.address, profile.port)
        } else {
            format!("{}:{}", profile.address, profile.port)
        };
        let username = cx.new(|cx| {
            Input::new("Username", String::new(), 128, cx).with_placeholder_vi("Tên đăng nhập")
        });
        let password = cx.new(|cx| {
            Input::new_secret("Password (one-shot)", String::new(), 64 * 1024, cx)
                .with_placeholder_vi("Mật khẩu (dùng một lần)")
        });
        window.focus(&username.read(cx).focus);
        self.ssh = Some(Connection {
            label: profile.name.clone(),
            retry_host: host.clone(),
            route: None,
            // Quick Connect has no verified inventory environment. Keep AI
            // draft insertion off instead of assuming a development target.
            environment: (host.revision != 0).then_some(profile.environment),
            address,
            endpoint,
            username,
            password,
            auth_mode: AuthMode::Agent,
            cancel_focus: cx.focus_handle().tab_stop(true),
            phase: Phase::Ready,
            message: None,
            cancelled: None,
            task: None,
        });
        self.ssh_shown = true;
        self.invalidate_terminal_input();
        self.preedit = None;
        cx.notify();
        true
    }

    pub(super) fn show_ssh_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = &self.ssh else {
            return;
        };
        window.focus(&setup.username.read(cx).focus);
        self.ssh_shown = true;
        self.invalidate_terminal_input();
        self.preedit = None;
        cx.notify();
    }

    pub(super) fn pending_ssh_label(&self) -> Option<String> {
        let setup = self.ssh.as_ref()?;
        Some(format!(
            "{} · {}",
            theme::t("SSH setup", "Thiết lập SSH"),
            setup.label
        ))
    }

    fn check_ssh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.ssh.as_mut() else {
            return;
        };
        if !matches!(setup.phase, Phase::Ready | Phase::Changed { .. }) {
            return;
        }
        let user = setup.username.read(cx).value.clone();
        let mut secret = (setup.auth_mode == AuthMode::Password)
            .then(|| setup.password.read(cx).value.as_bytes().to_vec());
        if setup.auth_mode == AuthMode::Password && secret.as_ref().is_some_and(Vec::is_empty) {
            setup.message = Some((
                theme::t(
                    "Enter a password or choose SSH agent authentication.",
                    "Nhập mật khẩu hoặc chọn xác thực qua tác nhân SSH.",
                ),
                true,
            ));
            cx.notify();
            return;
        }
        setup.message = None;
        if let Err(error) = ssh::validate_user(&user) {
            setup.message = Some((error, true));
            cx.notify();
            return;
        }
        // Retry and background sessions must validate the host carried by this
        // form, not the current Home selection (which may be empty or changed).
        if let Err(error) = setup.retry_host.context_with_username(&user) {
            setup.message = Some((error, true));
            cx.notify();
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        setup.cancelled = Some(cancelled.clone());
        let request = cancelled.clone();
        setup.phase = Phase::Checking;
        let endpoint = setup.endpoint.clone();
        let route = setup.retry_host.options.proxy_jump.clone();
        let identity = setup.retry_host.options.identity_path.clone();
        let task = cx.background_executor().spawn(async move {
            let store = ssh_trust_directory()?;
            let mut chain = route
                .as_deref()
                .map(|spec| ProxyJumpChain::parse(spec, &user))
                .transpose()?;
            if let Some(chain_ref) = chain.as_mut() {
                for index in 0..chain_ref.hops().len() {
                    let hop_endpoint =
                        Endpoint::new(&chain_ref.hops()[index].host, chain_ref.hops()[index].port)?;
                    let trust = if index == 0 {
                        ssh::probe(&store, &hop_endpoint)?
                    } else {
                        let prefix = ProxyJumpChain::new(chain_ref.hops()[..index].to_vec())?;
                        ssh::probe_via_proxy(&store, &hop_endpoint, &prefix, cancelled.clone())?
                    };
                    match trust {
                        HostTrust::Trusted => chain_ref.mark_trusted(index)?,
                        HostTrust::Unknown(key) => {
                            return Ok(Checked::Review(
                                key,
                                (index > 0).then(|| chain_ref.clone()),
                            ));
                        }
                        HostTrust::Changed { expected, observed } => {
                            return Ok(Checked::Changed { expected, observed });
                        }
                    }
                }
            }
            let trust = match chain.as_ref() {
                Some(chain) => ssh::probe_via_proxy(&store, &endpoint, chain, cancelled.clone())?,
                None => ssh::probe(&store, &endpoint)?,
            };
            let result = match trust {
                HostTrust::Trusted => ssh::connect_with_secret_and_options(
                    &store,
                    &endpoint,
                    &user,
                    secret.as_deref(),
                    identity.as_deref(),
                    chain.as_ref(),
                    cancelled,
                )
                .map(Checked::Started),
                HostTrust::Unknown(key) => Ok(Checked::Review(key, chain)),
                HostTrust::Changed { expected, observed } => {
                    Ok(Checked::Changed { expected, observed })
                }
            };
            if let Some(secret) = secret.as_mut() {
                secret.fill(0);
            }
            result
        });
        setup.task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(setup) = &mut this.ssh else {
                    return;
                };
                if !setup
                    .cancelled
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &request))
                {
                    return;
                }
                setup.cancelled = None;
                match result {
                    Ok(Checked::Started(terminal)) => {
                        let label = setup.label.clone();
                        let environment = setup.environment;
                        let address = setup.endpoint.address().to_owned();
                        let port = setup.endpoint.port();
                        let username = setup.username.read(cx).value.trim().to_owned();
                        let retry_host = setup.retry_host.clone();
                        this.remember_ssh_session(label.clone(), address, port, username, cx);
                        // Take the screen only if the user is still on this setup.
                        let show = this.ssh_shown && !this.palette_open;
                        this.ssh = None;
                        this.ssh_shown = false;
                        let mut session = Session::new(terminal, Some(label.clone()));
                        session.retry_host = Some(retry_host);
                        session.environment = environment;
                        this.attach_terminal(session, show, window, cx);
                        if !show {
                            let prefix = this
                                .localized("Connected in a background tab", "Đã kết nối ở tab nền");
                            this.show_toast(format!("{prefix}: {label}"), cx);
                        }
                    }
                    Ok(Checked::Review(key, route)) => {
                        setup.route = route.clone();
                        setup.phase = Phase::Review(key, route);
                        if this.tab == Tab::Terminal && this.ssh_shown {
                            window.focus(&setup.cancel_focus);
                        }
                    }
                    Ok(Checked::Changed { expected, observed }) => {
                        setup.phase = Phase::Changed { expected, observed };
                        if this.tab == Tab::Terminal && this.ssh_shown {
                            window.focus(&setup.cancel_focus);
                        }
                    }
                    Err(error) => {
                        setup.phase = Phase::Ready;
                        setup.message = Some((error, true));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn trust_ssh_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.ssh.as_mut() else {
            return;
        };
        let Phase::Review(key, route) = &setup.phase else {
            return;
        };
        let key = key.clone();
        let route = route.clone();
        setup.phase = Phase::Saving;
        // A late save result must not touch a setup opened after this one.
        let request = Arc::new(AtomicBool::new(false));
        setup.cancelled = Some(request.clone());
        let accept_request = request.clone();
        let task = cx.background_executor().spawn(async move {
            let store = ssh_trust_directory()?;
            if let Some(route) = route.as_ref() {
                ssh::accept_via_proxy(&store, &key, route, accept_request)
            } else {
                ssh::accept(&store, &key)
            }
        });
        setup.task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                if let Some(setup) = &mut this.ssh
                    && setup
                        .cancelled
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &request))
                {
                    setup.cancelled = None;
                    setup.phase = Phase::Ready;
                    setup.message = Some(match result {
                        Ok(()) => (
                            theme::t(
                                "Host key saved. Connect to start SSH.",
                                "Đã lưu khóa máy chủ. Bấm Kết nối để mở SSH.",
                            ),
                            false,
                        ),
                        Err(error) => (error, true),
                    });
                    if this.tab == Tab::Terminal && this.ssh_shown {
                        window.focus(&setup.username.read(cx).focus);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Connection {
    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let content = match &self.phase {
            Phase::Ready => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(theme::t("SSH username", "Tên đăng nhập SSH"))
                .child(self.username.clone())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(button(
                            "ssh-auth-agent",
                            theme::t("SSH agent", "Tác nhân SSH"),
                            self.auth_mode == AuthMode::Agent,
                        ).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(setup) = this.ssh.as_mut() {
                                setup.auth_mode = AuthMode::Agent;
                                cx.notify();
                            }
                        })))
                        .child(button(
                            "ssh-auth-password",
                            theme::t("One-shot password", "Mật khẩu một lần"),
                            self.auth_mode == AuthMode::Password,
                        ).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(setup) = this.ssh.as_mut() {
                                setup.auth_mode = AuthMode::Password;
                                cx.notify();
                            }
                        }))),
                )
                .when(self.auth_mode == AuthMode::Password, |view| {
                    view.child(self.password.clone()).child(
                        div().text_color(rgb(theme::muted())).child(theme::t(
                            "Password is used once and is never saved.",
                            "Mật khẩu chỉ dùng một lần và không bao giờ được lưu.",
                        )),
                    )
                })
                .when(self.auth_mode == AuthMode::Agent, |view| {
                    view.child(div().text_color(rgb(theme::muted())).child(theme::t(
                        "Authentication uses identities in your SSH agent.",
                        "Xác thực bằng các khóa có sẵn trong tác nhân SSH của bạn.",
                    )))
                }),
            Phase::Checking => div()
                .flex()
                .items_center()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::bg()))
                .child(ShellIcon::Refresh.sized(16., theme::muted()))
                .child(theme::t(
                    "Checking the SSH host key…",
                    "Đang kiểm tra khóa máy chủ SSH…",
                )),
            Phase::Review(key, _) => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(ShellIcon::ShieldAlert.sized(32., theme::prod()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text()))
                                        .child(theme::t(
                                            "Verify SSH host key",
                                            "Xác minh khóa máy chủ SSH",
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::prod()))
                                        .child(theme::t(
                                            "Unknown host — review fingerprint before connecting",
                                            "Máy chủ lạ — kiểm tra dấu vân tay trước khi kết nối",
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::bg()))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(key_value_row(
                            theme::t("Hostname:port", "Máy chủ:cổng"),
                            self.address.clone(),
                            true,
                        ))
                        .child(key_value_row(
                            theme::t("Algorithm", "Thuật toán"),
                            theme::t("SSH host key", "Khóa máy chủ SSH"),
                            false,
                        ))
                        .child(key_value_row(
                            theme::t("SHA256 fingerprint", "Dấu vân tay SHA256"),
                            key.fingerprint().to_owned(),
                            true,
                        )),
                )
                .child(callout_box(
                    ShellIcon::AlertTriangle,
                    theme::prod(),
                    theme::warning_bg(),
                    theme::border(),
                    theme::t("Verify out-of-band", "Xác minh qua kênh riêng"),
                    theme::t(
                        "Compare this fingerprint with one received from the server administrator through a trusted channel.",
                        "Đối chiếu dấu vân tay này với giá trị do quản trị viên máy chủ cung cấp qua kênh tin cậy.",
                    ),
                )),
            Phase::Changed { expected, observed } => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(ShellIcon::ShieldAlert.sized(32., theme::status_danger()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text()))
                                        .child(theme::t(
                                            "Host key mismatch",
                                            "Khóa máy chủ không khớp",
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::status_danger()))
                                        .child(theme::t(
                                            "Authentication blocked",
                                            "Đã chặn xác thực",
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::bg()))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(key_value_row(
                            theme::t("Hostname:port", "Máy chủ:cổng"),
                            self.address.clone(),
                            true,
                        ))
                        .child(key_value_row(
                            theme::t("Saved fingerprint", "Dấu vân tay đã lưu"),
                            expected.clone(),
                            true,
                        ))
                        .child(key_value_row(
                            theme::t("Observed fingerprint", "Dấu vân tay nhận được"),
                            observed.clone(),
                            true,
                        )),
                )
                .child(callout_box(
                    ShellIcon::ShieldAlert,
                    theme::status_danger(),
                    theme::danger_bg(),
                    theme::status_danger(),
                    theme::t("Host key mismatch", "Khóa máy chủ không khớp"),
                    theme::t(
                        "The presented host key does not match the saved key for this host. Authentication is blocked until verified with the server administrator.",
                        "Khóa máy chủ nhận được không khớp với khóa đã lưu. Xác thực bị chặn cho tới khi xác minh lại với quản trị viên.",
                    ),
                )),
            Phase::Saving => div()
                .flex()
                .items_center()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::bg()))
                .child(ShellIcon::Lock.sized(16., theme::status_success()))
                .child(theme::t(
                    "Saving the verified host key…",
                    "Đang lưu khóa máy chủ đã xác minh…",
                )),
        };
        let controls = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(rgb(theme::border()))
            .when(!matches!(self.phase, Phase::Saving), |controls| {
                controls.child(
                    button("cancel-ssh-setup", theme::t("Cancel", "Hủy"), false)
                        .track_focus(&self.cancel_focus)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ssh = None;
                            this.ssh_shown = false;
                            this.select(Tab::Home, window, cx);
                        })),
                )
            });
        let controls = match self.phase {
            Phase::Ready | Phase::Changed { .. } => controls.child(
                button(
                    "check-ssh-key",
                    if matches!(self.phase, Phase::Ready) {
                        theme::t("Connect", "Kết nối")
                    } else {
                        theme::t("Check again", "Kiểm tra lại")
                    },
                    true,
                )
                .on_click(cx.listener(|this, _, window, cx| this.check_ssh(window, cx))),
            ),
            Phase::Review(_, _) => controls.child(
                button(
                    "trust-ssh-key",
                    theme::t("✓ Trust and save", "✓ Tin cậy và lưu"),
                    false,
                )
                .bg(rgb(theme::success_bg()))
                .border_color(rgb(theme::status_success()))
                .text_color(rgb(theme::status_success()))
                .on_click(cx.listener(|this, _, window, cx| this.trust_ssh_key(window, cx))),
            ),
            Phase::Checking | Phase::Saving => controls,
        };
        div().flex_1().min_h_0().p_3().child(
            div()
                .id("ssh-setup")
                .overflow_y_scroll()
                .max_h_full()
                .max_w(px(620.))
                .min_w_0()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(heading(theme::t("Trust review", "Kiểm tra tin cậy")))
                        .child(status_pill(
                            Some(ShellIcon::Terminal),
                            format!("{} · {}", self.label, self.address),
                            theme::muted(),
                            theme::bg(),
                            theme::border(),
                        )),
                )
                .child(content)
                .children(self.message.map(|(message, error)| {
                    div()
                        .text_color(rgb(if error { theme::prod() } else { theme::muted() }))
                        .child(message)
                }))
                .child(controls),
        )
    }
}
