use std::sync::{Arc, atomic::AtomicBool};

use gpui::{Context, Div, Entity, FontWeight, Task, div, prelude::*, px, rgb};
use workspace_core::{
    ai::{AiContext, AiRequest, AiResponse, AiTask, ContextLimits, DiagnosticsAiState},
    diagnostics::{self, FailureCode, Report, Stage, StageStatus},
    tunnel::{
        ForwardTarget, LocalForward, ProxyJumpChain, ProxyJumpHop, SshTunnel, SshTunnelStatus,
    },
};

use super::{
    Desktop, MONO,
    ai_ui::{Job, availability_message},
    components::{
        ShellIcon, button, callout_box, empty_state, focus_ring, page_header, section_card,
        section_tab, status_pill,
    },
    home::{Host, Input},
    rdp_launch, route,
    theme::{self, t},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Section {
    RdpLauncher,
    #[default]
    Tunnels,
    ProxyJump,
    Diagnostics,
    Serial,
}

const TABS: [(Section, &str, &str, ShellIcon); 5] = [
    (
        Section::RdpLauncher,
        "network-rdp",
        "RDP launcher",
        ShellIcon::Pc,
    ),
    (
        Section::Tunnels,
        "network-tunnels",
        "SSH tunnels",
        ShellIcon::Network,
    ),
    (
        Section::ProxyJump,
        "network-proxy",
        "ProxyJump",
        ShellIcon::Layers,
    ),
    (
        Section::Diagnostics,
        "network-diagnostics",
        "Diagnostics",
        ShellIcon::Activity,
    ),
    (
        Section::Serial,
        "network-serial",
        "Serial console",
        ShellIcon::Terminal,
    ),
];

fn tunnel_plan(
    hosts: Result<Vec<Host>, &'static str>,
    id: Option<&str>,
    endpoint: &workspace_core::ssh::Endpoint,
    user: &str,
) -> Result<route::Plan, &'static str> {
    route::plan(hosts, id, id.is_some(), endpoint, user)
}

