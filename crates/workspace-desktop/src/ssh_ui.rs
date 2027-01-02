mod remembered_user;

use std::cell::Cell;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::{Context, Div, Entity, FocusHandle, FontWeight, Task, Window, div, prelude::*, px, rgb};
use workspace_core::{
    ssh::{self, Endpoint, HostKey},
    ssh_effective::{self, Authentication, TerminalPolicy},
    terminal::Terminal,
    tunnel::ProxyJumpChain,
};

use super::{
    Desktop, Tab,
    components::{
        ShellIcon, button, callout_box, ellipsis_text, field_error, focus_ring, heading,
        key_value_row, text_tooltip,
    },
    home::{ConnectionOptions, Host, Input, keepalive_label, saved_hosts, ssh_trust_directory},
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

enum Checked<T = Terminal> {
    Stopped(route::Verdict),
    RouteChanged(ConnectionOptions),
    Started(T),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RememberAction {
    Save,
    Remove,
    Noop,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct InitialLogin {
    username: String,
    remember_username: bool,
    auto_connect: bool,
}

fn remember_action_on_success(
    saved_host: bool,
    auth_mode: AuthMode,
    remember_opt_in: bool,
) -> RememberAction {
    if !saved_host || auth_mode != AuthMode::Agent {
        return RememberAction::Noop;
    }
    if remember_opt_in {
        RememberAction::Save
    } else {
        RememberAction::Remove
    }
}

fn plan_initial_login(
    allow_auto_connect: bool,
    saved_host: bool,
    remembered: Option<String>,
    has_route_error: bool,
) -> InitialLogin {
    let valid_remembered = saved_host
        .then_some(remembered)
        .flatten()
        .map(|user| user.trim().to_owned())
        .filter(|user| ssh::validate_user(user).is_ok());

    match valid_remembered {
        Some(username) => InitialLogin {
            username,
            remember_username: true,
            auto_connect: allow_auto_connect && !has_route_error,
        },
        None => InitialLogin {
            username: String::new(),
            remember_username: false,
            auto_connect: false,
        },
    }
}

fn can_trust_phase(phase: &Phase) -> bool {
    matches!(phase, Phase::Review { .. })
}

fn verify_and_connect<T>(
    shown: &ConnectionOptions,
    plan_fn: impl FnOnce() -> Result<route::Plan, String>,
    verify_fn: impl FnOnce(Option<ProxyJumpChain>) -> Result<route::Verdict, String>,
    connect_fn: impl FnOnce(Option<std::path::PathBuf>, Option<ProxyJumpChain>) -> Result<T, String>,
) -> Result<Checked<T>, String> {
    let plan = plan_fn()?;
    // Only ever connect on the route the user was shown.
    if plan.options != *shown {
        return Ok(Checked::RouteChanged(plan.options));
    }
    match verify_fn(plan.chain)? {
        route::Verdict::Trusted(chain) => connect_fn(plan.identity, chain).map(Checked::Started),
        stopped => Ok(Checked::Stopped(stopped)),
    }
}

fn trust_then_verify_and_connect<T>(
    accept_fn: impl FnOnce() -> Result<(), String>,
    shown: &ConnectionOptions,
    plan_fn: impl FnOnce() -> Result<route::Plan, String>,
    verify_fn: impl FnOnce(Option<ProxyJumpChain>) -> Result<route::Verdict, String>,
    connect_fn: impl FnOnce(Option<std::path::PathBuf>, Option<ProxyJumpChain>) -> Result<T, String>,
) -> Result<Checked<T>, String> {
    accept_fn()?;
    verify_and_connect(shown, plan_fn, verify_fn, connect_fn)
}

// A new review can belong to a different hop even within the same setup.
// Never reuse the previous controls or their GPUI press state across transitions.
struct SetupGuard {
    generation: u64,
    cancelled: Option<Arc<AtomicBool>>,
}

impl SetupGuard {
    fn next_generation() -> u64 {
        // Only the GPUI thread creates and dispatches setup controls.
        thread_local! { static LAST: Cell<u64> = const { Cell::new(0) }; }
        let next = LAST
            .get()
            .checked_add(1)
            .expect("SSH setup generation exhausted");
        LAST.set(next);
        next
    }

    fn new() -> Self {
        Self {
            generation: Self::next_generation(),
            cancelled: None,
        }
    }

    fn accepts(&self, generation: u64) -> bool {
        self.generation == generation
    }

    fn begin(&mut self) -> Arc<AtomicBool> {
        debug_assert!(self.cancelled.is_none());
        self.generation = Self::next_generation();
        let request = Arc::new(AtomicBool::new(false));
        self.cancelled = Some(request.clone());
        request
    }

    fn finish(&mut self, request: &Arc<AtomicBool>) -> bool {
        if !self
            .cancelled
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, request))
        {
            return false;
        }
        self.cancelled = None;
        self.generation = Self::next_generation();
        true
    }
}

impl Drop for SetupGuard {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.cancelled {
            cancelled.store(true, Ordering::Release);
        }
    }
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
    effective_open: bool,
    remember_username: bool,
    session_only: bool,
    restored_slot: Option<u32>,
    cancel_focus: FocusHandle,
    phase: Phase,
    message: Option<(String, bool)>,
    guard: SetupGuard,
    task: Option<Task<()>>,
}

