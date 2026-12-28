use gpui::{
    BoxShadow, Context, Div, FontWeight, Image, ImageFormat, ScrollHandle, SharedString, Stateful,
    Window, div, img, point, prelude::*, px, relative, rgb,
};
use std::sync::{Arc, LazyLock};

use super::{
    Desktop,
    components::{
        ShellIcon, button, empty_state, heading, page_header, sidebar_group, sidebar_item,
        sidebar_section_label,
    },
    home::{self, Environment, Host, Load},
    theme,
};

const PAGE_SIZE: usize = 48;
const INSPECTOR_BREAKPOINT: f32 = 1100.;

#[derive(Default)]
pub(super) struct Screen {
    list: bool,
    details_open: bool,
    environment: Option<Environment>,
    favorites_only: bool,
    selected: Option<String>,
    page: usize,
    scroll: ScrollHandle,
}

impl Screen {
    fn shows(&self, pc: &Host) -> bool {
        self.environment
            .is_none_or(|environment| environment == pc.profile.environment)
            && (!self.favorites_only || pc.favorite)
    }

    pub(super) fn select(&mut self, id: &str) {
        self.selected = Some(id.to_owned());
    }

    fn selected<'a>(&self, mut visible: impl Iterator<Item = &'a Host>) -> Option<&'a Host> {
        let id = self.selected.as_deref()?;
        visible.find(|pc| pc.id == id)
    }

    fn filter(&mut self, environment: Option<Environment>, favorites_only: bool) {
        self.environment = environment;
        self.favorites_only = favorites_only;
        self.page = 0;
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    pub(super) fn sidebar(&self, home: &home::Screen, cx: &mut Context<Desktop>) -> Stateful<Div> {
        let favorite_count = home.rdp_hosts().filter(|pc| pc.favorite).count();
        div()
            .id("library-groups")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .mt_2()
            .pt_1()
            .border_t_1()
            .border_color(rgb(theme::border()))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(sidebar_section_label("Filters"))
            .child(
                sidebar_item(
                    "library-starred",
                    sidebar_group(
                        div().child(ShellIcon::Star.sized(14., theme::prod())),
                        "Starred",
                        favorite_count.to_string(),
                        self.favorites_only,
                    ),
                    self.favorites_only,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let library = &mut this.library;
                    library.filter(library.environment, !library.favorites_only);
                    cx.notify();
                })),
            )
            .child(sidebar_section_label("Environments"))
            .children(environments().map(|environment| {
                let label = environment_label(environment);
                let count = home
                    .rdp_hosts()
                    .filter(|pc| environment.is_none_or(|value| value == pc.profile.environment))
                    .count();
                let active = self.environment == environment;
                let icon = match environment {
                    None => div().child(ShellIcon::Folder.sized(14., theme::text())),
                    Some(Environment::Production) => div()
                        .size(px(8.))
                        .rounded(px(999.))
                        .bg(rgb(theme::status_success())),
                    Some(Environment::Staging) => div()
                        .size(px(8.))
                        .rounded(px(999.))
                        .bg(rgb(theme::accent())),
                    Some(Environment::Development) => {
                        div().size(px(8.)).rounded(px(999.)).bg(rgb(theme::muted()))
                    }
                };
                sidebar_item(
                    label,
                    sidebar_group(icon, label, count.to_string(), active),
                    active,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let library = &mut this.library;
                    library.filter(environment, library.favorites_only);
                    cx.notify();
                }))
            }))
    }

    pub(super) fn view(
        &self,
        home: &home::Screen,
        compact: bool,
        cx: &mut Context<Desktop>,
    ) -> Div {
        let total = home.rdp_hosts().count();
        let visible: Vec<_> = home.rdp_hosts().filter(|pc| self.shows(pc)).collect();
        let count = visible.len();
        let pages = count.div_ceil(PAGE_SIZE).max(1);
        let page = self.page.min(pages - 1);
        let ready = home.load_state() == Load::Ready;
        let selected = self.selected(visible.iter().copied());

        let subtitle = match home.load_state() {
            Load::Loading => "Loading remote desktops…".to_owned(),
            Load::Failed if total > 0 => "Showing the last successful load.".to_owned(),
            Load::Failed => "Remote desktops unavailable".to_owned(),
            Load::Ready => format!("{count} {}", if count == 1 { "PC" } else { "PCs" }),
        };

        let view_toggle = div()
            .flex()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface()))
            .p(px(2.))
            .gap(px(2.))
            .child(
                button("library-grid", "", !self.list)
                    .min_h(px(26.))
                    .h(px(26.))
                    .px_2()
                    .py_0()
                    .border_0()
                    .child(ShellIcon::Grid.sized(
                        14.,
                        if !self.list {
                            theme::button_selected_fg()
                        } else {
                            theme::muted()
                        },
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.library.list = false;
                        cx.notify();
                    })),
            )
            .child(
                button("library-list", "", self.list)
                    .min_h(px(26.))
                    .h(px(26.))
                    .px_2()
                    .py_0()
                    .border_0()
                    .child(ShellIcon::List.sized(
                        14.,
                        if self.list {
                            theme::button_selected_fg()
                        } else {
                            theme::muted()
                        },
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.library.list = true;
                        cx.notify();
                    })),
            );

        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(view_toggle)
            .when(ready, |actions| {
                actions.child(
                    button("library-add", "+ Add PC", true)
                        .on_click(cx.listener(|this, _, window, cx| this.add_pc(window, cx))),
                )
            });

        let library =
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .p_5()
                .gap_4()
                .child(page_header("Remote desktops", subtitle, actions))
                .when(ready && home.inventory_busy(), |view| {
                    view.child(
                        div()
                            .text_color(rgb(theme::muted()))
                            .child("Saving inventory…"),
                    )
                })
                .when_some(home.load_error(), |view, error| {
                    view.child(div().text_color(rgb(theme::prod())).child(error))
                })
                .when(home.load_state() == Load::Failed, |view| {
                    view.child(div().child(
                        button("library-retry", "Reload", false).on_click(
                            cx.listener(|this, _, window, cx| this.reload_pcs(window, cx)),
                        ),
                    ))
                })
                .when(compact, |view| {
                    view.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(theme::muted()))
                                    .child("Environment"),
                            )
                            .children(environments().map(|environment| {
                                let label = environment_label(environment);
                                control(
                                    label,
                                    label,
                                    environment == self.environment,
                                    cx,
                                    move |screen, _, _| {
                                        screen.filter(environment, screen.favorites_only);
                                    },
                                )
                            }))
                            .child(control(
                                "library-favorites",
                                "Favorites",
                                self.favorites_only,
                                cx,
                                |screen, _, _| {
                                    screen.filter(screen.environment, !screen.favorites_only);
                                },
                            )),
                    )
                })
                .when(ready && count == 0, |view| {
                    view.child(if total == 0 {
                        empty_state(
                            ShellIcon::Pc,
                            "No remote desktops",
                            "Add a PC to launch RDP sessions from your workspace.",
                            Some(button("library-empty-add", "+ Add PC", true).on_click(
                                cx.listener(|this, _, window, cx| this.add_pc(window, cx)),
                            )),
                        )
                    } else {
                        empty_state(
                            ShellIcon::Pc,
                            "No matching PCs",
                            "No remote desktops match the current filters.",
                            Some(control(
                                "clear-library-filters",
                                "Clear filters",
                                false,
                                cx,
                                |screen, window, _| {
                                    window.focus_prev();
                                    screen.filter(None, false);
                                },
                            )),
                        )
                    })
                })
                .when(pages > 1, |view| {
                    view.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(page > 0, |controls| {
                                controls.child(control(
                                    "library-previous",
                                    "Previous",
                                    false,
                                    cx,
                                    move |screen, window, _| {
                                        if page == 1 {
                                            window.focus_next();
                                        }
                                        screen.page = page - 1;
                                    },
                                ))
                            })
                            .child(format!("Page {} of {pages}", page + 1))
                            .when(page + 1 < pages, |controls| {
                                controls.child(control(
                                    "library-next",
                                    "Next",
                                    false,
                                    cx,
                                    move |screen, window, _| {
                                        if page + 2 == pages {
                                            window.focus_prev();
                                        }
                                        screen.page = page + 1;
                                    },
                                ))
                            }),
                    )
                })
                .child(
                    div().flex().flex_wrap().gap_x_4().gap_y(px(19.)).children(
                        visible
                            .into_iter()
                            .skip(page * PAGE_SIZE)
                            .take(PAGE_SIZE)
                            .map(|pc| self.card(pc, ready, home.rdp_pending(), cx)),
                    ),
                );

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .child(
                div()
                    .id("remote-desktop-library-scroll")
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(Layout {
                        library,
                        panel: selected.map(|pc| inspector(pc, home, cx)),
                        expanded: self.details_open && selected.is_some(),
                        toggle: selected.map(|_| {
                            button(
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
                            }))
                        }),
                    }),
            )
    }

    fn card(
        &self,
        pc: &Host,
        ready: bool,
        launching: bool,
        cx: &mut Context<Desktop>,
    ) -> Stateful<Div> {
        let selected = self.selected.as_deref() == Some(&pc.id);
        let favorite = pc.favorite;
        let environment = pc.profile.environment;
        let selection_id = pc.id.clone();
        let favorite_id = pc.id.clone();
        let focus_text = theme::text();
        let tile = div()
            .id("library-tile")
            .flex()
            .items_center()
            .min_w_0()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(rgb(if self.list && selected {
                theme::selected()
            } else {
                theme::surface()
            }))
            .shadow(vec![outline(
                if selected {
                    theme::accent()
                } else {
                    theme::border()
                },
                if selected { 2. } else { 1. },
            )])
            .focus(move |style| style.shadow(vec![outline(focus_text, 2.)]))
            .tab_index(0)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.library.select(&selection_id);
                cx.notify();
            }))
            .when(self.list, |tile| tile.flex_1())
            .when(!self.list, |tile| {
                tile.flex_col().w_full().child(wallpaper(environment))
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
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(FontWeight::NORMAL)
                            .child(pc.profile.name.clone()),
                    )
                    .child(badge(environment))
                    .when(self.list, |row| {
                        row.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .text_color(rgb(theme::muted()))
                                .child(endpoint(pc)),
                        )
                    }),
            );

        div()
            .id(SharedString::from(pc.id.clone()))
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
            .bg(rgb(theme::surface()))
            .child(tile)
            .when(!self.list && selected && ready, |card| {
                card.child(
                    div()
                        .absolute()
                        .top(px(65.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(
                            connect_button(
                                "library-tile-connect",
                                "Connect",
                                &pc.id,
                                launching,
                                cx,
                            )
                            .block_mouse_except_scroll(),
                        ),
                )
            })
            .child(
                div()
                    .when(!self.list, |star| star.absolute().right_1().bottom_1())
                    .child(if ready {
                        button("star", if favorite { "★" } else { "☆" }, favorite)
                            .block_mouse_except_scroll()
                            .size_8()
                            .p_0()
                            .text_lg()
                            .border_color(rgb(theme::surface()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if this.home.inventory_busy() {
                                    return;
                                }
                                if this.library.favorites_only && favorite {
                                    window.focus_next();
                                }
                                this.set_pc_favorite(&favorite_id, !favorite, window, cx);
                            }))
                            .into_any_element()
                    } else {
                        div()
                            .size_8()
                            .text_center()
                            .text_lg()
                            .text_color(rgb(theme::muted()))
                            .child(if favorite { "★" } else { "☆" })
                            .into_any_element()
                    }),
            )
    }
}

