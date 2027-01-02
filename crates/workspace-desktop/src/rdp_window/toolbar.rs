use super::*;
use gpui::{DispatchPhase, MouseExitEvent, MouseMoveEvent};

const AUTO_HIDE_DELAY: Duration = Duration::from_millis(450);

pub(super) fn floating_width(viewport_width: Pixels) -> Pixels {
    (viewport_width - px(32.)).clamp(px(0.), px(760.))
}

#[derive(Default)]
struct Reveal {
    shown: bool,
    pinned: bool,
    hovered: bool,
}

impl Reveal {
    fn visible(&self) -> bool {
        self.pinned || self.shown
    }

    fn should_hide(&self, focused: bool, keyboard_menu: bool) -> bool {
        self.shown && !self.pinned && !self.hovered && !focused && !keyboard_menu
    }

    fn clear(&mut self) {
        self.shown = false;
        self.hovered = false;
    }

    fn toggle_pin(&mut self) {
        self.pinned = !self.pinned;
        self.shown = !self.pinned;
    }
}

pub(super) struct FullscreenToolbar {
    pub(super) focus: FocusHandle,
    floating: bool,
    reveal: Reveal,
    hitbox: Rc<Cell<Option<Bounds<Pixels>>>>,
    hide: Option<Task<()>>,
}

impl FullscreenToolbar {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            floating: false,
            reveal: Reveal::default(),
            hitbox: Rc::default(),
            hide: None,
        }
    }

    pub(super) fn reset_reveal(&mut self) {
        self.reveal.clear();
        self.hitbox.set(None);
        self.hide = None;
    }

    pub(super) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub(super) fn blocks_pointer(&self, position: Point<Pixels>) -> bool {
        self.hitbox
            .get()
            .is_some_and(|area| area.contains(&position))
    }

    pub(super) fn visible(&self) -> bool {
        self.reveal.visible()
    }
}

impl Desktop {
    pub(super) fn floating_toolbar_active(&self, window: &Window) -> bool {
        self.selected
            && self.stage == Stage::Live
            && self.frame.is_some()
            && window.is_fullscreen()
            && !self.info.is_visible()
    }

    pub(super) fn sync_toolbar_mode(
        &mut self,
        floating: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.toolbar.floating == floating {
            return;
        }
        self.toolbar.floating = floating;
        self.options.dismiss_popover();
        self.toolbar.reset_reveal();
        self.keyboard_menu = false;
        if !floating && self.selected && self.toolbar.has_focus(window, cx) {
            let view = cx.weak_entity();
            let original_focus = window.focused(cx);
            window.defer(cx, move |window, cx| {
                if window.focused(cx) == original_focus {
                    let _ = view.update(cx, |this, cx| this.focus_tab(window, cx));
                }
            });
        }
    }

