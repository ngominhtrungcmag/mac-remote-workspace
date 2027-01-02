//! Native visual-review entry point. Uses real components but no workspace services.
use super::{
    NextControl, PreviousControl,
    components::{
        ShellIcon, button, callout_box, disabled_button, page_header, section_card, state_badge,
    },
    theme::{self, StatusTone},
};
use gpui::{
    App, Bounds, Context, FocusHandle, KeyBinding, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, rgb, size,
};

struct Gallery {
    dark: bool,
    focus: FocusHandle,
}

pub(super) fn open(cx: &mut App, dark: bool) {
    theme::set_runtime_theme(dark, theme::ACCENT);
    cx.bind_keys([
        KeyBinding::new("tab", NextControl, Some("ComponentGallery")),
        KeyBinding::new("shift-tab", PreviousControl, Some("ComponentGallery")),
    ]);
    cx.on_window_closed(|cx| cx.quit()).detach();
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    if cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                window.set_window_title("Remote Workspace · Component gallery");
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus);
                    Gallery { dark, focus }
                })
            },
        )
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
                ("gallery-light", "Light", false),
                ("gallery-dark", "Dark", true),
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
            (ShellIcon::History, "Queued", StatusTone::Neutral),
            (ShellIcon::Transfer, "Downloading", StatusTone::Info),
            (ShellIcon::CheckCircle, "Completed", StatusTone::Success),
            (ShellIcon::AlertTriangle, "Production", StatusTone::Warning),
            (ShellIcon::ShieldAlert, "Failed", StatusTone::Danger),
        ];
        div()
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
                        "Component gallery",
                        "Offline fixture · no saved hosts or connections",
                        appearances,
                    ))
                    .child(section_card(
                        "Connection & transfer states",
                        Some("lab.example.test:22 · synthetic host"),
                        div().flex().flex_wrap().gap_2().children(
                            examples.map(|(icon, label, tone)| state_badge(icon, label, tone)),
                        ),
                    ))
                    .child(section_card(
                        "Unavailable action",
                        Some("The upload action stays unavailable until a session connects."),
                        div()
                            .flex()
                            .child(disabled_button("gallery-upload", "Upload…")),
                    ))
                    .child(callout_box(
                        ShellIcon::AlertTriangle,
                        theme::prod(),
                        theme::warning_bg(),
                        theme::prod(),
                        "Production host",
                        "Confirm the destination before changing files on lab.example.test.",
                    )),
            )
    }
}
