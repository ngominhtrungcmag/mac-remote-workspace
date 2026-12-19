use gpui::{
    AssetSource, BoxShadow, Div, FontWeight, SharedString, Stateful, Svg, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, rgb, svg,
};

use std::borrow::Cow;

use super::theme::{
    ACCENT, BG, BORDER, MUTED, ROW_HEIGHT, SELECTED, SHELL_ACCENT, SURFACE, TAB_BOTTOM, TAB_HEIGHT,
    TAB_SURFACE, TEXT,
};

const DEFAULT_COLORS: (u32, [u32; 3]) = (TEXT, [SURFACE, BORDER, BG]);
const SELECTED_COLORS: (u32, [u32; 3]) = (BG, [ACCENT, TEXT, MUTED]);

pub(super) fn button(id: &'static str, label: &'static str, selected: bool) -> Stateful<Div> {
    let (foreground, [background, hover, active]) = if selected {
        SELECTED_COLORS
    } else {
        DEFAULT_COLORS
    };

    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .min_h_8()
        .rounded(px(5.))
        .px_3()
        .py_2()
        .bg(rgb(background))
        .text_color(rgb(foreground))
        .text_size(px(13.))
        .text_center()
        .font_weight(FontWeight::MEDIUM)
        .border_1()
        .border_color(rgb(if selected { ACCENT } else { BORDER }))
        .hover(|style| style.bg(rgb(hover)))
        .active(|style| style.bg(rgb(active)))
        .focus(|style| {
            style.border_color(rgb(BG)).shadow(vec![BoxShadow {
                color: rgb(ACCENT).into(),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
            }])
        })
        .child(label)
}

pub(super) fn heading(label: &'static str) -> Div {
    div()
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(label)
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
    const ALL: [Self; 16] = [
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

    pub(super) fn sidebar(self) -> Svg {
        self.sized(20., 0xdce2f8)
    }

    pub(super) fn small(self) -> Svg {
        self.sized(18., 0xdce2f8)
    }
}

// The offline caption and unavailable actions stay outside the keyboard traversal order.
pub(super) fn library_caption(title: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .min_w(px(204.))
        .h(px(TAB_HEIGHT))
        .px(px(14.))
        .text_size(px(14.))
        .line_height(px(17.))
        .rounded_t(px(4.))
        .rounded_b(px(2.))
        .border_t_2()
        .border_color(rgb(SHELL_ACCENT))
        .bg(tab_background())
        .child(ShellIcon::Pc.small().mr(px(11.)))
        .child(title)
        .child(ShellIcon::Close.small().ml_auto().opacity(0.5))
}

pub(super) fn new_tab_slot() -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(50.))
        .mt(px(-3.))
        .h(px(TAB_HEIGHT + 3.))
        .border_l_1()
        .border_r_1()
        .border_color(rgb(BORDER))
        .child(ShellIcon::Plus.small().opacity(0.5))
}

fn tab_background() -> gpui::Background {
    linear_gradient(
        180.,
        linear_color_stop(rgb(TAB_SURFACE), 0.),
        linear_color_stop(rgb(TAB_BOTTOM), 1.),
    )
}

pub(super) const ROW_GAP: f32 = 3.;

pub(super) fn sidebar_group(name: &'static str, count: impl IntoElement, root: bool) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(ROW_HEIGHT + ROW_GAP))
        .pl(px(22.))
        .text_size(px(13.))
        .line_height(px(18.))
        .when(root, |row| {
            row.child(ShellIcon::Down.small().absolute().left(px(-7.)))
        })
        .child(ShellIcon::Folder.small().mr(px(14.)))
        // In the centered row, 2 pt of bottom margin lifts only the label by 1 pt.
        .child(div().mb(px(2.)).child(name))
        .child(
            div()
                .ml_auto()
                .text_size(px(14.))
                .line_height(px(17.))
                .text_color(rgb(0xd3dbef))
                .child(count),
        )
}

pub(super) fn sidebar_item(
    id: &'static str,
    label: impl IntoElement,
    selected: bool,
) -> Stateful<Div> {
    control(id, label)
        .min_h(px(ROW_HEIGHT))
        .justify_start()
        .pl(px(14.))
        .gap(px(17.))
        .rounded(px(4.))
        .text_size(px(13.))
        .bg(rgb(if selected { SELECTED } else { SURFACE }))
        .when(selected, |row| {
            row.border_l_2().border_color(rgb(SHELL_ACCENT)).pl(px(12.))
        })
        .hover(|style| style.bg(rgb(if selected { SELECTED } else { TAB_SURFACE })))
        .active(|style| style.bg(rgb(BORDER)))
}

