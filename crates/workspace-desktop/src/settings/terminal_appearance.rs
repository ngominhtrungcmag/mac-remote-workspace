mod model;

use gpui::{
    Context, Div, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder, px, rgb,
};
use workspace_core::terminal::{Color, ScrollbackLimit};

use crate::{
    Desktop, MONO, TERMINAL_BG,
    components::{button, disabled_button, field_error, section_card},
    theme::{self, t},
};
pub(crate) use model::CursorStyle;
use model::{Draft, FONT_SIZES, FontFamily, Palette, Profile};

#[derive(Clone, Copy)]
pub(crate) struct Colors {
    pub background: u32,
    pub foreground: u32,
    pub muted: u32,
    pub cursor: u32,
    pub dark: bool,
}

fn colors(profile: Profile) -> Colors {
    let dark = profile.palette.dark(theme::is_dark());
    if dark {
        Colors {
            background: TERMINAL_BG,
            foreground: theme::TEXT,
            muted: theme::MUTED,
            cursor: theme::ACCENT,
            dark,
        }
    } else {
        Colors {
            background: theme::LIGHT_SURFACE,
            foreground: theme::LIGHT_TEXT,
            muted: theme::LIGHT_MUTED,
            cursor: theme::BLUE,
            dark,
        }
    }
}

#[derive(Default)]
pub(super) struct Screen {
    draft: Draft,
    loading: bool,
    saving: bool,
    error: Option<&'static str>,
    available: Vec<FontFamily>,
}

fn font_choice(font: FontFamily) -> (&'static str, &'static str) {
    match font {
        FontFamily::System => (
            "terminal-font-system",
            t("System monospace", "Đơn cách hệ thống"),
        ),
        FontFamily::JetBrainsMono => ("terminal-font-jetbrains", "JetBrains Mono"),
        FontFamily::DejaVuSansMono => ("terminal-font-dejavu", "DejaVu Sans Mono"),
        FontFamily::CascadiaMono => ("terminal-font-cascadia", "Cascadia Mono"),
    }
}

fn palette_choice(palette: Palette) -> (&'static str, &'static str) {
    match palette {
        Palette::FollowApp => ("terminal-palette-follow", t("Follow app", "Theo ứng dụng")),
        Palette::Dark => ("terminal-palette-dark", t("Dark", "Tối")),
        Palette::Light => ("terminal-palette-light", t("Light", "Sáng")),
    }
}

fn cursor_choice(cursor: CursorStyle) -> (&'static str, &'static str) {
    match cursor {
        CursorStyle::Beam => ("terminal-cursor-beam", t("Beam", "Thanh dọc")),
        CursorStyle::Underline => ("terminal-cursor-underline", t("Underline", "Gạch dưới")),
        CursorStyle::Block => ("terminal-cursor-block", t("Block", "Khối")),
    }
}

fn cap_choice(cap: ScrollbackLimit) -> (&'static str, &'static str) {
    match cap {
        ScrollbackLimit::Off => ("terminal-history-off", t("Off", "Tắt")),
        ScrollbackLimit::Compact => ("terminal-history-1000", "1,000"),
        ScrollbackLimit::Standard => ("terminal-history-5000", "5,000"),
        ScrollbackLimit::Full => ("terminal-history-10000", "10,000"),
    }
}

fn setting_button(
    id: &'static str,
    label: impl Into<SharedString>,
    enabled: bool,
    selected: bool,
) -> Stateful<Div> {
    if enabled {
        button(id, label, selected)
    } else {
        disabled_button(id, label)
    }
}

