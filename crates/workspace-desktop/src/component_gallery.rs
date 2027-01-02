//! Native visual-review entry point. Uses real components but no workspace services.
use super::{
    NextControl, PreviousControl,
    components::{
        ShellIcon, button, callout_box, disabled_button, page_header, section_card, state_badge,
    },
    theme::{self, StatusTone, t},
};
use gpui::{
    App, Bounds, Context, FocusHandle, KeyBinding, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, rgb, size,
};

struct Gallery {
    dark: bool,
    focus: FocusHandle,
    #[cfg(debug_assertions)]
    snapshot: bool,
}

pub(super) fn open(cx: &mut App, dark: bool) {
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    open_window(
        cx,
        dark,
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        },
        false,
    );
}

#[cfg(debug_assertions)]
pub(super) fn open_fixture(cx: &mut App, options: super::visual_qa::Options) {
    open_window(cx, options.dark, options.window_options(cx), true);
}

fn open_window(cx: &mut App, dark: bool, options: WindowOptions, snapshot: bool) {
    theme::set_runtime_theme(dark, theme::ACCENT);
    cx.bind_keys([
        KeyBinding::new("tab", NextControl, Some("ComponentGallery")),
        KeyBinding::new("shift-tab", PreviousControl, Some("ComponentGallery")),
    ]);
    cx.on_window_closed(|cx| cx.quit()).detach();
    if cx
        .open_window(options, |window, cx| {
            window.set_window_title(if snapshot {
                "Remote Workspace - Visual QA"
            } else {
                "Remote Workspace · Component gallery"
            });
            cx.new(|cx| {
                let focus = cx.focus_handle();
                window.focus(&focus);
                Gallery {
                    dark,
                    focus,
                    #[cfg(debug_assertions)]
                    snapshot,
                }
            })
        })
        .is_err()
    {
        eprintln!("Could not open the component gallery.");
        std::process::exit(1);
    }
    cx.activate(true);
}

impl Render for Gallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let appearances = div().flex().gap_2().children(
            [
                ("gallery-light", t("Light", "Sáng"), false),
                ("gallery-dark", t("Dark", "Tối"), true),
            ]
            .into_iter()
            .map(|(id, label, dark)| {
                button(id, label, self.dark == dark).on_click(cx.listener(move |this, _, _, cx| {
                    this.dark = dark;
                    theme::set_runtime_theme(dark, theme::ACCENT);
                    cx.notify();
                }))
            }),
        );
        let examples = [
            (
                ShellIcon::History,
                t("Queued", "Đang chờ"),
                StatusTone::Neutral,
            ),
            (
                ShellIcon::Transfer,
                t("Downloading", "Đang tải xuống"),
                StatusTone::Info,
            ),
            (
                ShellIcon::CheckCircle,
                t("Completed", "Hoàn tất"),
                StatusTone::Success,
            ),
            (
                ShellIcon::AlertTriangle,
                t("Production", "Sản xuất"),
                StatusTone::Warning,
            ),
            (
                ShellIcon::ShieldAlert,
                t("Failed", "Thất bại"),
                StatusTone::Danger,
            ),
        ];
        let content = div()
            .id("component-gallery")
            .track_focus(&self.focus)
            .key_context("ComponentGallery")
            .on_action(|_: &NextControl, window, _| window.focus_next())
            .on_action(|_: &PreviousControl, window, _| window.focus_prev())
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .p_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(page_header(
                        t("Component gallery", "Thư viện thành phần"),
                        t(
                            "Offline fixture · no saved hosts or connections",
                            "Mẫu ngoại tuyến · không có máy chủ hay kết nối thật",
                        ),
                        appearances,
                    ))
                    .child(section_card(
                        t(
                            "Connection & transfer states",
                            "Trạng thái kết nối và truyền tệp",
                        ),
                        Some(t(
                            "lab.example.test:22 · synthetic host",
                            "lab.example.test:22 · máy chủ mẫu",
                        )),
                        div().flex().flex_wrap().gap_2().children(
                            examples.map(|(icon, label, tone)| state_badge(icon, label, tone)),
                        ),
                    ))
                    .child(section_card(
                        t("Unavailable action", "Thao tác không khả dụng"),
                        Some(t(
                            "The upload action stays unavailable until a session connects.",
                            "Chỉ tải lên khi đã kết nối phiên.",
                        )),
                        div()
                            .flex()
                            .child(disabled_button("gallery-upload", t("Upload…", "Tải lên…"))),
                    ))
                    .child(callout_box(
                        ShellIcon::AlertTriangle,
                        theme::prod(),
                        theme::warning_bg(),
                        theme::prod(),
                        t("Production host", "Máy chủ sản xuất"),
                        t(
                            "Confirm the destination before changing files on lab.example.test.",
                            "Xác nhận đích trước khi thay đổi tệp trên lab.example.test.",
                        ),
                    )),
            );
        #[cfg(debug_assertions)]
        if self.snapshot {
            return super::visual_qa::snapshot_only(content).into_any_element();
        }
        content.into_any_element()
    }
}
