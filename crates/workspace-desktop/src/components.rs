use gpui::{
    BoxShadow, Div, FontWeight, Stateful, div, linear_color_stop, linear_gradient, point,
    prelude::*, px, rgb,
};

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
        .rounded_md()
        .px_3()
        .py_2()
        .bg(rgb(background))
        .text_color(rgb(foreground))
        .text_sm()
        .text_center()
        .font_weight(FontWeight::SEMIBOLD)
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
        .text_lg()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(label)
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
        .rounded(px(5.))
        .text_size(px(15.))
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
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(rgb(TAB_SURFACE), 0.),
                    linear_color_stop(rgb(TAB_BOTTOM), 1.),
                ))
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
    fn shell_selection_keeps_reference_control_heights() {
        for selected in [false, true] {
            let mut row = sidebar_item("library", "Remote desktops", selected);
            let mut tab = session_tab("library-tab", "Remote desktops", selected);
            assert_eq!(row.style().min_size.height, Some(px(36.).into()));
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
