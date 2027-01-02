use gpui::{
    AnyView, App, AssetSource, BoxShadow, Context, Div, FontWeight, SharedString, Stateful, Svg,
    TextRun, Window, canvas, div, point, prelude::*, px, rgb, svg,
};

use std::borrow::Cow;

use super::theme::{self, RADIUS_LG, RADIUS_MD, ROW_HEIGHT};

struct TooltipText(SharedString);

impl Render for TooltipText {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .max_w(px(420.))
            .rounded(px(RADIUS_MD))
            .bg(rgb(theme::surface_elevated()))
            .border_1()
            .border_color(rgb(theme::border()))
            .text_size(px(theme::TYPE_CAPTION))
            .text_color(rgb(theme::text()))
            .child(self.0.clone())
    }
}

pub(super) fn text_tooltip(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
    let text = text.into();
    cx.new(move |_| TooltipText(text)).into()
}

pub(super) fn ellipsis_text(
    text: impl Into<SharedString>,
    color: u32,
    size_px: f32,
    weight: FontWeight,
    mono: bool,
) -> Div {
    let text = text.into();
    let line_height_px = (size_px * 1.45).ceil();
    div().w_full().min_w_0().h(px(line_height_px)).child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                if bounds.size.width <= px(1.) || text.is_empty() {
                    return;
                }
                let mut font = window.text_style().font();
                font.weight = weight;
                if mono {
                    font.family = super::MONO.into();
                }
                let font_size = px(size_px);
                let mut runs = vec![TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: rgb(color).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let display = window
                    .text_system()
                    .line_wrapper(font, font_size)
                    .truncate_line(text.clone(), bounds.size.width, "…", &mut runs);
                let shaped = window
                    .text_system()
                    .shape_line(display, font_size, &runs, None);
                let _ = shaped.paint(bounds.origin, px(line_height_px), window, cx);
            },
        )
        .w_full()
        .h(px(line_height_px)),
    )
}

pub(super) fn focus_ring() -> Vec<BoxShadow> {
    if !theme::focus_ring_enabled() {
        return Vec::new();
    }
    vec![
        BoxShadow {
            color: rgb(theme::accent()).into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
        },
        BoxShadow {
            color: rgb(theme::bg()).into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(0.5),
        },
    ]
}

pub(super) fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    let (background, hover, pressed) = if selected {
        theme::primary_button_fills()
    } else {
        (theme::surface(), theme::border(), theme::bg())
    };
    let ring = focus_ring();
    let focus_border = theme::bg();
    button_base(id, label)
        .tab_index(0)
        .cursor_pointer()
        .bg(rgb(background))
        .text_color(rgb(if selected {
            theme::button_selected_fg()
        } else {
            theme::text()
        }))
        .border_color(rgb(if selected {
            background
        } else {
            theme::border()
        }))
        .hover(move |style| style.bg(rgb(hover)))
        .active(move |style| style.bg(rgb(pressed)))
        .focus(move |style| style.border_color(rgb(focus_border)).shadow(ring.clone()))
}

/// No tab stop, pointer affordance, interaction styles or action handler.
pub(super) fn disabled_button(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    button_base(id, label)
        .cursor_default()
        .bg(rgb(theme::muted_pill_bg()))
        .text_color(rgb(theme::muted()))
        .border_color(rgb(theme::border_subtle()))
}

fn button_base(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_h_8()
        .rounded(px(RADIUS_MD))
        .px_3()
        .py_2()
        .text_size(px(theme::TYPE_CONTROL))
        .text_center()
        .font_weight(FontWeight::MEDIUM)
        .border_1()
        .when(!label.is_empty(), |el| el.child(label))
}

pub(super) fn button_sm(
    id: &'static str,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    button(id, label, selected)
        .min_h(px(28.))
        .h(px(28.))
        .px_2()
        .py_0()
        .text_size(px(theme::TYPE_CAPTION))
}