impl Desktop {
    pub(super) fn visible_setup_generation(&self) -> Option<u64> {
        self.ssh
            .as_ref()
            .filter(|_| self.tab == Tab::Terminal && self.ssh_shown)
            .map(|setup| setup.guard.generation)
    }

    fn current_setup(&mut self, generation: u64) -> Option<&mut Connection> {
        if self.tab != Tab::Terminal || !self.ssh_shown || self.palette_open || self.restored_open {
            return None;
        }
        self.ssh
            .as_mut()
            .filter(|setup| setup.guard.accepts(generation))
    }
}

#[cfg(test)]
mod setup_guard_tests {
    use super::*;

    #[test]
    fn cancelled_setup_cannot_cancel_or_complete_its_replacement() {
        let mut first = SetupGuard::new();
        let form = first.generation;
        let late = first.begin();
        let cancel = first.generation;
        drop(first);
        assert!(late.load(Ordering::Acquire));

        let mut replacement = SetupGuard::new();
        assert!(!replacement.accepts(form));
        let active = replacement.begin();
        let displayed = replacement.generation;
        assert!(!replacement.accepts(cancel));
        assert!(!replacement.finish(&late));
        assert!(replacement.accepts(displayed));
        assert!(!active.load(Ordering::Acquire));
        assert!(replacement.finish(&active));
        assert!(!replacement.finish(&active));
        drop(replacement);
        assert!(!active.load(Ordering::Acquire));
    }

    #[test]
    fn approval_expires_before_saving_and_cannot_approve_the_next_hop() {
        let mut setup = SetupGuard::new();
        let check = setup.begin();
        assert!(setup.finish(&check));
        let approve = setup.generation;
        assert!(setup.accepts(approve));
        let save = setup.begin();
        assert!(!setup.accepts(approve));
        let cancel_save = setup.generation;
        assert!(!setup.finish(&check));
        assert!(setup.finish(&save));
        assert!(!setup.accepts(approve));
        assert!(!setup.accepts(cancel_save));
        let next_review = setup.generation;
        assert!(!setup.finish(&save));
        assert!(setup.accepts(next_review));
        assert!(!SetupGuard::new().accepts(next_review));
    }
}

pub(super) fn preferred_ssh_user(host: &Host) -> Option<String> {
    if host.revision == 0 {
        return None;
    }
    let endpoint = Endpoint::new(&host.profile.address, host.profile.port).ok()?;
    remembered_user::lookup(&host.id, &endpoint)
}

impl Desktop {
    /// False when no new setup was created, so callers must not prefill the pending one.
    /// Keeps the setup form manual for retry, Quick Connect, and restored sessions.
    pub(super) fn open_ssh(
        &mut self,
        host: &Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_ssh_inner(host, false, window, cx)
    }

    /// Opens SSH for an explicitly selected saved host. If the host has an opted-in
    /// remembered SSH agent username for this host ID + endpoint, starts connecting
    /// immediately in one action.
    #[allow(dead_code)]
    pub(super) fn open_saved_ssh(
        &mut self,
        host: &Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_ssh_inner(host, true, window, cx)
    }