/// Blocking: resolves the saved route and requires every key already trusted.
fn start_tunnel(
    id: Option<String>,
    host: &str,
    port: u16,
    user: &str,
    forward: &LocalForward,
    cancelled: Arc<AtomicBool>,
) -> Result<SshTunnel, String> {
    let fail = |error| route::explain(error).to_owned();
    let store = super::home::ssh_trust_directory().map_err(fail)?;
    let endpoint = workspace_core::ssh::Endpoint::new(host, port).map_err(fail)?;
    let plan =
        tunnel_plan(super::home::saved_hosts(), id.as_deref(), &endpoint, user).map_err(fail)?;
    let chain = route::trusted(route::verify(
        &endpoint,
        user,
        plan.chain,
        route::probe(&store, &cancelled),
    ))?;
    SshTunnel::start_with_options(
        &store,
        endpoint.address(),
        port,
        user,
        forward,
        plan.identity.as_deref(),
        chain.as_ref(),
        cancelled,
    )
    .map_err(|error| {
        format!(
            "{}{}",
            route::explain(error),
            route::batch_limits(&plan.options)
        )
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RdpAction {
    Copy,
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RdpStatus {
    Copied,
    Failed(rdp_launch::LaunchError),
}

use super::rdp_launch::rdp_target;

#[derive(Default)]
pub(super) struct Screen {
    section: Section,
    #[cfg_attr(not(test), allow(dead_code))]
    show_failure: bool,
    // RDP Launcher
    rdp_host: Option<Entity<Input>>,
    rdp_port: Option<Entity<Input>>,
    rdp_status: Option<RdpStatus>,
    // SSH Tunnels
    tunnel_local_port: Option<Entity<Input>>,
    tunnel_ssh_host: Option<Entity<Input>>,
    tunnel_ssh_port: Option<Entity<Input>>,
    tunnel_ssh_user: Option<Entity<Input>>,
    tunnel_target_host: Option<Entity<Input>>,
    tunnel_target_port: Option<Entity<Input>>,
    tunnels: Vec<LocalForward>,
    tunnel_running: Vec<bool>,
    tunnel_processes: Vec<Option<SshTunnel>>,
    tunnel_starting: Vec<bool>,
    tunnel_cancelled: Vec<Option<Arc<AtomicBool>>>,
    tunnel_tasks: Vec<Option<Task<()>>>,
    tunnel_error: Option<String>,
    /// The saved host this form was prefilled from; picks its route.
    tunnel_host_id: Option<String>,
    // ProxyJump
    jump_host: Option<Entity<Input>>,
    jump_user: Option<Entity<Input>>,
    jump_port: Option<Entity<Input>>,
    jump_hops: Vec<ProxyJumpHop>,
    jump_status: Option<(String, bool)>,
    // Diagnostics
    diag_host: Option<Entity<Input>>,
    diag_port: Option<Entity<Input>>,
    diag_report: Option<Report>,
    diag_error: Option<String>,
    diag_loading: bool,
    diag_ai_state: DiagnosticsAiState,
    diag_job: Option<Job>,
    // Serial ports
    serial_ports: Vec<String>,
    selected_serial_port: Option<String>,
}

impl Screen {
    pub(super) fn prefill_tunnel(&mut self, address: &str, port: u16, cx: &mut Context<Desktop>) {
        if let Some(input) = &self.tunnel_ssh_host {
            input.update(cx, |input, cx| {
                input.prefill(address.to_owned());
                cx.notify();
            });
        }
        if let Some(input) = &self.tunnel_ssh_port {
            input.update(cx, |input, cx| {
                input.prefill(port.to_string());
                cx.notify();
            });
        }
        if let Some(input) = &self.tunnel_target_host {
            input.update(cx, |input, cx| {
                input.prefill(address.to_owned());
                cx.notify();
            });
        }
        if let Some(input) = &self.tunnel_target_port {
            input.update(cx, |input, cx| {
                input.prefill(port.to_string());
                cx.notify();
            });
        }
        self.section = Section::Tunnels;
        self.tunnel_error = None;
    }

    pub(super) fn set_tunnel_host(&mut self, id: &str) {
        self.apply_tunnel_host_identity(Some(id));
    }

    pub(super) fn clear_tunnel_host(&mut self) {
        self.apply_tunnel_host_identity(None);
    }

    pub(super) fn apply_tunnel_host_identity(&mut self, host_id: Option<&str>) {
        self.tunnel_host_id = host_id.map(str::to_owned);
    }

    pub(super) fn prefill_tunnel_with_user(
        &mut self,
        address: &str,
        port: u16,
        username: Option<&str>,
        cx: &mut Context<Desktop>,
    ) {
        self.prefill_tunnel(address, port, cx);
        let user = normalized_tunnel_user(username);
        if let Some(input) = &self.tunnel_ssh_user {
            input.update(cx, |input, cx| {
                input.prefill(user);
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        let serial_ports = scan_serial_ports();
        let selected_serial_port = serial_ports.first().cloned();
        let rdp_host = cx.new(|cx| Input::new("pc.example.com:3389", String::new(), 259, cx));
        let rdp_port = cx.new(|cx| Input::new("3389", "3389".into(), 5, cx));
        for input in [&rdp_host, &rdp_port] {
            // Input also notifies on caret movement and selection.
            let mut previous = input.read(cx).value.clone();
            cx.observe(input, move |desktop, input, cx| {
                let value = &input.read(cx).value;
                if *value != previous {
                    previous.clone_from(value);
                    desktop.network.rdp_status = None;
                    cx.notify();
                }
            })
            .detach();
        }
        Self {
            section: Section::default(),
            show_failure: false,
            serial_ports,
            selected_serial_port,
            rdp_host: Some(rdp_host),
            rdp_port: Some(rdp_port),
            rdp_status: None,
            tunnel_local_port: Some(cx.new(|cx| Input::new("15432", "15432".into(), 5, cx))),
            tunnel_ssh_host: Some(cx.new(|cx| {
                Input::new("SSH host", String::new(), 253, cx).with_placeholder_vi("máy-chủ-ssh")
            })),
            tunnel_ssh_port: Some(cx.new(|cx| Input::new("22", "22".into(), 5, cx))),
            tunnel_ssh_user: Some(cx.new(|cx| {
                Input::new("SSH user", "operator".into(), 64, cx).with_placeholder_vi("tài-khoản")
            })),
            tunnel_target_host: Some(
                cx.new(|cx| Input::new("db.internal", String::new(), 253, cx)),
            ),
            tunnel_target_port: Some(cx.new(|cx| Input::new("5432", "5432".into(), 5, cx))),
            tunnels: Vec::new(),
            tunnel_running: Vec::new(),
            tunnel_processes: Vec::new(),
            tunnel_starting: Vec::new(),
            tunnel_cancelled: Vec::new(),
            tunnel_tasks: Vec::new(),
            tunnel_error: None,
            tunnel_host_id: None,
            jump_host: Some(cx.new(|cx| Input::new("bastion.internal", String::new(), 253, cx))),
            jump_user: Some(cx.new(|cx| Input::new("ops", "ops".into(), 64, cx))),
            jump_port: Some(cx.new(|cx| Input::new("22", "22".into(), 5, cx))),
            jump_hops: Vec::new(),
            jump_status: None,
            diag_host: Some(cx.new(|cx| Input::new("host.internal", String::new(), 253, cx))),
            diag_port: Some(cx.new(|cx| Input::new("22", "22".into(), 5, cx))),
            diag_report: None,
            diag_error: None,
            diag_loading: false,
            diag_ai_state: DiagnosticsAiState::unavailable(),
            diag_job: None,
        }
    }

    pub(super) fn show_rdp(&mut self, window: &mut gpui::Window, cx: &mut Context<Desktop>) {
        self.section = Section::RdpLauncher;
        if let Some(host) = &self.rdp_host {
            window.focus(&host.read(cx).focus);
        }
        cx.notify();
    }

    fn rdp_action(&mut self, action: RdpAction, cx: &mut Context<Desktop>) {
        let Some((host, port)) = self.rdp_host.as_ref().zip(self.rdp_port.as_ref()) else {
            return;
        };
        let target = match rdp_target(&host.read(cx).value, &port.read(cx).value) {
            Ok(target) => target,
            Err(err) => {
                self.rdp_status = Some(RdpStatus::Failed(err));
                cx.notify();
                return;
            }
        };
        if action == RdpAction::Copy {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(target.endpoint));
            self.rdp_status = Some(RdpStatus::Copied);
            cx.notify();
            return;
        }
        let (host, port) = (target.host.to_owned(), target.port);
        self.rdp_status = rdp_launch::open(&host, port, cx)
            .err()
            .map(RdpStatus::Failed);
        cx.notify();
    }

    fn add_tunnel(&mut self, cx: &mut Context<Desktop>) {
        let local_port = self
            .tunnel_local_port
            .as_ref()
            .and_then(|i| i.read(cx).value.trim().parse::<u16>().ok())
            .unwrap_or(0);
        let host = self
            .tunnel_target_host
            .as_ref()
            .map(|i| i.read(cx).value.trim().to_owned())
            .unwrap_or_default();
        let target_port = self
            .tunnel_target_port
            .as_ref()
            .and_then(|i| i.read(cx).value.trim().parse::<u16>().ok())
            .unwrap_or(0);
        match ForwardTarget::new(&host, target_port)
            .and_then(|target| LocalForward::new(local_port, target))
        {
            Ok(forward) => {
                self.tunnels.push(forward);
                self.tunnel_running.push(false);
                self.tunnel_processes.push(None);
                self.tunnel_starting.push(false);
                self.tunnel_cancelled.push(None);
                self.tunnel_tasks.push(None);
                self.tunnel_error = None;
            }
            Err(err) => self.tunnel_error = Some(err.to_owned()),
        }
        cx.notify();
    }

    fn toggle_tunnel(&mut self, index: usize, cx: &mut Context<Desktop>) {
        if index >= self.tunnels.len() {
            return;
        }
        if let Some(status) = self
            .tunnel_processes
            .get(index)
            .and_then(Option::as_ref)
            .map(SshTunnel::status)
        {
            if matches!(status, SshTunnelStatus::Running) {
                if let Some(tunnel) = self.tunnel_processes[index].as_ref() {
                    tunnel.stop();
                }
                self.tunnel_processes[index] = None;
                self.tunnel_running[index] = false;
                self.tunnel_error = None;
                cx.notify();
                return;
            }
            // A failed or already stopped child is no longer a live tunnel.
            // Drop its handle so the same button can start a fresh attempt.
            self.tunnel_processes[index] = None;
            self.tunnel_running[index] = false;
        }
        if self.tunnel_starting.get(index).copied().unwrap_or(false) {
            return;
        }
        let Some(forward) = self.tunnels.get(index).cloned() else {
            return;
        };
        let host = self
            .tunnel_ssh_host
            .as_ref()
            .map(|input| input.read(cx).value.trim().to_owned())
            .unwrap_or_default();
        let ssh_user = self
            .tunnel_ssh_user
            .as_ref()
            .map(|input| input.read(cx).value.trim().to_owned())
            .unwrap_or_default();
        let ssh_port = self
            .tunnel_ssh_port
            .as_ref()
            .and_then(|input| input.read(cx).value.trim().parse::<u16>().ok())
            .unwrap_or(0);
        let cancelled = Arc::new(AtomicBool::new(false));
        let request = cancelled.clone();
        self.tunnel_starting[index] = true;
        self.tunnel_cancelled[index] = Some(cancelled.clone());
        self.tunnel_error = None;
        let id = self.tunnel_host_id.clone();
        let task = cx.background_executor().spawn(async move {
            start_tunnel(id, &host, ssh_port, &ssh_user, &forward, cancelled)
        });
        self.tunnel_tasks[index] = Some(cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let network = &mut desktop.network;
                if index >= network.tunnels.len()
                    || !network
                        .tunnel_cancelled
                        .get(index)
                        .and_then(Option::as_ref)
                        .is_some_and(|current| Arc::ptr_eq(current, &request))
                {
                    return;
                }
                network.tunnel_starting[index] = false;
                network.tunnel_cancelled[index] = None;
                network.tunnel_tasks[index] = None;
                match result {
                    Ok(tunnel) => {
                        network.tunnel_running[index] = true;
                        network.tunnel_processes[index] = Some(tunnel);
                        network.tunnel_error = None;
                    }
                    Err(error) => {
                        network.tunnel_running[index] = false;
                        network.tunnel_error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn remove_tunnel(&mut self, index: usize, cx: &mut Context<Desktop>) {
        if index >= self.tunnels.len() {
            return;
        }
        if let Some(cancelled) = self.tunnel_cancelled.get(index).and_then(Option::as_ref) {
            cancelled.store(true, std::sync::atomic::Ordering::Release);
        }
        if let Some(tunnel) = self.tunnel_processes.get(index).and_then(Option::as_ref) {
            tunnel.stop();
        }
        self.tunnels.remove(index);
        self.tunnel_running.remove(index);
        self.tunnel_processes.remove(index);
        self.tunnel_starting.remove(index);
        self.tunnel_cancelled.remove(index);
        self.tunnel_tasks.remove(index);
        cx.notify();
    }

    pub(super) fn stop_tunnels(&mut self) {
        for tunnel in self.tunnel_processes.iter().flatten() {
            tunnel.stop();
        }
        for cancelled in self.tunnel_cancelled.iter().flatten() {
            cancelled.store(true, std::sync::atomic::Ordering::Release);
        }
        self.tunnel_processes.clear();
        self.tunnel_running.clear();
        self.tunnel_starting.clear();
        self.tunnel_cancelled.clear();
        self.tunnel_tasks.clear();
    }

    fn add_jump_hop(&mut self, cx: &mut Context<Desktop>) {
        let host = self
            .jump_host
            .as_ref()
            .map(|i| i.read(cx).value.trim().to_owned())
            .unwrap_or_default();
        let user = self
            .jump_user
            .as_ref()
            .map(|i| i.read(cx).value.trim().to_owned())
            .unwrap_or_default();
        let port = self
            .jump_port
            .as_ref()
            .and_then(|i| i.read(cx).value.trim().parse::<u16>().ok())
            .unwrap_or(0);
        match ProxyJumpHop::new(&host, port, &user) {
            Ok(hop) => {
                self.jump_hops.push(hop);
                self.jump_status = None;
            }
            Err(err) => self.jump_status = Some((err.to_owned(), true)),
        }
        cx.notify();
    }

    fn validate_jump_chain(&mut self, cx: &mut Context<Desktop>) {
        match ProxyJumpChain::new(self.jump_hops.clone()).and_then(|chain| chain.argument()) {
            Ok(arg) => {
                self.jump_status = Some((format!("Chain ready: {arg}"), false));
            }
            Err(err) => {
                self.jump_status = Some((err.to_owned(), true));
            }
        }
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    #[cfg(target_os = "macos")]
    pub(super) fn selected_serial_path(&self) -> Option<String> {
        self.selected_serial_port.clone()
    }

    fn prepare_diagnostics(&mut self, cx: &mut Context<Desktop>) {
        let host = self
            .diag_host
            .as_ref()
            .map(|i| i.read(cx).value.trim().to_owned())
            .unwrap_or_default();
        let port = self
            .diag_port
            .as_ref()
            .and_then(|i| i.read(cx).value.trim().parse::<u16>().ok())
            .unwrap_or(0);
        if self.diag_loading {
            return;
        }
        self.reset_ai();
        if let Err(error) = Report::new(&host, port) {
            self.diag_error = Some(error.to_string());
            self.diag_report = None;
            cx.notify();
            return;
        }
        self.diag_loading = true;
        self.diag_error = None;
        self.diag_report = None;
        let task = cx.background_executor().spawn(async move {
            diagnostics::probe(&host, port, std::time::Duration::from_secs(5))
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let network = &mut desktop.network;
                network.diag_loading = false;
                match result {
                    Ok(report) => {
                        network.diag_report = Some(report);
                        network.diag_error = None;
                        network.diag_ai_state = DiagnosticsAiState::unavailable();
                    }
                    Err(error) => network.diag_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn reset_ai(&mut self) {
        self.diag_job = None;
        self.diag_ai_state = DiagnosticsAiState::default();
    }

    fn explain_diagnostics(&mut self, cx: &mut Context<Desktop>) {
        if self.diag_job.take().is_some() {
            self.diag_ai_state.cancel();
            cx.notify();
            return;
        }
        let Some(report) = self.diag_report.clone() else {
            return;
        };
        let Ok(request) = AiRequest::new(
            AiTask::ExplainDiagnostics,
            AiContext::Diagnostics(report),
            ContextLimits::default(),
        ) else {
            self.diag_ai_state =
                DiagnosticsAiState::Error("Report cannot be shared safely.".into());
            cx.notify();
            return;
        };
        self.diag_ai_state = DiagnosticsAiState::Loading;
        self.diag_job = Some(Job::start(request, cx, |this, result, _| {
            let network = &mut this.network;
            network.diag_job = None;
            network.diag_ai_state = match result {
                Ok(response @ AiResponse::Explanation(_)) => DiagnosticsAiState::Ready(response),
                Ok(_) => DiagnosticsAiState::Error("Unexpected AI reply.".into()),
                Err(reason) => DiagnosticsAiState::Error(availability_message(reason).into()),
            };
        }));
        cx.notify();
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let content = match self.section {
            Section::RdpLauncher => self.rdp_launcher(cx),
            Section::Tunnels => self.local_tunnels(cx),
            Section::ProxyJump => self.proxy_jump(cx),
            Section::Diagnostics => self.diagnostics(cx),
            Section::Serial => self.serial_console(cx),
        };
        let tab_label = |section: Section| match section {
            Section::RdpLauncher => t("RDP launcher", "Mở RDP"),
            Section::Tunnels => t("SSH tunnels", "Đường hầm SSH"),
            Section::ProxyJump => "ProxyJump",
            Section::Diagnostics => t("Diagnostics", "Chẩn đoán"),
            Section::Serial => t("Serial console", "Cổng nối tiếp"),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(rgb(theme::bg()))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(rgb(theme::text()))
            .child(div().px_5().pt_5().bg(rgb(theme::bg())).child(page_header(
                t("Network", "Mạng"),
                t(
                    "RDP launcher, loopback SSH tunnels, ProxyJump, and diagnostics",
                    "Khởi chạy RDP, đường hầm SSH loopback, ProxyJump và chẩn đoán",
                ),
                div(),
            )))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .px_5()
                    .bg(rgb(theme::surface()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .children(TABS.map(|(section, id, _, icon)| {
                        section_tab(id, icon, tab_label(section), self.section == section).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if section != Section::Diagnostics {
                                    this.network.reset_ai();
                                }
                                this.network.section = section;
                                cx.notify();
                            }),
                        )
                    })),
            )
            .child(
                div()
                    .id(match self.section {
                        Section::RdpLauncher => "rdp-launcher-content",
                        Section::Tunnels => "tunnels-content",
                        Section::ProxyJump => "proxy-content",
                        Section::Diagnostics => "diagnostics-content",
                        Section::Serial => "serial-content",
                    })
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .p_5()
                    .child(content),
            )
    }

    fn rdp_launcher(&self, cx: &mut Context<Desktop>) -> Div {
        let mut root = div().flex().flex_col().gap_4();
        let form = section_card(
            t("Remote desktop", "Máy tính từ xa"),
            Some(t(
                "Enter a PC name or IP address. A port in host:port or [IPv6]:port overrides the Port field.",
                "Nhập tên máy hoặc địa chỉ IP. Cổng trong tên-máy:cổng hoặc [IPv6]:cổng được ưu tiên hơn ô Cổng.",
            )),
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(220.))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(t(
                                            "PC name or IP address",
                                            "Tên máy hoặc địa chỉ IP",
                                        )),
                                )
                                .children(self.rdp_host.clone()),
                        )
                        .child(
                            div()
                                .w(px(110.))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(t("Port", "Cổng")),
                                )
                                .children(self.rdp_port.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .pt_2()
                        .border_t_1()
                        .border_color(rgb(theme::border()))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(240.))
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(ShellIcon::Info.sized(14., theme::muted()))
                                .child(t(
                                    "Verify the certificate before signing in.",
                                    "Xác minh chứng chỉ trước khi đăng nhập.",
                                )),
                        )
                        .child(
                            button(
                                "copy-rdp-endpoint",
                                t("Copy endpoint", "Sao chép địa chỉ"),
                                false,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.network.rdp_action(RdpAction::Copy, cx)
                            })),
                        )
                        .when(cfg!(target_os = "macos"), |row| {
                            row.child(
                                button("launch-rdp-client", t("Connect", "Kết nối"), true)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.network.rdp_action(RdpAction::Open, cx)
                                    })),
                            )
                        }),
                ),
        );
        root = root.child(form);
        if let Some(RdpStatus::Failed(err)) = self.rdp_status {
            let (title, body_vi) = match err {
                rdp_launch::LaunchError::InvalidEndpoint => (
                    t("Invalid endpoint", "Địa chỉ không hợp lệ"),
                    "Nhập tên máy hoặc địa chỉ IP hợp lệ và cổng từ 1 đến 65535.",
                ),
                rdp_launch::LaunchError::Unavailable => (
                    t("RDP unavailable", "RDP không khả dụng"),
                    "Không thể mở cửa sổ máy tính từ xa.",
                ),
            };
            root = root.child(callout_box(
                ShellIcon::AlertTriangle,
                theme::prod(),
                theme::warning_bg(),
                theme::prod(),
                title,
                t(err.message(), body_vi),
            ));
        }
        if self.rdp_status == Some(RdpStatus::Copied) {
            let (title, body) = (
                t("Endpoint copied", "Đã sao chép địa chỉ"),
                t(
                    "The PC address and port are on the clipboard.",
                    "Đã sao chép địa chỉ máy tính và cổng vào bảng nhớ tạm.",
                ),
            );
            root = root.child(callout_box(
                ShellIcon::CheckCircle,
                theme::status_success(),
                theme::success_bg(),
                theme::border(),
                title,
                body,
            ));
        }
        root
    }

    fn local_tunnels(&self, cx: &mut Context<Desktop>) -> Div {
        let mut root = div().flex().flex_col().gap_4();
        let form_body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(170.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(t("SSH gateway host", "Máy chủ SSH trung gian")),
                            )
                            .children(self.tunnel_ssh_host.clone()),
                    )
                    .child(
                        div()
                            .w(px(86.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(t("SSH port", "Cổng SSH")),
                            )
                            .children(self.tunnel_ssh_port.clone()),
                    )
                    .child(
                        div()
                            .w(px(130.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(t("SSH user", "Tài khoản SSH")),
                            )
                            .children(self.tunnel_ssh_user.clone()),
                    ),
            )
            .child(div().h(px(1.)).bg(rgb(theme::border())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_2()
                    .child(
                        div()
                            .w(px(116.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(t("Local port", "Cổng cục bộ")),
                            )
                            .children(self.tunnel_local_port.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(170.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(t("Remote host", "Máy chủ đích")),
                            )
                            .children(self.tunnel_target_host.clone()),
                    )
                    .child(
                        div()
                            .w(px(106.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(t("Remote port", "Cổng đích")),
                            )
                            .children(self.tunnel_target_port.clone()),
                    )
                    .child(
                        button(
                            "add-ssh-tunnel",
                            t("+ Add tunnel", "+ Thêm đường hầm"),
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.network.add_tunnel(cx))),
                    ),
            );
        root = root.child(section_card(
            t("New loopback forward", "Tạo chuyển tiếp cổng loopback"),
            Some(t(
                "Tunnels bind strictly to 127.0.0.1 and require a verified SSH host key.",
                "Đường hầm chỉ lắng nghe trên 127.0.0.1 và yêu cầu khóa máy chủ SSH đã xác minh.",
            )),
            form_body,
        ));
        if let Some(err) = &self.tunnel_error {
            root = root.child(callout_box(
                ShellIcon::AlertTriangle,
                theme::prod(),
                theme::warning_bg(),
                theme::prod(),
                t("Tunnel error", "Lỗi đường hầm"),
                err.clone(),
            ));
        }

        if self.tunnels.is_empty() {
            root = root.child(empty_state(
                ShellIcon::Network,
                t("No SSH tunnels configured", "Chưa có đường hầm SSH nào"),
                t(
                    "Configure an SSH gateway and loopback forward above to securely reach internal ports.",
                    "Cấu hình máy chủ SSH và cổng chuyển tiếp ở trên để truy cập an toàn các cổng nội bộ.",
                ),
                None,
            ));
        } else {
            let mut table = panel().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .bg(rgb(theme::surface_elevated()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .child(t("Local listen (loopback)", "Lắng nghe cục bộ")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .child(t("Remote target", "Đích từ xa")),
                    )
                    .child(
                        div()
                            .w(px(120.))
                            .flex_shrink_0()
                            .child(t("Status", "Trạng thái")),
                    )
                    .child(
                        div()
                            .w(px(208.))
                            .flex_shrink_0()
                            .text_right()
                            .child(t("Actions", "Hành động")),
                    ),
            );
            for (index, tunnel) in self.tunnels.iter().enumerate() {
                table = table.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(rgb(theme::border()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(MONO)
                                .text_size(px(12.))
                                .child(format!("127.0.0.1:{}", tunnel.local_port)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(MONO)
                                .text_size(px(12.))
                                .child(format!("{}:{}", tunnel.target.host, tunnel.target.port)),
                        )
                        .child(div().w(px(120.)).flex_shrink_0().child({
                            let process_status = self
                                .tunnel_processes
                                .get(index)
                                .and_then(Option::as_ref)
                                .map(SshTunnel::status);
                            let failed = matches!(
                                process_status,
                                Some(workspace_core::tunnel::SshTunnelStatus::Failed(_))
                            );
                            let running = matches!(
                                process_status,
                                Some(workspace_core::tunnel::SshTunnelStatus::Running)
                            ) || (process_status.is_none()
                                && self.tunnel_running.get(index).copied().unwrap_or(false));
                            status_pill(
                                None,
                                if failed {
                                    t("Failed", "Thất bại")
                                } else if running {
                                    t("Running", "Đang chạy")
                                } else if self.tunnel_starting.get(index).copied().unwrap_or(false)
                                {
                                    t("Starting…", "Đang bật…")
                                } else {
                                    t("Stopped", "Đã dừng")
                                },
                                if failed {
                                    theme::prod()
                                } else if running {
                                    theme::status_success()
                                } else {
                                    theme::muted()
                                },
                                if failed {
                                    theme::warning_bg()
                                } else if running {
                                    theme::success_bg()
                                } else {
                                    theme::muted_pill_bg()
                                },
                                theme::border(),
                            )
                        }))
                        .child(
                            div()
                                .w(px(208.))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .gap_1()
                                .child(
                                    button(
                                        "toggle-tunnel",
                                        if self.tunnel_running.get(index).copied().unwrap_or(false)
                                        {
                                            t("Stop", "Dừng")
                                        } else if self
                                            .tunnel_starting
                                            .get(index)
                                            .copied()
                                            .unwrap_or(false)
                                        {
                                            t("Starting…", "Đang bật…")
                                        } else {
                                            t("Start", "Bật")
                                        },
                                        false,
                                    )
                                    .id(("toggle-tunnel", index))
                                    .min_h(px(26.))
                                    .py_0()
                                    .when(
                                        !self.tunnel_starting.get(index).copied().unwrap_or(false),
                                        |button| {
                                            button.on_click(cx.listener(move |this, _, _, cx| {
                                                this.network.toggle_tunnel(index, cx);
                                            }))
                                        },
                                    ),
                                )
                                .child(
                                    button("copy-tunnel-endpoint", t("Copy", "Chép"), false)
                                        .id(("copy-tunnel-endpoint", index))
                                        .min_h(px(26.))
                                        .py_0()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(tunnel) = this.network.tunnels.get(index) {
                                                cx.write_to_clipboard(
                                                    gpui::ClipboardItem::new_string(format!(
                                                        "127.0.0.1:{}",
                                                        tunnel.local_port
                                                    )),
                                                );
                                                this.show_toast(
                                                    t(
                                                        "Tunnel endpoint copied",
                                                        "Đã sao chép địa chỉ đường hầm",
                                                    ),
                                                    cx,
                                                );
                                            }
                                        })),
                                )
                                .child(
                                    button("remove-tunnel", t("Remove", "Xóa"), false)
                                        .id(("remove-tunnel", index))
                                        .min_h(px(26.))
                                        .py_0()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.network.remove_tunnel(index, cx);
                                        })),
                                ),
                        ),
                );
            }
            root = root.child(table);
        }
        root
    }

    fn proxy_jump(&self, cx: &mut Context<Desktop>) -> Div {
        let mut root = div().flex().flex_col().gap_4();
        root = root.child(callout_box(
            ShellIcon::CheckCircle,
            theme::status_success(),
            theme::success_bg(),
            theme::status_success(),
            t("Trust each hop independently", "Tin cậy độc lập từng chặng"),
            t(
                "Each hop has an independent host-key trust decision. Unverified hops fail closed.",
                "Mỗi chặng ProxyJump được xác minh khóa máy chủ độc lập. Chặng chưa xác minh sẽ bị từ chối.",
            ),
        ));
        root = root.child(section_card(
            t("Multi-hop SSH chain", "Chuỗi nhảy SSH nhiều chặng"),
            Some(t(
                "Add bastion hops in order, then validate the ProxyJump argument.",
                "Thêm các máy chủ trung gian theo thứ tự, sau đó kiểm tra chuỗi ProxyJump.",
            )),
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(t("Jump host", "Máy chủ trung gian")),
                        )
                        .children(self.jump_host.clone()),
                )
                .child(
                    div()
                        .w(px(110.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(t("User", "Tài khoản")),
                        )
                        .children(self.jump_user.clone()),
                )
                .child(
                    div()
                        .w(px(80.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(t("Port", "Cổng")),
                        )
                        .children(self.jump_port.clone()),
                )
                .child(
                    button("add-jump-hop", t("+ Add hop", "+ Thêm chặng"), false)
                        .on_click(cx.listener(|this, _, _, cx| this.network.add_jump_hop(cx))),
                )
                .child(
                    button(
                        "validate-jump-chain",
                        t("Validate chain", "Kiểm tra chuỗi"),
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.network.validate_jump_chain(cx))),
                ),
        ));

        if self.jump_hops.is_empty() {
            root = root.child(empty_state(
                ShellIcon::Layers,
                t("No jump hops configured", "Chưa có chặng ProxyJump nào"),
                t(
                    "Add one or more bastion hops above to assemble a validated ProxyJump chain.",
                    "Thêm một hoặc nhiều máy chủ trung gian ở trên để tạo chuỗi ProxyJump hợp lệ.",
                ),
                None,
            ));
        } else {
            let mut list = panel();
            for (index, hop) in self.jump_hops.iter().enumerate() {
                let trusted = hop.is_trusted();
                list = list.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(rgb(theme::border()))
                        .child(
                            div()
                                .w(px(24.))
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(format!("{}", index + 1)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(MONO)
                                .text_size(px(12.))
                                .child(format!("{}@{}:{}", hop.user, hop.host, hop.port)),
                        )
                        .child(if trusted {
                            status_pill(
                                Some(ShellIcon::CheckCircle),
                                t("Trusted", "Đã tin cậy"),
                                theme::status_success(),
                                theme::success_bg(),
                                theme::border(),
                            )
                        } else {
                            status_pill(
                                Some(ShellIcon::AlertTriangle),
                                t("Untrusted", "Chưa tin cậy"),
                                theme::prod(),
                                theme::warning_bg(),
                                theme::border(),
                            )
                        })
                        .when(index > 0, |row| {
                            row.child(button("hop-up", "↑", false).id(("hop-up", index)).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.network.jump_hops.swap(index, index - 1);
                                    cx.notify();
                                }),
                            ))
                        })
                        .child(
                            button("hop-remove", t("Remove", "Xóa"), false)
                                .id(("hop-remove", index))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.network.jump_hops.remove(index);
                                    cx.notify();
                                })),
                        ),
                );
            }
            root = root.child(list);
        }
        if let Some((msg, is_error)) = &self.jump_status {
            root = root.child(callout_box(
                if *is_error {
                    ShellIcon::AlertTriangle
                } else {
                    ShellIcon::CheckCircle
                },
                if *is_error {
                    theme::prod()
                } else {
                    theme::status_success()
                },
                if *is_error {
                    theme::warning_bg()
                } else {
                    theme::success_bg()
                },
                theme::border(),
                if *is_error {
                    t("Validation failed", "Kiểm tra thất bại")
                } else {
                    t("Chain validated", "Chuỗi hợp lệ")
                },
                msg.clone(),
            ));
        }
        root
    }

    fn diagnostics(&self, cx: &mut Context<Desktop>) -> Div {
        let mut root = div().flex().flex_col().gap_4();
        root = root.child(section_card(
            t("Connectivity probe", "Kiểm tra kết nối"),
            Some(t(
                "Checks DNS resolution, TCP reachability, and SSH handshake with redacted endpoints.",
                "Kiểm tra phân giải DNS, kết nối TCP và bắt tay SSH với địa chỉ được ẩn bớt.",
            )),
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(t("Host", "Máy chủ")),
                        )
                        .children(self.diag_host.clone()),
                )
                .child(
                    div()
                        .w(px(100.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(t("Port", "Cổng")),
                        )
                        .children(self.diag_port.clone()),
                )
                .child(
                    button(
                        "diag-prepare",
                        if self.diag_loading {
                            t("Running…", "Đang chạy…")
                        } else {
                            t("Run diagnostics", "Chạy chẩn đoán")
                        },
                        !self.diag_loading,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.network.prepare_diagnostics(cx))),
                )
                .when(self.diag_report.is_some(), |bar| {
                    bar.child(
                        button("diag-clear", t("Clear", "Xóa"), false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.network.diag_report = None;
                                this.network.diag_error = None;
                                this.network.reset_ai();
                                cx.notify();
                            },
                        )),
                    )
                }),
        ));
        if self.diag_report.is_some() {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_1()
                    .child(
                        button(
                            "diag-explain-ai",
                            if self.diag_job.is_some() {
                                t("Cancel AI", "Hủy AI")
                            } else {
                                t("Explain with AI", "Giải thích bằng AI")
                            },
                            false,
                        )
                        .on_click(
                            cx.listener(|this, _, _, cx| this.network.explain_diagnostics(cx)),
                        ),
                    )
                    .child(div().flex_1().min_w_0().child(match &self.diag_ai_state {
                        DiagnosticsAiState::Unavailable => div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(t(
                                "On-device only. Share this redacted report with Apple Intelligence.",
                                "Chỉ xử lý trên thiết bị. Chia sẻ báo cáo đã ẩn thông tin này với Apple Intelligence.",
                            )),
                        DiagnosticsAiState::Loading => div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(t("Preparing explanation…", "Đang chuẩn bị giải thích…")),
                        DiagnosticsAiState::Cancelled => div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(t("AI explanation cancelled.", "Đã hủy giải thích AI.")),
                        DiagnosticsAiState::Error(error) => div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::prod()))
                            .child(error.clone()),
                        DiagnosticsAiState::Ready(AiResponse::Explanation(text)) => div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::text()))
                            .child(format!("AI · {text}")),
                        DiagnosticsAiState::Ready(_) => div().child(t(
                            "Unexpected AI reply.",
                            "Phản hồi AI không hợp lệ.",
                        )),
                    })),
            );
        }
        if let Some(err) = &self.diag_error {
            root = root.child(callout_box(
                ShellIcon::AlertTriangle,
                theme::prod(),
                theme::warning_bg(),
                theme::prod(),
                t("Diagnostics error", "Lỗi chẩn đoán"),
                err.clone(),
            ));
        }

        let endpoint_label = self
            .diag_report
            .as_ref()
            .map_or(t("No report prepared", "Chưa có báo cáo"), Report::endpoint);
        let stage_row = |stage: Stage, title: &'static str| {
            let result = self
                .diag_report
                .as_ref()
                .and_then(|report| report.results().iter().find(|r| r.stage == stage));
            let (icon, fg, bg, status_text, duration_text) = match result {
                Some(res) => match res.status {
                    StageStatus::Succeeded => (
                        ShellIcon::CheckCircle,
                        theme::status_success(),
                        theme::success_bg(),
                        t("Succeeded", "Thành công"),
                        format!("{} ms", res.duration_ms),
                    ),
                    StageStatus::Failed(code) => (
                        ShellIcon::AlertTriangle,
                        theme::prod(),
                        theme::warning_bg(),
                        match code {
                            FailureCode::ResolutionFailed => {
                                t("Resolution failed", "Phân giải DNS thất bại")
                            }
                            FailureCode::TcpTimeout => t("TCP timeout", "Hết thời gian TCP"),
                            FailureCode::TcpRefused => t("TCP refused", "TCP bị từ chối"),
                            FailureCode::SshHandshakeFailed => {
                                t("SSH handshake failed", "Bắt tay SSH thất bại")
                            }
                            FailureCode::HostKeyRejected => {
                                t("Host key rejected", "Khóa máy chủ bị từ chối")
                            }
                            FailureCode::AuthenticationRejected => {
                                t("Authentication rejected", "Xác thực bị từ chối")
                            }
                            FailureCode::Cancelled => t("Cancelled", "Đã hủy"),
                        },
                        format!("{} ms", res.duration_ms),
                    ),
                },
                None => (
                    ShellIcon::Info,
                    theme::muted(),
                    theme::surface(),
                    t("Not run", "Chưa chạy"),
                    "—".to_owned(),
                ),
            };
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .px_3()
                .py_3()
                .border_t_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(bg))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(icon.sized(18., fg))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text()))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(status_text),
                                ),
                        ),
                )
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(duration_text),
                )
        };

        root = root.child(
            panel()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .bg(rgb(theme::surface_elevated()))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(t("Redacted endpoint", "Địa chỉ đã ẩn bớt")),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(MONO)
                                .text_size(px(12.))
                                .text_color(rgb(theme::text()))
                                .child(endpoint_label.to_owned()),
                        ),
                )
                .child(stage_row(Stage::Dns, "DNS"))
                .child(stage_row(Stage::Tcp, "TCP"))
                .child(stage_row(Stage::SshHandshake, "SSH")),
        );
        root.child(callout_box(
            ShellIcon::Info,
            theme::cyan_accent(),
            theme::info_bg(),
            theme::cyan_accent(),
            t("Suggested next step", "Bước tiếp theo gợi ý"),
            t(
                "Run diagnostics above, then verify target reachability through your network, SSH tunnel, or ProxyJump chain.",
                "Chạy chẩn đoán ở trên, sau đó kiểm tra khả năng kết nối qua mạng, đường hầm SSH hoặc chuỗi ProxyJump.",
            ),
        ))
    }
}