pub(super) fn field_error(message: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(6.))
        .px_2()
        .py(px(6.))
        .rounded(px(RADIUS_MD))
        .bg(rgb(theme::warning_bg()))
        .border_1()
        .border_color(rgb(theme::prod()))
        .text_size(px(theme::TYPE_CAPTION))
        .text_color(rgb(theme::prod()))
        .child(
            div()
                .pt(px(1.))
                .flex_shrink_0()
                .child(ShellIcon::AlertTriangle.sized(13., theme::prod())),
        )
        .child(div().flex_1().min_w_0().child(message.into()))
}

pub(super) fn form_field(
    label: impl Into<SharedString>,
    input: impl IntoElement,
    hint: Option<impl Into<SharedString>>,
    error: Option<impl Into<SharedString>>,
) -> Div {
    let label = label.into();
    let hint = hint.map(Into::into);
    let error = error.map(Into::into);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(theme::TYPE_CAPTION))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(theme::muted()))
                .child(label),
        )
        .child(input)
        .when_some(hint, |el, text| {
            el.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(theme::muted()))
                    .child(text),
            )
        })
        .when_some(error, |el, text| el.child(field_error(text)))
}

pub(super) fn table_shell() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(RADIUS_MD))
        .overflow_hidden()
        .border_1()
        .border_color(rgb(theme::border_subtle()))
        .bg(rgb(theme::surface()))
}

pub(super) fn table_header() -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(34.))
        .px_3()
        .bg(rgb(theme::surface_elevated()))
        .border_b_1()
        .border_color(rgb(theme::border_subtle()))
        .text_size(px(theme::TYPE_CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(theme::muted()))
}

pub(super) fn heading(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::text()))
        .child(label.into())
}

pub(super) fn section_card(
    title: impl Into<SharedString>,
    subtitle: Option<impl Into<SharedString>>,
    body: impl IntoElement,
) -> Div {
    let title = title.into();
    let subtitle = subtitle.map(Into::into);
    div()
        .p_4()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(rgb(theme::border_subtle()))
        .bg(rgb(theme::surface()))
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::text()))
                        .child(title),
                )
                .when_some(subtitle, |header, text| {
                    header.child(
                        div()
                            .text_size(px(theme::TYPE_CAPTION))
                            .text_color(rgb(theme::muted()))
                            .child(text),
                    )
                }),
        )
        .child(body)
}

#[derive(Clone, Copy, Debug)]
pub(super) enum ShellIcon {
    Terminal,
    Pc,
    Transfer,
    Network,
    Settings,
    Star,
    Folder,
    Down,
    Layers,
    Search,
    Close,
    Plus,
    Split,
    Grid,
    List,
    More,
    ShieldAlert,
    CheckCircle,
    AlertTriangle,
    Lock,
    ChevronRight,
    Upload,
    Download,
    Activity,
    Command,
    History,
    Accessibility,
    Info,
    Copy,
    Eye,
    EyeOff,
    Key,
    Refresh,
    Server,
    File,
    BrandLogo,
}

pub(super) struct ShellAssets;

impl AssetSource for ShellAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ShellIcon::ALL
            .into_iter()
            .find(|icon| icon.path() == path)
            .map(|icon| Cow::Owned(icon.svg().into_bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ShellIcon::ALL
            .into_iter()
            .map(ShellIcon::path)
            .filter(|key| key.starts_with(path))
            .map(Into::into)
            .collect())
    }
}

impl ShellIcon {
    const ALL: [Self; 36] = [
        Self::Terminal,
        Self::Pc,
        Self::Transfer,
        Self::Network,
        Self::Settings,
        Self::Star,
        Self::Folder,
        Self::Down,
        Self::Layers,
        Self::Search,
        Self::Close,
        Self::Plus,
        Self::Split,
        Self::Grid,
        Self::List,
        Self::More,
        Self::ShieldAlert,
        Self::CheckCircle,
        Self::AlertTriangle,
        Self::Lock,
        Self::ChevronRight,
        Self::Upload,
        Self::Download,
        Self::Activity,
        Self::Command,
        Self::History,
        Self::Accessibility,
        Self::Info,
        Self::Copy,
        Self::Eye,
        Self::EyeOff,
        Self::Key,
        Self::Refresh,
        Self::Server,
        Self::File,
        Self::BrandLogo,
    ];