    fn open_ssh_inner(
        &mut self,
        host: &Host,
        allow_auto_connect: bool,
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
        let saved_host = host.revision != 0;
        let remembered = saved_host
            .then(|| remembered_user::lookup(&host.id, &endpoint))
            .flatten();
        let initial = plan_initial_login(
            allow_auto_connect,
            saved_host,
            remembered,
            route_error.is_some(),
        );
        let initial_username = initial.username;
        let username = cx.new(|cx| {
            Input::new("Username", initial_username, 128, cx).with_placeholder_vi("Tên đăng nhập")
        });
        let password = cx.new(|cx| {
            Input::new_secret("Password (one-shot)", String::new(), 64 * 1024, cx)
                .with_placeholder_vi("Mật khẩu (dùng một lần)")
        });
        window.focus(&username.read(cx).focus);
        self.ssh = Some(Connection {
            label: profile.name.clone(),
            retry_host,
            // Quick Connect has no verified inventory environment. Keep AI
            // draft insertion off instead of assuming a development target.
            environment: saved_host.then_some(profile.environment),
            address,
            endpoint,
            username,
            password,
            auth_mode: AuthMode::Agent,
            effective_open: false,
            remember_username: initial.remember_username,
            session_only: false,
            restored_slot: None,
            cancel_focus: cx.focus_handle().tab_stop(true),
            phase: Phase::Ready,
            message: route_error,
            guard: SetupGuard::new(),
            task: None,
        });
        self.ssh_shown = true;
        self.invalidate_terminal_input();
        self.preedit = None;
        cx.notify();
        if initial.auto_connect {
            self.check_ssh(window, cx);
        }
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

    fn validate_pending_credentials(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(String, Option<Vec<u8>>)> {
        let setup = self.ssh.as_mut()?;
        let user = setup.username.read(cx).value.clone();
        let secret = (setup.auth_mode == AuthMode::Password)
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
            return None;
        }
        setup.message = None;
        if let Err(error) = ssh::validate_user(&user) {
            setup.message = Some((error.into(), true));
            cx.notify();
            return None;
        }
        // Retry and background sessions must validate the host carried by this
        // form, not the current Home selection (which may be empty or changed).
        if let Err(error) = setup.retry_host.context_with_username(&user) {
            setup.message = Some((error.into(), true));
            cx.notify();
            return None;
        }
        Some((user, secret))
    }

    fn apply_checked_result(
        &mut self,
        request: Arc<AtomicBool>,
        auth_mode: AuthMode,
        remember_opt_in: bool,
        result: Result<Checked, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(setup) = &mut self.ssh else {
            return;
        };
        if !setup.guard.finish(&request) {
            return;
        }
        match result {
            Ok(Checked::Started(terminal)) => {
                let label = setup.label.clone();
                let environment = setup.environment;
                let endpoint = setup.endpoint.clone();
                let address = endpoint.address().to_owned();
                let port = endpoint.port();
                let username = setup.username.read(cx).value.trim().to_owned();
                let retry_host = setup.retry_host.clone();
                let restored_slot = setup.restored_slot;
                let can_update_login = retry_host.revision != 0 && !setup.session_only;
                setup.password.update(cx, |input, _| input.value.clear());
                self.remember_ssh_session(label.clone(), address, port, username.clone(), cx);
                match remember_action_on_success(can_update_login, auth_mode, remember_opt_in) {
                    RememberAction::Save => {
                        if remembered_user::save_for_host(&retry_host.id, &endpoint, &username)
                            .is_err()
                        {
                            self.show_toast(
                                self.localized(
                                    "Connected, but could not save remembered SSH username.",
                                    "Đã kết nối, nhưng không lưu được tên đăng nhập SSH đã ghi nhớ.",
                                ),
                                cx,
                            );
                        }
                    }
                    RememberAction::Remove => {
                        if remembered_user::remove_for_host(&retry_host.id).is_err() {
                            self.show_toast(
                                theme::t(
                                    "Could not turn off quick sign-in for this host.",
                                    "Không thể tắt đăng nhập nhanh cho máy chủ này.",
                                ),
                                cx,
                            );
                        }
                    }
                    RememberAction::Noop => {}
                }
                // Take the screen only if the user is still on this setup.
                let show = self.ssh_shown && !self.palette_open;
                self.ssh = None;
                self.ssh_shown = false;
                let mut session = Session::new(terminal, Some(label.clone()));
                session.retry_host = Some(retry_host);
                session.restored_slot = restored_slot;
                session.ssh_user = Some(username);
                session.password_input = Some(auth_mode == AuthMode::Password);
                session.environment = environment;
                self.attach_terminal(session, show, window, cx);
                if !show {
                    let prefix =
                        self.localized("Connected in a background tab", "Đã kết nối ở tab nền");
                    self.show_toast(format!("{prefix}: {label}"), cx);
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
                if self.tab == Tab::Terminal && self.ssh_shown {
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
                if self.tab == Tab::Terminal && self.ssh_shown {
                    window.focus(&setup.cancel_focus);
                }
            }
            // Trusted verdicts connect in the worker and never reach here.
            Ok(Checked::Stopped(route::Verdict::Trusted(_))) => setup.phase = Phase::Ready,
            Ok(Checked::RouteChanged(options)) => {
                setup.retry_host.options = options;
                setup.password.update(cx, |input, _| input.clear());
                setup.effective_open = true;
                setup.phase = Phase::Ready;
                setup.message = Some((
                    theme::t(
                        "The saved connection options changed. Review them, then connect again.",
                        "Tùy chọn kết nối đã thay đổi. Hãy xem lại rồi kết nối lại.",
                    )
                    .into(),
                    true,
                ));
            }
            Err(error) => {
                setup.password.update(cx, |input, _| input.clear());
                setup.phase = Phase::Ready;
                setup.message = Some((error, true));
            }
        }
        cx.notify();
    }

    fn check_ssh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .ssh
            .as_ref()
            .is_some_and(|setup| matches!(setup.phase, Phase::Ready | Phase::Changed { .. }))
        {
            return;
        }
        let Some((user, mut secret)) = self.validate_pending_credentials(cx) else {
            return;
        };
        let Some(setup) = self.ssh.as_mut() else {
            return;
        };
        let auth_mode = setup.auth_mode;
        let remember_opt_in = setup.remember_username;
        let cancelled = setup.guard.begin();
        let request = cancelled.clone();
        setup.phase = Phase::Checking;
        let endpoint = setup.endpoint.clone();
        let id = setup.retry_host.id.clone();
        let saved = setup.retry_host.revision != 0;
        let shown = setup.retry_host.options.clone();
        let layout_profile = setup.restored_slot.map(|_| setup.retry_host.clone());
        let scrollback_limit = self.settings.terminal_scrollback();
        let task = cx.background_executor().spawn(async move {
            let result = (|| {
                let fail = |error| route::explain(error).to_owned();
                let store = ssh_trust_directory().map_err(fail)?;
                verify_and_connect(
                    &shown,
                    || {
                        route::plan(
                            super::session_layout::guarded_inventory(
                                layout_profile.as_ref(),
                                saved_hosts(),
                            ),
                            Some(&id),
                            saved,
                            &endpoint,
                            &user,
                        )
                        .map_err(fail)
                    },
                    |chain| {
                        route::verify(&endpoint, &user, chain, route::probe(&store, &cancelled))
                            .map_err(|(name, error)| format!("{name}: {}", route::explain(error)))
                    },
                    |identity, chain| {
                        if let Some(profile) = layout_profile.as_ref() {
                            super::session_layout::guarded_inventory(Some(profile), saved_hosts())
                                .map_err(fail)?;
                        }
                        ssh::connect_with_policy(
                            &store,
                            &endpoint,
                            &user,
                            secret.as_deref(),
                            ssh::SessionOptions {
                                identity_file: identity.as_deref(),
                                jumps: chain.as_ref(),
                                keepalive: shown.keepalive,
                                scrollback_limit,
                            },
                            cancelled.clone(),
                        )
                        .map_err(fail)
                    },
                )
            })();
            if let Some(secret) = secret.as_mut() {
                secret.fill(0);
            }
            result
        });
        setup.task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.apply_checked_result(request, auth_mode, remember_opt_in, result, window, cx);
            });
        }));
        cx.notify();
    }

    fn trust_and_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, prefix)) = self.ssh.as_ref().and_then(|setup| {
            if !can_trust_phase(&setup.phase) {
                return None;
            }
            match &setup.phase {
                Phase::Review { key, prefix, .. } => Some((key.clone(), prefix.clone())),
                _ => None,
            }
        }) else {
            return;
        };
        let Some((user, mut secret)) = self.validate_pending_credentials(cx) else {
            return;
        };
        let Some(setup) = self.ssh.as_mut() else {
            return;
        };
        let auth_mode = setup.auth_mode;
        let remember_opt_in = setup.remember_username;
        setup.phase = Phase::Saving;
        // A late save/connect result must not touch a setup opened after this one.
        let cancelled = setup.guard.begin();
        let request = cancelled.clone();
        let endpoint = setup.endpoint.clone();
        let id = setup.retry_host.id.clone();
        let saved = setup.retry_host.revision != 0;
        let shown = setup.retry_host.options.clone();
        let layout_profile = setup.restored_slot.map(|_| setup.retry_host.clone());
        let scrollback_limit = self.settings.terminal_scrollback();
        let task = cx.background_executor().spawn(async move {
            let result = (|| {
                let fail = |error| route::explain(error).to_owned();
                let store = ssh_trust_directory().map_err(fail)?;
                trust_then_verify_and_connect(
                    || {
                        if let Some(profile) = layout_profile.as_ref() {
                            super::session_layout::guarded_inventory(Some(profile), saved_hosts())
                                .map_err(fail)?;
                        }
                        if let Some(prefix) = prefix.as_ref() {
                            ssh::accept_via_proxy(&store, &key, prefix, cancelled.clone())
                                .map_err(fail)
                        } else {
                            ssh::accept(&store, &key).map_err(fail)
                        }
                    },
                    &shown,
                    || {
                        route::plan(
                            super::session_layout::guarded_inventory(
                                layout_profile.as_ref(),
                                saved_hosts(),
                            ),
                            Some(&id),
                            saved,
                            &endpoint,
                            &user,
                        )
                        .map_err(fail)
                    },
                    |chain| {
                        route::verify(&endpoint, &user, chain, route::probe(&store, &cancelled))
                            .map_err(|(name, error)| format!("{name}: {}", route::explain(error)))
                    },
                    |identity, chain| {
                        if let Some(profile) = layout_profile.as_ref() {
                            super::session_layout::guarded_inventory(Some(profile), saved_hosts())
                                .map_err(fail)?;
                        }
                        ssh::connect_with_policy(
                            &store,
                            &endpoint,
                            &user,
                            secret.as_deref(),
                            ssh::SessionOptions {
                                identity_file: identity.as_deref(),
                                jumps: chain.as_ref(),
                                keepalive: shown.keepalive,
                                scrollback_limit,
                            },
                            cancelled.clone(),
                        )
                        .map_err(fail)
                    },
                )
            })();
            if let Some(secret) = secret.as_mut() {
                secret.fill(0);
            }
            result
        });
        setup.task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.apply_checked_result(request, auth_mode, remember_opt_in, result, window, cx);
            });
        }));
        cx.notify();
    }
}