    pub(super) fn blur_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.toolbar.floating {
            return;
        }
        if self.toolbar.has_focus(window, cx) {
            window.focus(&self.focus);
        }
        self.toolbar.reveal.clear();
        self.toolbar.hide = None;
        self.info.hide();
        cx.notify();
    }

    pub(super) fn focus_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release(window, cx);
        if !self.floating_toolbar_active(window) || !window.is_window_active() {
            return;
        }
        self.toolbar.hide = None;
        self.toolbar.reveal.shown = !self.toolbar.reveal.pinned;
        window.focus(&self.options_focus);
        cx.notify();
    }

    pub(super) fn dismiss_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.options.dismiss_popover();
        self.toolbar.hide = None;
        self.toolbar.reveal.clear();
        self.info.hide();
        self.release(window, cx);
        window.focus(&self.focus);
        cx.notify();
    }

    fn toolbar_hover(&mut self, inside: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.floating_toolbar_active(window) || !window.is_window_active() {
            return;
        }
        if self.toolbar.reveal.hovered == inside
            && (!inside || self.toolbar.reveal.visible() || self.keyboard_menu)
        {
            return;
        }
        self.toolbar.reveal.hovered = inside;
        if self.keyboard_menu {
            return;
        }
        if inside {
            self.release_pointer(window, cx);
            if self.floating_toolbar_active(window) {
                self.toolbar.hide = None;
                self.toolbar.reveal.shown = !self.toolbar.reveal.pinned;
                cx.notify();
            }
        } else {
            self.schedule_toolbar_hide(window, cx);
        }
    }

    pub(super) fn schedule_toolbar_hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.floating_toolbar_active(window)
            || !self
                .toolbar
                .reveal
                .should_hide(self.toolbar.has_focus(window, cx), self.keyboard_menu)
            || self.toolbar.hide.is_some()
        {
            return;
        }
        self.toolbar.hide = Some(cx.spawn_in(window, async move |view, cx| {
            cx.background_executor().timer(AUTO_HIDE_DELAY).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.toolbar.hide = None;
                if this.floating_toolbar_active(window)
                    && this
                        .toolbar
                        .reveal
                        .should_hide(this.toolbar.has_focus(window, cx), this.keyboard_menu)
                {
                    this.toolbar.reveal.clear();
                    this.info.hide();
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn floating_toolbar(
        &self,
        row: Option<Div>,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let overlay = if let Some(row) = row {
            div()
                .track_focus(&self.toolbar.focus)
                .flex()
                .flex_col()
                .w(width)
                .overflow_hidden()
                .rounded_xl()
                .shadow_lg()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
                .occlude()
                .capture_any_mouse_down(|event, window, cx| {
                    if event.first_mouse || !window.is_window_active() {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                })
                .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                    this.release(window, cx);
                }))
                .child(row)
                .children(self.connection_info(window, cx))
        } else {
            div()
                .w(px(140.))
                .h(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_b_md()
                .cursor_pointer()
                .bg(rgb(theme::surface_elevated()))
                .occlude()
                .on_any_mouse_down(
                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                        if !event.first_mouse {
                            this.toolbar_hover(true, window, cx);
                        }
                    }),
                )
                .child(
                    div()
                        .w(px(24.))
                        .h(px(2.))
                        .rounded_full()
                        .bg(rgb(theme::muted())),
                )
        };
        let hitbox = self.toolbar.hitbox.clone();
        // Listen across the window so leaving the overlay starts the hide delay even
        // when the move lands on another local control or exits the window directly.
        let pointer = cx.listener(|this, event: &MouseMoveEvent, window, cx| {
            this.toolbar_hover(this.toolbar.blocks_pointer(event.position), window, cx);
        });
        let exit = cx.listener(|this, _: &MouseExitEvent, window, cx| {
            this.toolbar_hover(false, window, cx);
        });
        // Paint after the remote surface. The floating controls and their hitbox never enter its layout.
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .flex()
            .justify_center()
            .on_children_prepainted(move |children, _, _| hitbox.set(children.first().copied()))
            .child(overlay)
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, (), window, _| {
                        window.on_mouse_event(move |event, phase, window, cx| {
                            if phase == DispatchPhase::Capture {
                                pointer(event, window, cx);
                            }
                        });
                        window.on_mouse_event(move |event, phase, window, cx| {
                            if phase == DispatchPhase::Capture {
                                exit(event, window, cx);
                            }
                        });
                    },
                )
                .absolute(),
            )
    }

    pub(super) fn fullscreen_controls(&self, bar: Div, cx: &mut Context<Self>) -> Div {
        let pinned = self.toolbar.reveal.pinned;
        bar.child(
            button(
                "rdp-pin-toolbar",
                if pinned {
                    t("Unpin toolbar", "Bỏ ghim thanh công cụ")
                } else {
                    t("Pin toolbar", "Ghim thanh công cụ")
                },
                pinned,
            )
            .whitespace_nowrap()
            .tooltip(|_, cx| {
                text_tooltip(
                    t(
                        "Focus toolbar: ⇧Esc or ⌘⇧H · Return to desktop: Esc",
                        "Đến thanh công cụ: ⇧Esc hoặc ⌘⇧H · Về màn hình từ xa: Esc",
                    ),
                    cx,
                )
            })
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(|this, _, window, cx| {
                if this.floating_toolbar_active(window) && window.is_window_active() {
                    this.toolbar.reveal.toggle_pin();
                    this.schedule_toolbar_hide(window, cx);
                    cx.notify();
                }
            })),
        )
        .child(
            button("rdp-toolbar-sessions", t("Sessions", "Phiên"), false)
                .tooltip(|_, cx| {
                    text_tooltip(
                        t(
                            "Switch sessions or connect · ⌘T",
                            "Đổi phiên hoặc kết nối · ⌘T",
                        ),
                        cx,
                    )
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.floating_toolbar_active(window) && window.is_window_active() {
                        cx.emit(ShowSessions);
                    }
                })),
        )
        .child(
            button(
                "rdp-toolbar-previews",
                t("Previews", "Xem trước"),
                self.previews.get(),
            )
            .tooltip(|_, cx| {
                text_tooltip(
                    t(
                        "Toggle live previews · ⌘⇧P",
                        "Bật/tắt xem trước trực tiếp · ⌘⇧P",
                    ),
                    cx,
                )
            })
            .on_click(cx.listener(|this, _, window, cx| {
                if this.floating_toolbar_active(window) && window.is_window_active() {
                    cx.emit(TogglePreviews);
                }
            })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_hides_only_when_unpinned_and_no_longer_interacting() {
        let mut reveal = Reveal::default();
        assert!(!reveal.visible());
        assert!(!reveal.should_hide(false, false));

        reveal.shown = true;
        reveal.hovered = true;
        assert!(reveal.visible());
        assert!(!reveal.should_hide(false, false));

        reveal.hovered = false;
        assert!(!reveal.should_hide(true, false));
        assert!(!reveal.should_hide(false, true));
        assert!(reveal.should_hide(false, false));

        reveal.clear();
        assert!(!reveal.visible());
        assert!(!reveal.should_hide(false, false));
    }

    #[test]
    fn pin_survives_blur_and_unpin_restores_auto_hide() {
        let mut reveal = Reveal {
            shown: true,
            hovered: true,
            ..Reveal::default()
        };
        reveal.toggle_pin();
        reveal.clear();
        assert!(reveal.visible());
        assert!(!reveal.hovered);
        assert!(!reveal.should_hide(false, false));

        reveal.toggle_pin();
        assert!(reveal.visible());
        assert!(reveal.should_hide(false, false));
    }
}