    fn path(self) -> String {
        format!("shell/{self:?}.svg")
    }

    fn svg(self) -> String {
        let shape = match self {
            Self::Terminal => {
                r#"<rect x="1" y="3" width="22" height="18" rx="2"/><path d="m6 8 4 4-4 4m6 0h6"/>"#
            }
            Self::Pc => {
                r#"<rect x="1.5" y="3" width="21" height="14.5" rx="1.5"/><path d="M12 18v3M7 21h10"/>"#
            }
            Self::Transfer => r#"<path d="M6 20V2L1 7m5-5 5 5m7-3v18l-5-5m5 5 5-5"/>"#,
            Self::Network => r#"<path d="M2 7h20l-5-5M22 17H2l5 5"/>"#,
            Self::Settings => {
                r#"<circle cx="12" cy="12" r="3"/><path d="M10 1h4l.8 3 1.6.7 2.7-1.4 2 2.5-1.5 2.8.7 1.7L23 11v3l-3 1-.7 1.6 1.2 2.5-2.5 2.2-2.6-1.5-1.6.6L13 23h-3l-.9-3-1.6-.7-2.6 1.3-2.2-2.4L4 15.6 3.4 14 1 13v-3l3-1 .6-1.6L3.4 5 6 2.8l2.5 1.4 1.2-.5z"/>"#
            }
            Self::Star => {
                r#"<path d="m12 1 3.4 7 7.5 1.1-5.5 5.4 1.3 7.5-6.7-3.6L5.3 22l1.3-7.5-5.5-5.4L8.6 8z"/>"#
            }
            Self::Folder => r#"<path d="M1 5q0-2 2-2h5l3 3h10q2 0 2 2v11q0 2-2 2H3q-2 0-2-2z"/>"#,
            Self::Down => r#"<path d="m6 9 6 6 6-6"/>"#,
            Self::Layers => r#"<path d="m1 7 11-5 11 5-11 5zM1 12l11 5 11-5M1 17l11 5 11-5"/>"#,
            Self::Search => r#"<circle cx="10" cy="10" r="8"/><path d="m16 16 6 6"/>"#,
            Self::Close => r#"<path d="m6 6 12 12M6 18 18 6"/>"#,
            Self::Plus => r#"<path d="M12 3v18M3 12h18"/>"#,
            Self::Split => {
                r#"<rect x="2" y="3" width="20" height="18" rx="2"/><path d="M12 3v18"/>"#
            }
            Self::Grid => {
                r#"<rect x="3" y="3" width="5" height="5" rx="1" stroke="none" fill="white"/><rect x="10" y="3" width="5" height="5" rx="1" stroke="none" fill="white"/><rect x="17" y="3" width="5" height="5" rx="1" stroke="none" fill="white"/><rect x="3" y="10" width="5" height="5" rx="1" stroke="none" fill="white"/><rect x="10" y="10" width="5" height="5" rx="1" stroke="none" fill="white"/><rect x="17" y="10" width="5" height="5" rx="1" stroke="none" fill="white"/><rect x="3" y="17" width="5" height="5" rx="1" stroke="none" fill="white"/><rect x="10" y="17" width="5" height="5" rx="1" stroke="none" fill="white"/><rect x="17" y="17" width="5" height="5" rx="1" stroke="none" fill="white"/>"#
            }
            Self::List => r#"<path d="M1 5h22M1 12h22M1 19h22"/>"#,
            Self::More => {
                r#"<circle cx="4" cy="12" r="1.6" stroke="none" fill="white"/><circle cx="12" cy="12" r="1.6" stroke="none" fill="white"/><circle cx="20" cy="12" r="1.6" stroke="none" fill="white"/>"#
            }
            Self::ShieldAlert => {
                r#"<path d="M12 2 4 5v6c0 5 3.4 9.7 8 11 4.6-1.3 8-6 8-11V5z"/><path d="M12 8v4m0 4h.01"/>"#
            }
            Self::CheckCircle => r#"<circle cx="12" cy="12" r="9"/><path d="m9 12 2 2 4-4"/>"#,
            Self::AlertTriangle => {
                r#"<path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/><path d="M12 9v4m0 4h.01"/>"#
            }
            Self::Lock => {
                r#"<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#
            }
            Self::ChevronRight => r#"<path d="m9 6 6 6-6 6"/>"#,
            Self::Upload => r#"<path d="M12 16V4m0 0-5 5m5-5 5 5M4 20h16"/>"#,
            Self::Download => r#"<path d="M12 4v12m0 0-5-5m5 5 5-5M4 20h16"/>"#,
            Self::Activity => r#"<path d="M2 12h4l3-7 4 14 3-7h6"/>"#,
            Self::Command => {
                r#"<path d="M18 3a3 3 0 0 0-3 3v12a3 3 0 0 0 3 3 3 3 0 0 0 3-3 3 3 0 0 0-3-3H6a3 3 0 0 0-3 3 3 3 0 0 0 3 3 3 3 0 0 0 3-3V6a3 3 0 0 0-3-3 3 3 0 0 0-3 3 3 3 0 0 0 3 3h12a3 3 0 0 0 3-3 3 3 0 0 0-3-3z"/>"#
            }
            Self::History => {
                r#"<path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5m4-1v5l3 2"/>"#
            }
            Self::Accessibility => {
                r#"<circle cx="12" cy="5" r="2"/><path d="M5 9h14m-7 0v6m0 0-3 6m3-6 3 6"/>"#
            }
            Self::Info => r#"<circle cx="12" cy="12" r="9"/><path d="M12 16v-4m0-4h.01"/>"#,
            Self::Eye => {
                r#"<path d="M2 12Q12 -3 22 12Q12 27 2 12Z"/><circle cx="12" cy="12" r="3"/>"#
            }
            Self::EyeOff => {
                r#"<path d="M3 3l18 18M9 5Q16 3 22 12l-3 4M5 8l-3 4Q9 22 16 18M10 10a3 3 0 0 0 4 4"/>"#
            }
            Self::Copy => {
                r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>"#
            }
            Self::Key => {
                r#"<circle cx="7.5" cy="15.5" r="4.5"/><path d="m21 2-9.6 9.6M15.5 7.5l3 3"/>"#
            }
            Self::Refresh => r#"<path d="M21 12a9 9 0 1 1-2.6-6.4L21 8"/><path d="M21 3v5h-5"/>"#,
            Self::Server => {
                r#"<rect x="3" y="4" width="18" height="7" rx="2"/><rect x="3" y="13" width="18" height="7" rx="2"/><path d="M7 7.5h.01M7 16.5h.01"/>"#
            }
            Self::File => {
                r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/>"#
            }
            Self::BrandLogo => {
                r#"<rect x="2" y="4" width="16" height="13" rx="2.5"/><path d="M2 8h16M5.5 11l2.5 2-2.5 2m4 0h3"/><circle cx="17.5" cy="16.5" r="4.5" fill="none" stroke="white" stroke-width="1.4"/>"#
            }
        };
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{shape}</svg>"##
        )
    }

    pub(super) fn sized(self, size: f32, color: u32) -> Svg {
        // GPUI 0.2.2 passes inline SVG pixels as RGBA to the BGRA image atlas.
        svg()
            .path(self.path())
            .text_color(rgb(color))
            .size(px(size))
            .flex_shrink_0()
    }

    #[cfg(test)]
    pub(super) fn sidebar(self) -> Svg {
        self.sized(20., theme::muted())
    }

    #[cfg(test)]
    pub(super) fn small(self) -> Svg {
        self.sized(18., theme::muted())
    }
}

