use gpui::{
    BoxShadow, Context, Div, FontWeight, Image, ImageFormat, Stateful, div, img, linear_color_stop,
    linear_gradient, point, prelude::*, px, relative, rgb,
};
use std::sync::Arc;

use super::{
    Desktop,
    components::{button, heading},
    theme::{BG, BORDER, MUTED, PROD, SURFACE, TEXT},
};

struct Pc {
    name: &'static str,
    environment: &'static str,
    group: &'static str,
    favorite_action: &'static str,
    wallpaper: Option<&'static [u8]>,
}

const PCS: [Pc; 6] = [
    Pc {
        name: "win-lab",
        environment: "LAB",
        group: "Lab",
        favorite_action: "favorite-win-lab",
        wallpaper: None,
    },
    Pc {
        name: "design-01",
        environment: "DEV",
        group: "Design",
        favorite_action: "favorite-design-01",
        wallpaper: Some(include_bytes!("../assets/library/design-01.png")),
    },
    Pc {
        name: "fin-prod",
        environment: "PROD",
        group: "Production",
        favorite_action: "favorite-fin-prod",
        wallpaper: Some(include_bytes!("../assets/library/fin-prod.png")),
    },
    Pc {
        name: "qa-win",
        environment: "QA",
        group: "Staging",
        favorite_action: "favorite-qa-win",
        wallpaper: Some(include_bytes!("../assets/library/qa-win.png")),
    },
    Pc {
        name: "build-02",
        environment: "CI",
        group: "Staging",
        favorite_action: "favorite-build-02",
        wallpaper: Some(include_bytes!("../assets/library/build-02.png")),
    },
    Pc {
        name: "office",
        environment: "CORP",
        group: "Corporate",
        favorite_action: "favorite-office",
        wallpaper: Some(include_bytes!("../assets/library/office.png")),
    },
];

const GROUPS: [&str; 6] = [
    "All groups",
    "Production",
    "Staging",
    "Lab",
    "Design",
    "Corporate",
];

pub(super) struct Screen {
    list: bool,
    details_open: bool,
    group: &'static str,
    favorites_only: bool,
    favorites: [bool; PCS.len()],
    selected: Option<usize>,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            list: false,
            details_open: false,
            group: "All groups",
            favorites_only: false,
            favorites: [false; PCS.len()],
            selected: Some(0),
        }
    }
}

impl Screen {
    fn shows(&self, index: usize) -> bool {
        (self.group == "All groups" || PCS[index].group == self.group)
            && (!self.favorites_only || self.favorites[index])
    }

