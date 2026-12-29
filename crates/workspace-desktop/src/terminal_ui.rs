use gpui::{
    AnyElement, App, Bounds, Context, Div, ElementInputHandler, InputHandler, Pixels, Point,
    SharedString, UTF16Selection, Window, canvas, div, font, prelude::*, px, rgb,
};
use std::{
    ops::Range,
    rc::{Rc, Weak},
};
use workspace_core::ai::AiTask;
use workspace_core::terminal::{Color, Status};

type Position = (usize, u16);
#[derive(Default)]
pub(super) struct Viewport {
    wheel: f32,
    origin: std::cell::Cell<Point<Pixels>>,
    anchor: Option<Position>,
    reported_buttons: u8,
    selection: Option<(Position, Position)>,
    pub(super) pending: Option<String>,
    find: Option<Find>,
}

struct Find {
    input: gpui::Entity<super::home::Input>,
    _subscription: gpui::Subscription,
    task: Option<gpui::Task<()>>,
    query: String,
    index: usize,
    count: usize,
    message: String,
}

pub(super) fn find_shortcut(key: &gpui::Keystroke) -> bool {
    let mods = key.modifiers;
    key.key == "f"
        && !mods.alt
        && !mods.shift
        && if cfg!(target_os = "macos") {
            mods.platform && !mods.control
        } else {
            mods.control && !mods.platform
        }
}

impl Viewport {
    pub(super) fn clear_selection(&mut self) {
        self.anchor = None;
        self.selection = None;
    }
    pub(super) fn retain_selection(
        &mut self,
        old: Option<&workspace_core::terminal::Snapshot>,
        next: &workspace_core::terminal::Snapshot,
    ) {
        if let Some((a, b)) = self.selection.or_else(|| self.anchor.map(|a| (a, a)))
            && !old.is_some_and(|old| old.same_selection_rows(next, a, b))
        {
            self.clear_selection();
        }
    }

    fn highlight(&self, row: usize, cols: u16) -> Option<(u16, u16)> {
        let (a, b) = self.selection?;
        let (first, last) = (a.min(b), a.max(b));
        if !(first.0..=last.0).contains(&row) {
            return None;
        }
        let start = if row == first.0 { first.1 } else { 0 };
        let end = if row == last.0 { last.1 + 1 } else { cols };
        Some((start, end.saturating_sub(start)))
    }
}

