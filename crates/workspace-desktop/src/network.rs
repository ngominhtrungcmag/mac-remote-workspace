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
    components::{ShellIcon, button, callout_box, heading, page_header, section_tab, status_pill},
    home::Input,
    rdp_launch, theme,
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

#[derive(Default)]
pub(super) struct Screen {
    section: Section,
    #[cfg_attr(not(test), allow(dead_code))]
    show_failure: bool,
    // RDP Launcher
    rdp_host: Option<Entity<Input>>,
    rdp_port: Option<Entity<Input>>,
    rdp_launching: bool,
    rdp_error: Option<rdp_launch::LaunchError>,
    rdp_notice: Option<String>,
    rdp_task: Option<Task<()>>,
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
                input.value = address.to_owned();
                cx.notify();
            });
        }
        if let Some(input) = &self.tunnel_ssh_port {
            input.update(cx, |input, cx| {
                input.value = port.to_string();
                cx.notify();
            });
        }
        if let Some(input) = &self.tunnel_target_host {
            input.update(cx, |input, cx| {
                input.value = address.to_owned();
                cx.notify();
            });
        }
        if let Some(input) = &self.tunnel_target_port {
            input.update(cx, |input, cx| {
                input.value = port.to_string();
                cx.notify();
            });
        }
        self.section = Section::Tunnels;
        self.tunnel_error = None;
    }

    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        let serial_ports = scan_serial_ports();
        let selected_serial_port = serial_ports.first().cloned();
        Self {
            section: Section::default(),
            show_failure: false,
            serial_ports,
            selected_serial_port,
            rdp_host: Some(cx.new(|cx| Input::new("rdp.example.internal", String::new(), 253, cx))),
            rdp_port: Some(cx.new(|cx| Input::new("3389", "3389".into(), 5, cx))),
            rdp_launching: false,
            rdp_error: None,
            rdp_notice: None,
            rdp_task: None,
            tunnel_local_port: Some(cx.new(|cx| Input::new("15432", "15432".into(), 5, cx))),
            tunnel_ssh_host: Some(cx.new(|cx| Input::new("SSH host", String::new(), 253, cx))),
            tunnel_ssh_port: Some(cx.new(|cx| Input::new("22", "22".into(), 5, cx))),
            tunnel_ssh_user: Some(cx.new(|cx| Input::new("SSH user", "operator".into(), 64, cx))),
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

    fn launch_rdp(&mut self, cx: &mut Context<Desktop>) {
        if self.rdp_launching {
            return;
        }
        let host = self
            .rdp_host
            .as_ref()
            .map(|i| i.read(cx).value.trim().to_owned())
            .unwrap_or_default();
        let port = self
            .rdp_port
            .as_ref()
            .and_then(|i| i.read(cx).value.trim().parse::<u16>().ok())
            .unwrap_or(0);
        if let Err(err) = rdp_launch::endpoint(&host, port) {
            self.rdp_error = Some(err);
            self.rdp_notice = None;
            cx.notify();
            return;
        }
        self.rdp_launching = true;
        self.rdp_error = None;
        self.rdp_notice = None;
        self.rdp_task = Some(cx.spawn(async move |view, cx| {
            let result = rdp_launch::launch(&host, port).await;
            let _ = view.update(cx, |desktop, cx| {
                let net = &mut desktop.network;
                net.rdp_launching = false;
                match result {
                    Ok(()) => {
                        net.rdp_error = None;
                        net.rdp_notice = Some("Opened endpoint in external RDP client.".into());
                    }
                    Err(err) => {
                        net.rdp_error = Some(err);
                        net.rdp_notice = None;
                    }
                }
                cx.notify();
            });
        }));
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
        let task = cx.background_executor().spawn(async move {
            let store = super::home::ssh_trust_directory()?;
            SshTunnel::start(&store, &host, ssh_port, &ssh_user, &forward, cancelled)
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
                        network.tunnel_error = Some(error.to_owned());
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
                "Network",
                "RDP launcher, local tunnels, ProxyJump, and diagnostics",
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
                    .children(TABS.map(|(section, id, label, icon)| {
                        section_tab(id, icon, label, self.section == section).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if section != Section::Diagnostics {
                                    this.network.reset_ai();
                                }
                                this.network.section = section;
                                cx.notify();
                            },
                        ))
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
        let mut root = header(
            ShellIcon::Pc,
            "RDP launcher",
            "Open a remote desktop in your installed RDP client",
        );
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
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
                                .child("Host"),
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
                                .child("Port"),
                        )
                        .children(self.rdp_port.clone()),
                ),
        );
        if let Some(err) = self.rdp_error {
            let title = match err {
                rdp_launch::LaunchError::InvalidEndpoint => "Invalid endpoint",
                #[cfg(target_os = "macos")]
                rdp_launch::LaunchError::ClientNotFound => "Client missing",
                #[cfg(target_os = "macos")]
                rdp_launch::LaunchError::HandoffFailed => "Handoff failed",
                #[cfg(target_os = "macos")]
                rdp_launch::LaunchError::TimedOut => "Handoff timed out",
                #[cfg(not(target_os = "macos"))]
                rdp_launch::LaunchError::UnsupportedPlatform => "Manual RDP handoff",
            };
            root = root.child(callout_box(
                ShellIcon::AlertTriangle,
                theme::prod(),
                theme::warning_bg(),
                theme::prod(),
                title,
                err.message(),
            ));
        }
        if let Some(notice) = &self.rdp_notice {
            root = root.child(callout_box(
                ShellIcon::CheckCircle,
                theme::status_success(),
                theme::success_bg(),
                theme::border(),
                "Handoff requested",
                notice.clone(),
            ));
        }
        root.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .pt_2()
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
                        .child("Note: this only opens the client. You'll be prompted to sign in by the RDP client. No password is stored or passed here."),
                )
                .child(
                    button(
                        "launch-rdp-client",
                        if self.rdp_launching {
                            "Opening…"
                        } else {
                            "Open in RDP Client"
                        },
                        true,
                    )
                    .when(!self.rdp_launching, |btn| {
                        btn.on_click(cx.listener(|this, _, _, cx| this.network.launch_rdp(cx)))
                    }),
                ),
        )
    }

    fn local_tunnels(&self, cx: &mut Context<Desktop>) -> Div {
        let mut root = header(
            ShellIcon::Network,
            "SSH tunnels",
            "Local, loopback-only tunnels for safe port forwarding",
        );
        let ssh_fields = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_end()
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
                            .child("SSH host"),
                    )
                    .children(self.tunnel_ssh_host.clone()),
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
                            .child("SSH port"),
                    )
                    .children(self.tunnel_ssh_port.clone()),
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
                            .child("SSH user"),
                    )
                    .children(self.tunnel_ssh_user.clone()),
            );
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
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
                                .child("Local port"),
                        )
                        .children(self.tunnel_local_port.clone()),
                )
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
                                .child("Remote host"),
                        )
                        .children(self.tunnel_target_host.clone()),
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
                                .child("Remote port"),
                        )
                        .children(self.tunnel_target_port.clone()),
                )
                .child(
                    button("add-ssh-tunnel", "+ Add tunnel", true)
                        .on_click(cx.listener(|this, _, _, cx| this.network.add_tunnel(cx))),
                ),
        );
        root = root.child(ssh_fields);
        if let Some(err) = &self.tunnel_error {
            root = root.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::prod()))
                    .child(err.clone()),
            );
        }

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
                .child(div().flex_1().child("Local listen (loopback)"))
                .child(div().flex_1().child("Remote target"))
                .child(div().w(px(140.)).child("Status"))
                .child(div().w(px(204.)).text_right().child("Actions")),
        );
        if self.tunnels.is_empty() {
            table = table.child(
                div()
                    .px_3()
                    .py_4()
                    .text_size(px(13.))
                    .text_color(rgb(theme::muted()))
                    .child("No tunnels configured. Add a loopback forward above."),
            );
        } else {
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
                                .font_family(MONO)
                                .text_size(px(12.))
                                .child(format!("127.0.0.1:{}", tunnel.local_port)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .font_family(MONO)
                                .text_size(px(12.))
                                .child(format!("{}:{}", tunnel.target.host, tunnel.target.port)),
                        )
                        .child(div().w(px(140.)).child({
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
                                    "Failed"
                                } else if running {
                                    "Running"
                                } else if self.tunnel_starting.get(index).copied().unwrap_or(false)
                                {
                                    "Starting…"
                                } else {
                                    "Stopped"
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
                                .w(px(204.))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .gap_1()
                                .child(
                                    button(
                                        "toggle-tunnel",
                                        if self.tunnel_running.get(index).copied().unwrap_or(false)
                                        {
                                            "Stop"
                                        } else if self
                                            .tunnel_starting
                                            .get(index)
                                            .copied()
                                            .unwrap_or(false)
                                        {
                                            "Starting…"
                                        } else {
                                            "Start"
                                        },
                                        false,
                                    )
                                    .id(("toggle-tunnel", index))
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
                                    button("copy-tunnel-endpoint", "Copy", false)
                                        .id(("copy-tunnel-endpoint", index))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(tunnel) = this.network.tunnels.get(index) {
                                                cx.write_to_clipboard(
                                                    gpui::ClipboardItem::new_string(format!(
                                                        "127.0.0.1:{}",
                                                        tunnel.local_port
                                                    )),
                                                );
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    button("remove-tunnel", "Remove", false)
                                        .id(("remove-tunnel", index))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.network.remove_tunnel(index, cx);
                                        })),
                                ),
                        ),
                );
            }
        }
        root.child(table).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(ShellIcon::Info.sized(13., theme::muted()))
                .child("Tunnels listen on 127.0.0.1 only (loopback) and are not exposed to your network."),
        )
    }

    fn proxy_jump(&self, cx: &mut Context<Desktop>) -> Div {
        let mut root = header(
            ShellIcon::Layers,
            "ProxyJump",
            "Build a multi-hop SSH chain (ProxyJump) for secure access",
        );
        root = root.child(callout_box(
            ShellIcon::CheckCircle,
            theme::status_success(),
            theme::success_bg(),
            theme::status_success(),
            "Trust each hop",
            "Each hop has an independent trust decision. Unverified hops fail closed.",
        ));
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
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
                                .child("Jump host"),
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
                                .child("User"),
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
                                .child("Port"),
                        )
                        .children(self.jump_port.clone()),
                )
                .child(
                    button("add-jump-hop", "+ Add hop", false)
                        .on_click(cx.listener(|this, _, _, cx| this.network.add_jump_hop(cx))),
                )
                .child(
                    button("validate-jump-chain", "Validate chain", true).on_click(
                        cx.listener(|this, _, _, cx| this.network.validate_jump_chain(cx)),
                    ),
                ),
        );

        let mut list = panel();
        if self.jump_hops.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_4()
                    .text_size(px(13.))
                    .text_color(rgb(theme::muted()))
                    .child("No jump hops added yet."),
            );
        } else {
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
                                .font_family(MONO)
                                .text_size(px(12.))
                                .child(format!("{}@{}:{}", hop.user, hop.host, hop.port)),
                        )
                        .child(if trusted {
                            status_pill(
                                Some(ShellIcon::CheckCircle),
                                "Trusted",
                                theme::status_success(),
                                theme::success_bg(),
                                theme::border(),
                            )
                        } else {
                            status_pill(
                                Some(ShellIcon::AlertTriangle),
                                "Untrusted",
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
                            button("hop-remove", "Remove", false)
                                .id(("hop-remove", index))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.network.jump_hops.remove(index);
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        root = root.child(list);
        if let Some((msg, is_error)) = &self.jump_status {
            root = root.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(if *is_error {
                        theme::prod()
                    } else {
                        theme::status_success()
                    }))
                    .child(msg.clone()),
            );
        }
        root
    }

    fn diagnostics(&self, cx: &mut Context<Desktop>) -> Div {
        let mut root = header(
            ShellIcon::Activity,
            "Diagnostics",
            "Check name resolution, connectivity, and SSH reachability with redacted endpoints",
        );
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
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
                                .child("Host"),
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
                                .child("Port"),
                        )
                        .children(self.diag_port.clone()),
                )
                .child(
                    button(
                        "diag-prepare",
                        if self.diag_loading {
                            "Running…"
                        } else {
                            "Run diagnostics"
                        },
                        !self.diag_loading,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.network.prepare_diagnostics(cx))),
                )
                .when(self.diag_report.is_some(), |bar| {
                    bar.child(button("diag-clear", "Clear", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.network.diag_report = None;
                            this.network.diag_error = None;
                            this.network.reset_ai();
                            cx.notify();
                        },
                    )))
                }),
        );
        if self.diag_report.is_some() {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .child(
                        button(
                            "diag-explain-ai",
                            if self.diag_job.is_some() { "Cancel AI" } else { "Explain with AI" },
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
                            .child("On-device only. Share this redacted report with Apple Intelligence."),
                        DiagnosticsAiState::Loading => div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child("Preparing explanation…"),
                        DiagnosticsAiState::Cancelled => div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child("AI explanation cancelled."),
                        DiagnosticsAiState::Error(error) => div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::prod()))
                            .child(error.clone()),
                        DiagnosticsAiState::Ready(AiResponse::Explanation(text)) => div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::text()))
                            .child(format!("AI explanation · {text}")),
                        DiagnosticsAiState::Ready(_) => div().child("Unexpected AI reply."),
                    })),
            );
        }
        if let Some(err) = &self.diag_error {
            root = root.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::prod()))
                    .child(err.clone()),
            );
        }

        let endpoint_label = self
            .diag_report
            .as_ref()
            .map_or("No report prepared", Report::endpoint);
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
                        "Succeeded",
                        format!("{} ms", res.duration_ms),
                    ),
                    StageStatus::Failed(code) => (
                        ShellIcon::AlertTriangle,
                        theme::prod(),
                        theme::warning_bg(),
                        match code {
                            FailureCode::ResolutionFailed => "Resolution failed",
                            FailureCode::TcpTimeout => "TCP timeout",
                            FailureCode::TcpRefused => "TCP refused",
                            FailureCode::SshHandshakeFailed => "SSH handshake failed",
                            FailureCode::HostKeyRejected => "Host key rejected",
                            FailureCode::AuthenticationRejected => "Authentication rejected",
                            FailureCode::Cancelled => "Cancelled",
                        },
                        format!("{} ms", res.duration_ms),
                    ),
                },
                None => (
                    ShellIcon::Info,
                    theme::muted(),
                    theme::surface(),
                    "Not run",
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
                        .px_3()
                        .py_2()
                        .bg(rgb(theme::surface_elevated()))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child("Redacted endpoint"),
                        )
                        .child(
                            div()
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
            "Suggested next step",
            "Prepare a redacted report above, then verify the target service and port from your network (e.g., via an SSH tunnel or ProxyJump chain).",
        ))
    }
}