impl Screen {
    fn serial_console(&self, cx: &mut Context<Desktop>) -> Div {
        let count_text = match self.serial_ports.len() {
            0 => t(
                "No USB serial devices detected in /dev.",
                "Không phát hiện thiết bị USB serial nào trong /dev.",
            )
            .to_owned(),
            1 => t("1 device detected", "Phát hiện 1 thiết bị").to_owned(),
            count if theme::is_vi() => format!("Phát hiện {count} thiết bị"),
            count => format!("{count} devices detected"),
        };

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(section_card(
                t("Serial devices", "Thiết bị cổng nối tiếp"),
                Some(t(
                    "Discovered macOS /dev/cu.* serial devices on this machine.",
                    "Danh sách thiết bị /dev/cu.* được phát hiện trên máy macOS này.",
                )),
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(theme::muted()))
                                    .child(count_text),
                            )
                            .child(
                                button(
                                    "serial-refresh",
                                    t("Refresh ports", "Quét lại cổng"),
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.network.serial_ports = scan_serial_ports();
                                        if !this
                                            .network
                                            .selected_serial_port
                                            .as_ref()
                                            .is_some_and(|p| this.network.serial_ports.contains(p))
                                        {
                                            this.network.selected_serial_port =
                                                this.network.serial_ports.first().cloned();
                                        }
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(if self.serial_ports.is_empty() {
                        empty_state(
                            ShellIcon::Terminal,
                            t("No serial devices", "Không có thiết bị serial"),
                            t(
                                "Connect a USB-to-Serial adapter and click Refresh ports.",
                                "Cắm bộ chuyển đổi USB-to-Serial rồi nhấn Quét lại cổng.",
                            ),
                            None,
                        )
                    } else {
                        div().flex().flex_col().gap_1().children(
                            self.serial_ports.iter().enumerate().map(|(idx, port)| {
                                let selected =
                                    self.selected_serial_port.as_deref() == Some(port.as_str());
                                let port_value = port.clone();
                                let ring = focus_ring();
                                div()
                                    .id(("serial-port", idx))
                                    .tab_index(0)
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .bg(rgb(if selected {
                                        theme::selected()
                                    } else {
                                        theme::bg()
                                    }))
                                    .border_1()
                                    .border_color(rgb(if selected {
                                        theme::accent()
                                    } else {
                                        theme::border()
                                    }))
                                    .focus(move |style| style.shadow(ring.clone()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.network.selected_serial_port =
                                            Some(port_value.clone());
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(MONO)
                                            .text_size(px(13.))
                                            .child(port.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(11.))
                                            .text_color(rgb(theme::muted()))
                                            .child(if selected {
                                                t("Selected", "Đã chọn")
                                            } else {
                                                t("Available", "Sẵn sàng")
                                            }),
                                    )
                            }),
                        )
                    }),
            ))
            .when_some(self.selected_serial_port.as_ref(), |root, port| {
                let cmd = format!("screen {port} 115200");
                root.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::surface()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(MONO)
                                .text_size(px(12.))
                                .child(format!("$ {cmd}")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    button(
                                        "serial-open",
                                        t("Open in terminal", "Mở trong terminal"),
                                        true,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            #[cfg(target_os = "macos")]
                                            this.open_serial_terminal(window, cx);
                                            #[cfg(not(target_os = "macos"))]
                                            let _ = (this, window, cx);
                                        },
                                    )),
                                )
                                .child(
                                    button(
                                        "serial-copy-cmd",
                                        t("Copy command", "Sao chép lệnh"),
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                cmd.clone(),
                                            ));
                                            this.show_toast(
                                                t(
                                                    "Serial command copied",
                                                    "Đã sao chép lệnh serial",
                                                ),
                                                cx,
                                            );
                                        },
                                    )),
                                ),
                        ),
                )
            })
    }
}