pub(super) const ROW_GAP: f32 = 2.;

pub(super) fn sidebar_section_label(label: impl Into<SharedString>) -> Div {
    div()
        .px(px(12.))
        .pt(px(14.))
        .pb(px(4.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::muted()))
        .child(label.into())
}

pub(super) fn count_badge(count: impl Into<SharedString>, active: bool) -> Div {
    let count = count.into();
    if count.is_empty() {
        return div();
    }
    div()
        .flex_shrink_0()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(4.))
        .bg(rgb(if active {
            theme::selected()
        } else {
            theme::muted_pill_bg()
        }))
        .font_family(super::MONO)
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if active {
            theme::text()
        } else {
            theme::muted()
        }))
        .child(count)
}

pub(super) fn sidebar_group(
    icon: Div,
    name: impl Into<SharedString>,
    count: impl Into<SharedString>,
    active: bool,
) -> Div {
    let name = name.into();
    div()
        .flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .min_w_0()
                .child(icon)
                .child(div().truncate().child(name)),
        )
        .child(count_badge(count, active))
}

pub(super) fn sidebar_item(
    id: &'static str,
    label: impl IntoElement,
    selected: bool,
) -> Stateful<Div> {
    let hover_bg = if selected {
        theme::selected()
    } else {
        theme::tab_surface()
    };
    let active_bg = theme::border();
    control(id, label)
        .w_full()
        .min_h(px(ROW_HEIGHT))
        .justify_start()
        .px(px(10.))
        .gap(px(10.))
        .rounded(px(RADIUS_MD))
        .text_size(px(theme::TYPE_CONTROL))
        .bg(rgb(if selected {
            theme::selected()
        } else {
            theme::surface()
        }))
        .when(selected, |row| {
            row.text_color(rgb(theme::shell_accent()))
                .font_weight(FontWeight::MEDIUM)
        })
        .hover(move |style| style.bg(rgb(hover_bg)))
        .active(move |style| style.bg(rgb(active_bg)))
}