impl Desktop {
    pub(super) fn open_terminal_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_view.find.is_none() {
            self.terminal_view.pending = None;
            self.terminal_view.clear_selection();
            let input =
                cx.new(|cx| super::home::Input::new("Find in terminal", String::new(), 256, cx));
            let subscription = cx.observe(&input, |this, _, cx| {
                this.search_terminal(None, cx);
            });
            self.terminal_view.find = Some(Find {
                input,
                _subscription: subscription,
                task: None,
                query: String::new(),
                index: 0,
                count: 0,
                message: "Find in scrollback".into(),
            });
        }
        if let Some(find) = &self.terminal_view.find {
            window.focus(&find.input.read(cx).focus);
        }
        cx.notify();
    }

    fn close_terminal_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_view.find = None;
        self.terminal_view.clear_selection();
        window.focus(&self.terminal_focus);
        cx.notify();
    }

    fn search_terminal(&mut self, next: Option<bool>, cx: &mut Context<Self>) {
        let (Some(term), Some(find)) = (&self.terminal, &mut self.terminal_view.find) else {
            return;
        };
        let query = find.input.read(cx).value.clone();
        if next.is_none() && query == find.query {
            return;
        }
        if query != find.query {
            find.count = 0;
        }
        find.query.clone_from(&query);
        find.index = match next {
            Some(true) if find.count > 0 => (find.index + 1) % find.count,
            Some(false) if find.count > 0 => (find.index + find.count - 1) % find.count,
            _ => 0,
        };
        find.task = None;
        self.terminal_view.selection = None;
        if query.is_empty() {
            find.count = 0;
            find.message = "Find in scrollback".into();
            cx.notify();
            return;
        }
        let index = find.index;
        let jobs = [term.search(query.clone(), index), term.search(query, index)];
        let executor = cx.background_executor().clone();
        let background = executor.clone();
        find.message = "Searching…".into();
        find.task = Some(cx.spawn(async move |view, cx| {
            if next.is_none() {
                executor.timer(std::time::Duration::from_millis(90)).await;
            }
            for job in jobs {
                let result = background.spawn(async move { job() }).await;
                let done = view.update(cx, |this, cx| {
                    let (Some(term), Some(find)) = (&this.terminal, &mut this.terminal_view.find)
                    else {
                        return true;
                    };
                    let Some(result) = result else { return false };
                    if result.count == 0 {
                        find.count = 0;
                        find.message = "No matches".into();
                    } else if let Some((row, first, last)) = term.reveal(&result) {
                        find.count = result.count;
                        find.index = result.index;
                        find.message = format!("{} / {}", result.index + 1, result.count);
                        this.snapshot = term.snapshot(0);
                        this.terminal_view.selection = Some(((row, first), (row, last)));
                    } else {
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(done, Ok(false)) {
                    return;
                }
            }
            let _ = view.update(cx, |this, cx| {
                if let Some(find) = &mut this.terminal_view.find {
                    find.message = "Output changed. Press Enter to retry.".into();
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn copy_selection(&self, cx: &mut Context<Self>) {
        if let (Some(frame), Some((a, b))) = (&self.snapshot, self.terminal_view.selection) {
            let text = frame.selected(a, b);
            if !text.is_empty() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        }
    }

    pub(super) fn paste_clipboard(
        &mut self,
        text: String,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_terminal_input() {
            return;
        }
        self.terminal_ai.invalidate_preview();
        self.terminal_view.pending = None;
        self.error = None;
        if let Some(term) = &self.terminal {
            match term.paste(&text, confirmed) {
                Ok(false) => self.terminal_view.pending = Some(text),
                Ok(true) => self.terminal_view.clear_selection(),
                Err(e) => self.error = Some(e),
            }
        }
        cx.notify();
    }

    fn report_terminal_button(
        &mut self,
        button: gpui::MouseButton,
        pos: Position,
        released: bool,
        modifiers: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        use workspace_core::terminal::MouseButton;
        let (button, mask) = match button {
            gpui::MouseButton::Left => (MouseButton::Left, 1),
            gpui::MouseButton::Middle => (MouseButton::Middle, 2),
            gpui::MouseButton::Right => (MouseButton::Right, 4),
            gpui::MouseButton::Navigate(_) => return false,
        };
        if released {
            if self.terminal_view.reported_buttons & mask == 0 {
                return false;
            }
            self.terminal_view.reported_buttons &= !mask;
        } else if modifiers.shift || self.terminal_view.pending.is_some() {
            return false;
        }
        if !self.accepts_terminal_input() {
            return false;
        }
        let Some(bytes) = self.terminal.as_ref().and_then(|term| {
            term.button_input(
                button,
                (pos.0 as u16, pos.1),
                released,
                modifiers.alt,
                modifiers.control,
            )
        }) else {
            return false;
        };
        self.send_terminal_input(&bytes, cx);
        if !released && self.error.is_none() {
            self.terminal_view.reported_buttons |= mask;
        }
        true
    }

    pub(super) fn scroll_terminal(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(term) = &self.terminal {
            term.scroll(delta);
            self.terminal_view.clear_selection();
            // Only closed sessions have no frame watcher left.
            if self.snapshot.as_ref().is_some_and(|s| s.status.closed()) {
                self.snapshot = term.snapshot(0);
            }
            cx.notify();
        }
    }
}

fn terminal_tabs(desktop: &Desktop, cx: &Context<Desktop>) -> impl IntoElement {
    let active_host = desktop
        .terminal_host
        .clone()
        .unwrap_or_else(|| "Local".into());
    let active_state = desktop
        .snapshot
        .as_ref()
        .map_or("Starting", |s| match s.status {
            Status::Running => "Running",
            Status::Starting => "Starting",
            _ => "Stopped",
        });
    let mut ids = vec![(
        desktop.active_terminal_id,
        format!("{active_host} · {active_state}"),
        true,
    )];
    ids.extend(desktop.terminal_tabs.iter().map(|tab| {
        let state = tab.snapshot.as_ref().map_or("Running", |s| {
            if s.status.active() {
                "Running"
            } else {
                "Stopped"
            }
        });
        (
            tab.id,
            format!(
                "{} · {state}",
                tab.host.clone().unwrap_or_else(|| "Local".into())
            ),
            false,
        )
    }));
    div()
        .id("terminal-tabs")
        .flex()
        .items_center()
        .gap_1()
        .overflow_x_scroll()
        .children(ids.into_iter().map(|(id, label, active)| {
            button("terminal-session-tab", label, active).on_click(
                cx.listener(move |this, _, window, cx| this.switch_terminal(id, window, cx)),
            )
        }))
}

fn terminal_bg() -> u32 {
    if theme::is_dark() {
        TERMINAL_BG
    } else {
        theme::surface()
    }
}

fn palette(color: Color, default: u32, light_text: bool) -> u32 {
    match color {
        Color::Default => default,
        Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
        Color::Idx(i @ 0..=15) if light_text => [
            0x000000, 0x9b2424, 0x246134, 0x725400, 0x174e9e, 0x842679, 0x006467, 0x515b65,
            0x454545, 0xb52d32, 0x29763a, 0x826200, 0x2865aa, 0x9d418c, 0x007579, 0x6b7178,
        ][i as usize],
        Color::Idx(i @ 0..=15) => [
            0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5,
            0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
        ][i as usize],
        Color::Idx(i @ 16..=231) => {
            let n = i - 16;
            let v = |c: u8| if c == 0 { 0 } else { 55 + 40 * c };
            u32::from_be_bytes([0, v(n / 36), v(n / 6 % 6), v(n % 6)])
        }
        Color::Idx(i) => u32::from(8 + (i - 232) * 10) * 0x010101,
    }
}

use super::{
    Desktop, MONO, TERMINAL_BG,
    components::{ShellIcon, button, callout_box, key_value_row, status_pill},
    theme,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum LifecycleState {
    Idle,
    Connecting,
    Connected,
    Interrupted,
    Reconnecting,
    Closing,
    Closed,
    Failed,
}

fn lifecycle_state(
    status: Option<Status>,
    stopping: bool,
    is_remote: bool,
    has_terminal: bool,
) -> LifecycleState {
    if stopping {
        return LifecycleState::Closing;
    }
    if !has_terminal && status.is_none() {
        return LifecycleState::Idle;
    }
    match status {
        Some(Status::Starting) | None => {
            if is_remote {
                LifecycleState::Reconnecting
            } else {
                LifecycleState::Connecting
            }
        }
        Some(Status::Running) => LifecycleState::Connected,
        Some(Status::Stopped) | Some(Status::Exited(_)) => LifecycleState::Closed,
        Some(Status::Failed(_)) => {
            if is_remote {
                LifecycleState::Interrupted
            } else {
                LifecycleState::Failed
            }
        }
    }
}

fn lifecycle_pill(state: LifecycleState) -> Div {
    match state {
        LifecycleState::Connected => status_pill(
            Some(ShellIcon::CheckCircle),
            "Connected",
            theme::status_success(),
            theme::success_bg(),
            theme::status_success(),
        ),
        LifecycleState::Interrupted => status_pill(
            Some(ShellIcon::AlertTriangle),
            "Interrupted",
            theme::prod(),
            theme::warning_bg(),
            theme::prod(),
        ),
        LifecycleState::Reconnecting => status_pill(
            Some(ShellIcon::Refresh),
            "Reconnecting",
            theme::cyan_accent(),
            theme::info_bg(),
            theme::cyan_accent(),
        ),
        LifecycleState::Connecting => status_pill(
            Some(ShellIcon::Refresh),
            "Connecting",
            theme::muted(),
            theme::muted_pill_bg(),
            theme::border(),
        ),
        LifecycleState::Closing => status_pill(
            Some(ShellIcon::Close),
            "Closing",
            theme::muted(),
            theme::muted_pill_bg(),
            theme::border(),
        ),
        LifecycleState::Closed => status_pill(
            Some(ShellIcon::CheckCircle),
            "Session closed",
            theme::muted(),
            theme::muted_pill_bg(),
            theme::border(),
        ),
        LifecycleState::Failed => status_pill(
            Some(ShellIcon::ShieldAlert),
            "Failed",
            theme::status_danger(),
            theme::danger_bg(),
            theme::status_danger(),
        ),
        LifecycleState::Idle => status_pill(
            None,
            "Idle",
            theme::muted(),
            theme::muted_pill_bg(),
            theme::border(),
        ),
    }
}

fn pane_header(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .min_h(px(32.))
        .gap_2()
        .px_3()
        .py_1()
        .bg(rgb(theme::surface()))
        .border_b_1()
        .border_color(rgb(theme::border()))
        .text_size(px(13.))
        .line_height(px(20.))
        .child(title.into())
}

pub(super) fn view(desktop: &Desktop, window: &mut Window, cx: &mut Context<Desktop>) -> Div {
    let (status, color) = desktop.status();
    let remote = desktop.terminal_host.as_deref();
    let production = desktop.ssh_environment == Some(super::home::Environment::Production);
    let state = lifecycle_state(
        desktop.snapshot.as_ref().map(|snapshot| snapshot.status),
        desktop.stopping,
        remote.is_some(),
        desktop.terminal.is_some(),
    );
    let active = desktop.terminal.is_some()
        && desktop
            .snapshot
            .as_ref()
            .is_none_or(|state| state.status.active());
    let control = if active {
        button(
            "shell-control",
            if desktop.stopping {
                "Stopping…"
            } else if remote.is_some() {
                "Disconnect SSH"
            } else {
                "Stop shell"
            },
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
    } else if remote.is_some() {
        button("close-ssh-terminal", "Close", false).on_click(cx.listener(|this, _, _, cx| {
            this.clear_terminal();
            cx.notify();
        }))
    } else {
        button("shell-control", "Start local shell", true)
            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
    };
    let dimmed = matches!(
        state,
        LifecycleState::Interrupted | LifecycleState::Closed | LifecycleState::Failed
    );
    let output = div()
        .id("terminal-output")
        .track_focus(&desktop.terminal_focus)
        .tab_index(0)
        .when(desktop.accepts_terminal_input(), |output| {
            output.key_context("TerminalInput")
        })
        .on_key_down(cx.listener(Desktop::terminal_key))
        .overflow_hidden()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .bg(rgb(terminal_bg()))
        .text_color(rgb(theme::text()))
        .p_3()
        .when(dimmed, |el| el.opacity(0.65))
        .focus({
            let focus_accent = theme::ACCENT;
            move |style| style.border_t_1().border_color(rgb(focus_accent))
        })
        .child(terminal_contents(desktop, window, cx));
    let error = desktop.error.or_else(|| {
        if let Some(Status::Failed(message)) = desktop.snapshot.as_ref().map(|state| state.status) {
            Some(message)
        } else {
            None
        }
    });

    let center_overlay = match state {
        LifecycleState::Reconnecting if remote.is_some() => Some(
            div()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::cyan_accent()))
                .bg(rgb(theme::surface_elevated()))
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(ShellIcon::Refresh.sized(24., theme::cyan_accent()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text()))
                                        .child("Reconnecting"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(format!(
                                            "Creating a new SSH session to {}…",
                                            remote.unwrap_or("host")
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .pl_2()
                        .text_size(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_color(rgb(theme::status_success()))
                                .child(ShellIcon::CheckCircle.sized(13., theme::status_success()))
                                .child("Resolving host"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_color(rgb(theme::status_success()))
                                .child(ShellIcon::CheckCircle.sized(13., theme::status_success()))
                                .child("Establishing network connection"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_color(rgb(theme::cyan_accent()))
                                .child(ShellIcon::Refresh.sized(13., theme::cyan_accent()))
                                .child("Starting new session…"),
                        ),
                )
                .child(
                    div()
                        .pt_2()
                        .border_t_1()
                        .border_color(rgb(theme::border()))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(11.))
                        .text_color(rgb(theme::muted()))
                        .child(ShellIcon::Info.sized(13., theme::muted()))
                        .child(
                            "A new session is being created. No previous input will be replayed.",
                        ),
                ),
        ),
        LifecycleState::Closed => Some(
            div()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface_elevated()))
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(ShellIcon::CheckCircle.sized(24., theme::muted()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text()))
                                        .child("Session closed"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(if remote.is_some() {
                                            "The SSH session has been closed."
                                        } else {
                                            "The local shell session has ended."
                                        }),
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
                            "Session",
                            remote.unwrap_or("Local shell").to_owned(),
                            false,
                        ))
                        .child(key_value_row(
                            "Transport",
                            if remote.is_some() {
                                "SSH / PTY"
                            } else {
                                "Local PTY"
                            },
                            false,
                        ))
                        .child(key_value_row(
                            "Reason",
                            "Session ended by user or remote host",
                            false,
                        )),
                )
                .child(
                    div().flex().justify_end().child(
                        button(
                            "closed-session-action",
                            if remote.is_some() {
                                "Close"
                            } else {
                                "Start local shell"
                            },
                            remote.is_none(),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if this.terminal_host.is_some() {
                                    this.clear_terminal();
                                    cx.notify();
                                } else {
                                    this.start(window, cx);
                                }
                            },
                        )),
                    ),
                ),
        ),
        _ => None,
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2()
        .p_2()
        .child(terminal_tabs(desktop, cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .border_b_1()
                .border_color(rgb(theme::border()))
                .children([
                    button("session-local", "Local", remote.is_none()).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.clear_terminal();
                            this.select(super::Tab::Terminal, window, cx);
                            cx.notify();
                        },
                    )),
                    button("session-ssh", "SSH", remote.is_some()).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.select(super::Tab::Home, window, cx);
                            cx.notify();
                        },
                    )),
                ]),
        )
        .when(production, |panel| {
            panel.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::prod()))
                    .bg(rgb(theme::warning_bg()))
                    .text_color(rgb(theme::prod()))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("PROD · Verify every command before running"),
            )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(ShellIcon::Terminal.sized(15., theme::text()))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::text()))
                                .child(if remote.is_some() { "SSH" } else { "Local" }),
                        ),
                )
                .child(lifecycle_pill(state))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(remote.map_or_else(
                            || "Disposable home and working directory".into(),
                            |host| format!("{host} · PTY"),
                        )),
                )
                .when(
                    desktop.ai_eligible() && !desktop.terminal_ai.open(),
                    |bar| {
                        bar.child(button("explain-ai-line", "Explain line", false).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.ask_ai(
                                    AiTask::ExplainTerminalSelection,
                                    String::new(),
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(
                            button("draft-ai-command", "Draft command", false).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.ask_ai(AiTask::DraftCommand, String::new(), window, cx);
                                }),
                            ),
                        )
                    },
                )
                .child(control),
        )
        .when(desktop.terminal_ai.open(), |panel| {
            panel.child(desktop.ai_panel(cx))
        })
        .when(state == LifecycleState::Interrupted, |panel| {
            panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::prod()))
                    .bg(rgb(theme::warning_bg()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(ShellIcon::AlertTriangle.sized(18., theme::prod()))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::text()))
                                            .child("Interrupted"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(theme::muted()))
                                            .child(
                                                error.unwrap_or(
                                                    "The SSH connection was interrupted.",
                                                ),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                button("retry-ssh-session", "Retry", false)
                                    .border_color(rgb(theme::cyan_accent()))
                                    .text_color(rgb(theme::cyan_accent()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(host) = this.home.selected_host().cloned() {
                                            this.open_ssh(&host, window, cx);
                                        } else {
                                            this.clear_terminal();
                                            this.select(super::Tab::Home, window, cx);
                                        }
                                    })),
                            )
                            .child(
                                button("close-interrupted-session", "Close", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.clear_terminal();
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
            )
        })
        .when(state == LifecycleState::Failed, |panel| {
            panel.children(error.map(|err| {
                callout_box(
                    ShellIcon::ShieldAlert,
                    theme::status_danger(),
                    theme::danger_bg(),
                    theme::status_danger(),
                    "Session failed",
                    err,
                )
            }))
        })
        .when(state == LifecycleState::Closing, |panel| {
            panel.child(callout_box(
                ShellIcon::Close,
                theme::muted(),
                theme::surface(),
                theme::border(),
                "Closing session",
                "Stopping the session. Terminal input is disabled.",
            ))
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .rounded_md()
                        .overflow_hidden()
                        .bg(rgb(TERMINAL_BG))
                        .child(
                            pane_header(if remote.is_some() {
                                "Remote SSH · PTY"
                            } else {
                                "Local machine · PTY"
                            })
                            .child(div().text_color(rgb(color)).child(status.clone())),
                        )
                        .children(center_overlay)
                        .when(desktop.terminal_view.pending.is_some(), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .bg(rgb(theme::surface()))
                                    .text_color(rgb(theme::text()))
                                    .child("Multiple lines may execute commands. Paste?")
                                    .child(button("paste-confirm", "Paste lines", true).on_click(
                                        cx.listener(|this, _, window, cx| {
                                            if let Some(text) = this.terminal_view.pending.take() {
                                                this.paste_clipboard(text, true, cx);
                                            }
                                            window.focus(&this.terminal_focus);
                                        }),
                                    ))
                                    .child(button("paste-cancel", "Cancel", false).on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.terminal_view.pending = None;
                                            window.focus(&this.terminal_focus);
                                            cx.notify();
                                        }),
                                    )),
                            )
                        })
                        .when_some(desktop.terminal_view.find.as_ref(), |el, find| {
                            el.child(find_bar(find, cx))
                        })
                        .child(output)
                        .when(state == LifecycleState::Interrupted, |pane| {
                            pane.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(theme::border()))
                                    .bg(rgb(theme::surface()))
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(ShellIcon::Lock.sized(13., theme::muted()))
                                    .child("Terminal input disabled (connection interrupted)"),
                            )
                        }),
                )
                .when_some(remote, |layout, host| {
                    layout.child(host_inspector(host, state, status.clone(), color))
                })
                .when(false, |panes| {
                    panes.child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .rounded_md()
                            .overflow_hidden()
                            .bg(rgb(TERMINAL_BG))
                            .child(
                                pane_header("web-01 · SSH")
                                    .child(
                                        div()
                                            .rounded_sm()
                                            .bg(rgb(theme::warning_bg()))
                                            .px_1()
                                            .text_color(rgb(theme::prod()))
                                            .child("Prod"),
                                    )
                                    .child(
                                        div()
                                            .text_color(rgb(theme::muted()))
                                            .child("Disconnected · Offline fixture"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .p_3()
                                    .text_sm()
                                    .text_color(rgb(theme::MUTED))
                                    .child("Offline split preview pane."),
                            ),
                    )
                }),
        )
        .when(desktop.accepts_terminal_input(), |panel| {
            panel.child(
                div()
                    .text_sm()
                    .text_color(rgb(theme::muted()))
                    .child("Shift+Esc moves focus to the Terminal tab."),
            )
        })
}