impl Screen {
    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        let installed = cx.text_system().all_font_names();
        let available = FontFamily::ALL
            .into_iter()
            .filter(|family| {
                *family == FontFamily::System
                    || installed.iter().any(|name| name == family.name(MONO))
            })
            .collect();
        let task = cx.background_executor().spawn(async {
            let (path, legacy) = model::paths()?;
            model::load(&path, &legacy)
        });
        cx.spawn(async move |view, cx| {
            let loaded = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let screen = &mut desktop.settings.terminal_appearance;
                screen.loading = false;
                match loaded {
                    Ok(profile) => screen.draft = Draft::loaded(profile),
                    Err(_) => {
                        screen.error = Some(
                            "Could not load terminal appearance. Review and apply a valid profile.",
                        )
                    }
                }
                cx.notify();
                cx.refresh_windows();
            });
        })
        .detach();
        Self {
            loading: true,
            available,
            ..Self::default()
        }
    }

    fn available(&self, family: FontFamily) -> bool {
        family == FontFamily::System || self.available.contains(&family)
    }

    fn font_for(&self, profile: Profile) -> &'static str {
        if self.available(profile.font_family) {
            profile.font_family.name(MONO)
        } else {
            MONO
        }
    }

    pub(super) fn font_size(&self) -> f32 {
        f32::from(self.draft.applied.font_size)
    }

    pub(super) fn font_family(&self) -> &'static str {
        self.font_for(self.draft.applied)
    }

    pub(super) fn colors(&self) -> Colors {
        colors(self.draft.applied)
    }

    pub(super) fn cursor(&self) -> CursorStyle {
        self.draft.applied.cursor
    }

    pub(super) fn scrollback(&self) -> ScrollbackLimit {
        self.draft.applied.scrollback
    }

    fn editing(&self) -> bool {
        !self.loading && !self.saving
    }

    fn edit(&mut self, change: impl FnOnce(&mut Profile)) {
        if self.editing() {
            change(&mut self.draft.preview);
        }
    }

    fn apply(&mut self, cx: &mut Context<Desktop>) {
        if !self.editing()
            || !self.available(self.draft.preview.font_family)
            || (!self.draft.changed() && self.error.is_none())
        {
            return;
        }
        let profile = self.draft.preview;
        self.saving = true;
        self.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let (path, _) = model::paths()?;
            model::save(&path, profile)
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let screen = &mut desktop.settings.terminal_appearance;
                screen.saving = false;
                match result {
                    Ok(()) => screen.draft.saved(profile),
                    Err(_) => screen.error = Some(t(
                        "Could not save terminal appearance. The previous profile is still applied.",
                        "Không thể lưu giao diện terminal. Hồ sơ trước vẫn đang được áp dụng.",
                    )),
                }
                // No session operations here: only presentation changes.
                cx.notify();
                cx.refresh_windows();
            });
        }).detach();
    }

    pub(super) fn view(&self, active: Option<ScrollbackLimit>, cx: &mut Context<Desktop>) -> Div {
        let profile = self.draft.preview;
        let preview_colors = colors(profile);
        let preview_font = self.font_for(profile);
        let sample_size = f32::from(profile.font_size);
        let cursor = div().bg(rgb(preview_colors.cursor));
        let cursor = match profile.cursor {
            CursorStyle::Beam => cursor.w(px(2.)).h(px(sample_size)),
            CursorStyle::Underline => cursor.w(px(sample_size * 0.6)).h(px(2.)),
            CursorStyle::Block => cursor
                .w(px(sample_size * 0.6))
                .h(px(sample_size))
                .bg(gpui::rgba((preview_colors.cursor << 8) | 0x66)),
        };
        let next = cap_choice(self.scrollback()).1;
        let active = active
            .map(|cap| cap_choice(cap).1)
            .unwrap_or(t("No selected terminal", "Chưa chọn terminal"));
        let editing = self.editing();
        let mut panel = div().flex().flex_col().gap_3()
            .child(super::preference(
                t("Font family", "Phông chữ"),
                div().flex().flex_wrap().gap_2()
                    .children(FontFamily::ALL.into_iter().filter(|family| self.available(*family)).map(|family| {
                        let (id, label) = font_choice(family);
                        setting_button(id, label, editing, profile.font_family == family).when(editing, |button| button.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.terminal_appearance.edit(|profile| profile.font_family = family);
                            cx.notify();
                        })))
                    })),
            ))
            .child(super::preference(
                t("Font size", "Cỡ chữ"),
                div().flex().flex_wrap().gap_2()
                    .children(FONT_SIZES.into_iter().zip(["terminal-size-12","terminal-size-14","terminal-size-16","terminal-size-18","terminal-size-20"]).map(|(size,id)| {
                        setting_button(id, size.to_string(), editing, size == profile.font_size).when(editing, |button| button.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.terminal_appearance.edit(|profile| profile.font_size = size);
                            cx.notify();
                        })))
                    })),
            ))
            .child(super::preference(
                t("Terminal colors", "Màu terminal"),
                div().flex().flex_wrap().gap_2().children(Palette::ALL.map(|palette| {
                    let (id, label) = palette_choice(palette);
                    setting_button(id, label, editing, profile.palette == palette).when(editing, |button| button.on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.terminal_appearance.edit(|profile| profile.palette = palette);
                        cx.notify();
                    })))
                })),
            ))
            .child(super::preference(
                t("Cursor", "Con trỏ"),
                div().flex().flex_wrap().gap_2().children(CursorStyle::ALL.map(|style| {
                    let (id, label) = cursor_choice(style);
                    setting_button(id, label, editing, profile.cursor == style).when(editing, |button| button.on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.terminal_appearance.edit(|profile| profile.cursor = style);
                        cx.notify();
                    })))
                })),
            ))
            .child(super::preference(
                t("Retained scrollback (new sessions)", "Lịch sử cuộn được giữ (phiên mới)"),
                div().flex().flex_wrap().gap_2().children(ScrollbackLimit::ALL.map(|cap| {
                    let (id, label) = cap_choice(cap);
                    setting_button(id, label, editing, profile.scrollback == cap).when(editing, |button| button.on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.terminal_appearance.edit(|profile| profile.scrollback = cap);
                        cx.notify();
                    })))
                })),
            ))
            .child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(format!(
                "{}: {active} · {}: {next}",
                t("Selected session's row capacity", "Giới hạn dòng của phiên đang chọn"),
                t("Applied for next session", "Áp dụng cho phiên tới"),
            )))
            .child(super::note(t(
                "The selected session retains its original scrollback capacity. Font, colors and cursor update on Apply without restarting or reconnecting any session.",
                "Phiên đang chọn giữ giới hạn lịch sử cuộn ban đầu. Phông, màu và con trỏ được cập nhật khi Áp dụng, không khởi động lại hoặc kết nối lại phiên.",
            )))
            .child(super::preference(
                t("Preview only", "Chỉ xem trước"),
                div().p_3().rounded_md().min_w_0().border_1().border_color(rgb(theme::border()))
                    .bg(rgb(preview_colors.background)).text_color(rgb(preview_colors.foreground))
                    .font_family(preview_font).text_size(px(sample_size)).line_height(px(sample_size + 6.))
                    .flex().flex_col().gap_1()
                    .child(div().child("workspace> printf 'Việt 界'"))
                    .child(div().text_color(rgb(crate::terminal_ui::palette(Color::Idx(2), preview_colors.foreground, !preview_colors.dark))).child("Việt 界 · exit 0"))
                    .child(div().flex().items_end().gap_1().child("workspace>").child(cursor)),
            ));
        if !self.available(profile.font_family) {
            panel = panel.child(field_error(t(
                "The saved font is not installed. The system monospace font is used; choose an available family before applying.",
                "Phông đã lưu chưa được cài. Đang dùng phông hệ thống; chọn phông có sẵn trước khi áp dụng.",
            )));
        }
        if self.loading || self.saving {
            panel = panel.child(super::note(t(
                "Loading or saving appearance…",
                "Đang tải hoặc lưu giao diện…",
            )));
        }
        if let Some(error) = self.error {
            panel = panel.child(field_error(error));
        }
        if self.draft.changed() {
            panel = panel.child(super::note(t(
                "Unsaved preview — live sessions are unchanged.",
                "Xem trước chưa lưu — phiên đang chạy không thay đổi.",
            )));
        }
        let defaults_enabled = editing && profile != Profile::default();
        let discard_enabled = editing && self.draft.changed();
        let apply_enabled = editing
            && self.available(profile.font_family)
            && (self.draft.changed() || self.error.is_some());
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    setting_button(
                        "terminal-appearance-defaults",
                        t("Reset defaults (preview)", "Mặc định (xem trước)"),
                        defaults_enabled,
                        false,
                    )
                    .when(defaults_enabled, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| {
                            let screen = &mut this.settings.terminal_appearance;
                            if screen.editing() {
                                screen.draft.defaults();
                                cx.notify();
                            }
                        }))
                    }),
                )
                .child(
                    setting_button(
                        "terminal-appearance-discard",
                        t("Discard preview", "Bỏ thay đổi xem trước"),
                        discard_enabled,
                        false,
                    )
                    .when(discard_enabled, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| {
                            let screen = &mut this.settings.terminal_appearance;
                            if screen.editing() {
                                screen.draft.discard();
                                cx.notify();
                            }
                        }))
                    }),
                )
                .child(
                    setting_button(
                        "terminal-appearance-apply",
                        t("Apply profile", "Áp dụng hồ sơ"),
                        apply_enabled,
                        true,
                    )
                    .when(apply_enabled, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| {
                            this.settings.terminal_appearance.apply(cx);
                        }))
                    }),
                ),
        );
        section_card(
            t("Terminal appearance profile", "Hồ sơ giao diện terminal"),
            Some(t(
                "Independent of app theme · local settings only",
                "Độc lập chủ đề ứng dụng · chỉ lưu cục bộ",
            )),
            panel,
        )
    }
}