pub(super) fn page_header(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    actions: Div,
) -> Div {
    let title = title.into();
    let subtitle = subtitle.into();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .pb(px(12.))
        .border_b_1()
        .border_color(rgb(theme::border_subtle()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(20.))
                        .line_height(px(26.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::text()))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(theme::TYPE_CAPTION))
                        .text_color(rgb(theme::muted()))
                        .child(subtitle),
                ),
        )
        .child(actions)
}

pub(super) fn section_tab(
    id: &'static str,
    icon: ShellIcon,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    let label = label.into();
    let text_hover = theme::text();
    let bg_hover = if selected {
        theme::bg()
    } else {
        theme::tab_surface()
    };
    let ring = focus_ring();
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(11.))
        .py(px(8.))
        .rounded_t(px(RADIUS_MD))
        .border_b_2()
        .border_color(rgb(if selected {
            theme::shell_accent()
        } else {
            theme::surface()
        }))
        .bg(rgb(if selected {
            theme::bg()
        } else {
            theme::surface()
        }))
        .text_size(px(theme::TYPE_CONTROL))
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(rgb(if selected {
            theme::text()
        } else {
            theme::muted()
        }))
        .hover(move |style| style.text_color(rgb(text_hover)).bg(rgb(bg_hover)))
        .focus(move |style| style.shadow(ring.clone()))
        .child(icon.sized(
            14.,
            if selected {
                theme::accent()
            } else {
                theme::muted()
            },
        ))
        .child(label)
}

pub(super) fn empty_state(
    icon: ShellIcon,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    action: Option<Stateful<Div>>,
) -> Div {
    let title = title.into();
    let description = description.into();
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .p(px(28.))
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(rgb(theme::border_subtle()))
        .bg(rgb(theme::surface()))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(44.))
                .rounded(px(RADIUS_LG))
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface_elevated()))
                .child(icon.sized(20., theme::muted())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::text()))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(theme::TYPE_CONTROL))
                        .text_color(rgb(theme::muted()))
                        .text_center()
                        .child(description),
                ),
        )
        .children(action)
}

fn control(id: &'static str, label: impl IntoElement) -> Stateful<Div> {
    let ring = focus_ring();
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .flex()
        .items_center()
        .flex_shrink_0()
        .px(px(12.))
        .text_color(rgb(theme::text()))
        .text_size(px(theme::TYPE_CONTROL))
        .line_height(px(20.))
        .font_weight(FontWeight::NORMAL)
        .focus(move |style| style.shadow(ring.clone()))
        .child(label)
}