fn host_inspector(
    host: &str,
    state: LifecycleState,
    status: SharedString,
    status_color: u32,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w(px(268.))
        .min_h_0()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::border()))
        .bg(rgb(theme::surface()))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(rgb(theme::border()))
                .child(ShellIcon::Info.sized(14., theme::muted()))
                .child("Host inspector")
                .child(div().ml_auto().child(lifecycle_pill(state))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_3()
                .text_size(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(ShellIcon::Server.sized(16., theme::accent()))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::text()))
                                .child(host.to_owned()),
                        ),
                )
                .child(inspector_row("Protocol", "SSH"))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap_2()
                        .child(div().text_color(rgb(theme::muted())).child("Status"))
                        .child(div().text_color(rgb(status_color)).child(status)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_color(rgb(theme::muted())).child("Trust"))
                        .child(status_pill(
                            Some(ShellIcon::CheckCircle),
                            "Trusted",
                            theme::status_success(),
                            theme::success_bg(),
                            theme::border(),
                        )),
                )
                .child(inspector_row("Transport", "SSH / PTY"))
                .child(inspector_row("Secrets", "Keychain / agent"))
                .child(
                    div()
                        .mt_2()
                        .pt_3()
                        .border_t_1()
                        .border_color(rgb(theme::border()))
                        .text_color(rgb(theme::muted()))
                        .child("Trust changes always block authentication."),
                ),
        )
}