fn header(icon: ShellIcon, title: &'static str, description: &'static str) -> Div {
    div().flex().flex_col().gap_3().pb_3().child(
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(icon.sized(24., theme::accent()))
            .child(
                div().flex().flex_col().child(heading(title)).child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(description),
                ),
            ),
    )
}

impl Screen {
    fn serial_console(&self, cx: &mut Context<Desktop>) -> Div {
        header(
            ShellIcon::Terminal,
            "Serial ports",
            "Discovered macOS /dev/cu.* serial devices on this machine",
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_sm().text_color(rgb(theme::muted())).child(
                    match self.serial_ports.len() {
                        0 => "No USB serial devices detected in /dev.".to_owned(),
                        1 => "1 device detected".to_owned(),
                        count => format!("{count} devices detected"),
                    },
                ))
                .child(
                    button("serial-refresh", "Refresh ports", false).on_click(cx.listener(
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
        .child(
            panel()
                .p_3()
                .bg(rgb(theme::surface()))
                .border_color(rgb(theme::border()))
                .child(if self.serial_ports.is_empty() {
                    div()
                        .py_4()
                        .text_center()
                        .text_color(rgb(theme::muted()))
                        .child("Connect a USB-to-Serial adapter and click Refresh ports.")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(self.serial_ports.iter().enumerate().map(|(idx, port)| {
                            let selected =
                                self.selected_serial_port.as_deref() == Some(port.as_str());
                            let port_value = port.clone();
                            div()
                                .id(("serial-port", idx))
                                .tab_index(0)
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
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
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.network.selected_serial_port = Some(port_value.clone());
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .font_family(MONO)
                                        .text_size(px(13.))
                                        .child(port.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(theme::muted()))
                                        .child(if selected { "Selected" } else { "Available" }),
                                )
                        }))
                        .into_any_element()
                }),
        )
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
                            .font_family(MONO)
                            .text_size(px(12.))
                            .child(format!("$ {cmd}")),
                    )
                    .child(
                        button("serial-open", "Open serial in terminal", true).on_click(
                            cx.listener(|this, _, window, cx| {
                                #[cfg(target_os = "macos")]
                                this.open_serial_terminal(window, cx);
                            }),
                        ),
                    )
                    .child(
                        button("serial-copy-cmd", "Copy screen command", false).on_click(
                            cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(cmd.clone()));
                            }),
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
}