/// Operational state must have a visible label; never encode it only as a tint.
pub(super) fn state_badge(
    icon: ShellIcon,
    label: impl Into<SharedString>,
    tone: theme::StatusTone,
) -> Div {
    let (ink, fill) = tone.colors(theme::is_dark());
    let outline = match tone {
        theme::StatusTone::Warning | theme::StatusTone::Danger => ink,
        _ => theme::border(),
    };
    status_pill(Some(icon), label, ink, fill, outline)
}

pub(super) fn status_pill(
    icon: Option<ShellIcon>,
    label: impl Into<SharedString>,
    fg: u32,
    bg: u32,
    border: u32,
) -> Div {
    let label = label.into();
    div()
        .flex()
        .items_center()
        .gap(px(theme::SPACE_UNIT))
        .px(px(8.))
        .py(px(2.))
        .rounded(px(theme::RADIUS_SM))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_color(rgb(fg))
        .text_size(px(theme::TYPE_CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .when_some(icon, |row, ic| row.child(ic.sized(theme::ICON_BADGE, fg)))
        .child(label)
}

pub(super) fn callout_box(
    icon: ShellIcon,
    fg: u32,
    bg: u32,
    border: u32,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
) -> Div {
    let title = title.into();
    let body = body.into();
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(RADIUS_LG))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .child(div().pt(px(1.)).child(icon.sized(16., fg)))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(theme::TYPE_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(fg))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(theme::TYPE_CAPTION))
                        .text_color(rgb(theme::text()))
                        .child(body),
                ),
        )
}

pub(super) fn key_value_row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    mono: bool,
) -> Div {
    let label = label.into();
    let value = value.into();
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .gap(px(12.))
        .py(px(2.))
        .child(
            div()
                .w(px(136.))
                .flex_shrink_0()
                .text_size(px(theme::TYPE_CAPTION))
                .text_color(rgb(theme::muted()))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(theme::TYPE_CAPTION))
                .text_color(rgb(theme::text()))
                .when(mono, |el| el.font_family(super::MONO))
                .child(value),
        )
}

pub(super) fn modal_overlay(
    id: &'static str,
    max_width: f32,
    card: impl IntoElement,
) -> Stateful<Div> {
    let backdrop = if theme::is_dark() {
        gpui::rgba(0x07090CCC)
    } else {
        gpui::rgba(0x0F172A66)
    };
    div()
        .id(id)
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .bg(backdrop)
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .child(
            div()
                .id((id, 1usize))
                .w_full()
                .max_w(px(max_width))
                .max_h_full()
                .overflow_y_scroll()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .rounded(px(RADIUS_LG))
                .bg(rgb(theme::surface_elevated()))
                .border_1()
                .border_color(rgb(theme::border()))
                .shadow(vec![BoxShadow {
                    color: gpui::rgba(0x00000088).into(),
                    offset: point(px(0.), px(12.)),
                    blur_radius: px(28.),
                    spread_radius: px(0.),
                }])
                .child(card),
        )
}