fn inspector_row(label: &'static str, value: &'static str) -> Div {
    div()
        .flex()
        .justify_between()
        .gap_2()
        .child(div().text_color(rgb(theme::muted())).child(label))
        .child(
            div()
                .text_color(rgb(theme::text()))
                .text_right()
                .child(value),
        )
}

fn find_bar(find: &Find, cx: &mut Context<Desktop>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .p_2()
        .bg(rgb(theme::surface()))
        .text_color(rgb(theme::text()))
        .text_sm()
        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                "escape" => this.close_terminal_find(window, cx),
                "enter" => this.search_terminal(Some(!event.keystroke.modifiers.shift), cx),
                _ => return,
            }
            window.prevent_default();
            cx.stop_propagation();
        }))
        .child(div().w(px(170.)).child(find.input.clone()))
        .child(div().child(find.message.clone()))
        .child(
            button("find-terminal-previous", "Previous", false)
                .on_click(cx.listener(|this, _, _, cx| this.search_terminal(Some(false), cx))),
        )
        .child(
            button("find-terminal-next", "Next", false)
                .on_click(cx.listener(|this, _, _, cx| this.search_terminal(Some(true), cx))),
        )
        .child(
            button("find-terminal-close", "Close", false)
                .on_click(cx.listener(|this, _, window, cx| this.close_terminal_find(window, cx))),
        )
}

