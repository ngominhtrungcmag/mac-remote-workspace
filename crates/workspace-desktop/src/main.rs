#[cfg(test)]
mod accessibility;
mod ai_ui;
mod component_gallery;
mod components;
mod duplicate;

// The contextual dock shares the SSH transport support boundary.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod session_dock;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod files;
#[cfg(target_os = "windows")]
#[path = "files_windows.rs"]
mod files;
mod home;
mod library;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod network;
#[cfg(target_os = "windows")]
#[path = "network_windows.rs"]
mod network;
mod rdp_launch;
#[cfg(target_os = "macos")]
mod rdp_session;
#[cfg(target_os = "macos")]
mod rdp_window;
mod replay;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod route;
mod session_persistence;
mod settings;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod ssh_ui;
#[cfg(target_os = "windows")]
mod ssh_ui {
    use super::{Desktop, home::Host};
    use gpui::{Context, Window};

    impl Desktop {
        pub(super) fn open_ssh(
            &mut self,
            _host: &Host,
            _window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            self.show_toast("SSH sessions are unavailable on Windows.", cx);
        }

        pub(super) fn show_ssh_setup(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

        pub(super) fn pending_ssh_label(&self) -> Option<String> {
            None
        }

        pub(super) fn visible_setup_generation(&self) -> Option<u64> {
            None
        }
    }
}
mod panes;
mod terminal_ui;
mod theme;
#[cfg(test)]
mod trust_fixture;
#[cfg(test)]
mod trust_ui;
#[cfg(target_os = "macos")]
mod updater;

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
                .bg(gpui::rgb(super::theme::bg()))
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

use components::{
    ShellIcon, button, count_badge, focus_ring, heading, sidebar_item, sidebar_section_label,
};
use gpui::{
    App, Application, Bounds, Context, Div, EntityInputHandler, FocusHandle, FontWeight,
    KeyBinding, KeyDownEvent, Menu, MenuItem, ObjectFit, Pixels, Point, PromptButton, PromptLevel,
    RenderImage, ScrollHandle, SharedString, Stateful, Task, UTF16Selection, Window, WindowBounds,
    WindowOptions, actions, canvas, div, prelude::*, px, rgb, size,
};
use replay::{FRAME_COUNT, HEIGHT, WIDTH};
use smol::channel::{Receiver, Sender};
use theme::{COLLAPSE_WIDTH, SIDEBAR_COLLAPSED_WIDTH, SIDEBAR_WIDTH, t};
use workspace_core::{
    quick_connect,
    terminal::{Status, Terminal},
};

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
const DIGIT_ROUTE_CONTEXT: Option<&str> = if cfg!(target_os = "macos") {
    Some("!SessionTabs")
} else {
    None
};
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
    const PRIMARY: [Self; 4] = [Self::Home, Self::Library, Self::Files, Self::Network];
    const COUNT: usize = Self::Network as usize + 1;

    const SESSIONS: [Self; 1] = [Self::Terminal];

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

struct RestoredSession {
    metadata: session_persistence::SessionMetadata,
}

const DEFAULT_PALETTE_SNIPPETS: [(&str, &str); 3] = [
    ("Check nginx status", "systemctl status nginx --no-pager"),
    ("Disk & memory summary", "df -h && free -h"),
    ("Tail system journal", "journalctl -n 50 --no-pager"),
];

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct UserSnippet {
    label: String,
    command: String,
}

const MAX_SNIPPETS: usize = 100;

fn snippets_path() -> Option<std::path::PathBuf> {
    dirs::data_dir().map(|dir| dir.join("Remote Workspace Rust").join("snippets.json"))
}
fn default_snippets() -> Vec<UserSnippet> {
    DEFAULT_PALETTE_SNIPPETS
        .into_iter()
        .map(|(label, command)| UserSnippet {
            label: label.into(),
            command: command.into(),
        })
        .collect()
}
fn validate_snippets(snippets: &[UserSnippet]) -> Result<(), &'static str> {
    if snippets.len() > MAX_SNIPPETS {
        return Err("Snippet limit reached (100). Delete a snippet before adding another.");
    }
    validate_snippet_text(snippets)
}

fn validate_snippet_text(snippets: &[UserSnippet]) -> Result<(), &'static str> {
    if snippets.iter().any(|snippet| {
        snippet.label.len() > 120
            || snippet.command.len() > 8192
            || snippet.label.chars().any(char::is_control)
            || snippet.command.chars().any(char::is_control)
    }) {
        return Err("The snippets file contains invalid snippet text.");
    }
    Ok(())
}

fn load_snippets_from(path: &std::path::Path) -> Result<Vec<UserSnippet>, &'static str> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(default_snippets()),
        Err(_) => return Err("Could not read snippets. The existing file was kept."),
    };
    let snippets: Vec<UserSnippet> = serde_json::from_str(&text)
        .map_err(|_| "The snippets file is invalid JSON. The existing file was kept.")?;
    validate_snippet_text(&snippets)?;
    Ok(snippets)
}

fn load_snippets() -> Result<Vec<UserSnippet>, &'static str> {
    snippets_path().map_or_else(|| Ok(default_snippets()), |path| load_snippets_from(&path))
}

fn save_snippets_to(path: &std::path::Path, snippets: &[UserSnippet]) -> Result<(), &'static str> {
    validate_snippets(snippets)?;
    let parent = path
        .parent()
        .ok_or("Could not determine the snippets directory.")?;
    std::fs::create_dir_all(parent).map_err(|_| "Could not create the snippets directory.")?;
    // Refuse to replace unreadable, corrupt, or legacy over-limit data, even
    // if it changed since the app opened. The existing file remains recoverable.
    validate_snippets(&load_snippets_from(path)?)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .map_err(|_| "Could not create the snippets temporary file.")?;
    serde_json::to_writer(&mut file, snippets).map_err(|_| "Could not write snippets.")?;
    file.as_file()
        .sync_all()
        .map_err(|_| "Could not flush snippets.")?;
    file.persist(path)
        .map_err(|_| "Could not replace snippets atomically.")?;
    Ok(())
}

fn save_snippets(snippets: &[UserSnippet]) -> Result<(), &'static str> {
    snippets_path().map_or(Err("Could not determine the snippets location."), |path| {
        save_snippets_to(&path, snippets)
    })
}

struct Desktop {
    tab: Tab,
    home: home::Screen,
    files: files::Screen,
    network: network::Screen,
    settings: settings::Screen,
    #[cfg(target_os = "macos")]
    updater: updater::Updater,
    library: library::Screen,
    sidebar_preference: Option<bool>,
    palette_open: bool,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    session_side_panel_open: bool,
    terminal_inspector_open: bool,
    palette_selected: Option<PaletteItem>,
    palette_last_query: String,
    palette_scroll: ScrollHandle,
    palette_return_focus: Option<FocusHandle>,
    palette_scope: FocusHandle,
    palette_query: gpui::Entity<home::Input>,
    palette_snippet: Option<usize>,
    palette_snippet_label: Option<gpui::Entity<home::Input>>,
    palette_snippet_command: Option<gpui::Entity<home::Input>>,
    palette_snippet_params: Vec<(String, gpui::Entity<home::Input>)>,
    palette_run_after_confirm: bool,
    palette_notice: Option<&'static str>,
    snippets: Vec<UserSnippet>,
    snippets_persistence_blocked: Option<&'static str>,
    toast: Option<String>,
    toast_generation: u64,
    restored_open: bool,
    restored_sessions: Vec<RestoredSession>,
    focus: FocusHandle,
    route_focus: [FocusHandle; Tab::COUNT],
    terminal_focus: FocusHandle,
    repeat_owner: Option<(u64, String)>,
    sessions: terminal_ui::Tabs<terminal_ui::Session>,
    panes: panes::Panes,
    /// Workers of closed tabs, awaited on quit.
    retiring: Vec<terminal_ui::Probe>,
    terminal_watch: Option<Task<()>>,
    /// The tab a running-session close prompt is open for.
    confirming_close: Option<u64>,
    /// The session the command palette was opened over.
    palette_session: Option<u64>,
    /// The pending SSH setup is on screen instead of the selected tab.
    ssh_shown: bool,
    terminal_ai: ai_ui::TerminalPanel,
    quick_host: Option<home::Host>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    ssh: Option<ssh_ui::Connection>,
    preedit: Option<(Vec<u16>, Range<usize>)>,
    closing: bool,
    error: Option<&'static str>,
    frames: Option<Result<Vec<Arc<RenderImage>>, &'static str>>,
    smoke_paint: Option<Sender<()>>,
    frame_index: usize,
    playback: Option<Task<()>>,
}

fn terminal_unobscured(palette_open: bool, restored_open: bool) -> bool {
    !palette_open && !restored_open
}

// A key can keep repeating across a pane switch without a new key-down.
fn owns_terminal_repeat(
    owner: &mut Option<(u64, String)>,
    token: u64,
    key: &str,
    held: bool,
) -> bool {
    if !held {
        *owner = Some((token, key.to_owned()));
        return true;
    }
    owner
        .as_ref()
        .is_some_and(|(generation, pressed)| *generation == token && pressed == key)
}

fn foreground_attachment(show: bool, selected: Option<u64>, unobscured: bool) -> bool {
    unobscured && (show || selected.is_none())
}

fn terminal_ime_allowed(focused: bool, accepts_input: bool, pending_paste: bool) -> bool {
    focused && accepts_input && !pending_paste
}