fn scan_serial_ports() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir("/dev") else {
        return Vec::new();
    };
    let mut ports: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            (name.starts_with("cu.") && name != "cu.debug-console").then(|| format!("/dev/{name}"))
        })
        .collect();
    ports.sort();
    ports
}

fn normalized_tunnel_user(username: Option<&str>) -> String {
    username.map(str::trim).unwrap_or("").to_owned()
}

fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded_md()
        .overflow_hidden()
        .border_1()
        .border_color(rgb(theme::border()))
        .bg(rgb(theme::bg()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rdp_copy_and_launch_use_the_same_canonical_endpoint() {
        for (input, port, expected) in [
            (" PC.Example ", "3390", "pc.example:3390"),
            ("PC.Example:443", "3389", "pc.example:443"),
            ("192.0.2.10:65535", "", "192.0.2.10:65535"),
            ("[2001:0db8::1]:443", "3389", "[2001:db8::1]:443"),
            ("[::1]", "1", "[::1]:1"),
            ("2001:db8::1:443", "3389", "[2001:db8::1:443]:3389"),
        ] {
            let target = rdp_target(input, port).unwrap();
            assert_eq!(target.endpoint, expected);
            assert_eq!(
                rdp_launch::endpoint(target.host, target.port).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn rdp_rejects_malformed_or_injected_endpoints_without_port_fallback() {
        for input in [
            "",
            ":3389",
            "pc:",
            "pc:0",
            "pc:65536",
            "pc:+22",
            "pc:1:2",
            "[::1]:",
            "[::1]:22:44",
            "[pc]:443",
            "[::1",
            "999.0.0.1",
            "rdp://pc:3389",
            "user:password@pc",
            "pc;open",
            "-option",
            "pc:3389&x=1",
            "pc%0A",
            "pc\n",
            "pc:3389\r\nusername:s:x",
        ] {
            assert!(
                matches!(
                    rdp_target(input, "3389"),
                    Err(rdp_launch::LaunchError::InvalidEndpoint)
                ),
                "{input:?}"
            );
        }
        for port in ["", "0", "65536", "+22", "3389\n", "22;id"] {
            assert!(rdp_target("::1", port).is_err());
        }
    }

    #[test]
    fn independent_network_tabs_start_on_tunnels_without_failure() {
        let screen = Screen::default();
        assert_eq!(screen.section, Section::Tunnels);
        assert!(!screen.show_failure);
        assert_eq!(
            TABS.map(|tab| tab.0),
            [
                Section::RdpLauncher,
                Section::Tunnels,
                Section::ProxyJump,
                Section::Diagnostics,
                Section::Serial,
            ]
        );
        for (i, (_, id, _, _)) in TABS.iter().enumerate() {
            assert!(TABS[..i].iter().all(|tab| tab.1 != *id));
        }
    }

    #[test]
    fn apply_tunnel_host_identity_preserves_saved_id_and_clears_unsaved_without_starting() {
        let mut screen = Screen::default();
        screen.apply_tunnel_host_identity(Some("host-1"));
        assert_eq!(screen.tunnel_host_id.as_deref(), Some("host-1"));
        assert!(screen.tunnels.is_empty());
        assert!(screen.tunnel_processes.is_empty());

        screen.clear_tunnel_host();
        assert_eq!(screen.tunnel_host_id, None);
        assert!(screen.tunnels.is_empty());

        screen.apply_tunnel_host_identity(Some("host-2"));
        assert_eq!(screen.tunnel_host_id.as_deref(), Some("host-2"));
        screen.apply_tunnel_host_identity(None);
        assert_eq!(screen.tunnel_host_id, None);
        assert!(screen.tunnels.is_empty());
    }

    #[test]
    fn tunnel_handoff_uses_selected_profile_and_account_on_shared_endpoint() {
        use super::super::home::{Environment, Profile, Protocol};
        let endpoint = workspace_core::ssh::Endpoint::new("shared.example.test", 2222).unwrap();
        let profile = |id: &str, hop: &str| {
            let mut host = Host {
                id: id.into(),
                revision: 1,
                favorite: false,
                profile: Profile {
                    name: id.into(),
                    address: endpoint.address().into(),
                    port: endpoint.port(),
                    protocol: Protocol::Ssh,
                    environment: Environment::Development,
                    tags: String::new(),
                },
                options: Default::default(),
            };
            host.options.proxy_jump = Some(hop.into());
            host
        };
        let hosts = vec![
            profile("a", "a.example.test"),
            profile("b", "b.example.test"),
        ];
        let mut screen = Screen::default();
        for (id, user, hop) in [
            ("a", "ops", "a.example.test"),
            ("b", "deploy", "b.example.test"),
            ("b", "ops", "b.example.test"),
        ] {
            screen.set_tunnel_host(id);
            let plan = tunnel_plan(
                Ok(hosts.clone()),
                screen.tunnel_host_id.as_deref(),
                &endpoint,
                &normalized_tunnel_user(Some(user)),
            )
            .unwrap();
            let chain = plan.chain.unwrap();
            assert_eq!(chain.hops().len(), 1);
            assert_eq!(chain.hops()[0].host, hop);
            assert_eq!(chain.hops()[0].user, user);
        }
        // A removed profile cannot silently fall back to the other account's route.
        assert!(
            tunnel_plan(
                Ok(vec![hosts[0].clone()]),
                screen.tunnel_host_id.as_deref(),
                &endpoint,
                "ops"
            )
            .is_err()
        );
        screen.clear_tunnel_host();
        assert!(
            tunnel_plan(
                Ok(hosts),
                screen.tunnel_host_id.as_deref(),
                &endpoint,
                "ops"
            )
            .is_err()
        );
        assert!(screen.tunnels.is_empty() && screen.tunnel_processes.is_empty());
    }

    #[test]
    fn normalized_tunnel_user_trims_and_clears_without_leaking() {
        assert_eq!(normalized_tunnel_user(Some("  deploy  ")), "deploy");
        assert_eq!(normalized_tunnel_user(Some("   ")), "");
        assert_eq!(normalized_tunnel_user(None), "");
    }
}