#[allow(dead_code)]
pub(super) fn error_details_card(
    event_id: impl Into<SharedString>,
    error_code: impl Into<SharedString>,
    summary: impl Into<SharedString>,
    remediation: &[&'static str],
) -> Div {
    let event_id = event_id.into();
    let error_code = error_code.into();
    let summary = summary.into();
    div()
        .p_4()
        .rounded(px(RADIUS_LG))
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
                .gap_2()
                .child(ShellIcon::AlertTriangle.sized(18., theme::prod()))
                .child(heading("Error details")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::bg()))
                .child(key_value_row("Event ID", event_id, true))
                .child(key_value_row("Error code", error_code, true))
                .child(key_value_row("Summary", summary, false)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(theme::TYPE_CAPTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::muted()))
                        .child("Remediation"),
                )
                .children(remediation.iter().map(|step| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(theme::TYPE_CAPTION))
                        .text_color(rgb(theme::text()))
                        .child(div().text_color(rgb(theme::accent())).child("•"))
                        .child(*step)
                })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: u32) -> f64 {
        let channel = |shift: u32| {
            let value = f64::from((color >> shift) & 0xff) / 255.;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast(first: u32, second: u32) -> f64 {
        let first = luminance(first);
        let second = luminance(second);
        (first.max(second) + 0.05) / (first.min(second) + 0.05)
    }

    #[test]
    fn selected_controls_share_fill_and_text_independent_of_screen_id() {
        for id in [
            "library-add",
            "library-empty-add",
            "library-connect",
            "rdp-connect",
            "rename-confirm",
        ] {
            let mut control = button(id, "Action", true);
            assert_eq!(
                control.style().background,
                Some(rgb(theme::accent()).into())
            );
            assert_eq!(
                control.style().text.as_ref().unwrap().color,
                Some(rgb(theme::button_selected_fg()).into())
            );
        }
        let mut unavailable = disabled_button("unavailable", "Upload…");
        assert_eq!(
            unavailable.style().background,
            Some(rgb(theme::muted_pill_bg()).into())
        );
        assert_eq!(
            unavailable.style().text.as_ref().unwrap().color,
            Some(rgb(theme::muted()).into())
        );
    }

    #[test]
    fn shell_icons_use_tinted_masks_from_the_registered_source() {
        let paths = ShellAssets.list("shell/").unwrap();
        assert_eq!(paths.len(), ShellIcon::ALL.len());
        for icon in ShellIcon::ALL {
            let bytes = ShellAssets.load(&icon.path()).unwrap().unwrap();
            assert_eq!(bytes.as_ref(), icon.svg().as_bytes());
            assert_eq!(
                icon.small().style().text.as_ref().unwrap().color,
                Some(rgb(theme::muted()).into())
            );
        }
        assert!(ShellAssets.load("shell/unknown.svg").unwrap().is_none());
    }

    #[test]
    fn icons_keep_their_intrinsic_sizes() {
        assert_eq!(
            ShellIcon::Pc.sidebar().style().size.width,
            Some(px(20.).into())
        );
        assert_eq!(
            ShellIcon::Pc.small().style().size.width,
            Some(px(18.).into())
        );
    }

    #[test]
    fn shell_selection_keeps_reference_control_heights() {
        for selected in [false, true] {
            let mut row = sidebar_item("library", "Remote desktops", selected);
            let mut tab = section_tab("network-rdp", ShellIcon::Pc, "RDP launcher", selected);
            assert_eq!(row.style().min_size.height, Some(px(ROW_HEIGHT).into()));
            assert_eq!(row.style().margin.bottom, None);
            let mut group = sidebar_group(
                div().child(ShellIcon::Folder.small()),
                "Workspaces",
                "6",
                selected,
            );
            assert!(group.style().justify_content.is_some());
            assert_eq!(row.style().border_widths.left, None);
            assert_eq!(row.style().border_color, None);
            assert_eq!(tab.style().border_widths.bottom, Some(px(2.).into()));
            assert_eq!(
                tab.style().border_color,
                Some(
                    rgb(if selected {
                        theme::shell_accent()
                    } else {
                        theme::surface()
                    })
                    .into()
                )
            );
        }
    }

    #[test]
    fn count_badge_and_shell_selection_contrast() {
        let mut badge_active = count_badge("12", true);
        let mut badge_idle = count_badge("0", false);
        assert_eq!(
            badge_active.style().background,
            Some(rgb(theme::selected()).into())
        );
        assert_eq!(
            badge_idle.style().background,
            Some(rgb(theme::muted_pill_bg()).into())
        );
        assert!(contrast(theme::text(), theme::selected()) >= 4.5);
        assert!(contrast(theme::muted(), theme::muted_pill_bg()) >= 4.5);

        for surface in [
            theme::surface(),
            theme::selected(),
            theme::border(),
            theme::bg(),
            theme::tab_surface(),
        ] {
            assert!(contrast(theme::shell_accent(), surface) >= 3.);
            assert!(contrast(theme::accent(), surface) >= 3.);
            assert!(contrast(theme::text(), surface) >= 4.5);
        }
    }

    #[test]
    fn key_value_row_top_aligns_multiline_values() {
        let mut row = key_value_row("Route", "This machine -> bastion -> dest", true);
        let style = row.style();
        assert_eq!(style.align_items, Some(gpui::AlignItems::FlexStart));
        assert_eq!(style.min_size.width, Some(px(0.).into()));
    }
}