#[derive(gpui::IntoElement)]
struct Layout {
    library: Div,
    panel: Option<Div>,
    expanded: bool,
    toggle: Option<Stateful<Div>>,
}

impl RenderOnce for Layout {
    fn render(self, window: &mut Window, _: &mut gpui::App) -> impl IntoElement {
        let layout = div().flex().min_h_full();
        if window.viewport_size().width < px(INSPECTOR_BREAKPOINT) {
            layout
                .flex_col()
                .children(self.toggle)
                .when(self.expanded, |layout| {
                    layout.children(self.panel.map(|p| p.w_full()))
                })
                .child(self.library.flex_none())
        } else {
            layout.child(self.library.flex_1()).children(self.panel)
        }
    }
}

fn environments() -> impl Iterator<Item = Option<Environment>> {
    std::iter::once(None).chain(Environment::ALL.map(Some))
}

fn environment_label(environment: Option<Environment>) -> &'static str {
    environment.map_or("All environments", Environment::label)
}

fn outline(color: u32, spread: f32) -> BoxShadow {
    BoxShadow {
        color: rgb(color).into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
    }
}

fn wallpaper(environment: Environment) -> Div {
    static DEVELOPMENT: LazyLock<Arc<Image>> =
        LazyLock::new(|| artwork(include_bytes!("../assets/library/design-01.png")));
    static STAGING: LazyLock<Arc<Image>> =
        LazyLock::new(|| artwork(include_bytes!("../assets/library/qa-win.png")));
    static PRODUCTION: LazyLock<Arc<Image>> =
        LazyLock::new(|| artwork(include_bytes!("../assets/library/fin-prod.png")));
    let image = match environment {
        Environment::Development => &DEVELOPMENT,
        Environment::Staging => &STAGING,
        Environment::Production => &PRODUCTION,
    };
    div().w_full().h(px(172.)).child(
        img(Arc::clone(image))
            .size_full()
            .object_fit(gpui::ObjectFit::Cover),
    )
}