impl Connection {
    // A duplicate can be for a different account than the saved quick login.
    // Keep the route tied to the saved host, but never update that preference.
    pub(super) fn prefill_duplicate(&mut self, user: String, cx: &mut Context<Desktop>) {
        self.session_only = true;
        self.remember_username = false;
        self.username.update(cx, |input, cx| {
            input.prefill(user);
            cx.notify();
        });
    }

    pub(super) fn prefill_layout_restore(
        &mut self,
        slot: u32,
        user: String,
        cx: &mut Context<Desktop>,
    ) {
        self.restored_slot = Some(slot);
        self.prefill_duplicate(user, cx);
    }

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

    /// A metadata-only view of the actual generated destination directives.
    /// Does not resolve aliases, inspect keys, load external config or start a
    /// connection. A fresh route and strict host-key check are still required.
    fn effective_options(&self) -> Div {
        let options = &self.retry_host.options;
        let policy = TerminalPolicy::new(
            options.identity_path.is_some(),
            self.auth_mode == AuthMode::Password,
            options.keepalive,
        );
        let auth = match policy.authentication {
            Authentication::Agent => theme::t("Local agent", "Tác nhân cục bộ"),
            Authentication::AgentThenPassword => theme::t(
                "Local agent, then one password prompt",
                "Tác nhân cục bộ, rồi một lần nhập mật khẩu",
            ),
            Authentication::SelectedKey => theme::t(
                "Selected identity only (agent may sign for that key)",
                "Chỉ khóa đã chọn (tác nhân có thể ký cho khóa đó)",
            ),
            Authentication::SelectedKeyPassphrase => theme::t(
                "Selected identity only; one key passphrase",
                "Chỉ khóa đã chọn; một lần nhập passphrase",
            ),
        };
        let source = if self.retry_host.revision != 0 {
            theme::t("Saved profile metadata", "Thông tin hồ sơ đã lưu")
        } else {
            theme::t("Current connection metadata", "Thông tin kết nối hiện tại")
        };
        let config = if options.proxy_jump.is_some() {
            theme::t(
                "Private app-generated jump config (not created yet)",
                "Cấu hình chặng riêng do ứng dụng tạo (chưa tạo)",
            )
        } else {
            "/dev/null"
        };
        let mut preview = div()
            .w_full()
            .min_w_0()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::bg()))
            .flex()
            .flex_col()
            .gap_1()
            .child(key_value_row(theme::t("Source", "Nguồn"), source, false))
            .child(key_value_row("-F", config, true))
            .child(key_value_row(theme::t("Authentication", "Xác thực"), auth, false))
            .child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(theme::t(
                "The route above and these destination flags come from the app, not a live OpenSSH resolution. User/system SSH config, Include, Match, ProxyCommand and imported agent forwarding are not executed or applied. Original import source paths are not retained.",
                "Tuyến bên trên và các tùy chọn đích này do ứng dụng tạo, không phải cấu hình OpenSSH đã phân giải. Không chạy hay áp dụng cấu hình SSH cá nhân/hệ thống, Include, Match, ProxyCommand và chuyển tiếp tác nhân đã nhập. Không lưu đường dẫn nguồn nhập ban đầu.",
            )));
        if let Some(path) = &options.identity_path {
            preview = preview.child(match ssh_effective::identity_path_for_preview(path) {
                Ok(path) => key_value_row("-i (saved path)", path.to_owned(), true),
                Err(error) => field_error(error),
            }).child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(theme::t(
                "Key path and file permissions must pass validation before connecting. Preview never reads private keys.",
                "Đường dẫn và quyền tệp khóa phải được xác thực trước khi kết nối. Xem trước không đọc khóa bí mật.",
            )));
        }
        preview
            .when(options.proxy_jump.is_some(), |view| {
                view.child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(theme::t(
                    "Jump hops use local agent authentication and separate strict pins; destination-only options do not configure hop identities or keepalive.",
                    "Các chặng dùng tác nhân cục bộ và khóa máy chủ riêng biệt; tùy chọn đích không cấu hình khóa hoặc keepalive cho các chặng.",
                )))
            })
            .children(policy.directives().into_iter().map(|option| {
                let (label, value) = option.split_once('=').expect("literal OpenSSH directive");
                key_value_row(label, value, true)
            }))
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let generation = self.guard.generation;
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
                        ).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(setup) = this.current_setup(generation) {
                                setup.auth_mode = AuthMode::Agent;
                                setup.password.update(cx, |input, _| input.clear());
                                cx.notify();
                            }
                        })))
                        .child(button(
                            "ssh-auth-password",
                            if options.identity_path.is_some() {
                                theme::t("One-shot key passphrase", "Passphrase khóa một lần")
                            } else {
                                theme::t("One-shot password", "Mật khẩu một lần")
                            },
                            self.auth_mode == AuthMode::Password,
                        ).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(setup) = this.current_setup(generation) {
                                setup.auth_mode = AuthMode::Password;
                                cx.notify();
                            }
                        }))),
                )
                .when(self.auth_mode == AuthMode::Password, |view| {
                    view.child(self.password.clone()).child(
                        div().text_color(rgb(theme::muted())).child(theme::t(
                            "Password or key passphrase is used once and is never saved.",
                            "Mật khẩu hoặc passphrase khóa chỉ dùng một lần và không được lưu.",
                        )),
                    )
                })
                .when(self.auth_mode == AuthMode::Agent, |view| {
                    view.child(div().text_color(rgb(theme::muted())).child(theme::t(
                        "Authentication uses the selected key, if set, or identities available in your SSH agent.",
                        "Xác thực dùng khóa đã chọn, nếu có, hoặc các khóa có sẵn trong tác nhân SSH.",
                    )))
                    .when(self.retry_host.revision != 0 && !self.session_only, |view| {
                        let checked = self.remember_username;
                        let ring = focus_ring();
                        view.child(
                            div()
                                .id("ssh-remember-username")
                                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                                    if matches!(event.keystroke.key.as_str(), "space" | "enter") && !event.keystroke.modifiers.modified() {
                                        cx.stop_propagation();
                                        window.prevent_default();
                                        if let Some(setup) = this.current_setup(generation) {
                                            setup.remember_username = !setup.remember_username;
                                            cx.notify();
                                        }
                                    }
                                }))
                                .tab_index(0)
                                .cursor_pointer()
                                .flex()
                                .items_start()
                                .gap_3()
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(rgb(if checked {
                                    theme::accent()
                                } else {
                                    theme::border()
                                }))
                                .bg(rgb(theme::bg()))
                                .focus(move |style| style.shadow(ring.clone()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(setup) = this.current_setup(generation) {
                                        setup.remember_username = !setup.remember_username;
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .mt(px(2.))
                                        .size(px(16.))
                                        .flex_shrink_0()
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(rgb(if checked {
                                            theme::accent()
                                        } else {
                                            theme::muted()
                                        }))
                                        .bg(rgb(if checked {
                                            theme::accent()
                                        } else {
                                            theme::surface()
                                        }))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(11.))
                                        .text_color(rgb(theme::button_selected_fg()))
                                        .child(if checked { "✓" } else { "" }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(theme::text()))
                                                .child(theme::t(
                                                    "Use this username for quick sign-in",
                                                    "Dùng tên đăng nhập này để kết nối nhanh",
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(theme::muted()))
                                                .child(theme::t(
                                                    "Applies after a successful connection. To change accounts, choose Sign-in options from the host menu.",
                                                    "Áp dụng sau khi kết nối thành công. Để đổi tài khoản, chọn Tùy chọn đăng nhập trong menu máy chủ.",
                                                )),
                                        ),
                                ),
                        )
                    })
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
                    "Saving the verified host key and rechecking route…",
                    "Đang lưu khóa máy chủ đã xác minh và kiểm tra lại tuyến…",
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.current_setup(generation).is_none() {
                            return;
                        }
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.current_setup(generation).is_some() {
                        this.check_ssh(window, cx);
                    }
                })),
            ),
            Phase::Review { .. } => controls.child(
                button(
                    "trust-ssh-key",
                    theme::t("✓ Trust & Connect", "✓ Tin cậy & Kết nối"),
                    false,
                )
                .bg(rgb(theme::success_bg()))
                .border_color(rgb(theme::status_success()))
                .text_color(rgb(theme::status_success()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.current_setup(generation).is_some() {
                        this.trust_and_connect(window, cx);
                    }
                })),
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
                    .child(
                        heading(if matches!(self.phase, Phase::Ready) {
                            theme::t("SSH connection", "Kết nối SSH")
                        } else {
                            theme::t("Trust review", "Kiểm tra tin cậy")
                        })
                        .flex_shrink_0(),
                    )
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
            .child(key_value_row(
                theme::t("SSH keepalive", "SSH keepalive"),
                keepalive_label(options.keepalive),
                false,
            ))
            .children(notes.into_iter().map(|note| {
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(note)
            }))
            .when(matches!(self.phase, Phase::Ready), |view| {
                view.child(div().w_full().min_w_0().flex().flex_col().gap_2()
                    .child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(theme::t(
                        "Keyboard-interactive authentication, OTP and multi-prompt MFA are not supported. If required, cancel and use an approved client or an administrator-supported key/agent method. No automatic credential retries.",
                        "Chưa hỗ trợ xác thực keyboard-interactive, OTP và MFA nhiều lượt. Nếu cần, hãy hủy và dùng ứng dụng SSH được phê duyệt hoặc phương thức khóa/tác nhân do quản trị viên hỗ trợ. Không tự thử lại thông tin xác thực.",
                    )))
                    .child(button(
                        "ssh-effective-options",
                        if self.effective_open {
                            theme::t("Hide effective SSH options", "Ẩn tùy chọn SSH hiệu lực")
                        } else {
                            theme::t("Review effective SSH options", "Xem tùy chọn SSH hiệu lực")
                        },
                        false,
                    ).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(setup) = this.current_setup(generation) {
                            setup.effective_open = !setup.effective_open;
                            cx.notify();
                        }
                    })))
                    .when(self.effective_open, |view| view.child(self.effective_options())))
            })
            .child(content)
            .children(self.message.clone().map(|(message, error)| {
                if error {
                    field_error(message)
                } else {
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(message)
                }
            }))
            .child(controls);
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(setup_scroll_shell(card.id(("ssh-form", generation))))
    }
}