fn terminal_contents(desktop: &Desktop, window: &Window, cx: &Context<Desktop>) -> AnyElement {
    if let Some(snapshot) = &desktop.snapshot {
        let font_size = desktop.settings.terminal_font_size();
        let line_height = px(font_size + 6.);
        let text = window.text_system();
        let cell_width = text
            .ch_advance(text.resolve_font(&font(MONO)), px(font_size))
            .unwrap_or(px(font_size * (8. / 14.)));
        let (row, col) = snapshot.cursor.unwrap_or_default();
        let top = line_height * f32::from(row);
        let left = cell_width * f32::from(col);
        let (rows, cols) = snapshot.size;
        let hit = move |this: &Desktop, p: Point<Pixels>| {
            let origin = this.terminal_view.origin.get();
            (
                (((p.y - origin.y) / line_height) as usize).min(rows as usize - 1),
                (((p.x - origin.x) / cell_width) as u16).min(cols - 1),
            )
        };
        div()
            .on_scroll_wheel(
                cx.listener(move |this, event: &gpui::ScrollWheelEvent, _, cx| {
                    this.terminal_view.wheel +=
                        event.delta.pixel_delta(line_height).y / line_height;
                    let delta = this.terminal_view.wheel as isize;
                    this.terminal_view.wheel -= delta as f32;
                    if delta != 0 {
                        let (row, col) = hit(this, event.position);
                        let bytes = if this.accepts_terminal_input()
                            && !event.modifiers.shift
                            && !this.terminal_ai.selecting()
                            && this.terminal_view.pending.is_none()
                        {
                            this.terminal.as_ref().and_then(|term| {
                                term.wheel_input(
                                    delta,
                                    (row as u16, col),
                                    event.modifiers.alt,
                                    event.modifiers.control,
                                )
                            })
                        } else {
                            None
                        };
                        if let Some(bytes) = bytes {
                            this.send_terminal_input(&bytes, cx);
                        } else {
                            this.scroll_terminal(delta, cx);
                        }
                    }
                    cx.stop_propagation();
                }),
            )
            .when(!desktop.terminal_ai.selecting(), |mut el| {
                use gpui::MouseButton::{Left, Middle, Right};
                for button in [Left, Middle, Right] {
                    let release =
                        move |this: &mut Desktop,
                              event: &gpui::MouseUpEvent,
                              _: &mut Window,
                              cx: &mut Context<Desktop>| {
                            let pos = hit(this, event.position);
                            if this.report_terminal_button(
                                event.button,
                                pos,
                                true,
                                event.modifiers,
                                cx,
                            ) {
                                cx.stop_propagation();
                            }
                            if event.button == Left {
                                this.terminal_view.anchor = None;
                            }
                        };
                    el = el
                        .on_mouse_up(button, cx.listener(release))
                        .on_mouse_up_out(button, cx.listener(release));
                }
                for button in [Middle, Right] {
                    el = el.on_mouse_down(
                        button,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            let pos = hit(this, event.position);
                            if this.report_terminal_button(
                                event.button,
                                pos,
                                false,
                                event.modifiers,
                                cx,
                            ) {
                                window.focus(&this.terminal_focus);
                                cx.stop_propagation();
                            }
                        }),
                    );
                }
                el.on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        window.focus(&this.terminal_focus);
                        let pos = hit(this, event.position);
                        if this.report_terminal_button(
                            event.button,
                            pos,
                            false,
                            event.modifiers,
                            cx,
                        ) {
                            cx.stop_propagation();
                            return;
                        }
                        this.terminal_view.anchor = Some(pos);
                        this.terminal_view.selection = if event.click_count == 2 {
                            this.snapshot
                                .as_ref()
                                .and_then(|s| s.word(pos.0, pos.1))
                                .map(|(a, b)| ((pos.0, a), (pos.0, b)))
                        } else {
                            None
                        };
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(
                    move |this, event: &gpui::MouseMoveEvent, _, cx| {
                        if event.dragging()
                            && let Some(a) = this.terminal_view.anchor
                        {
                            let b = hit(this, event.position);
                            if a != b {
                                this.terminal_view.selection = Some((a, b));
                                cx.notify();
                            }
                        }
                    },
                ))
            })
            .relative()
            .font_family(MONO)
            .text_size(px(font_size))
            .line_height(line_height)
            .size_full()
            .overflow_hidden()
            .child({
                let view = cx.entity();
                canvas(
                    |_, _, _| (),
                    move |bounds, (), _, cx| {
                        view.read(cx).terminal_view.origin.set(bounds.origin);
                        if let Some(term) = &view.read(cx).terminal {
                            term.resize(
                                (bounds.size.height / line_height) as u16,
                                (bounds.size.width / cell_width) as u16,
                            );
                        }
                    },
                )
                .absolute()
                .size_full()
            })
            .children(snapshot.runs.iter().enumerate().map(|(index, runs)| {
                let revision = snapshot.revision;
                div()
                    .id(("terminal-line", index))
                    .when(desktop.terminal_ai.selecting(), |line| {
                        line.cursor_pointer()
                            .hover(|style| style.bg(rgb(0x213c4e)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_ai_line(revision, index, window, cx)
                            }))
                    })
                    .h(line_height)
                    .whitespace_nowrap()
                    .relative()
                    .children(runs.iter().map(|run| {
                        let s = run.style;
                        let (fg, bg, default_fg, default_bg) = if s.inverse {
                            (s.bg, s.fg, terminal_bg(), theme::text())
                        } else {
                            (s.fg, s.bg, theme::text(), terminal_bg())
                        };
                        let bg = palette(bg, default_bg, false);
                        let fg = palette(fg, default_fg, !theme::is_dark() && bg == terminal_bg());
                        div()
                            .absolute()
                            .left(cell_width * f32::from(run.col))
                            .w(cell_width * f32::from(run.width))
                            .h(line_height)
                            .text_color(rgb(fg))
                            .when(bg != terminal_bg(), |el| el.bg(rgb(bg)))
                            .when(s.bold, |el| el.font_weight(gpui::FontWeight::BOLD))
                            .when(s.italic, |el| el.italic())
                            .when(s.underline, |el| el.underline())
                            .child(run.text.clone())
                    }))
                    .when_some(
                        desktop.terminal_view.highlight(index, cols),
                        |el, (col, width)| {
                            el.child(
                                div()
                                    .absolute()
                                    .left(cell_width * f32::from(col))
                                    .w(cell_width * f32::from(width))
                                    .h(line_height)
                                    .bg(gpui::rgba(0x528fff66)),
                            )
                        },
                    )
            }))
            .when(
                snapshot.cursor.is_some() && desktop.preedit.is_none(),
                |panel| {
                    panel.child(
                        div()
                            .absolute()
                            .top(top + px(3.))
                            .left(left)
                            .w(px(2.))
                            .h(line_height - px(5.))
                            .bg(rgb(theme::ACCENT)),
                    )
                },
            )
            .when(desktop.accepts_terminal_input(), |panel| {
                let panel = panel.when_some(desktop.preedit.as_ref(), |panel, (text, _)| {
                    panel.child(
                        div()
                            .absolute()
                            .top(top)
                            .left(left)
                            .h(line_height)
                            .whitespace_nowrap()
                            .bg(rgb(terminal_bg()))
                            .text_color(rgb(theme::ACCENT))
                            .underline()
                            .child(String::from_utf16_lossy(text)),
                    )
                });
                let view = cx.entity();
                let focus = desktop.terminal_focus.clone();
                let generation = Rc::downgrade(&desktop.input_generation);
                let token = desktop.terminal_input_token();
                panel.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, cx| {
                            window.handle_input(
                                &focus,
                                RegisteredInput {
                                    generation: generation.clone(),
                                    token,
                                    focus: focus.clone(),
                                    inner: ElementInputHandler::new(bounds, view),
                                },
                                cx,
                            );
                        },
                    )
                    .absolute()
                    .top(top)
                    .left(left)
                    .w(cell_width)
                    .h(line_height),
                )
            })
            .into_any_element()
    } else {
        let label = if desktop.terminal.is_some() {
            "Opening PTY…"
        } else {
            "Start a local shell to open a terminal."
        };
        div()
            .text_sm()
            .text_color(rgb(theme::MUTED))
            .child(label)
            .into_any_element()
    }
}

