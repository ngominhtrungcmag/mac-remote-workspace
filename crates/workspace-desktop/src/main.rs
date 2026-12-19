#[cfg(test)]
mod accessibility;
mod components;
mod files;
mod home;
mod library;
mod network;
mod rdp_launch;
mod replay;
mod settings;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod ssh_ui;
mod terminal_ui;
mod theme;
#[cfg(test)]
mod trust_fixture;
#[cfg(test)]
mod trust_ui;

#[cfg(test)]
mod trust_window {
    use super::{
        trust_fixture::*,
        trust_ui::{self, Generation, Panel},
    };
    use gpui::{App, Context, Entity, FocusHandle, Window, WindowOptions, div, prelude::*};
    use std::num::NonZeroU64;

    struct Fixture {
        panel: Panel,
        generation: Option<Generation>,
        state: Entity<State<'static>>,
        reject: FocusHandle,
        approve: FocusHandle,
    }

    fn presented(mismatch: bool) -> State<'static> {
        let endpoint = Endpoint::new("win-lab.example.test", 3389).unwrap();
        let pin = mismatch.then_some(Certificate {
            endpoint,
            fingerprint: [1; 32],
        });
        let mut state = State::new();
        let attempt = state
            .connect(endpoint, pin, TransportId(NonZeroU64::MIN))
            .unwrap();
        let result = state.apply(Event::Presented(Peer {
            attempt,
            fingerprint: [2; 32],
        }));
        assert_eq!(
            result,
            if mismatch {
                Err(TrustError::CertificateMismatch)
            } else {
                Ok(())
            }
        );
        state
    }

    // This window owns the entire fixture. No Desktop, shortcuts or PTY are mounted behind it.
    pub(super) fn open(cx: &mut App, mismatch: bool) {
        let bounds = gpui::Bounds::centered(
            None,
            gpui::size(gpui::px(920.), gpui::px(if mismatch { 440. } else { 320. })),
            cx,
        );
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                window_min_size: Some(bounds.size),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx: &mut Context<Fixture>| {
                    let state = cx.new(|_| State::new());
                    cx.observe_window_activation(window, |this, window, _| {
                        if !window.is_window_active()
                            && let Some(generation) = this.generation
                        {
                            this.panel.blur(generation);
                        }
                    })
                    .detach();
                    cx.observe_in(&state, window, |_, state, window, cx| {
                        if state.read(cx).snapshot().is_none() {
                            window.remove_window();
                        }
                    })
                    .detach();
                    let mut fixture = Fixture {
                        panel: Panel::default(),
                        generation: None,
                        state,
                        reject: cx.focus_handle(),
                        approve: cx.focus_handle(),
                    };
                    fixture.present(presented(mismatch), window, cx);
                    fixture
                })
            },
        )
        .unwrap();
        cx.activate(true);
    }

    impl Fixture {
        fn present(&mut self, next: State<'static>, window: &mut Window, cx: &mut Context<Self>) {
            let snapshot = next.snapshot();
            let generation = self.panel.open(&self.reject, &self.approve, window, cx);
            self.generation = Some(generation);
            self.state.update(cx, |state, _| *state = next);
            let view = cx.weak_entity();
            window.on_window_should_close(cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| this.close(generation, snapshot, window, cx));
                false
            });
            cx.notify();
        }

        fn close(
            &self,
            generation: Generation,
            snapshot: Option<TrustSnapshot<'static>>,
            window: &mut Window,
            cx: &mut App,
        ) {
            if Some(generation) != self.generation || snapshot != self.state.read(cx).snapshot() {
                return;
            }
            match snapshot {
                Some(TrustSnapshot::Awaiting { token, .. }) => {
                    self.panel.cancel(generation, &self.state, token, cx);
                }
                Some(TrustSnapshot::Blocked { .. }) if self.panel.dismiss(generation) => {
                    window.remove_window()
                }
                _ => {}
            }
        }
    }

    impl Render for Fixture {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let generation = self.generation.expect("trust challenge mounted");
            let snapshot = self.state.read(cx).snapshot();
            div()
                .size_full()
                .bg(gpui::rgb(super::BG))
                .occlude()
                .capture_key_down(cx.listener(
                    move |this, event: &gpui::KeyDownEvent, window, cx| {
                        if !matches!(event.keystroke.key.as_str(), "escape" | "tab") {
                            return;
                        }
                        cx.stop_propagation();
                        window.prevent_default();
                        if Some(generation) != this.generation || event.is_held {
                            return;
                        }
                        match event.keystroke.key.as_str() {
                            "tab" => {
                                let awaiting =
                                    matches!(snapshot, Some(TrustSnapshot::Awaiting { .. }));
                                window.focus(if awaiting && this.reject.is_focused(window) {
                                    &this.approve
                                } else {
                                    &this.reject
                                });
                            }
                            "escape" if !event.keystroke.modifiers.modified() => {
                                this.close(generation, snapshot, window, cx)
                            }
                            _ => {}
                        }
                    },
                ))
                .children(trust_ui::view(
                    &self.panel,
                    generation,
                    &self.state,
                    &self.reject,
                    &self.approve,
                    |window, _| window.remove_window(),
                    cx,
                ))
        }
    }

    #[test]
    fn fixture_has_no_approval_path_for_changed_certificates() {
        assert!(matches!(
            presented(false).snapshot(),
            Some(TrustSnapshot::Awaiting { .. })
        ));
        assert!(matches!(
            presented(true).snapshot(),
            Some(TrustSnapshot::Blocked { .. })
        ));
    }
}

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use components::{ShellIcon, button, heading, session_tab, sidebar_item};
use gpui::{
    App, Application, Bounds, Context, Div, EntityInputHandler, FocusHandle, FontWeight,
    KeyBinding, KeyDownEvent, Menu, MenuItem, ObjectFit, Pixels, Point, RenderImage, SharedString,
    Stateful, Task, UTF16Selection, Window, WindowBounds, WindowOptions, actions, canvas, div,
    prelude::*, px, rgb, size,
};
use replay::{FRAME_COUNT, HEIGHT, WIDTH};
use smol::channel::{Receiver, Sender};
use theme::{
    BG, BORDER, COLLAPSE_WIDTH, MUTED, SHELL_ACCENT, SIDEBAR_WIDTH, SURFACE, TAB_BOTTOM,
    TAB_HEIGHT, TEXT,
};
use workspace_core::terminal::{Snapshot, Status, Terminal};

