use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::{Context, Div, Entity, FocusHandle, FontWeight, Task, Window, div, prelude::*, px, rgb};
use workspace_core::{
    ssh::{self, Endpoint, HostKey},
    terminal::Terminal,
    tunnel::ProxyJumpChain,
};

use super::{
    Desktop, Tab,
    components::{
        ShellIcon, button, callout_box, ellipsis_text, heading, key_value_row, text_tooltip,
    },
    home::{ConnectionOptions, Host, Input, saved_hosts, ssh_trust_directory},
    route,
    terminal_ui::Session,
    theme,
};

enum Phase {
    Ready,
    Checking,
    Review {
        key: HostKey,
        prefix: Option<ProxyJumpChain>,
        name: String,
        hop: Option<usize>,
    },
    Changed {
        name: String,
        hop: Option<usize>,
        expected: String,
        observed: String,
    },
    Saving,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AuthMode {
    Agent,
    Password,
}

enum Checked {
    Stopped(route::Verdict),
    RouteChanged(ConnectionOptions),
    Started(Terminal),
}

pub(super) struct Connection {
    label: String,
    retry_host: Host,
    environment: Option<super::home::Environment>,
    address: String,
    endpoint: Endpoint,
    pub(super) username: Entity<Input>,
    password: Entity<Input>,
    auth_mode: AuthMode,
    cancel_focus: FocusHandle,
    phase: Phase,
    message: Option<(String, bool)>,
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
        // Quick Connect and restored sessions carry no options; borrow the saved
        // ones so the route is shown, and re-checked, before connecting.
        let mut retry_host = host.clone();
        let mut route_error = None;
        if host.revision == 0 && retry_host.options == ConnectionOptions::default() {
            match route::options_for(self.home.all_hosts_slice(), None, false, &endpoint) {
                Ok(options) => retry_host.options = options,
                Err(error) => route_error = Some((error.to_owned(), true)),
            }
        }
        self.ssh = Some(Connection {
            label: profile.name.clone(),
            retry_host,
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
            message: route_error,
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
                )
                .into(),
                true,
            ));
            cx.notify();
            return;
        }
        setup.message = None;
        if let Err(error) = ssh::validate_user(&user) {
            setup.message = Some((error.into(), true));
            cx.notify();
            return;
        }
        // Retry and background sessions must validate the host carried by this
        // form, not the current Home selection (which may be empty or changed).
        if let Err(error) = setup.retry_host.context_with_username(&user) {
            setup.message = Some((error.into(), true));
            cx.notify();
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        setup.cancelled = Some(cancelled.clone());
        let request = cancelled.clone();
        setup.phase = Phase::Checking;
        let endpoint = setup.endpoint.clone();
        let id = setup.retry_host.id.clone();
        let saved = setup.retry_host.revision != 0;
        let shown = setup.retry_host.options.clone();
        let task = cx.background_executor().spawn(async move {
            let result = (|| {
                let fail = |error| route::explain(error).to_owned();
                let store = ssh_trust_directory().map_err(fail)?;
                let plan =
                    route::plan(saved_hosts(), Some(&id), saved, &endpoint, &user).map_err(fail)?;
                // Only ever connect on the route the user was shown.
                if plan.options != shown {
                    return Ok(Checked::RouteChanged(plan.options));
                }
                let verdict = route::verify(
                    &endpoint,
                    &user,
                    plan.chain,
                    route::probe(&store, &cancelled),
                )
                .map_err(|(name, error)| format!("{name}: {}", route::explain(error)))?;
                match verdict {
                    route::Verdict::Trusted(chain) => ssh::connect_with_secret_and_options(
                        &store,
                        &endpoint,
                        &user,
                        secret.as_deref(),
                        plan.identity.as_deref(),
                        chain.as_ref(),
                        cancelled.clone(),
                    )
                    .map(Checked::Started)
                    .map_err(fail),
                    stopped => Ok(Checked::Stopped(stopped)),
                }
            })();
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
                    Ok(Checked::Stopped(route::Verdict::Review {
                        key,
                        prefix,
                        name,
                        hop,
                    })) => {
                        setup.phase = Phase::Review {
                            key,
                            prefix,
                            name,
                            hop,
                        };
                        if this.tab == Tab::Terminal && this.ssh_shown {
                            window.focus(&setup.cancel_focus);
                        }
                    }
                    Ok(Checked::Stopped(route::Verdict::Changed {
                        name,
                        hop,
                        expected,
                        observed,
                    })) => {
                        setup.phase = Phase::Changed {
                            name,
                            hop,
                            expected,
                            observed,
                        };
                        if this.tab == Tab::Terminal && this.ssh_shown {
                            window.focus(&setup.cancel_focus);
                        }
                    }
                    // Trusted verdicts connect in the worker and never reach here.
                    Ok(Checked::Stopped(route::Verdict::Trusted(_))) => setup.phase = Phase::Ready,
                    Ok(Checked::RouteChanged(options)) => {
                        setup.retry_host.options = options;
                        setup.phase = Phase::Ready;
                        setup.message = Some((
                            theme::t(
                                "The saved route changed. Review it, then connect again.",
                                "Tuyến đã lưu vừa thay đổi. Hãy xem lại rồi kết nối lại.",
                            )
                            .into(),
                            true,
                        ));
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
        let Phase::Review { key, prefix, .. } = &setup.phase else {
            return;
        };
        let key = key.clone();
        let prefix = prefix.clone();
        setup.phase = Phase::Saving;
        // A late save result must not touch a setup opened after this one.
        let request = Arc::new(AtomicBool::new(false));
        setup.cancelled = Some(request.clone());
        let accept_request = request.clone();
        let task = cx.background_executor().spawn(async move {
            let store = ssh_trust_directory()?;
            if let Some(prefix) = prefix.as_ref() {
                ssh::accept_via_proxy(&store, &key, prefix, accept_request)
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
                                "Host key saved. Connect to continue.",
                                "Đã lưu khóa máy chủ. Bấm Kết nối để tiếp tục.",
                            )
                            .into(),
                            false,
                        ),
                        Err(error) => (route::explain(error).into(), true),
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
    /// "This machine -> hop -> destination", from the options that will be used.
    fn route_line(&self, user: &str) -> String {
        let user = if ssh::validate_user(user).is_ok() {
            user
        } else {
            theme::t("login", "tài-khoản")
        };
        let mut line = theme::t("This machine", "Máy này").to_owned();
        if let Some(spec) = &self.retry_host.options.proxy_jump {
            // An ASCII stand-in keeps the parser happy for the localized placeholder.
            let parser_user = if user.is_ascii() { user } else { "login" };
            match ProxyJumpChain::parse(spec, parser_user) {
                Ok(chain) => {
                    for hop in chain.hops() {
                        line.push_str(" -> ");
                        line.push_str(&route::machine(&hop.user, &hop.host, hop.port));
                    }
                }
                Err(_) => {
                    line.push_str(" -> ");
                    line.push_str(theme::t("invalid ProxyJump", "ProxyJump không hợp lệ"));
                }
            }
        }
        line.push_str(" -> ");
        line.push_str(&route::machine(
            user,
            self.endpoint.address(),
            self.endpoint.port(),
        ));
        line
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let options = &self.retry_host.options;
        let route_line = self.route_line(&self.username.read(cx).value);
        let mut notes = Vec::new();
        if options.proxy_jump.is_some() {
            notes.push(theme::t(
                "ProxyJump hops authenticate only through your SSH agent. A hop without a user uses the destination login; the default port is 22.",
                "Chặng ProxyJump chỉ xác thực qua tác nhân SSH. Chặng không ghi tài khoản dùng tên đăng nhập của đích; cổng mặc định là 22.",
            ));
        }
        if options.identity_path.is_some() {
            notes.push(theme::t(
                "Uses the saved key file. Enter its passphrase as the one-shot password, or load it with ssh-add. SFTP and tunnels need the agent for passphrase keys.",
                "Dùng tệp khóa đã lưu. Nhập passphrase ở ô mật khẩu một lần hoặc nạp bằng ssh-add. SFTP và đường hầm cần tác nhân với khóa có passphrase.",
            ));
        }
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
            Phase::Review { key, name, hop, .. } => div()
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
                            role_label(*hop),
                            name.clone(),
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
            Phase::Changed {
                name,
                hop,
                expected,
                observed,
            } => div()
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
                            role_label(*hop),
                            name.clone(),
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
            // Also while saving: dropping the setup cancels a routed re-scan.
            .child(
                button("cancel-ssh-setup", theme::t("Cancel", "Hủy"), false)
                    .track_focus(&self.cancel_focus)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ssh = None;
                        this.ssh_shown = false;
                        this.select(Tab::Home, window, cx);
                    })),
            );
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
            Phase::Review { .. } => controls.child(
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
        let target_label = format!("{} · {}", self.label, self.address);
        let route_lines = route_display_lines(&route_line);
        let route_tooltip = route_line.clone();
        let card = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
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
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(heading(theme::t("Trust review", "Kiểm tra tin cậy")).flex_shrink_0())
                    .child(target_badge(target_label)),
            )
            .child(
                div()
                    .id("ssh-setup-route")
                    .w_full()
                    .min_w_0()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::bg()))
                    .tooltip(move |_, cx| text_tooltip(route_tooltip.clone(), cx))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::muted()))
                            .child(theme::t("Route", "Tuyến")),
                    )
                    .children(route_lines.into_iter().map(|line| {
                        ellipsis_text(line, theme::text(), 12., FontWeight::NORMAL, true)
                    })),
            )
            .children(notes.into_iter().map(|note| {
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(note)
            }))
            .child(content)
            .children(self.message.clone().map(|(message, error)| {
                div()
                    .w_full()
                    .min_w_0()
                    .text_color(rgb(if error { theme::prod() } else { theme::muted() }))
                    .child(message)
            }))
            .child(controls);
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(setup_scroll_shell(card))
    }
}