pub(super) fn session_tab(
    id: &'static str,
    label: impl IntoElement,
    selected: bool,
) -> Stateful<Div> {
    control(id, label)
        .min_h(px(TAB_HEIGHT))
        .px(px(14.))
        .gap(px(11.))
        .rounded_t(px(7.))
        .rounded_b(px(3.))
        .justify_center()
        .bg(rgb(BG))
        .when(selected, |tab| {
            tab.border_t_2()
                .border_color(rgb(SHELL_ACCENT))
                .bg(tab_background())
        })
        .hover(|style| style.bg(rgb(BORDER)))
        .active(|style| style.bg(rgb(SELECTED)))
}

fn control(id: &'static str, label: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .flex()
        .items_center()
        .flex_shrink_0()
        .px(px(12.))
        .text_color(rgb(TEXT))
        .text_size(px(14.))
        .line_height(px(20.))
        .font_weight(FontWeight::NORMAL)
        .focus(|style| {
            // Separate the outer focus ring from the selected edge without changing layout.
            let ring = |color, spread| BoxShadow {
                color: rgb(color).into(),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(spread),
            };
            style.shadow(vec![ring(ACCENT, 3.), ring(BG, 1.)])
        })
        .child(label)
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
    fn shell_icons_use_tinted_masks_from_the_registered_source() {
        let paths = ShellAssets.list("shell/").unwrap();
        assert_eq!(paths.len(), ShellIcon::ALL.len());
        for icon in ShellIcon::ALL {
            let bytes = ShellAssets.load(&icon.path()).unwrap().unwrap();
            assert_eq!(bytes.as_ref(), icon.svg().as_bytes());
            assert_eq!(
                icon.small().style().text.as_ref().unwrap().color,
                Some(rgb(0xdce2f8).into())
            );
        }
        assert!(ShellAssets.load("shell/unknown.svg").unwrap().is_none());
    }

    #[test]
    fn library_caption_and_icons_keep_their_intrinsic_sizes() {
        let mut caption = library_caption("Remote desktops");
        assert_eq!(
            caption.style().text.as_ref().unwrap().line_height,
            Some(px(17.).into())
        );
        assert_eq!(caption.style().min_size.width, Some(px(204.).into()));
        assert_eq!(caption.style().size.height, Some(px(TAB_HEIGHT).into()));
        assert_eq!(new_tab_slot().style().size.width, Some(px(50.).into()));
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
            let mut tab = session_tab("library-tab", "Remote desktops", selected);
            assert_eq!(row.style().min_size.height, Some(px(36.).into()));
            assert_eq!(row.style().margin.bottom, None);
            let mut group = sidebar_group("Workspaces", "6", selected);
            assert_eq!(
                group.style().text.as_ref().unwrap().line_height,
                Some(px(18.).into())
            );
            assert_eq!(group.style().size.height, Some(px(39.).into()));
            assert_eq!(tab.style().min_size.height, Some(px(38.).into()));
            let edge = selected.then(|| px(2.).into());
            assert_eq!(row.style().border_widths.left, edge);
            assert_eq!(tab.style().border_widths.top, edge);
            for control in [&mut row, &mut tab] {
                assert_eq!(
                    control.style().border_color,
                    selected.then(|| rgb(SHELL_ACCENT).into())
                );
            }
        }
    }

    #[test]
    fn button_labels_meet_contrast_in_every_state() {
        for (foreground, backgrounds) in [DEFAULT_COLORS, SELECTED_COLORS] {
            for background in backgrounds {
                assert!(contrast(foreground, background) >= 4.5);
            }
        }
    }

    #[test]
    fn shell_selection_and_focus_contrast_at_rest_on_hover_and_on_press() {
        for surface in [SURFACE, SELECTED, BORDER, BG, TAB_SURFACE, TAB_BOTTOM] {
            assert!(contrast(SHELL_ACCENT, surface) >= 3.);
            assert!(contrast(ACCENT, surface) >= 3.);
            assert!(contrast(TEXT, surface) >= 4.5);
        }
    }
}