fn artwork(bytes: &[u8]) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
}

fn control(
    id: &'static str,
    label: &'static str,
    selected: bool,
    cx: &mut Context<Desktop>,
    action: impl Fn(&mut Screen, &mut Window, &mut Context<Desktop>) + 'static,
) -> Stateful<Div> {
    button(id, label, selected)
        .px_2()
        .py_1()
        .text_size(px(13.))
        .on_click(cx.listener(move |this, _, window, cx| {
            action(&mut this.library, window, cx);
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
                .border_color(rgb(theme::text())),
        )
        .child(div().w(px(2.)).h(px(width * 0.15)).bg(rgb(theme::text())))
        .child(div().w(px(width * 0.5)).h(px(1.)).bg(rgb(theme::text())))
}

fn badge(environment: Environment) -> Div {
    let (label, background, foreground) = match environment {
        Environment::Production => ("Prod", theme::warning_bg(), theme::prod()),
        Environment::Development => ("Dev", theme::muted_pill_bg(), theme::muted()),
        Environment::Staging => ("Staging", theme::info_bg(), theme::accent()),
    };
    div()
        .rounded_md()
        .bg(rgb(background))
        .px_2()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(foreground))
        .child(label)
}

fn endpoint(pc: &Host) -> String {
    super::rdp_launch::endpoint(&pc.profile.address, pc.profile.port)
        .unwrap_or_else(|_| pc.profile.address.clone())
}

fn connect_button(
    id: &'static str,
    label: &'static str,
    host_id: &str,
    launching: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let host_id = host_id.to_owned();
    button(
        id,
        if launching {
            "Opening…"
        } else if cfg!(target_os = "macos") {
            label
        } else {
            "Copy endpoint"
        },
        true,
    )
    .on_click(cx.listener(move |this, _, window, cx| {
        if this.home.inventory_busy() || this.home.rdp_pending() {
            return;
        }
        if window.viewport_size().width < px(INSPECTOR_BREAKPOINT) {
            this.library.details_open = true;
            this.library.scroll.set_offset(point(px(0.), px(0.)));
        }
        if cfg!(target_os = "macos") {
            this.launch_pc(&host_id, cx);
        } else {
            this.copy_pc_endpoint(&host_id, cx);
        }
    }))
}

fn inspector(pc: &Host, home: &home::Screen, cx: &mut Context<Desktop>) -> Div {
    let panel = div()
        .flex()
        .flex_col()
        .w(px(280.))
        .flex_shrink_0()
        .max_w_full()
        .gap_4()
        .border_l_1()
        .border_color(rgb(theme::border()))
        .bg(rgb(theme::surface()))
        .p_4();

    let id = pc.id.clone();
    let copy_id = pc.id.clone();
    let environment = pc.profile.environment;
    panel
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(heading("PC details"))
                .child(
                    button("library-inspector-close", "", false)
                        .min_h(px(24.))
                        .h(px(24.))
                        .w(px(24.))
                        .px_0()
                        .py_0()
                        .child(ShellIcon::Close.sized(13., theme::muted()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.library.selected = None;
                            this.library.details_open = false;
                            cx.notify();
                        })),
                ),
        )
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
                        .min_w_0()
                        .items_start()
                        .gap_1()
                        .child(
                            div()
                                .w_full()
                                .truncate()
                                .text_size(px(18.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(pc.profile.name.clone()),
                        )
                        .child(badge(environment)),
                ),
        )
        .children(
            [
                ("Endpoint", endpoint(pc)),
                ("Environment", environment.label().into()),
                (
                    "Client",
                    if cfg!(target_os = "macos") {
                        "Windows App"
                    } else {
                        "Enter the endpoint in your RDP client."
                    }
                    .into(),
                ),
            ]
            .into_iter()
            .map(|(label, value)| {
                div()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .pt_2()
                    .child(div().text_sm().text_color(rgb(theme::muted())).child(label))
                    .child(div().text_sm().truncate().child(value))
            }),
        )
        .when(home.load_state() == Load::Ready, |panel| {
            panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(button("library-edit", "Edit", false).on_click(
                        cx.listener(move |this, _, window, cx| this.edit_pc(&id, window, cx)),
                    ))
                    .child(connect_button(
                        "library-connect",
                        "Open in Windows App",
                        &pc.id,
                        home.rdp_pending(),
                        cx,
                    ))
                    .when(cfg!(target_os = "macos"), |actions| {
                        actions.child(button("library-copy", "Copy endpoint", false).on_click(
                            cx.listener(move |this, _, _, cx| this.copy_pc_endpoint(&copy_id, cx)),
                        ))
                    }),
            )
        })
        .when_some(home.rdp_status(pc), |panel, message| {
            panel.child(
                div()
                    .text_sm()
                    .text_color(rgb(theme::muted()))
                    .child(message),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_selection_use_persisted_profile_identity() {
        use super::home::{Profile, Protocol};

        let pc = |id: &str, environment, favorite| Host {
            id: id.to_owned(),
            revision: 1,
            favorite,
            profile: Profile {
                name: "Shared display name".into(),
                address: "desktop.example.test".into(),
                port: 3389,
                protocol: Protocol::Rdp,
                environment,
                tags: String::new(),
            },
        };
        let mut records = [
            pc("staging", Environment::Staging, true),
            pc("selected", Environment::Production, true),
            pc("another", Environment::Production, false),
        ];
        let mut screen = Screen::default();
        screen.select("selected");
        screen.filter(Some(Environment::Production), true);
        assert_eq!(records.iter().filter(|pc| screen.shows(pc)).count(), 1);
        assert_eq!(
            screen
                .selected(records.iter().filter(|pc| screen.shows(pc)))
                .map(|pc| pc.id.as_str()),
            Some("selected")
        );

        records[1].favorite = false;
        assert!(
            screen
                .selected(records.iter().filter(|pc| screen.shows(pc)))
                .is_none()
        );
        screen.filter(None, false);
        assert_eq!(
            screen
                .selected(records.iter().rev())
                .map(|pc| pc.id.as_str()),
            Some("selected")
        );
        assert!(
            screen
                .selected(records.iter().filter(|pc| pc.id != "selected"))
                .is_none()
        );
    }

    #[test]
    fn environment_filter_resets_page_and_preserves_layout_and_selection() {
        let mut screen = Screen {
            list: true,
            page: 4,
            ..Screen::default()
        };
        screen.select("host-id");
        screen.filter(Some(Environment::Production), true);
        assert_eq!(screen.environment, Some(Environment::Production));
        assert!(screen.favorites_only);
        assert_eq!(screen.page, 0);
        assert!(screen.list);
        assert_eq!(screen.selected.as_deref(), Some("host-id"));
        screen.filter(None, false);
        assert_eq!(screen.environment, None);
        assert!(!screen.favorites_only);
    }
}