fn setup_scroll_shell(card: Div) -> gpui::Stateful<Div> {
    div()
        .id("ssh-setup")
        .flex_1()
        .min_h_0()
        .w_full()
        .min_w_0()
        .overflow_y_scroll()
        .p_3()
        .child(div().w(px(620.)).max_w_full().min_w_0().child(card))
}

fn target_badge(label: String) -> gpui::Stateful<Div> {
    let tooltip_label = label.clone();
    div()
        .id("ssh-setup-target")
        .flex_1()
        .min_w_0()
        .max_w(px(360.))
        .flex()
        .items_center()
        .gap(px(5.))
        .px(px(8.))
        .py(px(2.))
        .rounded(px(4.))
        .bg(rgb(theme::bg()))
        .border_1()
        .border_color(rgb(theme::border()))
        .tooltip(move |_, cx| text_tooltip(tooltip_label.clone(), cx))
        .child(ShellIcon::Terminal.sized(13., theme::muted()))
        .child(div().flex_1().min_w_0().child(ellipsis_text(
            label,
            theme::muted(),
            12.,
            FontWeight::MEDIUM,
            false,
        )))
}

fn route_display_lines(route_line: &str) -> Vec<String> {
    if route_line.chars().count() <= 60 {
        vec![route_line.to_owned()]
    } else {
        route_line
            .split(" -> ")
            .enumerate()
            .map(|(index, segment)| {
                if index == 0 {
                    segment.to_owned()
                } else {
                    format!("-> {segment}")
                }
            })
            .collect()
    }
}