impl Desktop {
    fn localized(&self, english: &'static str, vietnamese: &'static str) -> &'static str {
        if self.settings.is_vietnamese() {
            vietnamese
        } else {
            english
        }
    }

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
            this.terminal_ai = Default::default();
            this.network.reset_ai();
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            this.network.stop_tunnels();
            this.save_restored_sessions();
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            this.ssh.take();
            let running = this.stop_all_terminals();
            terminal_ui::wait_stopped(running, cx.background_executor().clone())
        })
        .detach();

        let view = cx.weak_entity();
        let close_shutdown = shutdown.clone();
        window.on_window_should_close(cx, move |window, cx| {
            close_shutdown.cancel.close();
            let terminal_stopping = view
                .update(cx, |this, cx| this.begin_quit(&close_shutdown, window, cx))
                .unwrap_or(false);
            if !terminal_stopping {
                close_shutdown.request_quit(cx);
            }
            false
        });

        let palette_query = cx.new(|cx| {
            home::Input::new(
                "Search hosts, actions or SSH endpoints",
                String::new(),
                512,
                cx,
            )
            .with_placeholder_vi("Tìm máy chủ, thao tác hoặc địa chỉ SSH")
        });
        cx.observe(&palette_query, |desktop, query, cx| {
            // Focus, selection and marked-text updates also notify this entity.
            // Reset only for a genuinely different query, not for a caret move.
            let raw_query = query.read(cx).value.clone();
            if desktop.palette_last_query != raw_query {
                desktop.palette_last_query = raw_query;
                desktop.palette_selected = desktop.palette_items(cx).into_iter().next();
                desktop
                    .palette_scroll
                    .set_offset(gpui::point(px(0.), px(0.)));
            }
            cx.notify();
        })
        .detach();
        let (snippets, snippets_error) = match load_snippets() {
            Ok(snippets) if snippets.len() > MAX_SNIPPETS => (
                snippets,
                Some(
                    "The legacy snippet file has more than 100 entries. It is read-only; back it up and reduce it to 100 entries before restarting.",
                ),
            ),
            Ok(snippets) => (snippets, None),
            Err(error) => (default_snippets(), Some(error)),
        };

        let mut desktop = Self {
            tab: Tab::initial(smoke_replay),
            home: home::Screen::new(cx, smoke_replay),
            files: files::Screen::new(cx),
            network: network::Screen::new(cx),
            settings: if smoke_replay {
                settings::Screen::default()
            } else {
                settings::Screen::load(cx)
            },
            #[cfg(target_os = "macos")]
            updater: if smoke_replay {
                Default::default()
            } else {
                updater::Updater::start(cx, shutdown.clone())
            },
            library: library::Screen::new(cx),
            sidebar_preference: None,
            palette_open: false,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            session_side_panel_open: false,
            terminal_inspector_open: false,
            palette_selected: None,
            palette_last_query: String::new(),
            palette_scroll: ScrollHandle::new(),
            palette_return_focus: None,
            palette_scope: cx.focus_handle(),
            palette_query,
            palette_snippet: None,
            palette_snippet_label: None,
            palette_snippet_command: None,
            palette_snippet_params: Vec::new(),
            palette_run_after_confirm: false,
            palette_notice: None,
            snippets,
            snippets_persistence_blocked: snippets_error,
            toast: None,
            toast_generation: 0,
            restored_open: false,
            restored_sessions: session_persistence::load()
                .into_iter()
                .map(|metadata| RestoredSession { metadata })
                .collect(),
            focus,
            route_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            terminal_focus,
            repeat_owner: None,
            sessions: Default::default(),
            panes: Default::default(),
            retiring: Vec::new(),
            terminal_watch: None,
            confirming_close: None,
            palette_session: None,
            ssh_shown: false,
            terminal_ai: Default::default(),
            quick_host: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            ssh: None,
            preedit: None,
            closing: false,
            error: snippets_error,
            frames: None,
            smoke_paint: smoke_replay.then_some(painted_frame),
            frame_index: 0,
            playback: None,
        };
        if !smoke_replay {
            desktop.home.sync_recent_ssh(&desktop.restored_sessions);
            desktop.home.start_load(window, cx);
        }
        desktop
    }

    /// Stop every session before quitting. True when the quit is deferred until
    /// they have exited; GPUI's own quit observers only get 100 ms.
    fn begin_quit(
        &mut self,
        shutdown: &Rc<ReplayShutdown>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.closing {
            return true;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.ssh.take();
        self.network.reset_ai();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.network.stop_tunnels();
        self.save_restored_sessions();
        let running = self.stop_all_terminals();
        if running.is_empty() {
            return false;
        }
        self.closing = true;
        let shutdown = shutdown.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |_, cx| {
            terminal_ui::wait_stopped(running, executor).await;
            let _ = cx.update(|cx| shutdown.request_quit(cx));
        })
        .detach();
        window.refresh();
        true
    }

    fn select(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.smoke_paint.is_some() {
            return;
        }
        if self.tab == Tab::Replay && tab != Tab::Replay {
            self.playback = None;
        }
        self.invalidate_terminal_input();
        if self.tab != tab {
            self.home.close_menus();
            self.terminal_ai = Default::default();
            self.network.reset_ai();
        }
        self.tab = tab;
        if self.accepts_terminal_input() {
            window.focus(&self.terminal_focus);
        } else {
            window.focus(&self.route_focus[tab as usize]);
        }
        cx.notify();
    }

    fn keep_palette_focus(&self, window: &mut Window, cx: &Context<Self>) {
        if self.palette_open && !self.palette_scope.contains_focused(window, cx) {
            window.focus(&self.palette_query.read(cx).focus);
        }
    }

    fn dismiss_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.clear_snippet_selection();
        if let Some(previous) = self.palette_return_focus.take() {
            window.focus(&previous);
        } else {
            window.focus(&self.route_focus[self.tab as usize]);
        }
        cx.notify();
    }

    fn search_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.home.close_menus();
        if self.smoke_paint.is_some() {
            return;
        }
        if self.palette_open {
            self.dismiss_palette(window, cx);
            return;
        }
        self.restored_open = false;
        self.palette_open = true;
        self.palette_return_focus = window.focused(cx);
        self.palette_session = self.sessions.selected();
        self.clear_snippet_selection();
        self.palette_notice = None;
        self.palette_query.update(cx, |input, cx| {
            input.prefill(String::new());
            cx.notify();
        });
        self.palette_last_query.clear();
        self.palette_selected = self.palette_items(cx).into_iter().next();
        self.palette_scroll.set_offset(gpui::point(px(0.), px(0.)));
        let focus = self.palette_query.read(cx).focus.clone();
        window.focus(&focus);
        cx.notify();
    }

    fn connect_host(&mut self, host: &home::Host, window: &mut Window, cx: &mut Context<Self>) {
        match host.profile.protocol {
            home::Protocol::Ssh => {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                self.open_saved_ssh(host, window, cx);
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                self.open_ssh(host, window, cx);
            }
            home::Protocol::Rdp => {
                if cfg!(target_os = "macos") {
                    self.launch_pc(&host.id, cx);
                } else {
                    self.copy_pc_endpoint(&host.id, cx);
                }
            }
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
        self.settings
            .record_activity("RDP", "Remote desktop", "Requested");
        self.home.launch_rdp(id, cx);
    }

    fn show_toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.toast_generation = self.toast_generation.wrapping_add(1);
        let generation = self.toast_generation;
        self.toast = Some(message.into());
        cx.notify();
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2500))
                .await;
            let _ = view.update(cx, |desktop, cx| {
                if desktop.toast_generation == generation {
                    desktop.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn copy_pc_endpoint(&mut self, id: &str, cx: &mut Context<Self>) {
        self.settings
            .record_activity("RDP", "Endpoint copied", "Clipboard");
        self.home.copy_pc_endpoint(id, cx);
        self.show_toast("RDP endpoint copied", cx);
    }

    fn open_quick_connect(
        &mut self,
        target: quick_connect::QuickConnect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let address = target.host.clone();
        let port = target.port;
        let host = home::Host {
            options: Default::default(),
            id: format!("quick-{address}-{port}"),
            revision: 0,
            favorite: false,
            profile: home::Profile {
                name: address.clone(),
                address,
                port,
                protocol: home::Protocol::Ssh,
                environment: home::Environment::Development,
                tags: String::new(),
            },
        };
        self.quick_host = Some(host.clone());
        #[cfg(target_os = "windows")]
        self.open_ssh(&host, window, cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.open_ssh(&host, window, cx)
            && let Some(connection) = self.ssh.as_ref()
        {
            connection.username.update(cx, |input, cx| {
                input.value = target.user.unwrap_or_default();
                cx.notify();
            });
        }
    }

    fn open_files_for_host(
        &mut self,
        host: &home::Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.files
            .prefill_from_host(host, ssh_ui::preferred_ssh_user(host).as_deref(), cx);
        #[cfg(target_os = "windows")]
        let _ = host;
        self.select(Tab::Files, window, cx);
    }

    fn open_tunnel_for_host(
        &mut self,
        host: &home::Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.network.set_tunnel_host(&host.id);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.network.prefill_tunnel_with_user(
            &host.profile.address,
            host.profile.port,
            ssh_ui::preferred_ssh_user(host).as_deref(),
            cx,
        );
        #[cfg(target_os = "windows")]
        self.network
            .prefill_tunnel(&host.profile.address, host.profile.port, cx);
        self.select(Tab::Network, window, cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn remember_ssh_session(
        &mut self,
        label: String,
        address: String,
        port: u16,
        user: String,
        cx: &mut Context<Self>,
    ) {
        let row = session_persistence::SessionMetadata {
            label,
            address,
            port,
            user,
        };
        let mut rows = self
            .restored_sessions
            .iter()
            .map(|item| item.metadata.clone())
            .collect::<Vec<_>>();
        match session_persistence::upsert(&mut rows, row) {
            Ok(()) => {
                self.restored_sessions = rows
                    .into_iter()
                    .map(|metadata| RestoredSession { metadata })
                    .collect();
                self.home.sync_recent_ssh(&self.restored_sessions);
            }
            Err(error) => {
                self.show_toast(error, cx);
            }
        }
        cx.notify();
    }

    fn save_restored_sessions(&self) {
        let rows = self
            .restored_sessions
            .iter()
            .map(|item| item.metadata.clone())
            .collect::<Vec<_>>();
        let _ = session_persistence::save(&rows);
    }

    fn reconnect_restored(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.restored_sessions.get(index) else {
            return;
        };
        let metadata = item.metadata.clone();
        let host = home::Host {
            options: Default::default(),
            id: format!("restored-{}-{}", metadata.address, metadata.port),
            revision: 0,
            favorite: false,
            profile: home::Profile {
                name: metadata.label.clone(),
                address: metadata.address.clone(),
                port: metadata.port,
                protocol: home::Protocol::Ssh,
                environment: home::Environment::Development,
                tags: String::new(),
            },
        };
        #[cfg(target_os = "windows")]
        self.open_ssh(&host, window, cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.open_ssh(&host, window, cx)
            && let Some(connection) = self.ssh.as_ref()
        {
            connection.username.update(cx, |input, cx| {
                input.value = metadata.user;
                cx.notify();
            });
        }
    }

    fn discard_restored(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.restored_sessions.len() {
            return;
        }
        self.restored_sessions.remove(index);
        self.home.sync_recent_ssh(&self.restored_sessions);
        let rows = self
            .restored_sessions
            .iter()
            .map(|item| item.metadata.clone())
            .collect::<Vec<_>>();
        if let Err(error) = session_persistence::save(&rows) {
            self.show_toast(error, cx);
        }
        cx.notify();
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

    fn reload_pcs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.home.reload(window, cx);
    }

    fn watch_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        self.terminal_watch = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                executor.timer(Duration::from_millis(33)).await;
                let any_active = view.update(cx, |this, cx| this.refresh_terminals(cx));
                if !matches!(any_active, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn refresh_terminals(&mut self, cx: &mut Context<Self>) -> bool {
        let tick = terminal_ui::poll_visible(&mut self.sessions, &self.panes);
        if tick.selected_ended {
            self.terminal_ai = Default::default();
            self.invalidate_terminal_input();
            self.preedit = None;
        }
        if tick.changed {
            cx.notify();
        }
        tick.active
    }

    /// Reset everything that was tied to the previously selected session.
    fn show_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.terminal_ai = Default::default();
        self.preedit = None;
        self.invalidate_terminal_input();
        self.refresh_terminals(cx);
        if self.terminal_can_take_focus() {
            window.focus(&self.terminal_focus);
        }
        cx.notify();
    }

    fn switch_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.sessions.get(id).is_none() {
            return;
        }
        // Keep an in-progress native composition attached to its original shell.
        if self.preedit.is_some() && self.sessions.selected() != Some(id) {
            self.show_toast(
                t(
                    "Finish typing or press Esc before switching terminals.",
                    "Hoàn tất nhập hoặc nhấn Esc trước khi đổi terminal.",
                ),
                cx,
            );
            return;
        }
        if self.sessions.selected() != Some(id)
            && let Some(previous) = self.sessions.current_mut()
        {
            previous.leave();
        }
        self.sessions.select(id);
        self.ssh_shown = false;
        self.show_selected(window, cx);
    }

    /// Close acts on the given tab only, and asks first while it is still running.
    fn request_close(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(id) else {
            return;
        };
        if !session.terminal.is_active() {
            self.close_terminal(id, window, cx);
            return;
        }
        if self.confirming_close.is_some() {
            return;
        }
        self.confirming_close = Some(id);
        let name = session.name();
        let (level, message) = if session.production() {
            (
                PromptLevel::Critical,
                if self.settings.is_vietnamese() {
                    format!("PRODUCTION: đóng phiên đang chạy trên {name}?")
                } else {
                    format!("PRODUCTION: close the running session on {name}?")
                },
            )
        } else {
            (
                PromptLevel::Warning,
                if self.settings.is_vietnamese() {
                    format!("Đóng phiên đang chạy: {name}?")
                } else {
                    format!("Close the running session: {name}?")
                },
            )
        };
        let answer = window.prompt(
            level,
            &message,
            Some(self.localized("The session will be stopped.", "Phiên sẽ bị dừng.")),
            &[
                PromptButton::cancel(self.localized("Cancel", "Hủy")),
                PromptButton::ok(self.localized("Close session", "Đóng phiên")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let answer = answer.await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.confirming_close = None;
                if answer == Ok(1) {
                    this.close_terminal(id, window, cx);
                }
            });
        })
        .detach();
    }

    /// A pending SSH connection is never touched here: it has no tab yet.
    fn close_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let was_selected = self.sessions.selected() == Some(id);
        let Some(session) = self.sessions.close_pane(id, &mut self.panes) else {
            return;
        };
        session.terminal.stop();
        self.retiring.retain(|active| active());
        self.retiring.push(Box::new(session.terminal.activity()));
        if was_selected {
            self.show_selected(window, cx);
        } else if self.tab == Tab::Terminal
            && terminal_unobscured(self.palette_open, self.restored_open)
        {
            // The clicked close button is gone; without a focus, tab keys and typing are lost.
            window.focus(if self.ssh_visible() {
                &self.focus
            } else {
                &self.terminal_focus
            });
        }
        cx.notify();
    }

    fn close_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match terminal_ui::close_target(self.ssh_visible(), self.sessions.selected()) {
            terminal_ui::CloseTarget::PendingSsh => {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                {
                    self.ssh = None;
                }
                self.ssh_shown = false;
                self.show_selected(window, cx);
            }
            terminal_ui::CloseTarget::Session(id) => self.request_close(id, window, cx),
            terminal_ui::CloseTarget::Nothing => {}
        }
    }

    fn run_tab_command(
        &mut self,
        command: terminal_ui::TabCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use terminal_ui::TabCommand;
        let target = match command {
            TabCommand::New => return self.start(window, cx),
            TabCommand::Close => return self.close_shown(window, cx),
            TabCommand::Nth(number) => self.sessions.nth(number),
            TabCommand::Cycle { back } => self.sessions.cycle(back),
        };
        if let Some(id) = target {
            self.switch_terminal(id, window, cx);
        }
    }

    fn retry_session(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.sessions.get(id).is_none() {
            return;
        }
        // The session's own host, never whatever is selected on the Home screen.
        if let Some(host) = terminal_ui::retry_target(&self.sessions, id) {
            self.open_ssh(&host, window, cx);
        } else {
            self.close_terminal(id, window, cx);
            self.select(Tab::Home, window, cx);
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Terminal::start() {
            Ok(terminal) => {
                self.settings
                    .record_activity("Local terminal", "Shell started", "Running");
                self.attach_terminal(terminal_ui::Session::new(terminal, None), true, window, cx)
            }
            Err(_) => {
                self.settings
                    .record_activity("Local terminal", "Shell start", "Failed");
                self.error = Some("Could not start the local terminal worker.");
                cx.notify();
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn open_serial_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.network.selected_serial_path() else {
            self.show_toast("Select a serial device first", cx);
            return;
        };
        if self.ssh.is_some() {
            self.show_toast("Finish the SSH connection before opening serial", cx);
            return;
        }
        match Terminal::start_serial(&path) {
            Ok(terminal) => {
                let host = Some(format!("Serial · {path}"));
                self.attach_terminal(terminal_ui::Session::new(terminal, host), true, window, cx)
            }
            Err(error) => self.show_toast(format!("Could not open serial port: {error}"), cx),
        }
    }

    /// Adds a tab. A late arrival passes `show = false` so it cannot take over typing.
    fn attach_terminal(
        &mut self,
        session: terminal_ui::Session,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Dropping the session stops it: nothing new may start while quitting.
        if self.closing {
            return;
        }
        // Tabs::push selects the first session even when an overlay keeps focus.
        let show = foreground_attachment(
            show,
            self.sessions.selected(),
            terminal_unobscured(self.palette_open, self.restored_open),
        );
        if show && let Some(previous) = self.sessions.current_mut() {
            previous.leave();
        }
        self.sessions.push(session, show);
        self.watch_terminals(window, cx);
        if show {
            self.ssh_shown = false;
            self.show_selected(window, cx);
        }
        cx.notify();
    }

    fn stop(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        session.terminal.stop();
        session.stopping = true;
        session.view.pending = None;
        let name = session.host.clone();
        if self.sessions.selected() == Some(id) {
            self.terminal_ai = Default::default();
            self.invalidate_terminal_input();
            self.preedit = None;
        }
        self.settings.record_activity(
            name.as_deref().unwrap_or("Local terminal"),
            "Session stopped",
            "Stopping",
        );
        cx.notify();
    }

    fn stop_all_terminals(&mut self) -> Vec<terminal_ui::Probe> {
        self.terminal_ai = Default::default();
        self.invalidate_terminal_input();
        self.preedit = None;
        terminal_ui::stop_all(&mut self.sessions, &mut self.retiring)
    }

    fn ssh_visible(&self) -> bool {
        self.ssh_shown && self.has_ssh_session()
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn has_ssh_session(&self) -> bool {
        self.ssh.is_some()
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn has_ssh_session(&self) -> bool {
        false
    }

    fn run_confirmed_snippet(
        &mut self,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette_open = false;
        let input = match workspace_core::snippets::terminal_input(&command) {
            Ok(input) => input,
            Err(message) => {
                self.show_toast(message, cx);
                return;
            }
        };
        if self.sessions.selected() != self.palette_session {
            self.show_toast(
                self.localized(
                    "The active terminal changed. Run the snippet again.",
                    "Terminal đang chọn đã đổi. Hãy chạy lại đoạn lệnh.",
                ),
                cx,
            );
            return;
        }
        if self.sessions.current().is_some_and(|s| s.host.is_some()) || self.has_ssh_session() {
            self.show_toast(
                "Close the SSH session before opening a local terminal for this snippet",
                cx,
            );
            return;
        }
        if let Some(session) = self.sessions.current()
            && session.terminal.is_active()
        {
            match session.terminal.send(&input) {
                Ok(()) => self.select(Tab::Terminal, window, cx),
                Err(message) => self.show_toast(format!("Could not send snippet: {message}"), cx),
            }
            return;
        }
        match Terminal::start() {
            Ok(terminal) => {
                if let Err(message) = terminal.send(&input) {
                    terminal.stop();
                    self.show_toast(format!("Could not send snippet: {message}"), cx);
                    return;
                }
                self.attach_terminal(terminal_ui::Session::new(terminal, None), true, window, cx);
            }
            Err(error) => self.show_toast(format!("Could not start terminal: {error}"), cx),
        }
    }

    fn invalidate_terminal_input(&self) {
        self.sessions.invalidate_input();
    }

    fn terminal_input_token(&self) -> u64 {
        self.sessions.input.get()
    }

    fn terminal_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.terminal_input_token();
        if !owns_terminal_repeat(
            &mut self.repeat_owner,
            token,
            &event.keystroke.key,
            event.is_held,
        ) {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if self.preedit.is_some()
            && event.keystroke.key == "escape"
            && !event.keystroke.modifiers.modified()
        {
            self.unmark_text(window, cx);
            cx.stop_propagation();
            return;
        }
        if self.preedit.is_some() {
            return;
        }
        let key = &event.keystroke;
        if terminal_ui::find_shortcut(key) && self.sessions.current().is_some() {
            self.open_terminal_find(window, cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let shortcut = key.modifiers.platform
            || (cfg!(any(target_os = "linux", target_os = "windows"))
                && key.modifiers.control
                && key.modifiers.shift);
        if shortcut && matches!(key.key.as_str(), "c" | "v") {
            if key.key == "c" {
                self.copy_selection(cx);
            } else if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.paste_clipboard(text, false, cx);
            }
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if let Some(session) = self.sessions.current_mut()
            && session.view.pending.is_some()
        {
            if key.key == "escape" {
                session.view.pending = None;
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        if key.modifiers.platform {
            return;
        }
        if key.modifiers.shift && matches!(key.key.as_str(), "pageup" | "pagedown") {
            let Some(snapshot) = self.sessions.current().and_then(|s| s.snapshot.as_ref()) else {
                return;
            };
            let page = isize::from(snapshot.size.0 as i16);
            self.scroll_terminal(if key.key == "pageup" { page } else { -page }, cx);
            cx.stop_propagation();
            return;
        }
        if !self.accepts_terminal_input() {
            return;
        }
        let Some(bytes) = workspace_core::terminal::encode_key(
            &key.key,
            self.sessions
                .current()
                .is_some_and(|s| s.terminal.application_cursor()),
            key.modifiers.control,
            key.modifiers.alt,
            key.modifiers.shift,
        ) else {
            return;
        };
        self.send_terminal_input(&bytes, cx);
        window.prevent_default();
        cx.stop_propagation();
    }

    fn terminal_can_take_focus(&self) -> bool {
        self.tab == Tab::Terminal
            && !self.ssh_visible()
            && terminal_unobscured(self.palette_open, self.restored_open)
    }

    fn accepts_terminal_input(&self) -> bool {
        self.terminal_can_take_focus()
            && self.sessions.current().is_some_and(|session| {
                !session.stopping
                    && session
                        .snapshot
                        .as_ref()
                        .is_some_and(|state| state.status == Status::Running)
            })
    }

    fn accepts_terminal_ime(&self, window: &Window) -> bool {
        terminal_ime_allowed(
            self.terminal_focus.is_focused(window),
            self.accepts_terminal_input(),
            self.sessions
                .current()
                .is_some_and(|s| s.view.pending.is_some()),
        )
    }

    fn send_terminal_input(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.terminal_ai.invalidate_preview();
        if let Some(session) = self.sessions.current_mut() {
            session.view.clear_selection();
            session.view.pending = None;
            session.error = session.terminal.send(bytes).err();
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
        let session = self.sessions.current();
        let status = session.and_then(|s| s.snapshot.as_ref().map(|state| state.status));
        let stopping = session.is_some_and(|s| s.stopping);
        if session.is_some_and(|s| s.host.is_some()) {
            return match status {
                Some(Status::Starting | Status::Running) if stopping => (
                    t("Disconnecting…", "Đang ngắt kết nối…").into(),
                    theme::muted(),
                ),
                Some(Status::Running) => (
                    t("SSH connected", "SSH đang kết nối").into(),
                    theme::status_success(),
                ),
                Some(Status::Exited(code)) => (
                    if theme::is_vi() {
                        format!("SSH đã thoát · {code}")
                    } else {
                        format!("SSH exited · {code}")
                    }
                    .into(),
                    theme::muted(),
                ),
                Some(Status::Stopped) => (t("SSH stopped", "SSH đã dừng").into(), theme::muted()),
                Some(Status::Failed(_)) => (
                    t("SSH client error", "Lỗi phiên SSH").into(),
                    theme::status_danger(),
                ),
                _ => (
                    t("Starting SSH…", "Đang khởi tạo SSH…").into(),
                    theme::muted(),
                ),
            };
        }
        match status {
            Some(Status::Starting | Status::Running) if stopping => {
                (t("Stopping…", "Đang dừng…").into(), theme::muted())
            }
            Some(Status::Running) => (
                t("Shell running", "Shell đang chạy").into(),
                theme::status_success(),
            ),
            Some(Status::Starting) => (
                t("Starting shell…", "Đang mở shell…").into(),
                theme::muted(),
            ),
            Some(Status::Exited(code)) => (
                if theme::is_vi() {
                    format!("Shell đã thoát · {code}")
                } else {
                    format!("Shell exited · {code}")
                }
                .into(),
                theme::muted(),
            ),
            Some(Status::Stopped) => (t("Shell stopped", "Shell đã dừng").into(), theme::muted()),
            Some(Status::Failed(_)) => {
                (t("Shell error", "Lỗi shell").into(), theme::status_danger())
            }
            None if session.is_some() => (
                t("Starting shell…", "Đang mở shell…").into(),
                theme::muted(),
            ),
            None => (t("Shell idle", "Shell chờ").into(), theme::muted()),
        }
    }

    fn route_button(&self, tab: Tab, compact: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, label, icon) = match tab {
            Tab::Home => (
                "home-tab",
                self.localized("All hosts", "Tất cả máy chủ"),
                ShellIcon::Server,
            ),
            Tab::Terminal => ("terminal-tab", self.terminal_title(), ShellIcon::Terminal),
            Tab::Files => (
                "files-tab",
                self.localized("Files", "Tệp"),
                ShellIcon::Transfer,
            ),
            Tab::Library => (
                "library-tab",
                self.localized("Remote desktops", "Máy tính từ xa"),
                ShellIcon::Pc,
            ),
            Tab::Settings => (
                "settings-tab",
                self.localized("Settings", "Cài đặt"),
                ShellIcon::Settings,
            ),
            Tab::Network => (
                "network-tab",
                self.localized("Network", "Mạng"),
                ShellIcon::Network,
            ),
            Tab::Replay => (
                "replay-tab",
                self.localized("Offline replay", "Phát lại ngoại tuyến"),
                ShellIcon::Activity,
            ),
        };
        let selected = self.tab == tab;
        let item = if compact {
            sidebar_item(
                id,
                icon.sized(
                    18.,
                    if selected {
                        theme::accent()
                    } else {
                        theme::text()
                    },
                ),
                selected,
            )
            .w(px(40.))
            .h(px(40.))
            .min_h(px(40.))
            .px_0()
            .justify_center()
        } else {
            let ready = self.home.load_state() == home::Load::Ready;
            let terminal_active = self.sessions.iter().any(|(_, s)| s.status.active());
            let row = div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .min_w_0()
                        .child(icon.sized(
                            16.,
                            if selected {
                                theme::accent()
                            } else {
                                theme::muted()
                            },
                        ))
                        .child(div().truncate().child(label)),
                )
                .when(tab == Tab::Home && ready, |row| {
                    row.child(count_badge(
                        self.home.all_hosts_count().to_string(),
                        selected,
                    ))
                })
                .when(tab == Tab::Library && ready, |row| {
                    row.child(count_badge(
                        self.home.rdp_hosts().count().to_string(),
                        selected,
                    ))
                })
                .when(tab == Tab::Terminal && terminal_active, |row| {
                    row.child(
                        div()
                            .size(px(7.))
                            .rounded(px(999.))
                            .bg(rgb(theme::status_success())),
                    )
                });
            sidebar_item(id, row, selected)
        };
        item.track_focus(&self.route_focus[tab as usize])
            .on_click(cx.listener(move |this, _, window, cx| this.select(tab, window, cx)))
    }

    fn terminal_title(&self) -> &'static str {
        if self.ssh_visible() || self.sessions.current().is_some_and(|s| s.host.is_some()) {
            t("SSH terminal", "Terminal SSH")
        } else {
            t("Local terminal", "Terminal cục bộ")
        }
    }

    fn sidebar(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let base = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(if compact {
                SIDEBAR_COLLAPSED_WIDTH
            } else {
                SIDEBAR_WIDTH
            }))
            .bg(rgb(theme::surface()))
            .border_r_1()
            .border_color(rgb(theme::border()));

        if compact {
            return base
                .items_center()
                .py_2()
                .gap(px(components::ROW_GAP))
                .children(
                    Tab::PRIMARY
                        .into_iter()
                        .map(|tab| self.route_button(tab, true, cx)),
                )
                .child(div().h(px(1.)).w(px(32.)).my_1().bg(rgb(theme::border())))
                .children(
                    Tab::SESSIONS
                        .into_iter()
                        .map(|tab| self.route_button(tab, true, cx)),
                )
                .child(
                    div()
                        .mt_auto()
                        .pt_2()
                        .border_t_1()
                        .border_color(rgb(theme::border()))
                        .child(self.route_button(Tab::Settings, true, cx)),
                );
        }

        base.px(px(8.))
            .py_2()
            .gap(px(components::ROW_GAP))
            .child(sidebar_section_label(t("Workspace", "Không gian làm việc")).pt(px(4.)))
            .children(
                Tab::PRIMARY
                    .into_iter()
                    .map(|tab| self.route_button(tab, false, cx)),
            )
            .child(sidebar_section_label(t("Sessions", "Phiên làm việc")))
            .children(
                Tab::SESSIONS
                    .into_iter()
                    .map(|tab| self.route_button(tab, false, cx)),
            )
            .child(match self.tab {
                Tab::Home => div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(self.home.sidebar(cx))
                    .into_any_element(),
                Tab::Library => div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(self.library.sidebar(&self.home, cx))
                    .into_any_element(),
                _ => div().flex_1().into_any_element(),
            })
            .child(
                div()
                    .mt_auto()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .child(self.route_button(Tab::Settings, false, cx)),
            )
    }

    fn replay_panel(&self, cx: &mut Context<Self>) -> Div {
        let panel = panel(
            t("Offline replay", "Phát lại ngoại tuyến"),
            t(
                "Offline RDP test frames decoded by the local helper.",
                "Khung hình kiểm thử RDP ngoại tuyến do trình hỗ trợ cục bộ giải mã.",
            ),
        );
        let frames = match &self.frames {
            Some(Ok(frames)) => frames,
            Some(Err(error)) => {
                return panel.child(div().text_color(rgb(theme::status_danger())).child(*error));
            }
            None => {
                return panel.child(div().text_color(rgb(theme::muted())).child(t(
                    "Loading offline replay…",
                    "Đang tải bản phát lại ngoại tuyến…",
                )));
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
                    .child(div().text_sm().text_color(rgb(theme::muted())).child(
                        if theme::is_vi() {
                            format!(
                                "{WIDTH} × {HEIGHT} · Khung {} / {FRAME_COUNT}",
                                self.frame_index + 1
                            )
                        } else {
                            format!(
                                "{WIDTH} × {HEIGHT} · Frame {} of {FRAME_COUNT}",
                                self.frame_index + 1
                            )
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("next-frame", t("Next frame", "Khung tiếp"), false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.frame_index = (this.frame_index + 1) % FRAME_COUNT;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                button(
                                    "play-replay",
                                    if self.playback.is_some() {
                                        t("Pause", "Tạm dừng")
                                    } else {
                                        t("Play", "Phát")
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
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p_4()
                    .rounded_md()
                    .bg(rgb(TERMINAL_BG))
                    .border_1()
                    .border_color(rgb(theme::border()))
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
                        .flex_1()
                        .min_h_0()
                        .w_full(),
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
        if !self.accepts_terminal_ime(window)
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
        if !self.accepts_terminal_ime(window) || text.is_empty() {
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
        let is_dark = match self.settings.theme_mode() {
            theme::ThemeMode::Dark => true,
            theme::ThemeMode::Light => false,
            theme::ThemeMode::System => matches!(
                window.appearance(),
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            ),
        };
        theme::set_runtime_theme(is_dark, self.settings.accent_color());
        theme::set_runtime_locale(self.settings.is_vietnamese());
        theme::set_runtime_focus_ring(self.settings.focus_ring_enabled());

        #[cfg(target_os = "macos")]
        if self.updater.preparing_restart() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(theme::bg()))
                .text_color(rgb(theme::text()))
                .child(t("Preparing to restart…", "Đang chuẩn bị khởi động lại…"));
        }

        let collapsed = sidebar_collapsed(window.viewport_size().width, self.sidebar_preference);
        let setup_generation = self.visible_setup_generation();
        let mut root = div()
            .relative()
            .track_focus(&self.focus)
            .key_context(if self.tab == Tab::Terminal {
                "Workspace SessionTabs"
            } else {
                "Workspace"
            })
            .tab_group()
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if this.tab == Tab::Terminal
                    && !this.palette_open
                    && !this.restored_open
                    && let Some(command) =
                        terminal_ui::tab_command(&event.keystroke, cfg!(target_os = "macos"))
                {
                    // Auto-repeat must not close or open a row of tabs.
                    if !event.is_held
                        && (command != terminal_ui::TabCommand::Close
                            || this.visible_setup_generation() == setup_generation)
                    {
                        this.run_tab_command(command, window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if this.accepts_terminal_input() {
                    return;
                }
                let key = event.keystroke.key.as_str();
                let unmodified = !event.keystroke.modifiers.modified();
                if key == "escape" && unmodified {
                    if this.palette_open {
                        if this.palette_has_marked_text(cx) {
                            return;
                        }
                        if this.palette_snippet.is_some() {
                            this.clear_snippet_selection();
                            let focus = this.palette_query.read(cx).focus.clone();
                            window.focus(&focus);
                        } else {
                            this.dismiss_palette(window, cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.restored_open {
                        this.restored_open = false;
                        window.focus(&this.route_focus[this.tab as usize]);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.files.has_marked_text(cx) {
                        return;
                    }
                    if this.files.dismiss_safety_dialog(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if this.home.has_marked_text(cx) {
                        return;
                    }
                    match this.home.dismiss_overlay(window, cx) {
                        home::DismissOutcome::ReturnToLibrary => {
                            this.select(Tab::Library, window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        home::DismissOutcome::Dismissed | home::DismissOutcome::KeptOpen => {
                            cx.stop_propagation();
                            return;
                        }
                        home::DismissOutcome::None => {}
                    }
                    return;
                }
                if this.palette_open && unmodified {
                    let search_focused = this.palette_query.read(cx).focus.is_focused(window);
                    let items = this.palette_items(cx);
                    let selected = palette_selection_index(&items, this.palette_selected.as_ref());
                    match palette_key_action(
                        search_focused,
                        this.palette_has_marked_text(cx),
                        this.palette_snippet.is_some(),
                        event.is_held,
                        key,
                        selected,
                    ) {
                        PaletteKeyAction::Move(delta) => {
                            if let Some(index) = palette_step(selected, items.len(), delta) {
                                this.palette_selected = items.get(index).cloned();
                                this.palette_scroll
                                    .scroll_to_item(palette_scroll_index(&items, index));
                            }
                            cx.notify();
                        }
                        PaletteKeyAction::Activate(index) => {
                            if let Some(item) = items.get(index).cloned() {
                                this.execute_palette_item(item, window, cx);
                            }
                        }
                        PaletteKeyAction::Suppress => {}
                        PaletteKeyAction::Ignore => return,
                    }
                    cx.stop_propagation();
                    window.prevent_default();
                    return;
                }
                if !this.restored_open
                    && !this.files.has_safety_dialog()
                    && !this.home.has_overlay()
                    && unmodified
                {
                    match this.tab {
                        Tab::Home => match list_key_action(
                            this.home.list_or_search_focused(window),
                            this.home.search_has_marked_text(cx),
                            this.home.selected_host().is_some(),
                            key,
                        ) {
                            ListKeyAction::Move(delta) => {
                                this.home.move_selection(delta);
                                cx.stop_propagation();
                                window.prevent_default();
                                cx.notify();
                            }
                            ListKeyAction::ActivateSelected => {
                                if let Some(host) = this.home.selected_host().cloned() {
                                    this.connect_host(&host, window, cx);
                                    cx.stop_propagation();
                                    window.prevent_default();
                                }
                            }
                            ListKeyAction::Ignore => {}
                        },
                        Tab::Library => match list_key_action(
                            this.library.list_focused(window),
                            false,
                            this.library.selected_host_id(&this.home).is_some(),
                            key,
                        ) {
                            ListKeyAction::Move(delta) => {
                                this.library.move_selection(&this.home, delta);
                                cx.stop_propagation();
                                window.prevent_default();
                                cx.notify();
                            }
                            ListKeyAction::ActivateSelected => {
                                if let Some(id) = this.library.selected_host_id(&this.home)
                                    && !this.home.inventory_busy()
                                {
                                    if cfg!(target_os = "macos") {
                                        this.launch_pc(&id, cx);
                                    } else {
                                        this.copy_pc_endpoint(&id, cx);
                                    }
                                    cx.stop_propagation();
                                    window.prevent_default();
                                }
                            }
                            ListKeyAction::Ignore => {}
                        },
                        _ => {}
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &ShowTerminal, window, cx| {
                if !this.palette_open {
                    this.select(Tab::Terminal, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowReplay, window, cx| {
                if !this.palette_open {
                    this.select(Tab::Replay, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SearchHosts, window, cx| {
                this.search_hosts(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                if !this.palette_open {
                    this.select(Tab::Settings, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextControl, window, cx| {
                window.focus_next();
                this.keep_palette_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousControl, window, cx| {
                window.focus_prev();
                this.keep_palette_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &LeaveTerminal, window, _| {
                window.focus(&this.route_focus[Tab::Terminal as usize]);
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .h(px(42.))
                    .pl(px(if cfg!(target_os = "macos") { 84. } else { 12. }))
                    .pr_3()
                    .bg(rgb(theme::surface()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                button("toggle-sidebar", "", false)
                                    .w(px(28.))
                                    .min_h(px(28.))
                                    .h(px(28.))
                                    .px_0()
                                    .py_0()
                                    .child(ShellIcon::Split.sized(15., theme::muted()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.sidebar_preference = Some(!collapsed);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .window_control_area(gpui::WindowControlArea::Drag)
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(ShellIcon::BrandLogo.sized(16., theme::text()))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme::text()))
                                            .child("Remote Workspace"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .justify_center()
                            .px_4()
                            .window_control_area(gpui::WindowControlArea::Drag)
                            .child(
                                button("search-hosts", "", false)
                                    .w_full()
                                    .max_w(px(420.))
                                    .min_h(px(28.))
                                    .h(px(28.))
                                    .px_3()
                                    .py_0()
                                    .justify_between()
                                    .bg(rgb(theme::bg()))
                                    .border_color(rgb(theme::border()))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_color(rgb(theme::muted()))
                                            .font_weight(FontWeight::NORMAL)
                                            .child(ShellIcon::Search.sized(13., theme::muted()))
                                            .child(self.localized(
                                                "Find hosts & actions",
                                                "Tìm máy chủ & thao tác",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .px(px(4.))
                                            .py(px(2.))
                                            .rounded(px(4.))
                                            .bg(rgb(theme::muted_pill_bg()))
                                            .font_family(MONO)
                                            .text_size(px(11.))
                                            .text_color(rgb(theme::muted()))
                                            .child(if cfg!(target_os = "macos") {
                                                "⌘K"
                                            } else {
                                                "Ctrl+Shift+K"
                                            }),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.search_hosts(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(self.sessions.current().is_some(), |right| {
                                let (status, color) = self.status();
                                right.child(
                                    button("titlebar-terminal-status", "", false)
                                        .min_h(px(28.))
                                        .h(px(28.))
                                        .py_0()
                                        .gap(px(6.))
                                        .child(div().size(px(7.)).rounded(px(999.)).bg(rgb(color)))
                                        .child(div().text_size(px(12.)).child(status))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.select(Tab::Terminal, window, cx);
                                        })),
                                )
                            })
                            .child({
                                let sessions_fg = if self.restored_open {
                                    theme::button_selected_fg()
                                } else {
                                    theme::muted()
                                };
                                button("open-restored-sessions", "", self.restored_open)
                                    .min_h(px(28.))
                                    .h(px(28.))
                                    .py_0()
                                    .gap(px(6.))
                                    .child(ShellIcon::History.sized(14., sessions_fg))
                                    .child(self.localized("Sessions", "Phiên"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.palette_open = false;
                                        this.restored_open = !this.restored_open;
                                        if this.restored_open {
                                            this.invalidate_terminal_input();
                                            this.preedit = None;
                                            window.focus(&this.route_focus[this.tab as usize]);
                                        }
                                        cx.notify();
                                    }))
                            }),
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
                            .child(match self.tab {
                                Tab::Home => self.home.view(collapsed, cx),
                                Tab::Terminal => {
                                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                                    if let Some(ssh) = self.ssh.as_ref().filter(|_| self.ssh_shown)
                                    {
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_h_0()
                                            .p_2()
                                            .child(terminal_ui::terminal_tabs(self, cx))
                                            .child(ssh.view(cx))
                                    } else {
                                        let term = terminal_ui::view(self, window, cx);
                                        if self.session_side_panel_open {
                                            let bottom = session_dock::bottom_layout(
                                                f32::from(window.viewport_size().width),
                                                collapsed,
                                            );
                                            div()
                                                .flex()
                                                .flex_1()
                                                .min_h_0()
                                                .min_w_0()
                                                .when(bottom, |el| el.flex_col())
                                                .when(!bottom, |el| el.flex_row())
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .min_h_0()
                                                        .child(term),
                                                )
                                                .child(session_dock::view(self, bottom, cx))
                                        } else {
                                            term
                                        }
                                    }
                                    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                                    terminal_ui::view(self, window, cx)
                                }
                                Tab::Files => self.files.view(self.home.all_hosts_slice(), cx),
                                Tab::Library => self.library.view(&self.home, collapsed, cx),
                                Tab::Settings => self.settings.view(
                                    &self.home,
                                    #[cfg(target_os = "macos")]
                                    &self.updater,
                                    cx,
                                ),
                                Tab::Network => self.network.view(cx),
                                Tab::Replay => self
                                    .replay_panel(cx)
                                    .track_focus(&self.route_focus[Tab::Replay as usize]),
                            })
                            .child({
                                let (status, color) = self.status();
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .flex_shrink_0()
                                    .h(px(24.))
                                    .px(px(12.))
                                    .border_t_1()
                                    .border_color(rgb(theme::border()))
                                    .bg(rgb(theme::surface()))
                                    .text_size(px(11.))
                                    .text_color(rgb(theme::muted()))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(ShellIcon::Lock.sized(11., theme::muted()))
                                            .child(self.localized(
                                                "Local-first · Encrypted transports",
                                                "Ưu tiên cục bộ · Kết nối mã hóa",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(div().text_color(rgb(color)).child(status))
                                            .child("·")
                                            .child(t("⌘, Settings", "⌘, Cài đặt")),
                                    )
                            }),
                    ),
            );
        if self.palette_open {
            root = root.child(self.palette_modal(window, cx));
        }
        if self.restored_open {
            root = root.child(self.restored_modal(cx));
        }
        if let Some(message) = &self.toast {
            root = root.child(
                div()
                    .absolute()
                    .right(px(16.))
                    .bottom(px(34.))
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::accent()))
                    .bg(rgb(theme::surface_elevated()))
                    .text_color(rgb(theme::text()))
                    .child(message.clone()),
            );
        }
        root
    }
}

impl Desktop {
    fn clear_snippet_selection(&mut self) {
        self.palette_snippet = None;
        self.palette_snippet_label = None;
        self.palette_snippet_command = None;
        self.palette_snippet_params.clear();
    }

    fn sync_snippet_params(&mut self, template: &str, cx: &mut Context<Self>) {
        let Ok(names) = workspace_core::snippets::parameters(template) else {
            self.palette_snippet_params.clear();
            return;
        };
        let mut next = Vec::with_capacity(names.len());
        for name in names {
            if let Some((_, existing)) = self
                .palette_snippet_params
                .iter()
                .find(|(existing_name, _)| existing_name == &name)
            {
                next.push((name, existing.clone()));
            } else {
                let input =
                    cx.new(|cx| home::Input::new("Enter parameter value", String::new(), 512, cx));
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                next.push((name, input));
            }
        }
        self.palette_snippet_params = next;
    }

    fn select_snippet(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(snippet) = self.snippets.get(index).cloned() else {
            self.clear_snippet_selection();
            return;
        };
        self.palette_snippet = Some(index);
        self.palette_notice = None;
        let label_input = cx.new(|cx| home::Input::new("Snippet label", snippet.label, 120, cx));
        let cmd_input =
            cx.new(|cx| home::Input::new("Command template", snippet.command.clone(), 4096, cx));
        cx.observe(&label_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&cmd_input, |this, input, cx| {
            let template = input.read(cx).value.clone();
            this.sync_snippet_params(&template, cx);
            cx.notify();
        })
        .detach();
        self.palette_snippet_label = Some(label_input);
        self.palette_snippet_command = Some(cmd_input);
        self.palette_snippet_params.clear();
        self.sync_snippet_params(&snippet.command, cx);
        cx.notify();
    }

    fn save_selected_snippet(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(error) = self.snippets_persistence_blocked {
            self.show_toast(error, cx);
            return;
        }
        let (Some(label_input), Some(cmd_input)) =
            (&self.palette_snippet_label, &self.palette_snippet_command)
        else {
            return;
        };
        let label = label_input.read(cx).value.trim().to_owned();
        let command = cmd_input.read(cx).value.trim().to_owned();
        if label.is_empty() || workspace_core::snippets::parameters(&command).is_err() {
            self.show_toast("Enter a snippet label and valid {{param}} template.", cx);
            return;
        }
        if self.snippets.get(index).is_none() {
            return;
        }
        let mut updated = self.snippets.clone();
        updated[index] = UserSnippet {
            label,
            command: command.clone(),
        };
        match save_snippets(&updated) {
            Ok(()) => {
                self.snippets = updated;
                self.sync_snippet_params(&command, cx);
                self.show_toast("Snippet saved", cx);
            }
            Err(error) => self.show_toast(error, cx),
        }
    }

    fn add_snippet(&mut self, cx: &mut Context<Self>) {
        if let Some(error) = self.snippets_persistence_blocked {
            self.show_toast(error, cx);
            return;
        }
        if self.snippets.len() >= MAX_SNIPPETS {
            self.show_toast(
                "Snippet limit reached (100). Delete a snippet before adding another.",
                cx,
            );
            return;
        }
        let mut updated = self.snippets.clone();
        updated.push(UserSnippet {
            label: "New snippet".into(),
            command: "echo {{value}}".into(),
        });
        match save_snippets(&updated) {
            Ok(()) => {
                self.snippets = updated;
                self.select_snippet(self.snippets.len() - 1, cx);
            }
            Err(error) => self.show_toast(error, cx),
        }
    }

    fn delete_snippet(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(error) = self.snippets_persistence_blocked {
            self.show_toast(error, cx);
            return;
        }
        if self.snippets.len() <= 1 || index >= self.snippets.len() {
            return;
        }
        let mut updated = self.snippets.clone();
        updated.remove(index);
        match save_snippets(&updated) {
            Ok(()) => {
                self.snippets = updated;
                self.clear_snippet_selection();
                cx.notify();
            }
            Err(error) => self.show_toast(error, cx),
        }
    }

    fn palette_commands() -> &'static [(
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        PaletteAction,
    )] {
        const COMMANDS: &[(&str, &str, &str, &str, PaletteAction)] = &[
            (
                "cmd-hosts",
                "All hosts inventory",
                "Danh sách máy chủ",
                "",
                PaletteAction::Tab(Tab::Home),
            ),
            (
                "cmd-library",
                "Remote desktops",
                "Máy tính từ xa",
                "",
                PaletteAction::Tab(Tab::Library),
            ),
            (
                "cmd-terminal",
                "SSH / Local terminal",
                "Terminal SSH / cục bộ",
                if cfg!(target_os = "macos") {
                    "⌘1"
                } else {
                    "Ctrl+1"
                },
                PaletteAction::Tab(Tab::Terminal),
            ),
            (
                "cmd-files",
                "SFTP file manager",
                "Trình quản lý tệp SFTP",
                "",
                PaletteAction::Tab(Tab::Files),
            ),
            (
                "cmd-network",
                "Network · RDP, Tunnels, ProxyJump & Diagnostics",
                "Mạng · RDP, Đường hầm, ProxyJump & Chẩn đoán",
                "",
                PaletteAction::Tab(Tab::Network),
            ),
            (
                "cmd-settings",
                "Settings & Accessibility",
                "Cài đặt & Trợ năng",
                if cfg!(target_os = "macos") {
                    "⌘,"
                } else {
                    "Ctrl+,"
                },
                PaletteAction::Tab(Tab::Settings),
            ),
            (
                "cmd-replay",
                "Developer tools · Offline RDP replay",
                "Công cụ phát triển · Phát lại RDP ngoại tuyến",
                if cfg!(target_os = "macos") {
                    "⌘2"
                } else {
                    "Ctrl+2"
                },
                PaletteAction::Tab(Tab::Replay),
            ),
            (
                "cmd-add-host",
                "Add new host",
                "Thêm máy chủ mới",
                "",
                PaletteAction::AddHost,
            ),
            (
                "cmd-toggle-theme",
                "Toggle Dark / Light theme",
                "Chuyển giao diện Sáng / Tối",
                "",
                PaletteAction::ToggleTheme,
            ),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            (
                "toggle-side-panel",
                "Toggle Session Side Panel",
                "Bật/tắt bảng công cụ phiên",
                "",
                PaletteAction::ToggleSidePanel,
            ),
            (
                "cmd-toggle-lang",
                "Switch language (English / Tiếng Việt)",
                "Đổi ngôn ngữ (Tiếng Việt / English)",
                "",
                PaletteAction::ToggleLanguage,
            ),
        ];
        COMMANDS
    }

    fn palette_has_marked_text(&self, cx: &Context<Self>) -> bool {
        self.palette_query.read(cx).has_marked_text()
            || self
                .palette_snippet_label
                .as_ref()
                .is_some_and(|input| input.read(cx).has_marked_text())
            || self
                .palette_snippet_command
                .as_ref()
                .is_some_and(|input| input.read(cx).has_marked_text())
            || self
                .palette_snippet_params
                .iter()
                .any(|(_, input)| input.read(cx).has_marked_text())
    }

    fn palette_items(&self, cx: &Context<Self>) -> Vec<PaletteItem> {
        let raw_query = self.palette_query.read(cx).value.trim().to_owned();
        build_palette_items(&raw_query, self.home.all_hosts_slice(), &self.snippets)
    }

    fn execute_palette_item(
        &mut self,
        item: PaletteItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette_has_marked_text(cx) {
            return;
        }
        // Clicks (like Enter) can arrive after the inventory or snippet list has
        // changed. Recheck the exact item, including host revision and routing
        // data; a recycled index must not act on another host.
        if !self.palette_items(cx).contains(&item) {
            self.palette_selected = None;
            self.show_toast(
                t(
                    "Result changed. Choose it again.",
                    "Kết quả đã thay đổi. Hãy chọn lại.",
                ),
                cx,
            );
            return;
        }
        if matches!(
            &item,
            PaletteItem::QuickConnect(_) | PaletteItem::Host(..) | PaletteItem::Command(_)
        ) {
            self.dismiss_palette(window, cx);
        }
        match item {
            PaletteItem::QuickConnect(target) => self.open_quick_connect(target, window, cx),
            PaletteItem::Host(host, action) => match action {
                HostAction::Connect => self.connect_host(&host, window, cx),
                HostAction::Files => self.open_files_for_host(&host, window, cx),
                HostAction::Tunnel => self.open_tunnel_for_host(&host, window, cx),
            },
            PaletteItem::Command(command) => match command.action {
                PaletteAction::Tab(tab) => self.select(tab, window, cx),
                PaletteAction::AddHost => {
                    self.select(Tab::Home, window, cx);
                    self.home.open_editor(false, window, cx);
                }
                PaletteAction::ToggleTheme => self.settings.toggle_theme_mode(cx),
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                PaletteAction::ToggleSidePanel => {
                    self.session_side_panel_open = !self.session_side_panel_open;
                }
                PaletteAction::ToggleLanguage => self.settings.toggle_language(cx),
            },
            PaletteItem::Snippet { index, .. } => {
                self.select_snippet(index, cx);
                if let Some(input) = &self.palette_snippet_label {
                    window.focus(&input.read(cx).focus);
                }
            }
        }
    }

    fn palette_modal(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let items = self.palette_items(cx);
        let total_items = items.len();
        let active_index = palette_selection_index(&items, self.palette_selected.as_ref());
        let ring = focus_ring();
        let mut card = div()
            .track_focus(&self.palette_scope)
            .tab_group()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(components::heading(t("Command palette", "Bảng lệnh")))
                    .child(
                        button("close-palette", "Esc", false)
                            .min_h(px(24.))
                            .py_0()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dismiss_palette(window, cx);
                            })),
                    ),
            )
            .child(self.palette_query.clone())
            .when(self.palette_snippet.is_none(), |card| card.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(t(
                        "Search a saved host, sftp <host>, tunnel <host> or rdp <host>. For an unsaved SSH target: connect <host> or user@host:port.",
                        "Tìm máy đã lưu, sftp <máy>, tunnel <máy> hoặc rdp <máy>. SSH chưa lưu: connect <máy> hoặc user@host:port.",
                    )),
            ));
        let mut results = div()
            .id("palette-results")
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .max_h(px(palette_results_height(f32::from(
                window.viewport_size().height,
            ))))
            .overflow_y_scroll()
            .track_scroll(&self.palette_scroll);

        let mut current_section: Option<PaletteSection> = None;
        let mut rendered_snippets_header = false;

        for (item_index, item) in items.into_iter().enumerate() {
            let highlighted = Some(item_index) == active_index;
            let section = item.section();
            if current_section != Some(section) {
                current_section = Some(section);
                match section {
                    PaletteSection::QuickConnect => {
                        results = results.child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::muted()))
                                .child(t(
                                    "Unsaved SSH · manual setup",
                                    "SSH chưa lưu · thiết lập thủ công",
                                )),
                        );
                    }
                    PaletteSection::Host => {
                        results = results.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::muted()))
                                .child(t("Saved hosts", "Máy chủ đã lưu")),
                        );
                    }
                    PaletteSection::Command => {
                        results = results.child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::muted()))
                                .child(t("Workspace actions", "Thao tác không gian làm việc")),
                        );
                    }
                    PaletteSection::Snippet => {
                        rendered_snippets_header = true;
                        results = results.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::muted()))
                                .child(t(
                                    "Snippets — confirm before run",
                                    "Đoạn lệnh — luôn xác nhận trước khi chạy",
                                ))
                                .child(
                                    button("add-snippet", t("+ Add", "+ Thêm"), false)
                                        .min_h(px(26.))
                                        .py_0()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.add_snippet(cx)),
                                        ),
                                ),
                        );
                    }
                }
            }

            match item {
                PaletteItem::QuickConnect(target) => {
                    let click_item = PaletteItem::QuickConnect(target.clone());
                    let target_label = quick_endpoint_label(&target);
                    let tooltip = target_label.clone();
                    results = results.child(
                        div()
                            .id("palette-quick-connect")
                            .tooltip(move |_, cx| components::text_tooltip(tooltip.clone(), cx))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(if highlighted { theme::accent() } else { theme::border() }))
                            .bg(rgb(if highlighted { theme::selected() } else { theme::bg() }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.execute_palette_item(click_item.clone(), window, cx);
                            }))
                            .child(
                                div().flex().items_center().justify_between().gap_2()
                                    .child(components::ellipsis_text(
                                        target_label, theme::text(), 14.,
                                        FontWeight::MEDIUM, true,
                                    ))
                                    .child(div().flex_shrink_0().text_size(px(11.)).text_color(rgb(theme::muted()))
                                        .child(if cfg!(target_os = "windows") { t("Unavailable", "Không hỗ trợ") } else { t("Set up SSH", "Thiết lập SSH") })),
                            )
                            .child(div().text_size(px(11.)).text_color(rgb(theme::muted())).child(t(
                                "Manual setup • Review the username and route before connecting",
                                "Thiết lập thủ công • Kiểm tra tên đăng nhập và đường kết nối trước",
                            ))),
                    );
                }
                PaletteItem::Host(host, action) => {
                    let is_prod = host.profile.environment == home::Environment::Production;
                    let click_item = PaletteItem::Host(host.clone(), action);
                    let tooltip = format!(
                        "{} · {} · {} · {}",
                        host.profile.name,
                        endpoint_label(&host.profile.address, host.profile.port),
                        host.profile.environment.label(),
                        palette_host_action_label(host.profile.protocol, action)
                    );
                    results = results.child(
                        div()
                            .id(("palette-host", item_index))
                            .tooltip(move |_, cx| components::text_tooltip(tooltip.clone(), cx))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w_0()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(if highlighted {
                                theme::selected()
                            } else if is_prod {
                                theme::prod_row_bg()
                            } else {
                                theme::bg()
                            }))
                            .border_1()
                            .border_color(rgb(if highlighted {
                                theme::accent()
                            } else if is_prod {
                                theme::prod()
                            } else {
                                theme::border()
                            }))
                            .when(is_prod, |row| row.border_l(px(3.)))
                            .hover(|s| s.border_color(rgb(theme::accent())))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.execute_palette_item(click_item.clone(), window, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        match host.profile.protocol {
                                            home::Protocol::Ssh => ShellIcon::Server,
                                            home::Protocol::Rdp => ShellIcon::Pc,
                                        }
                                        .sized(
                                            14.,
                                            if is_prod {
                                                theme::prod()
                                            } else {
                                                theme::muted()
                                            },
                                        ),
                                    )
                                    .child(div().flex_1().min_w_0().child(
                                        components::ellipsis_text(
                                            host.profile.name.clone(),
                                            theme::text(),
                                            13.,
                                            FontWeight::MEDIUM,
                                            false,
                                        ),
                                    ))
                                    .when(host.favorite, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_color(rgb(theme::muted()))
                                                .child("★"),
                                        )
                                    })
                                    .child(components::status_pill(
                                        if is_prod {
                                            Some(ShellIcon::AlertTriangle)
                                        } else {
                                            None
                                        },
                                        match host.profile.environment {
                                            home::Environment::Production => "PROD",
                                            home::Environment::Staging => "STAGING",
                                            home::Environment::Development => "DEV",
                                        },
                                        if is_prod {
                                            theme::prod()
                                        } else {
                                            theme::muted()
                                        },
                                        if is_prod {
                                            theme::warning_bg()
                                        } else {
                                            theme::bg()
                                        },
                                        if is_prod {
                                            theme::prod()
                                        } else {
                                            theme::border()
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .pl(px(22.))
                                    .child(div().flex_1().min_w_0().child(
                                        components::ellipsis_text(
                                            endpoint_label(
                                                &host.profile.address,
                                                host.profile.port,
                                            ),
                                            theme::muted(),
                                            11.,
                                            FontWeight::NORMAL,
                                            true,
                                        ),
                                    ))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(11.))
                                            .text_color(rgb(theme::muted()))
                                            .child(palette_host_action_label(
                                                host.profile.protocol,
                                                action,
                                            )),
                                    ),
                            ),
                    );
                }
                PaletteItem::Command(command) => {
                    let action = command.action;
                    results = results.child(
                        div()
                            .id(command.id)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(if highlighted {
                                theme::selected()
                            } else {
                                theme::bg()
                            }))
                            .border_1()
                            .border_color(rgb(if highlighted {
                                theme::accent()
                            } else {
                                theme::border()
                            }))
                            .hover(|s| s.border_color(rgb(theme::accent())))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.execute_palette_item(
                                    PaletteItem::Command(PaletteCommand {
                                        id: command.id,
                                        en: command.en,
                                        vi: command.vi,
                                        shortcut: command.shortcut,
                                        action,
                                    }),
                                    window,
                                    cx,
                                );
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(ShellIcon::Command.sized(14., theme::accent()))
                                    .child(div().flex_1().min_w_0().child(
                                        components::ellipsis_text(
                                            t(command.en, command.vi),
                                            theme::text(),
                                            13.,
                                            FontWeight::NORMAL,
                                            false,
                                        ),
                                    )),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(MONO)
                                    .text_size(px(11.))
                                    .text_color(rgb(if highlighted {
                                        theme::accent()
                                    } else {
                                        theme::muted()
                                    }))
                                    .child(if highlighted { "↵" } else { "" }),
                            ),
                    );
                }
                PaletteItem::Snippet { index, snippet } => {
                    let selected = self.palette_snippet == Some(index);
                    let click_item = PaletteItem::Snippet {
                        index,
                        snippet: snippet.clone(),
                    };
                    results = results.child(
                        div()
                            .id(("palette-snippet", index))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(if selected || highlighted {
                                theme::selected()
                            } else {
                                theme::bg()
                            }))
                            .border_1()
                            .border_color(rgb(if selected || highlighted {
                                theme::accent()
                            } else {
                                theme::border()
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.execute_palette_item(click_item.clone(), window, cx);
                            }))
                            .child(div().flex_1().min_w_0().child(components::ellipsis_text(
                                snippet.label,
                                theme::text(),
                                13.,
                                FontWeight::NORMAL,
                                false,
                            )))
                            .child(components::status_pill(
                                None,
                                t("snippet", "đoạn lệnh"),
                                theme::accent(),
                                theme::info_bg(),
                                theme::border(),
                            )),
                    );
                }
            }
        }

        if !rendered_snippets_header && self.palette_query.read(cx).value.trim().is_empty() {
            results = results.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::muted()))
                    .child(t(
                        "Snippets — confirm before run",
                        "Đoạn lệnh — luôn xác nhận trước khi chạy",
                    ))
                    .child(
                        button("add-snippet", t("+ Add", "+ Thêm"), false)
                            .min_h(px(26.))
                            .py_0()
                            .on_click(cx.listener(|this, _, _, cx| this.add_snippet(cx))),
                    ),
            );
        }

        if total_items == 0 {
            let query = self.palette_last_query.trim();
            let (title, hint) = palette_empty_message(query);
            results = results.child(components::empty_state(
                ShellIcon::Search,
                title,
                hint,
                None,
            ));
        } else if active_index.is_none() {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(t(
                        "Results updated. Press ↑ or ↓ to select a result again.",
                        "Kết quả đã cập nhật. Nhấn ↑ hoặc ↓ để chọn lại.",
                    )),
            );
        }
        if self.palette_snippet.is_none() {
            card = card.child(results);
        }

        if self.palette_snippet.is_none()
            && let Some(item) = self.palette_selected.as_ref()
            && active_index.is_some()
            && let Some(identity) = palette_endpoint_identity(item)
        {
            card = card.child(
                div()
                    .text_size(px(11.))
                    .font_family(MONO)
                    .text_color(rgb(theme::muted()))
                    .child(identity),
            );
        }

        if let Some(idx) = self.palette_snippet {
            let template = self
                .palette_snippet_command
                .as_ref()
                .map(|input| input.read(cx).value.clone())
                .unwrap_or_else(|| self.snippets[idx].command.clone());
            let param_values: Vec<(String, String)> = self
                .palette_snippet_params
                .iter()
                .map(|(name, input)| (name.clone(), input.read(cx).value.trim().to_owned()))
                .collect();
            let all_filled = param_values.iter().all(|(_, value)| !value.is_empty());
            let rendered = if all_filled {
                workspace_core::snippets::render(&template, &param_values)
            } else {
                Err(t(
                    "Fill all snippet parameters above to preview and confirm.",
                    "Điền đầy đủ tham số ở trên để xem trước và xác nhận.",
                ))
            };
            let checked = self.palette_run_after_confirm;
            let can_confirm = rendered.is_ok();
            let preview_text = match &rendered {
                Ok(cmd) => format!("$ {cmd}"),
                Err(err) => (*err).to_owned(),
            };
            let confirm_cmd = rendered.ok();

            let mut draft = div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::bg()))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("Draft command", "Lệnh nháp")),
                        )
                        .child(
                            div()
                                .id("palette-confirm-checkbox")
                                .tab_index(0)
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_size(px(12.))
                                .focus({
                                    let ring = ring.clone();
                                    move |s| s.shadow(ring.clone())
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.palette_run_after_confirm =
                                        !this.palette_run_after_confirm;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(14.))
                                        .rounded(px(3.))
                                        .border_1()
                                        .border_color(rgb(if checked {
                                            theme::accent()
                                        } else {
                                            theme::border()
                                        }))
                                        .bg(rgb(if checked {
                                            theme::accent()
                                        } else {
                                            theme::surface()
                                        }))
                                        .when(checked, |box_el| {
                                            box_el.child(
                                                ShellIcon::CheckCircle
                                                    .sized(10., theme::button_selected_fg()),
                                            )
                                        }),
                                )
                                .child(t("Copy & open terminal", "Sao chép & mở terminal")),
                        ),
                );

            if let (Some(label_input), Some(cmd_input)) =
                (&self.palette_snippet_label, &self.palette_snippet_command)
            {
                draft = draft.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(170.)).child(label_input.clone()))
                        .child(div().flex_1().child(cmd_input.clone()))
                        .child(button("save-snippet", t("Save", "Lưu"), false).on_click(
                            cx.listener(move |this, _, _, cx| this.save_selected_snippet(idx, cx)),
                        )),
                );
            }

            if !self.palette_snippet_params.is_empty() {
                draft = draft.child(div().flex().flex_wrap().gap_2().children(
                    self.palette_snippet_params.iter().map(|(name, input)| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(theme::muted()))
                                    .child(format!("{name}:")),
                            )
                            .child(div().w(px(210.)).child(input.clone()))
                    }),
                ));
            }

            draft = draft
                .child(
                    div()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::surface()))
                        .font_family(MONO)
                        .text_size(px(12.))
                        .text_color(rgb(if can_confirm {
                            theme::text()
                        } else {
                            theme::muted()
                        }))
                        .child(preview_text),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(theme::muted()))
                                .child(t(
                                    "You'll review and confirm before any command runs",
                                    "Bạn luôn xem lại và xác nhận trước khi bất kỳ lệnh nào chạy",
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(button("draft-cancel", t("Cancel", "Hủy"), false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.clear_snippet_selection();
                                        cx.notify();
                                    }),
                                ))
                                .child(
                                    button("delete-snippet", t("Delete", "Xóa"), false).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.delete_snippet(idx, cx)
                                        }),
                                    ),
                                )
                                .child(
                                    button(
                                        "draft-confirm",
                                        t("Confirm…", "Xác nhận…"),
                                        can_confirm,
                                    )
                                    .when(!can_confirm, |btn| btn.opacity(0.45).cursor_default())
                                    .when_some(
                                        confirm_cmd,
                                        |btn, cmd| {
                                            btn.on_click(cx.listener(move |this, _, window, cx| {
                                                cx.write_to_clipboard(
                                                    gpui::ClipboardItem::new_string(cmd.clone()),
                                                );
                                                this.palette_notice = Some(t(
                                                    "Draft command copied to clipboard",
                                                    "Đã sao chép lệnh nháp vào bảng tạm",
                                                ));
                                                if this.palette_run_after_confirm {
                                                    this.run_confirmed_snippet(
                                                        cmd.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                } else {
                                                    this.show_toast(
                                                        t(
                                                            "Snippet command copied to clipboard",
                                                            "Đã sao chép lệnh vào bảng tạm",
                                                        ),
                                                        cx,
                                                    );
                                                    cx.notify();
                                                }
                                            }))
                                        },
                                    ),
                                ),
                        ),
                );
            card = card.child(draft);
        }
        if let Some(notice) = self.snippets_persistence_blocked.or(self.palette_notice) {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::status_success()))
                    .child(notice),
            );
        }
        card = card.child(
            div()
                .pt_2()
                .border_t_1()
                .border_color(rgb(theme::border()))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(11.))
                .text_color(rgb(theme::muted()))
                .child(t(
                    "↑↓ Choose · Enter Open · Esc Back",
                    "↑↓ Chọn · Enter Mở · Esc Quay lại",
                ))
                .child(if theme::is_vi() {
                    format!("{total_items} mục")
                } else if total_items == 1 {
                    "1 item".to_owned()
                } else {
                    format!("{total_items} items")
                }),
        );

        components::modal_overlay("command-palette-modal", 640., card).on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.dismiss_palette(window, cx);
            }),
        )
    }

    fn restored_modal(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut card = div()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(ShellIcon::History.sized(20., theme::accent()))
                            .child(components::heading(t(
                                "Restored sessions",
                                "Phiên đã khôi phục",
                            ))),
                    )
                    .child(
                        button("close-restored", t("Close", "Đóng"), false).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.restored_open = false;
                                window.focus(&this.route_focus[this.tab as usize]);
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(t(
                        "Previously open tabs are restored disconnected and never auto-connect.",
                        "Các thẻ mở trước đó được khôi phục ở trạng thái ngắt kết nối và không tự động kết nối lại.",
                    )),
            );

        if self.restored_sessions.is_empty() {
            card = card.child(components::empty_state(
                ShellIcon::History,
                t("No previous sessions", "Không có phiên trước đó"),
                t(
                    "No disconnected sessions were recorded from a previous launch.",
                    "Không có phiên ngắt kết nối nào từ lần mở trước.",
                ),
                None,
            ));
        } else {
            for (index, item) in self.restored_sessions.iter().enumerate() {
                let metadata = item.metadata.clone();
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::bg()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .flex_1()
                                .child(div().truncate().child(metadata.label.clone()))
                                .child(
                                    div()
                                        .font_family(MONO)
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .truncate()
                                        .child(format!(
                                            "{}@{}:{}",
                                            metadata.user, metadata.address, metadata.port
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_shrink_0()
                                .child(components::status_pill(
                                    None,
                                    t("Disconnected", "Ngắt kết nối"),
                                    theme::muted(),
                                    theme::muted_pill_bg(),
                                    theme::border(),
                                ))
                                .child(
                                    button(
                                        "restore-reconnect",
                                        t("Reconnect", "Kết nối lại"),
                                        true,
                                    )
                                    .id(("restore-reconnect", index))
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.restored_open = false;
                                            this.reconnect_restored(index, window, cx);
                                        },
                                    )),
                                )
                                .child(
                                    button("restore-discard", t("Discard", "Bỏ qua"), false)
                                        .id(("restore-discard", index))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.discard_restored(index, cx);
                                        })),
                                ),
                        ),
                );
            }
        }

        components::modal_overlay("restored-sessions-modal", 580., card).on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.restored_open = false;
                window.focus(&this.route_focus[this.tab as usize]);
                cx.notify();
            }),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListKeyAction {
    Ignore,
    Move(isize),
    ActivateSelected,
}

