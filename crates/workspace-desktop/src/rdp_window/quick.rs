use super::*;
use crate::rdp_launch::rdp_target;

pub(super) struct Quick {
    pub input: Entity<Input>,
    pub open: bool,
    pub compact: bool,
    invalid: bool,
    closed: Vec<(String, u16)>,
}

fn remember(closed: &mut Vec<(String, u16)>, host: String, port: u16) {
    closed.retain(|(h, p)| *p != port || !h.eq_ignore_ascii_case(&host));
    if closed.len() >= 8 {
        closed.remove(0);
    }
    closed.push((host, port));
}

impl Quick {
    pub fn new(cx: &mut Context<RdpTabs>) -> Self {
        let input = cx.new(|cx| {
            Input::new("PC name or address[:port]", String::new(), 259, cx)
                .with_placeholder_vi("Tên PC hoặc địa chỉ[:cổng]")
        });
        cx.observe(&input, |tabs, _, cx| {
            if tabs.quick.invalid {
                tabs.quick.invalid = false;
                cx.notify();
            }
        })
        .detach();
        Self {
            input,
            open: false,
            compact: false,
            invalid: false,
            closed: Vec::new(),
        }
    }
    pub fn remember(&mut self, host: String, port: u16) {
        remember(&mut self.closed, host, port);
    }
    pub fn forget(&mut self, host: &str, port: u16) {
        self.closed
            .retain(|(h, p)| *p != port || !h.eq_ignore_ascii_case(host));
    }
}

impl RdpTabs {
    pub(super) fn quick_choices(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("rdp-choices")
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading(t("Open sessions", "Phiên đang mở")));
        if self.sessions.iter().next().is_none() {
            panel = panel.child(t("No open sessions.", "Không có phiên đang mở."));
        }
        for (id, view) in self.sessions.iter() {
            let view = view.read(cx);
            let (status, color) = view.stage.indicator();
            let active = self.sessions.selected() == Some(id);
            let endpoint = view.endpoint.clone();
            panel = panel.child(
                div()
                    .id(("quick-tab", id))
                    .tab_index(0)
                    .focus(|style| style.shadow(focus_ring()))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if active {
                        theme::selected()
                    } else {
                        theme::surface()
                    }))
                    .hover(|s| s.bg(rgb(theme::selected())))
                    .child(div().min_w_0().truncate().child(endpoint.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(7.)).rounded_full().bg(rgb(color)))
                            .child(status)
                            .child(if active {
                                t("Current session · Return", "Phiên hiện tại · Quay lại")
                            } else {
                                t("Switch to session", "Chuyển đến phiên")
                            }),
                    )
                    .tooltip(move |_, cx| text_tooltip(endpoint.clone(), cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.select(id, window, cx))),
            );
        }
        if !self.quick.closed.is_empty() {
            panel = panel.child(heading(t("Recently closed", "Vừa đóng")));
            for (i, (host, port)) in self.quick.closed.iter().rev().enumerate() {
                let Ok(endpoint) = crate::rdp_launch::endpoint(host, *port) else {
                    continue;
                };
                let host = host.clone();
                let port = *port;
                let full_endpoint = endpoint.clone();
                panel = panel.child(
                    div()
                        .id(("quick-closed", i))
                        .tab_index(0)
                        .focus(|style| style.shadow(focus_ring()))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_3()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(rgb(theme::surface()))
                        .hover(|s| s.bg(rgb(theme::selected())))
                        .child(div().min_w_0().truncate().child(endpoint))
                        .child(t("Reconnect", "Kết nối lại"))
                        .tooltip(move |_, cx| text_tooltip(full_endpoint.clone(), cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_tab(host.clone(), port, window, cx)
                        })),
                );
            }
        }
        panel
    }
    pub(super) fn show_quick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick.compact = false;
        if !self.quick.open {
            self.leave_current(window, cx);
            self.quick.open = true;
            self.quick.invalid = false;
            self.quick.input.update(cx, |field, cx| {
                field.prefill(String::new());
                cx.notify();
            });
        }
        window.focus(&self.quick.input.read(cx).focus);
        cx.notify();
    }
    pub(super) fn dismiss_quick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick.open = false;
        self.enter_current(window, cx);
    }
    pub(super) fn submit_quick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.quick.input.read(cx);
        if field.has_marked_text() {
            return;
        }
        match rdp_target(&field.value, "3389") {
            Ok(target) => self.open_tab(target.host.to_owned(), target.port, window, cx),
            Err(_) => {
                self.quick.invalid = true;
                window.focus(&field.focus);
                cx.notify();
            }
        }
    }
    pub(super) fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((host, port)) = self.quick.closed.pop() {
            self.open_tab(host, port, window, cx);
        } else {
            self.show_quick(window, cx);
        }
    }
    pub(super) fn toggle_compact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.quick.open
            && self
                .sessions
                .current()
                .is_some_and(|view| view.read(cx).stage == Stage::Live)
        {
            self.quick.compact = !self.quick.compact;
            if self.quick.compact && self.previews.get() {
                self.toggle_previews(window, cx);
            }
            self.enter_current(window, cx);
        }
    }
    pub(super) fn quick_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .p_2()
            .gap_1()
            .bg(rgb(theme::surface()))
            .child(heading(t("Quick Connect", "Kết nối nhanh")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().min_w_0().child(self.quick.input.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                button("quick-connect", t("Connect", "Kết nối"), true).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.submit_quick(window, cx)
                                    }),
                                ),
                            )
                            .when(!self.quick.closed.is_empty(), |row| {
                                row.child(
                                    button(
                                        "quick-reopen",
                                        t("Reconnect last closed", "Kết nối lại phiên vừa đóng"),
                                        false,
                                    )
                                    .tooltip(|_, cx| {
                                        text_tooltip(
                                            t(
                                                "Reconnect last closed session · ⌘⇧T",
                                                "Kết nối lại phiên vừa đóng · ⌘⇧T",
                                            ),
                                            cx,
                                        )
                                    })
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.reopen(window, cx)),
                                    ),
                                )
                            })
                            .child(button("quick-cancel", t("Cancel", "Hủy"), false).on_click(
                                cx.listener(|this, _, window, cx| this.dismiss_quick(window, cx)),
                            )),
                    ),
            )
            .child(t(
                "Enter to connect · Esc to return",
                "Enter để kết nối · Esc để quay lại",
            ))
            .when(self.quick.invalid, |row| {
                row.child(div().text_color(rgb(theme::status_danger())).child(t(
                    "Enter a valid PC address and port (1–65535).",
                    "Nhập địa chỉ PC và cổng hợp lệ (1–65535).",
                )))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recently_closed_is_bounded_and_deduplicated() {
        let mut closed = vec![];
        for i in 0..12 {
            remember(&mut closed, format!("pc{i}"), 3389);
        }
        assert_eq!(closed.len(), 8);
        assert_eq!(closed[0].0, "pc4");
        remember(&mut closed, "PC4".into(), 3389);
        assert_eq!(closed.len(), 8);
        assert_eq!(closed.pop().unwrap().0, "PC4");
    }
    #[test]
    fn new_tab_shortcuts_leave_windows_keys_alone() {
        for (key, expected) in [
            ("cmd-t", TabShortcut::New),
            ("cmd-shift-t", TabShortcut::Reopen),
            ("cmd-shift-h", TabShortcut::Compact),
        ] {
            assert_eq!(
                tab_shortcut(&Keystroke::parse(key).unwrap()),
                Some(expected)
            );
        }
        assert_eq!(tab_shortcut(&Keystroke::parse("ctrl-t").unwrap()), None);
    }
}