fn role_label(hop: Option<usize>) -> &'static str {
    match hop {
        None => theme::t("Destination", "Máy đích"),
        Some(0) => theme::t("Jump hop 1", "Chặng 1"),
        Some(1) => theme::t("Jump hop 2", "Chặng 2"),
        Some(_) => theme::t("Jump hop", "Chặng trung gian"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_display_splits_long_multihop_routes_onto_separate_lines() {
        let short = "This machine -> user@127.0.0.1:22";
        assert_eq!(route_display_lines(short), vec![short]);

        let long = "This machine -> ops-bastion@bastion-eu-west-1.internal.mrw.test:57184 -> ops-dest@dest-cluster.internal.mrw.test:57185";
        assert_eq!(
            route_display_lines(long),
            vec![
                "This machine",
                "-> ops-bastion@bastion-eu-west-1.internal.mrw.test:57184",
                "-> ops-dest@dest-cluster.internal.mrw.test:57185",
            ]
        );
    }

    #[test]
    fn setup_shell_scrolls_outer_viewport_and_target_badge_caps_width() {
        let mut shell = setup_scroll_shell(div());
        assert_eq!(shell.style().min_size.height, Some(px(0.).into()));

        let mut badge =
            target_badge("very-long-host-label · very-long-address.internal:57185".into());
        let style = badge.style();
        assert_eq!(style.min_size.width, Some(px(0.).into()));
        assert_eq!(style.max_size.width, Some(px(360.).into()));
    }
}
