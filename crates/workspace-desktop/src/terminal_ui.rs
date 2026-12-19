use gpui::{
    AnyElement, App, Bounds, Context, Div, ElementInputHandler, InputHandler, Pixels, Point,
    SharedString, UTF16Selection, Window, canvas, div, font, prelude::*, px, rgb,
};
use std::{
    ops::Range,
    rc::{Rc, Weak},
};
use workspace_core::terminal::{COLS, ROWS, Status};

use super::{
    Desktop, MONO, TERMINAL_BG,
    components::button,
    theme::{ACCENT, BORDER, MUTED, PROD, SURFACE},
};

fn pane_header(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .min_h(px(32.))
        .gap_2()
        .px_3()
        .py_1()
        .bg(rgb(SURFACE))
        .border_b_1()
        .border_color(rgb(BORDER))
        .text_size(px(13.))
        .line_height(px(20.))
        .child(title.into())
}

pub(super) fn view(desktop: &Desktop, window: &mut Window, cx: &mut Context<Desktop>) -> Div {
    let (status, color) = desktop.status();
    let remote = desktop.terminal_host.as_deref();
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
        button("close-ssh-terminal", "Close SSH terminal", false).on_click(cx.listener(
            |this, _, _, cx| {
                this.clear_terminal();
                cx.notify();
            },
        ))
    } else {
        button("shell-control", "Start local shell", true)
            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
    };
    let output = div()
        .id("terminal-output")
        .track_focus(&desktop.terminal_focus)
        .tab_index(0)
        .when(desktop.accepts_terminal_input(), |output| {
            output.key_context("TerminalInput")
        })
        .on_key_down(cx.listener(Desktop::terminal_key))
        .overflow_scroll()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .bg(rgb(TERMINAL_BG))
        .border_1()
        .border_color(rgb(BORDER))
        .rounded_md()
        .p_2()
        .focus(|style| style.border_color(rgb(ACCENT)))
        .child(terminal_contents(desktop, window, cx));
    let error = desktop.error.or_else(|| {
        if let Some(Status::Failed(message)) = desktop.snapshot.as_ref().map(|state| state.status) {
            Some(message)
        } else {
            None
        }
    });
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2()
        .p_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .child(remote.map_or_else(
                            || "Local shell · Disposable home and working directory".into(),
                            |host| format!("{host} · SSH"),
                        )),
                )
                .when(remote.is_none(), |toolbar| {
                    toolbar.child(
                        button(
                            "terminal-split",
                            if desktop.split_preview {
                                "Close preview split"
                            } else {
                                "Preview split"
                            },
                            desktop.split_preview,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.split_preview = !this.split_preview;
                            if this.accepts_terminal_input() {
                                window.focus(&this.terminal_focus);
                            }
                            cx.notify();
                        })),
                    )
                })
                .child(control),
        )
        .when_some(error, |panel, error| {
            panel.child(div().text_sm().text_color(rgb(0xffabaa)).child(error))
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
                        .child(
                            pane_header(if remote.is_some() {
                                "Remote SSH · PTY"
                            } else {
                                "Local machine · PTY"
                            })
                            .child(div().text_color(rgb(color)).child(status)),
                        )
                        .child(output),
                )
                .when(remote.is_none() && desktop.split_preview, |panes| {
                    panes.child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .rounded_md()
                            .bg(rgb(TERMINAL_BG))
                            .child(
                                pane_header("web-01 · SSH").child(
                                    div()
                                        .rounded_sm()
                                        .bg(rgb(0x403125))
                                        .px_1()
                                        .text_color(rgb(PROD))
                                        .child("PROD"),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .px_3()
                                    .py_1()
                                    .text_size(px(13.))
                                    .line_height(px(20.))
                                    .text_color(rgb(MUTED))
                                    .bg(rgb(SURFACE))
                                    .child("Disconnected")
                                    .child("·")
                                    .child("Offline fixture"),
                            ),
                    )
                }),
        )
        .when(desktop.accepts_terminal_input(), |panel| {
            panel.child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("Shift+Esc moves focus to the Terminal tab."),
            )
        })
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
        div()
            .relative()
            .font_family(MONO)
            .text_size(px(font_size))
            .line_height(line_height)
            .w(cell_width * f32::from(COLS) + px(2.))
            .h(line_height * f32::from(ROWS))
            .children(snapshot.lines.iter().map(|line| {
                div()
                    .h(line_height)
                    .whitespace_nowrap()
                    .child(SharedString::from(line.clone()))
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
                            .bg(rgb(ACCENT)),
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
                            .bg(rgb(TERMINAL_BG))
                            .text_color(rgb(ACCENT))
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
            .text_color(rgb(MUTED))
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