fn setup_scroll_shell(card: impl IntoElement) -> gpui::Stateful<Div> {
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

    #[test]
    fn one_action_login_only_runs_for_explicit_saved_host_with_remembered_user() {
        assert_eq!(
            plan_initial_login(true, true, Some("deploy".into()), false),
            InitialLogin {
                username: "deploy".into(),
                remember_username: true,
                auto_connect: true,
            }
        );

        // open_ssh (retry, quick connect, restore) must stay manual even when a
        // saved host has a remembered username.
        assert_eq!(
            plan_initial_login(false, true, Some("deploy".into()), false),
            InitialLogin {
                username: "deploy".into(),
                remember_username: true,
                auto_connect: false,
            }
        );

        // Unsaved hosts (Quick Connect / restored) never prefill or auto-connect.
        assert_eq!(
            plan_initial_login(true, false, Some("deploy".into()), false),
            InitialLogin {
                username: String::new(),
                remember_username: false,
                auto_connect: false,
            }
        );

        // Route error or invalid remembered username disables auto-connect.
        assert_eq!(
            plan_initial_login(true, true, Some("deploy".into()), true),
            InitialLogin {
                username: "deploy".into(),
                remember_username: true,
                auto_connect: false,
            }
        );
        assert_eq!(
            plan_initial_login(true, true, Some("bad;user".into()), false),
            InitialLogin {
                username: String::new(),
                remember_username: false,
                auto_connect: false,
            }
        );
    }

    #[test]
    fn remember_action_only_persists_opted_in_agent_logins_for_saved_hosts() {
        assert_eq!(
            remember_action_on_success(true, AuthMode::Agent, true),
            RememberAction::Save
        );
        assert_eq!(
            remember_action_on_success(true, AuthMode::Agent, false),
            RememberAction::Remove
        );
        assert_eq!(
            remember_action_on_success(true, AuthMode::Password, true),
            RememberAction::Noop
        );
        assert_eq!(
            remember_action_on_success(false, AuthMode::Agent, true),
            RememberAction::Noop
        );
    }

    #[test]
    fn trust_action_is_only_allowed_in_review_phase_and_never_on_changed_key() {
        assert!(!can_trust_phase(&Phase::Ready));
        assert!(!can_trust_phase(&Phase::Checking));
        assert!(!can_trust_phase(&Phase::Saving));
        assert!(!can_trust_phase(&Phase::Changed {
            name: "ops@10.0.0.1:22".into(),
            hop: None,
            expected: "SHA256:aaa".into(),
            observed: "SHA256:bbb".into(),
        }));
    }

    #[test]
    fn restored_route_change_requires_another_connect_and_fresh_hop_checks() {
        use crate::home::{Environment, Profile, Protocol};

        let endpoint = Endpoint::new("target.example.test", 22).unwrap();
        let mut host = Host {
            id: "saved".into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: "Target".into(),
                address: endpoint.address().into(),
                port: endpoint.port(),
                protocol: Protocol::Ssh,
                environment: Environment::Development,
                tags: String::new(),
            },
            options: ConnectionOptions {
                proxy_jump: Some("old".into()),
                identity_path: None,
                keepalive: Default::default(),
            },
        };
        let shown =
            route::options_for(std::slice::from_ref(&host), None, false, &endpoint).unwrap();
        host.options.proxy_jump = Some("edge,ops@inner:2222".into());
        let plan = || {
            route::plan(
                Ok(vec![host.clone()]),
                Some("restored-target.example.test-22"),
                false,
                &endpoint,
                "deploy",
            )
            .map_err(str::to_owned)
        };
        let changed = verify_and_connect::<()>(
            &shown,
            plan,
            |_| panic!("probed an unseen route"),
            |_, _| panic!("connected on route change"),
        )
        .unwrap();
        let Checked::RouteChanged(reviewed) = changed else {
            panic!("expected route review")
        };
        assert_eq!(reviewed, host.options);

        // A second explicit Connect must check the replacement route from hop zero.
        let mut seen = Vec::new();
        let retry = verify_and_connect::<()>(
            &reviewed,
            plan,
            |chain| {
                route::verify(&endpoint, "deploy", chain, |target, prefix| {
                    seen.push(target.address().to_owned());
                    if target.address() == "edge" {
                        assert!(prefix.is_none());
                        return Ok(ssh::HostTrust::Trusted);
                    }
                    assert_eq!(prefix.unwrap().argument().unwrap(), "deploy@edge:22");
                    Ok(ssh::HostTrust::Changed {
                        expected: "old".into(),
                        observed: "new".into(),
                    })
                })
                .map_err(|(_, error)| error.to_owned())
            },
            |_, _| panic!("authenticated after a changed jump key"),
        )
        .unwrap();
        assert_eq!(seen, ["edge", "inner"]);
        assert!(
            matches!(retry, Checked::Stopped(route::Verdict::Changed { name, hop: Some(1), expected, observed })
            if name == "ops@inner:2222" && expected == "old" && observed == "new")
        );
    }

    #[test]
    fn changed_keepalive_requires_review_before_any_trust_or_auth() {
        let shown = ConnectionOptions::default();
        let changed = ConnectionOptions {
            keepalive: workspace_core::ssh_keepalive::Keepalive::Off,
            ..shown.clone()
        };
        let outcome = verify_and_connect::<()>(
            &shown,
            || {
                Ok(route::Plan {
                    options: changed.clone(),
                    identity: None,
                    chain: None,
                })
            },
            |_| panic!("must not probe until the changed policy is shown"),
            |_, _| panic!("must not authenticate with a changed policy"),
        )
        .unwrap();
        assert!(matches!(outcome, Checked::RouteChanged(options) if options == changed));
    }

    #[test]
    fn cancellation_after_trusted_hop_stops_destination_probe_before_auth() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("trust");
        let endpoint = Endpoint::new("127.0.0.1", 2222).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut probe = route::probe(&store, &cancelled);
        let shown = ConnectionOptions {
            proxy_jump: Some("127.0.0.1:2223".into()),
            identity_path: None,
            keepalive: Default::default(),
        };
        let result = verify_and_connect::<()>(
            &shown,
            || {
                Ok(route::Plan {
                    options: shown.clone(),
                    chain: Some(
                        ProxyJumpChain::parse(shown.proxy_jump.as_deref().unwrap(), "ops").unwrap(),
                    ),
                    identity: None,
                })
            },
            |chain| {
                route::verify(&endpoint, "ops", chain, |target, prefix| {
                    if target.port() == 2223 {
                        cancelled.store(true, Ordering::Release);
                        return Ok(ssh::HostTrust::Trusted);
                    }
                    assert!(prefix.is_some() && cancelled.load(Ordering::Acquire));
                    probe(target, prefix)
                })
                .map_err(|(name, error)| format!("{name}: {error}"))
            },
            |_, _| panic!("authenticated after cancellation"),
        );
        assert_eq!(
            result.err().as_deref(),
            Some("ops@127.0.0.1:2222: SSH connection cancelled.")
        );
        assert!(!endpoint.known_hosts_file(&store).exists());
    }

    #[test]
    #[ignore = "requires MRW_RUST_TEST_SSH_PORT from the disposable loopback sshd"]
    fn loopback_first_trust_requires_review_and_reprobes_before_connect() {
        let port = std::env::var("MRW_RUST_TEST_SSH_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let endpoint = Endpoint::new("127.0.0.1", port).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("trust");
        let cancelled = Arc::new(AtomicBool::new(false));
        let shown = ConnectionOptions::default();
        let plan = || route::plan(Ok(vec![]), None, false, &endpoint, "ops").map_err(str::to_owned);
        let verify = |chain| {
            route::verify(&endpoint, "ops", chain, route::probe(&store, &cancelled))
                .map_err(|(_, error)| error.to_owned())
        };
        let first = verify_and_connect::<()>(&shown, plan, verify, |_, _| {
            panic!("unknown key reached authentication")
        })
        .unwrap();
        let Checked::Stopped(route::Verdict::Review {
            key,
            prefix: None,
            name,
            hop: None,
        }) = first
        else {
            panic!("expected first trust review")
        };
        assert_eq!(name, format!("ops@127.0.0.1:{port}"));
        assert!(key.fingerprint().starts_with("SHA256:"));
        assert!(!endpoint.known_hosts_file(&store).exists());
        let result = trust_then_verify_and_connect(
            || ssh::accept(&store, &key).map_err(str::to_owned),
            &shown,
            plan,
            verify,
            |identity, chain| {
                assert!(identity.is_none() && chain.is_none());
                Ok(())
            },
        )
        .unwrap();
        assert!(matches!(result, Checked::Started(())));
        assert!(endpoint.known_hosts_file(&store).is_file());
    }

    #[test]
    fn trust_and_connect_rechecks_full_route_and_never_connects_on_failure_or_mismatch() {
        let shown = ConnectionOptions::default();

        // 1. Accept failure (e.g. changed key) must abort before plan/verify/connect.
        let mut plan_called = false;
        let mut verify_called = false;
        let mut connect_called = false;
        let err = trust_then_verify_and_connect::<()>(
            || Err("The server host key changed.".into()),
            &shown,
            || {
                plan_called = true;
                unreachable!()
            },
            |_| {
                verify_called = true;
                unreachable!()
            },
            |_, _| {
                connect_called = true;
                unreachable!()
            },
        );
        assert!(err.is_err());
        assert!(!plan_called && !verify_called && !connect_called);

        // 2. Route changed during recheck must stop before verify/connect.
        let changed_route = ConnectionOptions {
            proxy_jump: Some("bastion.example.test".into()),
            ..ConnectionOptions::default()
        };
        let mut verify_called = false;
        let mut connect_called = false;
        let outcome = trust_then_verify_and_connect::<()>(
            || Ok(()),
            &shown,
            || {
                Ok(route::Plan {
                    options: changed_route.clone(),
                    chain: None,
                    identity: None,
                })
            },
            |_| {
                verify_called = true;
                unreachable!()
            },
            |_, _| {
                connect_called = true;
                unreachable!()
            },
        )
        .unwrap();
        assert!(matches!(outcome, Checked::RouteChanged(opts) if opts == changed_route));
        assert!(!verify_called && !connect_called);

        // 3. Full-route recheck returning Changed must block connect.
        let mut connect_called = false;
        let outcome = trust_then_verify_and_connect::<()>(
            || Ok(()),
            &shown,
            || {
                Ok(route::Plan {
                    options: shown.clone(),
                    chain: None,
                    identity: None,
                })
            },
            |_| {
                Ok(route::Verdict::Changed {
                    name: "ops@10.0.0.1:22".into(),
                    hop: None,
                    expected: "SHA256:old".into(),
                    observed: "SHA256:new".into(),
                })
            },
            |_, _| {
                connect_called = true;
                unreachable!()
            },
        )
        .unwrap();
        assert!(matches!(
            outcome,
            Checked::Stopped(route::Verdict::Changed { .. })
        ));
        assert!(!connect_called);

        // 4. Accept + full-route Trusted connects.
        let mut connect_called = false;
        let outcome = trust_then_verify_and_connect::<&'static str>(
            || Ok(()),
            &shown,
            || {
                Ok(route::Plan {
                    options: shown.clone(),
                    chain: None,
                    identity: None,
                })
            },
            |_| Ok(route::Verdict::Trusted(None)),
            |_, _| {
                connect_called = true;
                Ok("connected")
            },
        )
        .unwrap();
        assert!(matches!(outcome, Checked::Started("connected")));
        assert!(connect_called);
    }
}