actions!(
    workspace,
    [
        ShowTerminal,
        ShowReplay,
        SearchHosts,
        ShowSettings,
        NextControl,
        PreviousControl,
        LeaveTerminal,
        Quit
    ]
);

const TERMINAL_BG: u32 = 0x0b1013;
const FOCUS_TRAVERSAL_CONTEXT: &str = "!TerminalInput";

#[cfg(target_os = "macos")]
const MONO: &str = "Menlo";
#[cfg(target_os = "linux")]
const MONO: &str = "DejaVu Sans Mono";
#[cfg(target_os = "windows")]
const MONO: &str = "Consolas";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Home,
    Terminal,
    Files,
    Library,
    Settings,
    Replay,
    Network,
}

impl Tab {
    const PRIMARY: [Self; 3] = [Self::Home, Self::Library, Self::Files];
    const COUNT: usize = Self::Network as usize + 1;

    const SESSIONS: [Self; 2] = [Self::Terminal, Self::Replay];

    fn initial(smoke_replay: bool) -> Self {
        if smoke_replay {
            Self::Replay
        } else {
            Self::Home
        }
    }
}

fn sidebar_collapsed(width: Pixels, preference: Option<bool>) -> bool {
    preference.unwrap_or(width < px(COLLAPSE_WIDTH))
}

struct ReplayShutdown {
    cancel: Sender<()>,
    completion: RefCell<Option<Receiver<bool>>>,
    smoke_error: Cell<Option<&'static str>>,
}

impl ReplayShutdown {
    fn begin(&self) -> Option<impl Future<Output = bool> + use<>> {
        let completion = self.completion.borrow_mut().take()?;
        self.cancel.close();
        Some(async move { completion.recv().await == Ok(true) })
    }

