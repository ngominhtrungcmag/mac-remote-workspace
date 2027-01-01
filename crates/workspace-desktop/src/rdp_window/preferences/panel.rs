use super::*;
use crate::{
    NextControl, PreviousControl,
    components::{ShellIcon, button, field_error, form_field, section_card},
    rdp_window::RESOLUTIONS,
    theme::{self, t},
};
use gpui::{
    Context, Div, FontWeight, KeyDownEvent, Modifiers, SharedString, Stateful, Window, div,
    prelude::*, px, rgb,
};

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if !self.loaded {
            self.render_load_state(cx)
        } else {
            match self.section {
                Section::General => self.render_general(),
                Section::Display => self.render_display(cx),
                Section::Devices => self.render_devices(cx),
            }
        };
        let scroll_id = match self.section {
            Section::General => "pc-prefs-general-body",
            Section::Display => "pc-prefs-display-body",
            Section::Devices => "pc-prefs-devices-body",
        };

        div()
            .id("pc-preferences")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .text_size(px(13.))
            .on_action(|_: &NextControl, window, _| window.focus_next())
            .on_action(|_: &PreviousControl, window, _| window.focus_prev())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let gateway = this.gateway.read(cx);
                if event.keystroke.key == "escape"
                    && event.keystroke.modifiers == Modifiers::default()
                    && !(gateway.focus.is_focused(window) && gateway.has_marked_text())
                {
                    cx.stop_propagation();
                    window.prevent_default();
                    if !event.is_held {
                        this.cancel(window, cx);
                    }
                }
            }))
            .child(self.render_header())
            .child(self.render_tabs(cx))
            .when(self.existing_tab(cx).is_some(), |root| root.child(div().px_5().pt_2().child(muted(t(
                "Changes apply on the next connection. The open session keeps its current settings.",
                "Thay đổi áp dụng từ lần kết nối sau. Phiên đang mở giữ nguyên cài đặt hiện tại.",
            )))))
            .child(
                div()
                    .id(scroll_id)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_5()
                    .py_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .when_some(self.error.filter(|_| self.loaded), |body, error| {
                                body.child(field_error(error))
                            })
                            .child(body),
                    ),
            )
            .child(self.render_footer(cx))
    }
}