fn list_key_action(
    in_list_or_search: bool,
    has_marked_text: bool,
    has_selection: bool,
    key: &str,
) -> ListKeyAction {
    if !in_list_or_search || has_marked_text {
        return ListKeyAction::Ignore;
    }
    match key {
        "down" => ListKeyAction::Move(1),
        "up" => ListKeyAction::Move(-1),
        "enter" if has_selection => ListKeyAction::ActivateSelected,
        _ => ListKeyAction::Ignore,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteAction {
    Tab(Tab),
    AddHost,
    ToggleTheme,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    ToggleSidePanel,
    ToggleLanguage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PaletteCommand {
    id: &'static str,
    en: &'static str,
    vi: &'static str,
    shortcut: &'static str,
    action: PaletteAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteSection {
    QuickConnect,
    Host,
    Command,
    Snippet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostAction {
    Connect,
    Files,
    Tunnel,
}

#[derive(Clone, PartialEq, Eq)]
enum PaletteItem {
    QuickConnect(quick_connect::QuickConnect),
    Host(home::Host, HostAction),
    Command(PaletteCommand),
    Snippet { index: usize, snippet: UserSnippet },
}

impl PaletteItem {
    fn section(&self) -> PaletteSection {
        match self {
            Self::QuickConnect(_) => PaletteSection::QuickConnect,
            Self::Host(..) => PaletteSection::Host,
            Self::Command(_) => PaletteSection::Command,
            Self::Snippet { .. } => PaletteSection::Snippet,
        }
    }
}

fn quick_payload(input: &str) -> Option<&str> {
    let (prefix, payload) = input.split_once(' ')?;
    prefix
        .eq_ignore_ascii_case("connect")
        .then_some(payload.trim())
}

fn is_explicit_quick_connect(raw_query: &str) -> bool {
    let trimmed = raw_query.trim();
    quick_payload(trimmed).is_some()
        || trimmed.contains('@')
        || trimmed.contains(':')
        || trimmed.parse::<std::net::IpAddr>().is_ok()
}

fn quick_candidate(input: &str) -> Option<quick_connect::QuickConnect> {
    let trimmed = input.trim();
    if let Some(payload) = quick_payload(trimmed) {
        return quick_connect::parse(payload).ok();
    }
    // Bare words are aliases/search text, not connection targets. Explicit
    // "connect host" preserves single-label and local DNS names.
    (is_explicit_quick_connect(trimmed) || trimmed.contains('.'))
        .then(|| quick_connect::parse(trimmed).ok())
        .flatten()
}

fn endpoint_label(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn quick_endpoint_label(target: &quick_connect::QuickConnect) -> String {
    let address = endpoint_label(&target.host, target.port);
    target
        .user
        .as_ref()
        .map_or_else(|| address.clone(), |user| format!("{user}@{address}"))
}

fn palette_endpoint_identity(item: &PaletteItem) -> Option<String> {
    match item {
        PaletteItem::Host(host, action) => Some(format!(
            "{} · {} · {}",
            host.profile.environment.label(),
            palette_host_action_label(host.profile.protocol, *action),
            endpoint_label(&host.profile.address, host.profile.port),
        )),
        PaletteItem::QuickConnect(target) => {
            Some(format!("SSH · {}", quick_endpoint_label(target)))
        }
        _ => None,
    }
}

const SCOPED_PALETTE_SEARCHES: [(&str, home::Protocol, HostAction); 5] = [
    ("sftp", home::Protocol::Ssh, HostAction::Files),
    ("tunnel", home::Protocol::Ssh, HostAction::Tunnel),
    ("đường hầm", home::Protocol::Ssh, HostAction::Tunnel),
    ("rdp", home::Protocol::Rdp, HostAction::Connect),
    ("ssh", home::Protocol::Ssh, HostAction::Connect),
];

fn scoped_palette_search(query: &str) -> Option<(&str, home::Protocol, HostAction)> {
    SCOPED_PALETTE_SEARCHES
        .iter()
        .find_map(|&(prefix, protocol, action)| {
            let suffix = query.strip_prefix(prefix)?;
            suffix
                .starts_with(' ')
                .then_some((suffix.trim(), protocol, action))
        })
}

fn palette_host_action_label(protocol: home::Protocol, action: HostAction) -> &'static str {
    match action {
        HostAction::Files => t("Open SFTP", "Mở SFTP"),
        HostAction::Tunnel => t("Set up tunnel", "Tạo đường hầm"),
        HostAction::Connect if protocol == home::Protocol::Rdp => {
            if cfg!(target_os = "macos") {
                t("Open RDP", "Mở RDP")
            } else {
                t("Copy RDP", "Chép RDP")
            }
        }
        HostAction::Connect => t("Connect SSH", "Kết nối SSH"),
    }
}

fn palette_empty_message(query: &str) -> (&'static str, &'static str) {
    if scoped_palette_search(&query.to_lowercase()).is_some() {
        (
            t("No matching saved host", "Không tìm thấy máy đã lưu"),
            t(
                "This filter only lists saved hosts with a compatible protocol. Try another name or remove the prefix.",
                "Bộ lọc chỉ hiện máy đã lưu hỗ trợ giao thức phù hợp. Thử tên khác hoặc bỏ tiền tố.",
            ),
        )
    } else if is_explicit_quick_connect(query) || query.eq_ignore_ascii_case("connect") {
        (
            t(
                "Invalid SSH target or no matching result",
                "Địa chỉ SSH không hợp lệ hoặc không có kết quả",
            ),
            t(
                "Use connect <host>, user@host:port or a bracketed IPv6 address. Check the host name and port.",
                "Dùng connect <máy>, user@host:port hoặc IPv6 trong ngoặc vuông. Kiểm tra tên máy và cổng.",
            ),
        )
    } else {
        (
            t("No matching results", "Không tìm thấy kết quả"),
            t(
                "Try a saved host, action name, or type connect <host> to set up an unsaved SSH connection.",
                "Thử tên máy đã lưu, tên thao tác hoặc nhập connect <máy> để thiết lập SSH chưa lưu.",
            ),
        )
    }
}

fn build_palette_items(
    raw_query: &str,
    hosts: &[home::Host],
    snippets: &[UserSnippet],
) -> Vec<PaletteItem> {
    let trimmed = raw_query.trim();
    let query = trimmed.to_lowercase();
    // A scoped search must never fall back to connecting to a typed endpoint.
    if let Some((needle, protocol, action)) = scoped_palette_search(&query) {
        return home::rank_matching_hosts(hosts, needle, hosts.len())
            .into_iter()
            .filter(|host| host.profile.protocol == protocol)
            .take(6)
            .map(|host| PaletteItem::Host(host, action))
            .collect();
    }
    let quick_target = quick_candidate(trimmed);
    if quick_payload(trimmed).is_some() {
        return quick_target
            .into_iter()
            .map(PaletteItem::QuickConnect)
            .collect();
    }
    let mut items = Vec::new();
    // If an endpoint without an explicit user matches the inventory, retain
    // its saved security context and put unsaved/manual setup after it.
    if let Some(target) = &quick_target
        && target.user.is_none()
    {
        items.extend(
            hosts
                .iter()
                .filter(|host| {
                    host.profile.address.eq_ignore_ascii_case(&target.host)
                        && host.profile.port == target.port
                })
                .take(6)
                .cloned()
                .map(|host| PaletteItem::Host(host, HostAction::Connect)),
        );
    }
    let quick_first =
        quick_target.is_some() && is_explicit_quick_connect(trimmed) && items.is_empty();
    if quick_first && let Some(target) = quick_target.clone() {
        items.push(PaletteItem::QuickConnect(target));
    }
    let host_matches = home::rank_matching_hosts(hosts, &query, 6);
    for host in host_matches {
        if items
            .iter()
            .filter(|item| matches!(item, PaletteItem::Host(..)))
            .count()
            >= 6
        {
            break;
        }
        let item = PaletteItem::Host(host, HostAction::Connect);
        if !items.contains(&item) {
            items.push(item);
        }
    }
    // Place the one explicit manual setup result next to saved hosts so an
    // endpoint never gets visually lost beneath the action or snippet groups.
    if !quick_first && let Some(target) = quick_target {
        items.push(PaletteItem::QuickConnect(target));
    }
    for &(id, en, vi, shortcut, action) in Desktop::palette_commands() {
        if query.is_empty()
            || en.to_lowercase().contains(&query)
            || vi.to_lowercase().contains(&query)
            || (!shortcut.is_empty() && shortcut.to_lowercase().contains(&query))
        {
            items.push(PaletteItem::Command(PaletteCommand {
                id,
                en,
                vi,
                shortcut,
                action,
            }));
        }
    }
    for (index, snippet) in snippets.iter().enumerate() {
        if query.is_empty()
            || snippet.label.to_lowercase().contains(&query)
            || snippet.command.to_lowercase().contains(&query)
        {
            items.push(PaletteItem::Snippet {
                index,
                snippet: snippet.clone(),
            });
        }
    }
    items
}

#[derive(Debug, PartialEq, Eq)]
enum PaletteKeyAction {
    Ignore,
    Move(isize),
    Activate(usize),
    Suppress,
}

fn palette_key_action(
    search_focused: bool,
    composing: bool,
    editing_snippet: bool,
    held: bool,
    key: &str,
    selected: Option<usize>,
) -> PaletteKeyAction {
    if !search_focused || composing || editing_snippet {
        return PaletteKeyAction::Ignore;
    }
    match key {
        "down" => PaletteKeyAction::Move(1),
        "up" => PaletteKeyAction::Move(-1),
        "enter" if !held => selected.map_or(PaletteKeyAction::Suppress, PaletteKeyAction::Activate),
        "enter" => PaletteKeyAction::Suppress,
        _ => PaletteKeyAction::Ignore,
    }
}

fn palette_results_height(viewport_height: f32) -> f32 {
    (viewport_height - 270.).clamp(100., 440.)
}

fn palette_selection_index(items: &[PaletteItem], selected: Option<&PaletteItem>) -> Option<usize> {
    let selected = selected?;
    items.iter().position(|item| item == selected)
}

// The scroll handle sees both section headers and the selectable result rows.
fn palette_scroll_index(items: &[PaletteItem], selected: usize) -> usize {
    let mut last_section = None;
    let mut headers = 0;
    for item in items.iter().take(selected + 1) {
        if last_section != Some(item.section()) {
            headers += 1;
            last_section = Some(item.section());
        }
    }
    selected + headers
}

fn palette_step(current: Option<usize>, len: usize, delta: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match current {
        Some(index) if index < len => {
            Some((index as isize + delta).rem_euclid(len as isize) as usize)
        }
        _ => Some(if delta < 0 { len - 1 } else { 0 }),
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
                .child(div().text_sm().text_color(rgb(theme::muted())).child(text)),
        )
}

fn main() {
    let smoke_replay = std::env::args_os().any(|arg| arg == "--smoke-replay");
    Application::new()
        .with_assets(components::ShellAssets)
        .run(move |cx: &mut App| {
            // Separate offline process: never mount Desktop, inventory, credentials or transports.
            if let Some(mode) = std::env::args_os().find_map(|arg| match arg.to_str() {
                Some("--component-gallery-light") => Some(false),
                Some("--component-gallery-dark") => Some(true),
                _ => None,
            }) {
                return component_gallery::open(cx, mode);
            }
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
                // On the Terminal screen Cmd+digit selects a session tab instead.
                KeyBinding::new("secondary-1", ShowTerminal, DIGIT_ROUTE_CONTEXT),
                KeyBinding::new("secondary-2", ShowReplay, DIGIT_ROUTE_CONTEXT),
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
            cx.on_action(move |_: &Quit, cx| {
                let shutdown = app_shutdown.clone();
                // Deferred: the window that dispatched the action is still borrowed.
                cx.defer(move |cx| {
                    let waiting = cx
                        .windows()
                        .into_iter()
                        .find_map(|window| window.downcast::<Desktop>())
                        .and_then(|window| {
                            window
                                .update(cx, |this, window, cx| {
                                    this.begin_quit(&shutdown, window, cx)
                                })
                                .ok()
                        });
                    if waiting != Some(true) {
                        shutdown.request_quit(cx);
                    }
                });
            });
            cx.set_menus(vec![Menu {
                name: "Workspace".into(),
                items: vec![
                    MenuItem::action("Search Hosts", SearchHosts),
                    MenuItem::action("Settings", ShowSettings),
                    MenuItem::action("Terminal", ShowTerminal),
                    MenuItem::submenu(Menu {
                        name: "Developer Tools".into(),
                        items: vec![MenuItem::action("Offline RDP Replay", ShowReplay)],
                    }),
                    MenuItem::separator(),
                    MenuItem::action("Quit Workspace", Quit),
                ],
            }]);
            let bounds = Bounds::centered(None, size(px(1220.), px(780.)), cx);
            let result = cx.open_window(
                WindowOptions {
                    #[cfg(target_os = "macos")]
                    titlebar: Some(gpui::TitlebarOptions {
                        title: None,
                        appears_transparent: true,
                        traffic_light_position: Some(gpui::point(px(15.), px(16.))),
                    }),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(960.), px(620.))),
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

    use super::{
        FOCUS_TRAVERSAL_CONTEXT, ListKeyAction, PaletteItem, Tab, UserSnippet, build_palette_items,
        home, is_explicit_quick_connect, list_key_action, load_snippets_from, palette_step, px,
        save_snippets_to, sidebar_collapsed,
    };

    #[test]
    fn held_keys_require_a_fresh_press_after_focus_changes() {
        let mut owner = None;
        let mut press =
            |token, key, held| super::owns_terminal_repeat(&mut owner, token, key, held);
        assert!(!press(1, "backspace", true));
        assert!(press(1, "backspace", false));
        assert!(press(1, "backspace", true));
        assert!(!press(2, "backspace", true));
        assert!(press(2, "left", false));
        assert!(!press(2, "backspace", true));
        assert!(!press(3, "left", true));
        assert!(press(3, "left", false));
        assert!(press(3, "left", true));
    }

    #[test]
    fn ssh_completion_keeps_overlay_focus_and_existing_selection() {
        for (palette, restored) in [(true, false), (false, true)] {
            let clear = super::terminal_unobscured(palette, restored);
            assert!(!clear);
            for existing in [false, true] {
                let mut tabs = super::terminal_ui::Tabs::default();
                let previous = existing.then(|| tabs.push("original", true));
                let show = super::foreground_attachment(!palette, tabs.selected(), clear);
                assert!(!show);
                let incoming = tabs.push("connected", show);
                assert_eq!(tabs.selected(), previous.or(Some(incoming)));
            }
        }
    }

    #[test]
    fn unobscured_attachment_preserves_foreground_and_background_behavior() {
        let clear = super::terminal_unobscured(false, false);
        assert!(super::foreground_attachment(false, None, clear));
        assert!(super::foreground_attachment(true, Some(1), clear));
        assert!(!super::foreground_attachment(false, Some(1), clear));
    }

    #[test]
    fn terminal_ime_marks_and_commits_require_focus_and_no_pending_paste() {
        use super::terminal_ime_allowed;
        assert!(!terminal_ime_allowed(true, true, true));
        assert!(!terminal_ime_allowed(false, true, false));
        assert!(!terminal_ime_allowed(true, false, false));
        assert!(terminal_ime_allowed(true, true, false));
    }

    #[test]
    fn snippets_reject_item_101_without_replacing_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snippets.json");
        let original = br#"[{"label":"keep","command":"echo keep"}]"#;
        std::fs::write(&path, original).unwrap();
        let too_many = (0..101)
            .map(|i| UserSnippet {
                label: format!("s{i}"),
                command: "echo x".into(),
            })
            .collect::<Vec<_>>();
        assert!(save_snippets_to(&path, &too_many).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(load_snippets_from(&path).unwrap().len(), 1);
    }

    #[test]
    fn snippets_invalid_json_is_reported_and_preserves_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snippets.json");
        std::fs::write(&path, b"not json").unwrap();
        assert!(load_snippets_from(&path).is_err());
        let mut fallback = super::default_snippets();
        fallback.push(UserSnippet {
            label: "draft".into(),
            command: "echo draft".into(),
        });
        assert!(save_snippets_to(&path, &fallback).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
        let legacy = vec![fallback[0].clone(); 101];
        let data = serde_json::to_vec(&legacy).unwrap();
        std::fs::write(&path, &data).unwrap();
        assert_eq!(load_snippets_from(&path).unwrap().len(), 101);
        assert!(save_snippets_to(&path, &fallback).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), data);
    }

    #[test]
    fn snippets_write_failure_is_returned_without_mutating_input() {
        let dir = tempfile::tempdir().unwrap();
        let parent_file = dir.path().join("not-a-directory");
        std::fs::write(&parent_file, b"sentinel").unwrap();
        let path = parent_file.join("snippets.json");
        let snippets = vec![UserSnippet {
            label: "draft".into(),
            command: "echo draft".into(),
        }];
        assert!(save_snippets_to(&path, &snippets).is_err());
        assert_eq!(std::fs::read(&parent_file).unwrap(), b"sentinel");
    }

    fn sample_hosts() -> Vec<home::Host> {
        vec![
            home::Host {
                options: Default::default(),
                id: "h-prod".into(),
                revision: 1,
                favorite: true,
                profile: home::Profile {
                    name: "prod-api-01".into(),
                    address: "10.0.1.15".into(),
                    port: 22,
                    protocol: home::Protocol::Ssh,
                    environment: home::Environment::Production,
                    tags: "core".into(),
                },
            },
            home::Host {
                options: Default::default(),
                id: "h-staging".into(),
                revision: 1,
                favorite: false,
                profile: home::Profile {
                    name: "staging-web-02".into(),
                    address: "10.0.2.21".into(),
                    port: 22,
                    protocol: home::Protocol::Ssh,
                    environment: home::Environment::Staging,
                    tags: "web".into(),
                },
            },
        ]
    }

    #[test]
    fn enter_does_not_connect_when_focus_is_on_other_control_or_ime_composing() {
        // Focus on "+ Add host", "Edit", Delete, filter chip, or sidebar -> Enter/Up/Down pass through.
        assert_eq!(
            list_key_action(false, false, true, "enter"),
            ListKeyAction::Ignore
        );
        assert_eq!(
            list_key_action(false, false, true, "down"),
            ListKeyAction::Ignore
        );
        assert_eq!(
            list_key_action(false, false, true, "up"),
            ListKeyAction::Ignore
        );

        // IME composing (Vietnamese marked text) -> Enter/Up/Down belong to IME.
        assert_eq!(
            list_key_action(true, true, true, "enter"),
            ListKeyAction::Ignore
        );
        assert_eq!(
            list_key_action(true, true, true, "down"),
            ListKeyAction::Ignore
        );
        assert_eq!(
            list_key_action(true, true, true, "up"),
            ListKeyAction::Ignore
        );

        // Nothing selected (e.g. initial launch with no pre-selected Production host) -> Enter does not connect.
        assert_eq!(
            list_key_action(true, false, false, "enter"),
            ListKeyAction::Ignore
        );
        assert_eq!(
            list_key_action(true, false, false, "down"),
            ListKeyAction::Move(1)
        );

        // Explicitly selected host while focus is in search/list and no IME marked text -> Enter connects.
        assert_eq!(
            list_key_action(true, false, true, "enter"),
            ListKeyAction::ActivateSelected
        );
    }

    #[test]
    fn palette_host_verbs_only_target_compatible_saved_hosts() {
        let mut hosts = sample_hosts();
        hosts[1].profile.protocol = home::Protocol::Rdp;
        use super::HostAction::{Connect, Files, Tunnel};
        for (query, expected) in [
            ("sftp prod", Files),
            ("Tunnel prod", Tunnel),
            ("đường hầm prod", Tunnel),
            ("rdp staging", Connect),
            ("ssh prod", Connect),
        ] {
            let items = build_palette_items(query, &hosts, &[]);
            assert_eq!(items.len(), 1, "{query}");
            assert!(matches!(items[0], PaletteItem::Host(_, action) if action == expected));
        }
        for query in ["sftp staging", "tunnel staging", "rdp prod", "sftp missing"] {
            assert!(build_palette_items(query, &hosts, &[]).is_empty());
        }
    }

    #[test]
    fn palette_alias_search_never_offers_unsaved_ssh() {
        let hosts = sample_hosts();
        let snippets = vec![UserSnippet {
            label: "Check prod".into(),
            command: "uptime".into(),
        }];
        let items = build_palette_items("prod", &hosts, &snippets);
        assert!(items.len() >= 2);
        match &items[0] {
            PaletteItem::Host(host, super::HostAction::Connect) => assert_eq!(host.id, "h-prod"),
            _ => panic!("expected saved host at index 0 for query 'prod'"),
        }
        assert!(
            !items
                .iter()
                .any(|item| matches!(item, PaletteItem::QuickConnect(_)))
        );
        assert!(build_palette_items("missing-host-alias", &[], &[]).is_empty());
    }

    #[test]
    fn palette_explicit_quick_connect_ranks_first() {
        let hosts = sample_hosts();
        let snippets = Vec::new();
        for query in [
            "ops@prod.example.test",
            "prod.example.test:2222",
            "192.0.2.10",
        ] {
            assert!(
                is_explicit_quick_connect(query),
                "expected explicit: {query}"
            );
            let items = build_palette_items(query, &hosts, &snippets);
            assert!(
                matches!(items.first(), Some(PaletteItem::QuickConnect(_))),
                "expected QuickConnect first for {query}"
            );
        }
        assert!(!is_explicit_quick_connect("prod"));
        assert!(!is_explicit_quick_connect("prod.example.test"));
    }

    #[test]
    fn session_side_panel_palette_action_matches_supported_platforms() {
        let advertised = super::Desktop::palette_commands()
            .iter()
            .any(|(id, ..)| *id == "toggle-side-panel");
        assert_eq!(
            advertised,
            cfg!(any(target_os = "macos", target_os = "linux"))
        );
    }

    #[test]
    fn palette_keyboard_stepping_wraps_and_handles_empty_results() {
        assert_eq!(palette_step(Some(0), 0, 1), None);
        assert_eq!(palette_step(None, 0, -1), None);
        assert_eq!(palette_step(Some(0), 4, 1), Some(1));
        assert_eq!(palette_step(Some(3), 4, 1), Some(0));
        assert_eq!(palette_step(Some(0), 4, -1), Some(3));
        assert_eq!(palette_step(Some(10), 4, 1), Some(0));
        assert_eq!(palette_step(None, 4, -1), Some(3));
    }

    #[test]
    fn palette_explicit_setup_and_saved_endpoint_routing_are_distinct() {
        let hosts = sample_hosts();
        let items = build_palette_items("10.0.1.15:22", &hosts, &[]);
        assert!(
            matches!(&items[0], PaletteItem::Host(host, super::HostAction::Connect) if host.id == "h-prod")
        );
        assert!(matches!(&items[1], PaletteItem::QuickConnect(_)));
        for query in [
            "connect 10.0.1.15",
            "connect hostname",
            "ops@[2001:db8::1]:2200",
        ] {
            let results = build_palette_items(query, &hosts, &[]);
            assert_eq!(results.len(), 1);
            assert!(
                matches!(&results[0], PaletteItem::QuickConnect(_)),
                "{query}"
            );
        }
        let results = build_palette_items("ops@[2001:db8::1]:2200", &hosts, &[]);
        let PaletteItem::QuickConnect(target) = &results[0] else {
            panic!("expected quick target")
        };
        assert_eq!(
            super::quick_endpoint_label(target),
            "ops@[2001:db8::1]:2200"
        );
        assert!(build_palette_items("connect host:0", &hosts, &[]).is_empty());
        assert!(build_palette_items("connect [2001:db8::1]oops", &hosts, &[]).is_empty());
    }

    #[test]
    fn palette_keyboard_cannot_activate_while_composing_editing_or_repeating() {
        use super::{PaletteKeyAction as Action, palette_key_action};
        assert_eq!(
            palette_key_action(false, false, false, false, "enter", Some(2)),
            Action::Ignore
        );
        assert_eq!(
            palette_key_action(true, true, false, false, "enter", Some(2)),
            Action::Ignore
        );
        assert_eq!(
            palette_key_action(true, false, true, false, "enter", Some(2)),
            Action::Ignore
        );
        assert_eq!(
            palette_key_action(true, false, false, true, "enter", Some(2)),
            Action::Suppress
        );
        assert_eq!(
            palette_key_action(true, false, false, false, "enter", None),
            Action::Suppress
        );
        assert_eq!(
            palette_key_action(true, false, false, false, "enter", Some(2)),
            Action::Activate(2)
        );
        assert_eq!(
            palette_key_action(true, false, false, true, "down", Some(2)),
            Action::Move(1)
        );
    }

    #[test]
    fn palette_results_keep_a_bounded_viewport_and_exact_identity() {
        assert_eq!(super::palette_results_height(360.), 100.);
        assert_eq!(super::palette_results_height(600.), 330.);
        assert_eq!(super::palette_results_height(1200.), 440.);
        let items = build_palette_items("prod", &sample_hosts(), &[]);
        let label = super::palette_endpoint_identity(&items[0]).unwrap();
        assert!(label.contains("Production"));
        assert!(label.contains("10.0.1.15:22"));
        assert!(label.contains("SSH"));
    }

    #[test]
    fn palette_preserves_exact_selection_or_requires_deliberate_reselection() {
        use super::{palette_scroll_index, palette_selection_index};
        let hosts = sample_hosts();
        let items = build_palette_items("", &hosts, &[]);
        let picked = items[0].clone();
        assert_eq!(palette_selection_index(&items, Some(&picked)), Some(0));
        assert_eq!(palette_scroll_index(&items, 0), 1);
        assert_eq!(palette_scroll_index(&items, 2), 4); // saved hosts header + actions header
        let mut changed = hosts.clone();
        changed[0].revision += 1;
        changed[0].profile.address = "192.0.2.8".into();
        let updated = build_palette_items("", &changed, &[]);
        assert_eq!(palette_selection_index(&updated, Some(&picked)), None);
        let removed = build_palette_items("", &hosts[1..], &[]);
        assert_eq!(palette_selection_index(&removed, Some(&picked)), None);
        let snippets = [UserSnippet {
            label: "x-note".into(),
            command: "uptime".into(),
        }];
        let old = build_palette_items("x-note", &[], &snippets);
        let selected = old.first().unwrap();
        let new = build_palette_items(
            "x-note",
            &[],
            &[UserSnippet {
                label: "x-note".into(),
                command: "df".into(),
            }],
        );
        assert_eq!(palette_selection_index(&new, Some(selected)), None);
    }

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

    #[cfg(target_os = "macos")]
    #[test]
    fn route_digit_keys_yield_to_session_tabs() {
        let predicate =
            KeyBindingContextPredicate::parse(super::DIGIT_ROUTE_CONTEXT.unwrap()).unwrap();
        let workspace = [KeyContext::parse("Workspace").unwrap()];
        let terminal = [
            KeyContext::parse("Workspace SessionTabs").unwrap(),
            KeyContext::parse("TerminalInput").unwrap(),
        ];
        assert!(predicate.depth_of(&workspace).is_some());
        assert_eq!(predicate.depth_of(&terminal), None);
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
            .chain([Tab::Settings, Tab::Replay])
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