    fn request_quit(&self, cx: &App) {
        let Some(reaped) = self.begin() else {
            return;
        };
        let smoke_error = self.smoke_error.get();
        cx.spawn(async move |cx| {
            if !reaped.await {
                eprintln!("{}", replay::REAP_FAILED);
                if smoke_error.is_some() {
                    std::process::exit(1);
                }
                return;
            }
            if let Some(error) = smoke_error {
                eprintln!("{error}");
                std::process::exit(1);
            }
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    }
}

struct Desktop {
    tab: Tab,
    home: home::Screen,
    files: files::Screen,
    network: network::Screen,
    settings: settings::Screen,
    library: library::Screen,
    sidebar_preference: Option<bool>,
    split_preview: bool,
    focus: FocusHandle,
    route_focus: [FocusHandle; Tab::COUNT],
    terminal_focus: FocusHandle,
    terminal: Option<Terminal>,
    terminal_watch: Option<Task<()>>,
    terminal_host: Option<String>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    ssh: Option<ssh_ui::Connection>,
    snapshot: Option<Snapshot>,
    preedit: Option<(Vec<u16>, Range<usize>)>,
    input_generation: Rc<Cell<u64>>,
    stopping: bool,
    closing: bool,
    error: Option<&'static str>,
    frames: Option<Result<Vec<Arc<RenderImage>>, &'static str>>,
    smoke_paint: Option<Sender<()>>,
    frame_index: usize,
    playback: Option<Task<()>>,
}

impl Desktop {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        smoke_replay: bool,
        shutdown: Rc<ReplayShutdown>,
        receive_frames: Receiver<Result<Vec<Arc<RenderImage>>, &'static str>>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let terminal_focus = cx.focus_handle();
        let input_generation = Rc::new(Cell::new(0));
        cx.on_blur(&terminal_focus, window, |this, _, cx| {
            this.invalidate_terminal_input();
            if this.preedit.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        let (painted_frame, paint_complete) = smol::channel::bounded(1);
        let replay_shutdown = shutdown.clone();
        cx.spawn_in(window, async move |view, cx| {
            let Ok(frames) = receive_frames.recv().await else {
                return;
            };
            let _ = view.update_in(cx, |this, window, cx| {
                let error = frames.as_ref().err().copied();
                this.frames = Some(frames);
                cx.notify();
                window.refresh();
                if smoke_replay {
                    if let Some(error) = error {
                        replay_shutdown.smoke_error.set(Some(error));
                        replay_shutdown.request_quit(cx);
                        return;
                    }
                    replay_shutdown
                        .smoke_error
                        .set(Some("The offline RDP replay did not present a frame."));
                    let executor = cx.background_executor().clone();
                    cx.spawn(async move |_, cx| {
                        let painted = smol::future::or(
                            async { paint_complete.recv().await.is_ok() },
                            async {
                                executor.timer(Duration::from_secs(12)).await;
                                false
                            },
                        )
                        .await;
                        if painted {
                            // Leave the painted card visible briefly before smoke shutdown.
                            executor.timer(Duration::from_millis(500)).await;
                            replay_shutdown.smoke_error.set(None);
                        }
                        let _ = cx.update(|cx| replay_shutdown.request_quit(cx));
                    })
                    .detach();
                }
            });
        })
        .detach();

        cx.on_app_quit(|this, cx| {
            this.home.cancel_rdp_launch();
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            this.ssh.take();
            let terminal = this.terminal.take();
            let executor = cx.background_executor().clone();
            async move {
                if let Some(terminal) = terminal {
                    terminal.stop();
                    while terminal.is_active() {
                        executor.timer(Duration::from_millis(10)).await;
                    }
                }
            }
        })
        .detach();

        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            shutdown.cancel.close();
            let terminal_stopping = view
                .update(cx, |this, cx| {
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    this.ssh.take();
                    this.invalidate_terminal_input();
                    if this
                        .terminal
                        .as_ref()
                        .is_some_and(|terminal| terminal.is_active())
                    {
                        this.closing = true;
                        this.stop(cx);
                        window.refresh();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if !terminal_stopping {
                shutdown.request_quit(cx);
            }
            false
        });

        let mut desktop = Self {
            tab: Tab::initial(smoke_replay),
            home: home::Screen::new(cx, smoke_replay),
            files: files::Screen::new(cx),
            network: network::Screen::default(),
            settings: if smoke_replay {
                settings::Screen::default()
            } else {
                settings::Screen::load(cx)
            },
            library: library::Screen::default(),
            sidebar_preference: None,
            split_preview: false,
            focus,
            route_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            terminal_focus,
            input_generation,
            terminal: None,
            terminal_watch: None,
            terminal_host: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            ssh: None,
            snapshot: None,
            preedit: None,
            stopping: false,
            closing: false,
            error: None,
            frames: None,
            smoke_paint: smoke_replay.then_some(painted_frame),
            frame_index: 0,
            playback: None,
        };
        if !smoke_replay {
            desktop.home.start_load(cx);
        }
        desktop
    }

    fn select(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.smoke_paint.is_some() {
            return;
        }
        if self.tab == Tab::Replay && tab != Tab::Replay {
            self.playback = None;
        }
        self.invalidate_terminal_input();
        self.tab = tab;
        if self.accepts_terminal_input() {
            window.focus(&self.terminal_focus);
        } else {
            window.focus(&self.route_focus[tab as usize]);
        }
        cx.notify();
    }

    fn search_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select(Tab::Home, window, cx);
        if self.tab == Tab::Home {
            self.home.focus_search(window);
        }
    }

    fn add_pc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.home.inventory_busy() {
            return;
        }
        self.select(Tab::Home, window, cx);
        self.home.open_pc_editor(None, window, cx);
    }

    fn edit_pc(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.home.inventory_busy() {
            return;
        }
        self.select(Tab::Home, window, cx);
        self.home.open_pc_editor(Some(id), window, cx);
    }

    fn launch_pc(&mut self, id: &str, cx: &mut Context<Self>) {
        self.home.launch_rdp(id, cx);
    }

    fn copy_pc_endpoint(&mut self, id: &str, cx: &mut Context<Self>) {
        self.home.copy_pc_endpoint(id, cx);
    }

    fn set_pc_favorite(
        &mut self,
        id: &str,
        favorite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.home.set_pc_favorite(id, favorite, window, cx);
    }

    fn reload_pcs(&mut self, cx: &mut Context<Self>) {
        self.home.reload(cx);
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .terminal
            .as_ref()
            .is_some_and(|terminal| terminal.is_active())
        {
            return;
        }
        match Terminal::start() {
            Ok(terminal) => self.attach_terminal(terminal, None, window, cx),
            Err(_) => {
                self.error = Some("Could not start the local terminal worker.");
                cx.notify();
            }
        }
    }

    fn attach_terminal(
        &mut self,
        terminal: Terminal,
        host: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.invalidate_terminal_input();
        self.terminal = Some(terminal);
        self.terminal_host = host;
        self.snapshot = None;
        self.preedit = None;
        self.stopping = false;
        if self.tab == Tab::Terminal {
            window.focus(&self.terminal_focus);
        }
        let executor = cx.background_executor().clone();
        self.terminal_watch = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                executor.timer(Duration::from_millis(33)).await;
                let any_active = view.update_in(cx, |this, window, cx| {
                    let Some(terminal) = &this.terminal else {
                        return false;
                    };
                    let revision = this.snapshot.as_ref().map_or(0, |state| state.revision);
                    if let Some(snapshot) = terminal.snapshot(revision) {
                        let active = snapshot.status.active();
                        this.snapshot = Some(snapshot);
                        if !active {
                            this.invalidate_terminal_input();
                            this.preedit = None;
                        }
                        if !active && this.closing {
                            window.dispatch_action(Box::new(Quit), cx);
                        }
                        cx.notify();
                        return active;
                    }
                    true
                });
                if !matches!(any_active, Ok(true)) {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.invalidate_terminal_input();
        if let Some(terminal) = &self.terminal {
            terminal.stop();
            self.stopping = true;
            self.preedit = None;
            cx.notify();
        }
    }

    fn clear_terminal(&mut self) {
        self.invalidate_terminal_input();
        self.terminal_watch = None;
        self.terminal = None;
        self.terminal_host = None;
        self.snapshot = None;
        self.preedit = None;
        self.error = None;
        self.stopping = false;
    }

    fn invalidate_terminal_input(&self) {
        self.input_generation
            .set(self.input_generation.get().wrapping_add(1));
    }

    fn terminal_input_token(&self) -> u64 {
        self.input_generation.get()
    }

    fn terminal_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.preedit.is_some()
            && event.keystroke.key == "escape"
            && !event.keystroke.modifiers.modified()
        {
            self.unmark_text(window, cx);
            cx.stop_propagation();
            return;
        }
        if self.preedit.is_some() || !self.accepts_terminal_input() {
            return;
        }
        let key = &event.keystroke;
        if key.modifiers.alt || key.modifiers.platform {
            return;
        }
        let ctrl_byte;
        let bytes: &[u8] = if key.modifiers.control {
            let [letter @ b'a'..=b'z'] = key.key.as_bytes() else {
                return;
            };
            ctrl_byte = [letter - b'a' + 1];
            &ctrl_byte[..]
        } else {
            match key.key.as_str() {
                "tab" if key.modifiers.shift => b"\x1b[Z",
                "tab" => b"\t",
                "enter" => b"\r",
                "backspace" => b"\x7f",
                "escape" => b"\x1b",
                "left" => b"\x1b[D",
                "right" => b"\x1b[C",
                "up" => b"\x1b[A",
                "down" => b"\x1b[B",
                "home" => b"\x1b[H",
                "end" => b"\x1b[F",
                "delete" => b"\x1b[3~",
                _ => return, // Printable text arrives through the platform input handler.
            }
        };
        self.send_terminal_input(bytes, cx);
        cx.stop_propagation();
    }

    fn accepts_terminal_input(&self) -> bool {
        self.tab == Tab::Terminal
            && !self.stopping
            && self
                .snapshot
                .as_ref()
                .is_some_and(|state| state.status == Status::Running)
    }

    fn send_terminal_input(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            self.error = terminal.send(bytes).err();
            cx.notify();
        }
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.playback.take().is_some() {
            return;
        }
        let executor = cx.background_executor().clone();
        self.playback = Some(cx.spawn(async move |view, cx| {
            loop {
                executor.timer(Duration::from_millis(500)).await;
                if view
                    .update(cx, |this, cx| {
                        this.frame_index = (this.frame_index + 1) % FRAME_COUNT;
                        if this.tab == Tab::Replay {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn status(&self) -> (SharedString, u32) {
        let status = self.snapshot.as_ref().map(|state| state.status);
        if self.terminal_host.is_some() {
            return match status {
                Some(Status::Starting | Status::Running) if self.stopping => {
                    ("Disconnecting…".into(), MUTED)
                }
                Some(Status::Running) => ("SSH client running".into(), TEXT),
                Some(Status::Exited(code)) => (format!("SSH client exited · {code}").into(), MUTED),
                Some(Status::Stopped) => ("SSH stopped".into(), MUTED),
                Some(Status::Failed(_)) => ("SSH client error".into(), 0xffabaa),
                _ => ("Starting SSH client…".into(), MUTED),
            };
        }
        match status {
            Some(Status::Starting | Status::Running) if self.stopping => {
                ("Stopping…".into(), MUTED)
            }
            Some(Status::Running) => ("Shell running".into(), 0x7de092),
            Some(Status::Starting) => ("Starting shell…".into(), MUTED),
            Some(Status::Exited(code)) => (format!("Shell exited · {code}").into(), MUTED),
            Some(Status::Stopped) => ("Shell stopped".into(), MUTED),
            Some(Status::Failed(_)) => ("Shell error".into(), 0xffabaa),
            None if self.terminal.is_some() => ("Starting shell…".into(), MUTED),
            None => ("Shell idle".into(), MUTED),
        }
    }

    fn route_button(&self, tab: Tab, compact: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, label, short) = match tab {
            Tab::Home => ("home-tab", "All hosts", "Hosts"),
            Tab::Terminal => ("terminal-tab", self.terminal_title(), ""),
            Tab::Files => ("files-tab", "Files", "Files"),
            Tab::Library => ("library-tab", "Remote desktops", "RDP"),
            Tab::Settings => ("settings-tab", "Settings", "Settings"),
            Tab::Network => ("network-tab", "Network", "Network"),
            Tab::Replay => ("replay-tab", "Offline replay · RDP", ""),
        };
        let selected = self.tab == tab;
        let item = if Tab::SESSIONS.contains(&tab) {
            session_tab(id, label, selected).h(px(TAB_HEIGHT)).ml_1()
        } else if compact {
            sidebar_item(id, short, selected)
                .px_0()
                .justify_center()
                .text_size(px(13.))
        } else {
            let icon = match tab {
                Tab::Home => ShellIcon::Terminal,
                Tab::Library => ShellIcon::Pc,
                Tab::Files => ShellIcon::Transfer,
                Tab::Network => ShellIcon::Network,
                Tab::Settings => ShellIcon::Settings,
                _ => unreachable!(),
            };
            let row = div()
                .flex()
                .flex_1()
                .items_center()
                .child(icon.sidebar().mr(px(17.)))
                .child(div().flex_1().child(label))
                .when(
                    tab == Tab::Library && self.home.load_state() == home::Load::Ready,
                    |row| {
                        row.child(
                            div()
                                .ml_auto()
                                .min_w(px(21.))
                                .px_1()
                                .rounded(px(6.))
                                .text_center()
                                .text_size(px(14.))
                                .line_height(px(19.))
                                .font_weight(FontWeight::MEDIUM)
                                .bg(rgb(SHELL_ACCENT))
                                .text_color(rgb(0x14162c))
                                .child(self.home.rdp_hosts().count().to_string()),
                        )
                    },
                );
            sidebar_item(id, row, selected)
        };
        item.track_focus(&self.route_focus[tab as usize])
            .on_click(cx.listener(move |this, _, window, cx| this.select(tab, window, cx)))
    }

    fn terminal_title(&self) -> &'static str {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.ssh.is_some() {
            return "SSH terminal";
        }
        if self.terminal_host.is_some() {
            "SSH terminal"
        } else {
            "Local terminal"
        }
    }

    fn sidebar(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(if compact { 80. } else { SIDEBAR_WIDTH }))
            .pt_2()
            .pb(px(if compact { 10. } else { 3. }))
            .px(px(if compact { 4. } else { 8. }))
            .gap(px(components::ROW_GAP))
            .bg(rgb(SURFACE))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .px(px(14.))
                    .pb(px(8.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child(if compact { "" } else { "WORKSPACE" }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap(px(components::ROW_GAP))
                    .children(
                        Tab::PRIMARY
                            .into_iter()
                            .map(|tab| self.route_button(tab, compact, cx)),
                    ),
            )
            .when(!compact && self.tab == Tab::Home, |sidebar| {
                sidebar.child(self.home.sidebar(cx))
            })
            .when(!compact && self.tab == Tab::Library, |sidebar| {
                sidebar.child(self.library.sidebar(&self.home, cx))
            })
            .child(self.route_button(Tab::Network, compact, cx))
            .child(
                div()
                    .mt_auto()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .pt_2()
                    .child(self.route_button(Tab::Settings, compact, cx)),
            )
    }

    fn replay_panel(&self, cx: &mut Context<Self>) -> Div {
        let panel = panel(
            "Frame replay",
            "Offline RDP test frames decoded by the local helper.",
        );
        let frames = match &self.frames {
            Some(Ok(frames)) => frames,
            Some(Err(error)) => {
                return panel.child(div().text_color(rgb(0xffabaa)).child(*error));
            }
            None => {
                return panel.child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("Loading offline replay…"),
                );
            }
        };
        let frame = frames[self.frame_index].clone();
        let smoke_paint = self.smoke_paint.clone();
        panel
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().text_sm().text_color(rgb(MUTED)).child(format!(
                        "{WIDTH} × {HEIGHT} · Frame {} of {FRAME_COUNT}",
                        self.frame_index + 1
                    )))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("next-frame", "Next frame", false).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.frame_index = (this.frame_index + 1) % FRAME_COUNT;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                button(
                                    "play-replay",
                                    if self.playback.is_some() {
                                        "Pause"
                                    } else {
                                        "Play"
                                    },
                                    true,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p_4()
                    .rounded_md()
                    .bg(rgb(TERMINAL_BG))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, _| {
                                if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                                    return;
                                }
                                let bounds = ObjectFit::Contain.get_bounds(bounds, frame.size(0));
                                match window.paint_image(
                                    bounds,
                                    Default::default(),
                                    frame,
                                    0,
                                    false,
                                ) {
                                    Ok(()) => {
                                        if let Some(painted) = smoke_paint {
                                            let _ = painted.try_send(());
                                        }
                                    }
                                    Err(_) => eprintln!("Could not paint the offline replay card."),
                                }
                            },
                        )
                        .size_full(),
                    ),
            )
    }
}

impl EntityInputHandler for Desktop {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let (text, _) = self.preedit.as_ref()?;
        let text = String::from_utf16(text.get(range.clone())?).ok()?;
        *adjusted = Some(range);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.accepts_terminal_input().then(|| UTF16Selection {
            range: self
                .preedit
                .as_ref()
                .map_or(0..0, |(_, range)| range.clone()),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.preedit.as_ref().map(|(text, _)| 0..text.len())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_terminal_input();
        self.preedit = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.terminal_focus.is_focused(window)
            || !self.accepts_terminal_input()
            || text.is_empty()
            || text.chars().any(char::is_control)
        {
            self.unmark_text(window, cx);
            return;
        }
        // AppKit can deliver another insertText before the next paint installs a handler.
        if self.preedit.take().is_some() {
            cx.notify();
        }
        self.send_terminal_input(text.as_bytes(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.terminal_focus.is_focused(window)
            || !self.accepts_terminal_input()
            || text.is_empty()
        {
            self.unmark_text(window, cx);
            return;
        }
        let text: Vec<_> = text.encode_utf16().collect();
        let end = text.len();
        let selection = selection
            .filter(|range| range.start <= range.end && range.end <= end)
            .unwrap_or(end..end);
        self.preedit = Some((text, selection));
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = sidebar_collapsed(window.viewport_size().width, self.sidebar_preference);
        div()
            .track_focus(&self.focus)
            .key_context("Workspace")
            .tab_group()
            .on_action(cx.listener(|this, _: &ShowTerminal, window, cx| {
                this.select(Tab::Terminal, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ShowReplay, window, cx| {
                    this.select(Tab::Replay, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &SearchHosts, window, cx| {
                this.search_hosts(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                this.select(Tab::Settings, window, cx);
            }))
            .on_action(|_: &NextControl, window, _| window.focus_next())
            .on_action(|_: &PreviousControl, window, _| window.focus_prev())
            .on_action(cx.listener(|this, _: &LeaveTerminal, window, _| {
                window.focus(&this.route_focus[Tab::Terminal as usize]);
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .h(px(40.))
                    .pl(px(if cfg!(target_os = "macos") { 84. } else { 12. }))
                    .pr_3()
                    .bg(rgb(SURFACE))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        button("toggle-sidebar", "MRW", false)
                            .w(px(112.))
                            .min_h(px(28.))
                            .h(px(28.))
                            .py_0()
                            .gap_2()
                            .rounded(px(5.))
                            .bg(rgb(0x1d222d))
                            .font_weight(FontWeight::NORMAL)
                            .child(if collapsed { "›" } else { "⌄" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sidebar_preference = Some(!collapsed);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .justify_center()
                            .px_3()
                            .when(window.viewport_size().width >= px(1100.), |bar| {
                                bar.pl(px(134.))
                            })
                            .child(
                                button("search-hosts", "Search hosts", false)
                                    .w_full()
                                    .max_w(px(490.))
                                    .min_h(px(30.))
                                    .h(px(30.))
                                    .py_0()
                                    .font_family(MONO)
                                    .font_weight(FontWeight::NORMAL)
                                    .bg(rgb(BG))
                                    .border_color(rgb(BORDER))
                                    .child(if cfg!(target_os = "macos") {
                                        "⌘K"
                                    } else {
                                        "Ctrl+Shift+K"
                                    })
                                    .gap_2()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.search_hosts(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .w(px(112.))
                            .window_control_area(gpui::WindowControlArea::Drag)
                            .text_color(rgb(MUTED))
                            .text_size(px(12.))
                            .child("LOCAL WORKSPACE"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(collapsed, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_end()
                                    .pt(px(3.))
                                    .bg(rgb(SURFACE))
                                    .gap_1()
                                    .px_2()
                                    .flex_shrink_0()
                                    .border_b_1()
                                    .border_color(rgb(BORDER))
                                    .when(!Tab::SESSIONS.contains(&self.tab), |tabs| {
                                        let title = match self.tab {
                                            Tab::Home => "Home",
                                            Tab::Files => "Files",
                                            Tab::Library => {
                                                return tabs
                                                    .child(components::library_caption(
                                                        "Remote desktops",
                                                    ))
                                                    .child(components::new_tab_slot());
                                            }
                                            Tab::Settings => "Settings",
                                            Tab::Network => "Network",
                                            _ => unreachable!(),
                                        };
                                        tabs.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .h(px(TAB_HEIGHT))
                                                .min_w(px(204.))
                                                .text_size(px(14.))
                                                .rounded_t_md()
                                                .px_3()
                                                .bg(rgb(TAB_BOTTOM))
                                                .border_t_2()
                                                .border_color(rgb(SHELL_ACCENT))
                                                .child(title),
                                        )
                                    })
                                    .children(
                                        Tab::SESSIONS
                                            .into_iter()
                                            .map(|tab| self.route_button(tab, false, cx)),
                                    )
                                    .when(
                                        self.tab != Tab::Terminal && self.terminal.is_some(),
                                        |tabs| {
                                            let (status, color) = self.status();
                                            tabs.child(
                                                div()
                                                    .text_sm()
                                                    .text_color(rgb(color))
                                                    .child(status),
                                            )
                                        },
                                    ),
                            )
                            .child(match self.tab {
                                Tab::Home => self.home.view(collapsed, cx),
                                Tab::Terminal => {
                                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                                    if let Some(ssh) = &self.ssh {
                                        ssh.view(cx)
                                    } else {
                                        terminal_ui::view(self, window, cx)
                                    }
                                    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                                    terminal_ui::view(self, window, cx)
                                }
                                Tab::Files => self.files.view(cx),
                                Tab::Library => self.library.view(&self.home, cx),
                                Tab::Settings => self.settings.view(cx),
                                Tab::Network => self.network.view(cx),
                                Tab::Replay => self.replay_panel(cx),
                            }),
                    ),
            )
    }
}

fn panel(title: &'static str, text: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_4()
        .p_5()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(heading(title))
                .child(div().text_sm().text_color(rgb(MUTED)).child(text)),
        )
}

fn main() {
    let smoke_replay = std::env::args_os().any(|arg| arg == "--smoke-replay");
    Application::new()
        .with_assets(components::ShellAssets)
        .run(move |cx: &mut App| {
            #[cfg(test)]
            if let Some(arg) = std::env::args_os()
                .find(|arg| arg == "--trust-fixture" || arg == "--mismatch-fixture")
            {
                return trust_window::open(cx, arg == "--mismatch-fixture");
            }
            let (cancel, cancelled) = smol::channel::bounded(1);
            let (complete, completion) = smol::channel::bounded(1);
            let (publish_frames, receive_frames) = smol::channel::bounded(1);
            let shutdown = Rc::new(ReplayShutdown {
                cancel,
                completion: RefCell::new(Some(completion)),
                smoke_error: Cell::new(
                    smoke_replay.then_some("The offline RDP replay quit before loading finished."),
                ),
            });
            let app_shutdown = shutdown.clone();
            cx.bind_keys([
                KeyBinding::new("secondary-1", ShowTerminal, None),
                KeyBinding::new("secondary-2", ShowReplay, None),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "secondary-k"
                    } else {
                        "secondary-shift-k"
                    },
                    SearchHosts,
                    None,
                ),
                KeyBinding::new("secondary-,", ShowSettings, None),
                KeyBinding::new("tab", NextControl, Some(FOCUS_TRAVERSAL_CONTEXT)),
                KeyBinding::new("shift-tab", PreviousControl, Some(FOCUS_TRAVERSAL_CONTEXT)),
                KeyBinding::new("shift-escape", LeaveTerminal, Some("TerminalInput")),
                KeyBinding::new("secondary-q", Quit, None),
            ]);
            cx.on_action(move |_: &Quit, cx| app_shutdown.request_quit(cx));
            cx.set_menus(vec![Menu {
                name: "Workspace".into(),
                items: vec![
                    MenuItem::action("Search Hosts", SearchHosts),
                    MenuItem::action("Settings", ShowSettings),
                    MenuItem::action("Terminal", ShowTerminal),
                    MenuItem::action("Frame Replay", ShowReplay),
                    MenuItem::separator(),
                    MenuItem::action("Quit Workspace", Quit),
                ],
            }]);
            let bounds = Bounds::centered(None, size(px(1060.), px(730.)), cx);
            let result = cx.open_window(
                WindowOptions {
                    #[cfg(target_os = "macos")]
                    titlebar: Some(gpui::TitlebarOptions {
                        title: None,
                        appears_transparent: true,
                        traffic_light_position: Some(gpui::point(px(15.), px(16.))),
                    }),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(690.), px(490.))),
                    ..Default::default()
                },
                |window, cx| {
                    window.set_window_title("Remote Workspace");
                    cx.new(|cx| Desktop::new(window, cx, smoke_replay, shutdown, receive_frames))
                },
            );
            if result.is_err() {
                eprintln!("Could not open the Workspace window.");
                std::process::exit(1);
            }
            cx.background_executor()
                .spawn(async move {
                    let frames = replay::load(cancelled).await;
                    let _ = complete.try_send(!matches!(frames, Err(replay::REAP_FAILED)));
                    let _ = publish_frames.try_send(frames);
                })
                .detach();
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use gpui::{KeyBindingContextPredicate, KeyContext};

    use super::{FOCUS_TRAVERSAL_CONTEXT, Tab, px, sidebar_collapsed};

    #[test]
    fn focus_traversal_yields_to_nested_terminal_input() {
        let predicate = KeyBindingContextPredicate::parse(FOCUS_TRAVERSAL_CONTEXT).unwrap();
        let contexts = [
            KeyContext::parse("Workspace").unwrap(),
            KeyContext::parse("TerminalInput").unwrap(),
        ];

        assert_eq!(predicate.depth_of(&[]), None);
        assert_eq!(predicate.depth_of(&contexts[..1]), Some(1));
        assert_eq!(predicate.depth_of(&contexts), None);
    }

    #[test]
    fn initial_tab_follows_replay_smoke_mode() {
        assert!(matches!(Tab::initial(false), Tab::Home));
        assert!(matches!(Tab::initial(true), Tab::Replay));
    }

    #[test]
    fn network_has_a_focus_slot_in_both_sidebar_layouts() {
        let mut focus_slots = [false; Tab::COUNT];
        for route in Tab::PRIMARY
            .into_iter()
            .chain([Tab::Network, Tab::Settings])
            .chain(Tab::SESSIONS)
        {
            assert!(!std::mem::replace(&mut focus_slots[route as usize], true));
        }
        assert!(focus_slots.into_iter().all(|present| present));
    }

    #[test]
    fn sidebar_uses_width_boundary_unless_preference_is_set() {
        assert!(sidebar_collapsed(px(959.), None));
        assert!(!sidebar_collapsed(px(960.), None));
        assert!(!sidebar_collapsed(px(959.), Some(false)));
        assert!(sidebar_collapsed(px(960.), Some(true)));
    }
}