impl Settings {
    fn render_header(&self) -> Div {
        div()
            .flex()
            .items_center()
            .gap_3()
            .flex_shrink_0()
            .px_5()
            .pt_5()
            .pb_3()
            .bg(rgb(theme::surface()))
            .child(
                div()
                    .size(px(42.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(rgb(theme::selected()))
                    .child(ShellIcon::Pc.sized(22., theme::accent())),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_size(px(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("PC settings", "Cài đặt PC")),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(rgb(theme::muted()))
                            .child(self.endpoint.clone()),
                    ),
            )
            .when(self.loaded || self.saving, |header| {
                let (label, color) = if self.saving {
                    (t("Saving…", "Đang lưu…"), theme::accent())
                } else if self.saved {
                    (
                        t("Saved settings", "Có cài đặt đã lưu"),
                        theme::status_success(),
                    )
                } else {
                    (
                        t("No saved settings", "Chưa có cài đặt đã lưu"),
                        theme::muted(),
                    )
                };
                header.child(
                    div()
                        .flex_shrink_0()
                        .rounded_md()
                        .bg(rgb(theme::bg()))
                        .px_2()
                        .py_1()
                        .text_size(px(12.))
                        .text_color(rgb(color))
                        .child(label),
                )
            })
    }

    fn render_tabs(&self, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_shrink_0()
            .gap_1()
            .px_5()
            .border_b_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface()))
            .children(
                [
                    (Section::General, "pc-prefs-general", t("General", "Chung")),
                    (
                        Section::Display,
                        "pc-prefs-display",
                        t("Display", "Hiển thị"),
                    ),
                    (
                        Section::Devices,
                        "pc-prefs-devices",
                        t("Devices", "Thiết bị"),
                    ),
                ]
                .map(|(section, id, label)| {
                    let selected = section == self.section;
                    let ring = crate::components::focus_ring();
                    div()
                        .id(id)
                        .tab_index(0)
                        .cursor_pointer()
                        .px_3()
                        .py_2()
                        .border_b_2()
                        .border_color(rgb(if selected {
                            theme::accent()
                        } else {
                            theme::surface()
                        }))
                        .text_color(rgb(if selected {
                            theme::accent()
                        } else {
                            theme::muted()
                        }))
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .hover(|style| {
                            style
                                .bg(rgb(theme::surface_elevated()))
                                .text_color(rgb(theme::text()))
                        })
                        .focus(move |style| style.shadow(ring.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.section = section;
                            cx.notify();
                        }))
                        .child(label)
                }),
            )
    }

    fn render_load_state(&self, cx: &Context<Self>) -> Div {
        if let Some(error) = self.error {
            section_card(
                t("Couldn’t load PC settings", "Không thể tải cài đặt PC"),
                None::<&str>,
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(field_error(error))
                    .child(div().flex().child(self.panel_button(
                        "pc-prefs-reload",
                        t("Try again", "Thử lại"),
                        true,
                        !self.saving,
                        cx,
                        Self::reload,
                    ))),
            )
        } else {
            section_card(
                t("Loading PC settings…", "Đang tải cài đặt PC…"),
                None::<&str>,
                muted(t(
                    "Reading settings stored on this Mac.",
                    "Đang đọc cài đặt lưu trên máy Mac này.",
                )),
            )
        }
    }

    fn render_general(&self) -> Div {
        let address = if self.saving {
            div()
                .min_h_8()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface_elevated()))
                .truncate()
                .text_color(rgb(theme::muted()))
                .child(t(
                    "Saving gateway settings…",
                    "Đang lưu cài đặt cổng kết nối…",
                ))
        } else {
            div().child(self.gateway.clone())
        };
        section_card(
            "RD Gateway",
            Some(t(
                "Use a gateway when your organization requires one to reach this PC.",
                "Dùng cổng kết nối nếu tổ chức của bạn yêu cầu để truy cập PC này.",
            )),
            form_field(
                t("Gateway address", "Địa chỉ cổng kết nối"),
                address,
                Some(t(
                    "Enter a host and port (for example, gateway.example.com:443). Leave blank to connect directly.",
                    "Nhập tên máy chủ và cổng (ví dụ: gateway.example.com:443). Để trống để kết nối trực tiếp.",
                )),
                None::<&str>,
            ),
        )
    }

    fn render_display(&self, cx: &Context<Self>) -> Div {
        let modes = [
            (
                "pc-prefs-last-used",
                t("Last used", "Lần trước"),
                DisplayMode::LastUsed,
            ),
            (
                "pc-prefs-fit",
                t("Fit to window", "Vừa cửa sổ"),
                DisplayMode::Fit,
            ),
            ("pc-prefs-retina", "Retina", DisplayMode::Retina),
        ];
        let resolution = section_card(
            t("Resolution", "Độ phân giải"),
            Some(t(
                "Reuse the last resolution, fit the window, or use Retina for a sharper image.",
                "Dùng lại độ phân giải lần trước, vừa cửa sổ hoặc chọn Retina để hình ảnh sắc nét hơn.",
            )),
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().flex().gap_2().children(
                    modes.map(|(id, label, mode)| self.resolution_button(id, label, mode, cx)),
                ))
                .child(muted(t("Fixed resolution", "Độ phân giải cố định")))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .children(RESOLUTIONS.map(|(id, (w, h))| {
                            self.resolution_button(
                                id,
                                format!("{w} × {h}"),
                                DisplayMode::Fixed(w, h),
                                cx,
                            )
                        })),
                ),
        );
        let quality = section_card(
            t("Image quality", "Chất lượng hình ảnh"),
            None::<&str>,
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.toggle_row(
                    "pc-prefs-h264",
                    t("Request H.264", "Yêu cầu H.264"),
                    t(
                        "Use H.264 when the PC supports it.",
                        "Dùng H.264 khi PC hỗ trợ.",
                    ),
                    self.draft.h264,
                    cx,
                    |draft| draft.h264 = !draft.h264,
                ))
                .child(div().h(px(1.)).bg(rgb(theme::border_subtle())))
                .child(self.toggle_row(
                    "pc-prefs-adaptive",
                    t("Adaptive quality", "Chất lượng thích ứng"),
                    t(
                        "Adjust image quality as the connection changes.",
                        "Điều chỉnh chất lượng hình ảnh theo tình trạng kết nối.",
                    ),
                    self.draft.adaptive,
                    cx,
                    |draft| draft.adaptive = !draft.adaptive,
                )),
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(resolution)
            .child(quality)
    }

    fn resolution_button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        mode: DisplayMode,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.draft.display == mode;
        let label = label.into();
        let label = if selected {
            format!("✓  {label}").into()
        } else {
            label
        };
        self.panel_button(id, label, selected, !self.saving, cx, move |this, _, cx| {
            this.draft.display = mode;
            cx.notify();
        })
        .flex_1()
    }

    fn render_devices(&self, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_card(
                t("Audio", "Âm thanh"),
                None::<&str>,
                self.toggle_row(
                    "pc-prefs-audio",
                    t("Play sound on this Mac", "Phát âm thanh trên máy Mac này"),
                    t("Play audio from the remote PC through your Mac’s audio output.", "Phát âm thanh từ PC từ xa qua đầu ra âm thanh của máy Mac."),
                    self.draft.audio,
                    cx,
                    |draft| draft.audio = !draft.audio,
                ),
            ))
            .child(
                section_card(
                    t("Sharing is session-only", "Chỉ chia sẻ trong phiên"),
                    None::<&str>,
                    muted(t(
                        "Clipboard, microphone, drive, and printer sharing can be enabled from the remote session when needed. These choices aren’t saved with this PC.",
                        "Bạn có thể bật chia sẻ bảng nhớ tạm, micrô, ổ đĩa và máy in trong phiên từ xa khi cần. Các lựa chọn này không được lưu cùng PC này.",
                    )),
                ),
            )
    }

    fn toggle_row(
        &self,
        id: &'static str,
        label: &'static str,
        description: &'static str,
        checked: bool,
        cx: &Context<Self>,
        toggle: impl Fn(&mut Preferences) + 'static,
    ) -> Div {
        let control = self.panel_button(id, "", false, !self.saving, cx, move |this, _, cx| {
            toggle(&mut this.draft);
            cx.notify();
        });
        div().child(
            control
                .w_full()
                .justify_between()
                .gap_4()
                .border_0()
                .px_2()
                .py_1()
                .text_left()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(label)
                        .child(muted(description)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .gap_2()
                        .child(muted(if checked {
                            t("On", "Bật")
                        } else {
                            t("Off", "Tắt")
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .w(px(32.))
                                .h(px(18.))
                                .p(px(2.))
                                .rounded_full()
                                .bg(rgb(if checked {
                                    theme::accent()
                                } else {
                                    theme::muted()
                                }))
                                .when(checked, |track| track.justify_end())
                                .child(div().size(px(14.)).rounded_full().bg(rgb(if checked {
                                    theme::button_selected_fg()
                                } else {
                                    theme::surface()
                                }))),
                        ),
                ),
        )
    }

    fn render_footer(&self, cx: &Context<Self>) -> Div {
        let editable = self.loaded && !self.saving;
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .px_5()
            .py_3()
            .border_t_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface()))
            .child(self.panel_button(
                "pc-prefs-reset",
                t("Reset", "Đặt lại"),
                false,
                !self.saving
                    && ((self.loaded && self.saved) || (!self.loaded && self.error.is_some())),
                cx,
                Self::reset,
            ))
            .child(div().flex_1())
            .child(self.panel_button(
                "pc-prefs-cancel",
                t("Cancel", "Hủy"),
                false,
                !self.saving,
                cx,
                Self::cancel,
            ))
            .child(self.panel_button(
                "pc-prefs-save",
                t("Save", "Lưu"),
                false,
                editable,
                cx,
                |this, window, cx| {
                    this.save(false, window, cx);
                },
            ))
            .child(self.panel_button(
                "pc-prefs-connect",
                if self.existing_tab(cx).is_some() {
                    t("Save & Return", "Lưu và quay lại")
                } else {
                    t("Save & Connect", "Lưu và kết nối")
                },
                true,
                editable,
                cx,
                |this, window, cx| {
                    this.save(true, window, cx);
                },
            ))
    }

    fn panel_button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        selected: bool,
        enabled: bool,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let control = button(id, label, selected);
        if enabled {
            control.on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
        } else {
            control.tab_stop(false).cursor_default().opacity(0.55)
        }
    }
}

fn muted(label: &'static str) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(theme::muted()))
        .child(label)
}