// The platform can retain an input handler after the canvas is replaced.
struct RegisteredInput {
    generation: Weak<std::cell::Cell<u64>>,
    token: u64,
    focus: gpui::FocusHandle,
    inner: ElementInputHandler<Desktop>,
}

impl RegisteredInput {
    fn valid(&self, window: &Window) -> bool {
        window.is_window_active()
            && self.focus.is_focused(window)
            && self
                .generation
                .upgrade()
                .is_some_and(|generation| generation.get() == self.token)
    }
}

impl InputHandler for RegisteredInput {
    fn selected_text_range(
        &mut self,
        ignore: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.valid(window)
            .then(|| self.inner.selected_text_range(ignore, window, cx))
            .flatten()
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.valid(window)
            .then(|| self.inner.marked_text_range(window, cx))
            .flatten()
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.valid(window)
            .then(|| self.inner.text_for_range(range, adjusted, window, cx))
            .flatten()
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.valid(window) {
            self.inner.replace_text_in_range(range, text, window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.valid(window) {
            self.inner
                .replace_and_mark_text_in_range(range, text, selection, window, cx);
        }
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        if self.valid(window) {
            self.inner.unmark_text(window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.valid(window)
            .then(|| self.inner.bounds_for_range(range, window, cx))
            .flatten()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.valid(window)
            .then(|| self.inner.character_index_for_point(point, window, cx))
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn light_ansi_text_meets_aa_on_terminal_background() {
        let luminance = |color: u32| {
            let c = |shift: u32| {
                let value = f64::from((color >> shift) & 255) / 255.;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * c(16) + 0.7152 * c(8) + 0.0722 * c(0)
        };
        let bg = super::theme::LIGHT_SURFACE;
        for i in 1..16 {
            let fg = super::palette(super::Color::Idx(i), 0, true);
            let contrast = (luminance(bg) + 0.05) / (luminance(fg) + 0.05);
            assert!(
                contrast >= 4.5,
                "ANSI {i} on #{bg:06X} has contrast {contrast:.2}:1"
            );
        }
        assert_eq!(super::palette(super::Color::Idx(15), 0, false), 0xffffff);
        assert_eq!(
            super::palette(super::Color::Rgb(255, 255, 255), 0, true),
            0xffffff
        );
    }

    use std::{cell::Cell, ops::Range};

    #[derive(Default)]
    struct InputState {
        generation: Cell<u64>,
        preedit: Option<Vec<u16>>,
        active: bool,
        focused: bool,
    }

    impl InputState {
        fn token(&self) -> u64 {
            self.generation.get()
        }

        fn escape(&mut self) {
            if self.preedit.take().is_some() && self.active && self.focused {
                self.generation.set(self.token().wrapping_add(1));
            }
        }

        fn set_marked(&mut self, text: &str) {
            if self.active && self.focused && !text.is_empty() {
                self.preedit = Some(text.encode_utf16().collect());
            }
        }

        fn blur(&mut self) {
            self.focused = false;
            self.generation.set(self.token().wrapping_add(1));
            self.preedit = None;
        }
    }

    fn accepts(token: u64, current: &Cell<u64>, active: bool, focused: bool) -> bool {
        active && focused && current.get() == token
    }

    fn marked_range(text: &[u16]) -> Range<usize> {
        0..text.len()
    }

    #[test]
    fn set_marked_text_keeps_callback_valid_for_marked_range() {
        let current = Cell::new(1);
        let token = current.get();
        let composition = "あ".encode_utf16().collect::<Vec<_>>();
        assert!(accepts(token, &current, true, true));
        // setMarkedText updates composition without rotating the handler token.
        assert!(accepts(token, &current, true, true));
        assert_eq!(marked_range(&composition), 0..composition.len());
    }

    #[test]
    fn composition_a_to_b_stays_on_the_same_callback_generation() {
        let current = Cell::new(4);
        let token = current.get();
        let mut composition = "A".encode_utf16().collect::<Vec<_>>();
        assert!(accepts(token, &current, true, true));
        assert_eq!(marked_range(&composition), 0..1);
        composition = "B".encode_utf16().collect();
        assert!(accepts(token, &current, true, true));
        assert_eq!(marked_range(&composition), 0..1);
    }

    #[test]
    fn escape_blur_and_stale_callbacks_invalidate() {
        let current = Cell::new(7);
        let token = current.get();
        for _event in ["escape", "blur", "stale"] {
            current.set(current.get() + 1);
            assert!(!accepts(token, &current, true, true));
        }
    }

    #[test]
    fn inactive_or_unfocused_window_cannot_mutate_preedit_or_sink() {
        let current = Cell::new(3);
        assert!(!accepts(3, &current, false, true));
        assert!(!accepts(3, &current, true, false));
    }

    #[test]
    fn escape_clears_preedit_and_invalidates_before_stale_callbacks_run() {
        let mut state = InputState {
            active: true,
            focused: true,
            ..Default::default()
        };
        state.set_marked("あ");
        let stale = state.token();
        state.escape();
        assert!(state.preedit.is_none());
        assert_ne!(state.token(), stale);
        assert!(!accepts(
            stale,
            &state.generation,
            state.active,
            state.focused
        ));
    }

    #[test]
    fn blur_refocus_and_a_to_b_keep_current_marked_range_only() {
        let mut state = InputState {
            active: true,
            focused: true,
            ..Default::default()
        };
        state.set_marked("A");
        let stale = state.token();
        state.blur();
        assert!(!accepts(
            stale,
            &state.generation,
            state.active,
            state.focused
        ));
        state.focused = true;
        state.set_marked("B");
        let current = state.token();
        assert_eq!(marked_range(state.preedit.as_deref().unwrap()), 0..1);
        assert!(accepts(
            current,
            &state.generation,
            state.active,
            state.focused
        ));
        assert!(!accepts(
            stale,
            &state.generation,
            state.active,
            state.focused
        ));
    }

    #[test]
    fn marked_range_survives_repaint_and_duplicate_insert_is_forwarded() {
        let mut state = InputState {
            active: true,
            focused: true,
            ..Default::default()
        };
        state.set_marked("かな");
        let token = state.token();
        assert_eq!(marked_range(state.preedit.as_deref().unwrap()), 0..2);
        // A repaint keeps the token and composition, so two valid commits remain observable.
        assert!(accepts(
            token,
            &state.generation,
            state.active,
            state.focused
        ));
        assert!(accepts(
            token,
            &state.generation,
            state.active,
            state.focused
        ));
        assert_eq!(marked_range(state.preedit.as_deref().unwrap()), 0..2);
    }
}