    pub(super) fn activate(&mut self, action: &'static str) {
        match action {
            "Grid" => self.list = false,
            "List" => self.list = true,
            "Favorites" => self.favorites_only = !self.favorites_only,
            "clear-library-filters" => {
                self.group = "All groups";
                self.favorites_only = false;
            }
            group if GROUPS.contains(&group) => self.group = group,
            _ => {
                if let Some(index) = PCS.iter().position(|pc| pc.favorite_action == action) {
                    if self.shows(index) {
                        self.favorites[index] = !self.favorites[index];
                    }
                } else if let Some(index) = PCS.iter().position(|pc| pc.name == action)
                    && self.shows(index)
                {
                    self.selected = Some(index);
                }
            }
        }
        if self.selected.is_some_and(|index| !self.shows(index)) {
            self.selected = None;
        }
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let visible: Vec<_> = (0..PCS.len()).filter(|&index| self.shows(index)).collect();
        let count = visible.len();
        let library = div()
            .flex()
            .flex_col()
            .min_w_0()
            .px(px(20.))
            .py(px(30.))
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .child(
                                heading("Remote desktops")
                                    .text_size(px(25.))
                                    .line_height(px(30.))
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .line_height(px(18.))
                                    .text_color(rgb(0xbcc5d9))
                                    .child(format!(
                                        "Offline preview · {count} {}",
                                        if count == 1 { "PC" } else { "PCs" }
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(control("Grid", "Grid", !self.list, cx))
                            .child(control("List", "List", self.list, cx))
                            .child(unavailable("Add PC (unavailable)")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().text_color(rgb(MUTED)).child("Group"))
                    .children(
                        GROUPS
                            .iter()
                            .map(|&group| control(group, group, group == self.group, cx)),
                    )
                    .child(control("Favorites", "Favorites", self.favorites_only, cx)),
            )
            .child(if count == 0 {
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .bg(rgb(SURFACE))
                    .rounded_md()
                    .p_4()
                    .child(heading("No matching PCs"))
                    .child(control("clear-library-filters", "Clear filters", false, cx))
            } else {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y(px(19.))
                    .children(visible.into_iter().map(|index| self.card(index, cx)))
            });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(rgb(0x161a23))
            .text_color(rgb(0xf4f6ff))
            .child(
                div()
                    .id("remote-desktop-library-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(Layout {
                        library,
                        panel: inspector(self.selected.map(|index| &PCS[index])),
                        expanded: self.details_open,
                        toggle: button(
                            "library-details",
                            if self.details_open {
                                "Hide details"
                            } else {
                                "Show details"
                            },
                            self.details_open,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.library.details_open = !this.library.details_open;
                            cx.notify();
                        })),
                    }),
            )
    }

    fn card(&self, index: usize, cx: &mut Context<Desktop>) -> Stateful<Div> {
        let pc = &PCS[index];
        let selected = self.selected == Some(index);
        let favorite = self.favorites[index];
        let tile = div()
            .id(pc.name)
            .flex()
            .items_center()
            .min_w_0()
            .rounded(px(9.))
            .overflow_hidden()
            .shadow(vec![outline(
                if selected { 0xa299ff } else { BORDER },
                if selected { 2. } else { 1. },
            )])
            .focus(|style| style.shadow(vec![outline(TEXT, 2.)]))
            .tab_index(0)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.library.activate(pc.name);
                cx.notify();
            }))
            .when(self.list, |tile| tile.flex_1())
            .when(!self.list, |tile| {
                tile.flex_col().w_full().child(wallpaper(pc))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .min_h(px(43.))
                    .when(!self.list, |row| row.w_full().pr_10())
                    .child(monitor(16.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::NORMAL)
                            .child(pc.name),
                    )
                    .child(badge(pc))
                    .when(self.list, |row| {
                        row.child(div().text_sm().text_color(rgb(MUTED)).child(pc.group))
                    }),
            );

        div()
            .id(pc.favorite_action)
            .flex()
            .when(self.list, |card| card.w_full().items_center())
            .when(!self.list, |card| {
                card.flex_col()
                    // Three columns with two 16 px gaps in the 724 px reference grid.
                    .w(relative(692. / (3. * 724.)))
                    .min_w(px(192.))
                    .max_w_full()
            })
            .rounded_md()
            .bg(rgb(SURFACE))
            .child(tile)
            .when(!self.list && selected, |card| {
                card.child(
                    div()
                        .absolute()
                        .top(px(65.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(
                            unavailable("Connect\n(unavailable)")
                                .block_mouse_except_scroll()
                                .cursor_not_allowed()
                                .w(px(128.))
                                .h(px(42.))
                                .p_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgb(BG))
                                .text_center()
                                .line_height(px(17.)),
                        ),
                )
            })
            .child(
                div()
                    .when(!self.list, |star| star.absolute().right_1().bottom_1())
                    .child(
                        button("star", if favorite { "★" } else { "☆" }, favorite)
                            .block_mouse_except_scroll()
                            .size_8()
                            .p_0()
                            .text_lg()
                            .border_color(rgb(SURFACE))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if this.library.favorites_only {
                                    window.focus_next();
                                }
                                this.library.activate(pc.favorite_action);
                                cx.notify();
                            })),
                    ),
            )
    }
}

#[derive(gpui::IntoElement)]
struct Layout {
    library: Div,
    panel: Div,
    expanded: bool,
    toggle: Stateful<Div>,
}

impl RenderOnce for Layout {
    fn render(self, window: &mut gpui::Window, _: &mut gpui::App) -> impl IntoElement {
        let layout = div().flex().min_h_full();
        if window.viewport_size().width < px(1100.) {
            layout
                .flex_col()
                .child(self.toggle)
                .when(self.expanded, |layout| layout.child(self.panel.w_full()))
                .child(self.library.flex_none())
        } else {
            layout.child(self.library.flex_1()).child(self.panel)
        }
    }
}

fn outline(color: u32, spread: f32) -> BoxShadow {
    BoxShadow {
        color: rgb(color).into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
    }
}

fn wallpaper(pc: &Pc) -> Div {
    let wall = div()
        .w_full()
        .h(px(172.))
        .flex()
        .items_center()
        .justify_center();
    if let Some(bytes) = pc.wallpaper {
        wall.child(
            img(Arc::new(Image::from_bytes(
                ImageFormat::Png,
                bytes.to_vec(),
            )))
            .size_full()
            .object_fit(gpui::ObjectFit::Cover),
        )
    } else {
        // The reference for win-lab already contains a Connect button.
        wall.bg(linear_gradient(
            155.,
            linear_color_stop(rgb(0x061530), 0.),
            linear_color_stop(rgb(0x124bc2), 1.),
        ))
    }
}

fn control(
    action: &'static str,
    label: &'static str,
    selected: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    button(action, label, selected)
        .px_2()
        .py_1()
        .text_size(px(13.))
        .on_click(cx.listener(move |this, _, window, cx| {
            if action == "clear-library-filters" {
                window.focus_prev();
            }
            this.library.activate(action);
            cx.notify();
        }))
}

