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
        let username = cx.new(|cx| Input::new("Username", String::new(), 128, cx));
        let password =
            cx.new(|cx| Input::new_secret("Password (one-shot)", String::new(), 64 * 1024, cx));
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
            setup.message = Some(("Enter a password or choose SSH agent authentication.", true));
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
                        Ok(()) => ("Host key saved. Connect to start SSH.", false),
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
                .child("SSH username")
                .child(self.username.clone())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(button(
                            "ssh-auth-agent",
                            "SSH agent",
                            self.auth_mode == AuthMode::Agent,
                        ).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(setup) = this.ssh.as_mut() {
                                setup.auth_mode = AuthMode::Agent;
                                cx.notify();
                            }
                        })))
                        .child(button(
                            "ssh-auth-password",
                            "One-shot password",
                            self.auth_mode == AuthMode::Password,
                        ).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(setup) = this.ssh.as_mut() {
                                setup.auth_mode = AuthMode::Password;
                                cx.notify();
                            }
                        }))),
                )
                .when(self.auth_mode == AuthMode::Password, |view| {
                    view.child(self.password.clone())
                        .child(div().text_color(rgb(theme::muted())).child("Password is used once and is never saved."))
                })
                .when(self.auth_mode == AuthMode::Agent, |view| {
                    view.child(div().text_color(rgb(theme::muted())).child("Authentication uses identities in your SSH agent."))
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
                .child("Checking the SSH host key…"),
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
                                        .child("Verify SSH host key"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::prod()))
                                        .child("Unknown host — review fingerprint before connecting"),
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
                        .child(key_value_row("Hostname:port", self.address.clone(), true))
                        .child(key_value_row("Algorithm", "SSH host key", false))
                        .child(key_value_row(
                            "SHA256 fingerprint",
                            key.fingerprint().to_owned(),
                            true,
                        )),
                )
                .child(callout_box(
                    ShellIcon::AlertTriangle,
                    theme::prod(),
                    theme::warning_bg(),
                    theme::border(),
                    "Verify out-of-band",
                    "Compare this fingerprint with one received from the server administrator through a trusted channel.",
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
                                        .child("Host key mismatch"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::status_danger()))
                                        .child("Authentication blocked"),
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
                        .child(key_value_row("Hostname:port", self.address.clone(), true))
                        .child(key_value_row("Saved fingerprint", expected.clone(), true))
                        .child(key_value_row("Observed fingerprint", observed.clone(), true)),
                )
                .child(callout_box(
                    ShellIcon::ShieldAlert,
                    theme::status_danger(),
                    theme::danger_bg(),
                    theme::status_danger(),
                    "Host key mismatch",
                    "The presented host key does not match the saved key for this host. Authentication is blocked until verified with the server administrator.",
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
                .child("Saving the verified host key…"),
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
                    button("cancel-ssh-setup", "Cancel", false)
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
                        "Connect"
                    } else {
                        "Check again"
                    },
                    true,
                )
                .on_click(cx.listener(|this, _, window, cx| this.check_ssh(window, cx))),
            ),
            Phase::Review(_, _) => controls.child(
                button("trust-ssh-key", "✓ Trust and save", false)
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
                        .child(heading("Trust review"))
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