fn monitor(width: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .flex_shrink_0()
        .child(
            div()
                .w(px(width))
                .h(px(width * 0.66))
                .rounded_sm()
                .border_1()
                .border_color(rgb(TEXT)),
        )
        .child(div().w(px(2.)).h(px(width * 0.15)).bg(rgb(TEXT)))
        .child(div().w(px(width * 0.5)).h(px(1.)).bg(rgb(TEXT)))
}

fn badge(pc: &Pc) -> Div {
    let (background, foreground) = match pc.environment {
        "PROD" => (0x393126, PROD),
        "DEV" | "CI" => (0x203548, 0x86d6ff),
        "CORP" => (0x312d4b, 0xc8baff),
        _ => (0x2d324b, 0xc2caff),
    };
    div()
        .rounded_md()
        .bg(rgb(background))
        .px_2()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(foreground))
        .child(pc.environment)
}

fn unavailable(label: &'static str) -> Div {
    div()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .px_3()
        .py_2()
        .text_sm()
        .text_color(rgb(MUTED))
        .child(label)
}

fn inspector(pc: Option<&Pc>) -> Div {
    let panel = div()
        .flex()
        .flex_col()
        .w(px(268.))
        .flex_shrink_0()
        .max_w_full()
        .gap_4()
        .border_l_1()
        .border_color(rgb(BORDER))
        .bg(rgb(0x1a1f29))
        .px_4()
        .pt(px(27.));

    let Some(pc) = pc else {
        return panel
            .child(heading("PC details"))
            .child("Select a PC to view its details.");
    };

    panel
        .child(
            div()
                .flex()
                .items_start()
                .gap_4()
                .child(monitor(36.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_1()
                        .child(heading(pc.name).text_size(px(20.)))
                        .child(badge(pc)),
                ),
        )
        .children(
            [
                ("PC name", pc.name),
                ("Group", pc.group),
                ("Account", "Ask when connecting"),
                ("Display", "Fit to window"),
                ("Last connected", "Never"),
            ]
            .into_iter()
            .map(|(label, value)| {
                div()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .pt_2()
                    .child(div().text_sm().text_color(rgb(MUTED)).child(label))
                    .child(div().text_sm().child(value))
            }),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(unavailable("Edit (unavailable)"))
                .child(unavailable("Connect (unavailable)")),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_another_cards_star_preserves_inspector_in_both_layouts() {
        let mut screen = Screen::default();
        for layout in ["Grid", "List"] {
            screen.activate(layout);
            let before = screen.favorites[1];
            screen.activate(PCS[1].favorite_action);
            assert_eq!(screen.favorites[1], !before);
            assert_eq!(screen.selected, Some(0));
        }
    }

    #[test]
    fn switching_layout_preserves_selected_pc_and_favorites() {
        let mut screen = Screen::default();
        screen.activate("fin-prod");
        screen.activate("favorite-fin-prod");
        screen.activate("List");
        assert!(screen.list);
        assert_eq!(screen.selected, Some(2));
        assert!(screen.favorites[2]);
        screen.activate("Grid");
        assert!(!screen.list);
        assert_eq!(screen.selected, Some(2));
    }

    #[test]
    fn filters_combine_and_hide_selection_without_selecting_another_pc() {
        let mut screen = Screen::default();
        screen.activate("favorite-win-lab");
        screen.activate("Favorites");
        assert!(screen.shows(0));
        assert!(!screen.shows(2));
        screen.activate("Production");
        assert_eq!(screen.selected, None);
        assert!((0..PCS.len()).all(|index| !screen.shows(index)));
        screen.activate("fin-prod");
        assert_eq!(screen.selected, None);
        screen.activate("All groups");
        screen.activate("win-lab");
        assert_eq!(screen.selected, Some(0));
        screen.activate("favorite-win-lab");
        assert!(!screen.shows(0));
        assert_eq!(screen.selected, None);
    }

    #[test]
    fn clearing_empty_filters_preserves_layout_and_favorites() {
        let mut screen = Screen::default();
        screen.activate("favorite-win-lab");
        screen.activate("List");
        screen.activate("Favorites");
        screen.activate("Production");
        assert!((0..PCS.len()).all(|index| !screen.shows(index)));

        screen.activate("clear-library-filters");
        assert!((0..PCS.len()).all(|index| screen.shows(index)));
        assert!(screen.list);
        assert!(screen.favorites[0]);
        assert_eq!(screen.selected, None);
        screen.activate("fin-prod");
        assert_eq!(screen.selected, Some(2));
    }

    #[test]
    fn favorites_without_stars_can_return_to_all_pcs() {
        let mut screen = Screen::default();
        screen.activate("Favorites");
        assert!((0..PCS.len()).all(|index| !screen.shows(index)));
        screen.activate("clear-library-filters");
        assert!((0..PCS.len()).all(|index| screen.shows(index)));
        assert_eq!(screen.selected, None);
    }
}
