use gpui::{
    BoxShadow, ClickEvent, Context, Div, FocusHandle, FontWeight, Image, ImageFormat, ScrollHandle,
    SharedString, Stateful, Window, div, img, point, prelude::*, px, rgb,
};
use std::sync::{Arc, LazyLock};

use super::{
    Desktop,
    components::{
        ShellIcon, button, ellipsis_text, empty_state, focus_ring, heading, page_header,
        sidebar_group, sidebar_item, sidebar_section_label, status_pill, text_tooltip,
    },
    home::{self, Environment, Host, Load},
    theme::{self, t},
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
    list_focus: Option<FocusHandle>,
}

impl Screen {
    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        Self {
            list_focus: Some(cx.focus_handle().tab_stop(true)),
            ..Self::default()
        }
    }

    pub(super) fn list_focused(&self, window: &Window) -> bool {
        self.list_focus
            .as_ref()
            .is_some_and(|focus| focus.is_focused(window))
    }
    fn shows(&self, pc: &Host) -> bool {
        self.environment
            .is_none_or(|environment| environment == pc.profile.environment)
            && (!self.favorites_only || pc.favorite)
    }

    pub(super) fn select(&mut self, id: &str) {
        self.selected = Some(id.to_owned());
    }

    pub(super) fn selected_host_id(&self, home: &home::Screen) -> Option<String> {
        self.selected(home.rdp_hosts().filter(|pc| self.shows(pc)))
            .map(|pc| pc.id.clone())
    }

    pub(super) fn move_selection(&mut self, home: &home::Screen, delta: isize) -> Option<String> {
        let ids: Vec<String> = home
            .rdp_hosts()
            .filter(|pc| self.shows(pc))
            .map(|pc| pc.id.clone())
            .collect();
        self.move_selection_in_ids(&ids, delta)
    }

    fn move_selection_in_ids(&mut self, ids: &[String], delta: isize) -> Option<String> {
        if ids.is_empty() {
            self.selected = None;
            return None;
        }
        let next_idx = match self
            .selected
            .as_deref()
            .and_then(|id| ids.iter().position(|item| item == id))
        {
            Some(current) => ((current as isize + delta).rem_euclid(ids.len() as isize)) as usize,
            None if delta >= 0 => 0,
            None => ids.len() - 1,
        };
        let next = ids[next_idx].clone();
        self.selected = Some(next.clone());
        let target_page = next_idx / PAGE_SIZE;
        if self.page != target_page {
            self.page = target_page;
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        Some(next)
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
            .child(sidebar_section_label(t("Filters", "Bộ lọc")))
            .child(
                sidebar_item(
                    "library-starred",
                    sidebar_group(
                        div().child(ShellIcon::Star.sized(14., theme::prod())),
                        t("Starred", "Yêu thích"),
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
            .child(sidebar_section_label(t("Environments", "Môi trường")))
            .children(environments().map(|environment| {
                let id = environment_id(environment);
                let label = environment_label(environment);
                let count = home
                    .rdp_hosts()
                    .filter(|pc| environment.is_none_or(|value| value == pc.profile.environment))
                    .count();
                let active = self.environment == environment;
                let icon = match environment {
                    None => div().child(ShellIcon::Folder.sized(14., theme::text())),
                    Some(Environment::Production) => {
                        div().size(px(8.)).rounded(px(999.)).bg(rgb(theme::prod()))
                    }
                    Some(Environment::Staging) => div()
                        .size(px(8.))
                        .rounded(px(999.))
                        .bg(rgb(theme::accent())),
                    Some(Environment::Development) => {
                        div().size(px(8.)).rounded(px(999.)).bg(rgb(theme::muted()))
                    }
                };
                sidebar_item(
                    id,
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
        let prod_count = visible
            .iter()
            .filter(|pc| pc.profile.environment == Environment::Production)
            .count();
        let pages = count.div_ceil(PAGE_SIZE).max(1);
        let page = self.page.min(pages - 1);
        let ready = home.load_state() == Load::Ready;
        let selected = self.selected(visible.iter().copied());

        let subtitle = match home.load_state() {
            Load::Loading => t("Loading remote desktops…", "Đang tải máy tính từ xa…").to_owned(),
            Load::Failed if total > 0 => t(
                "Showing the last successful load.",
                "Đang hiển thị lần tải thành công gần nhất.",
            )
            .to_owned(),
            Load::Failed => t(
                "Remote desktops unavailable",
                "Không thể tải danh sách máy tính từ xa",
            )
            .to_owned(),
            Load::Ready if theme::is_vi() => {
                if prod_count > 0 {
                    format!("{count} máy tính · {prod_count} Production")
                } else {
                    format!("{count} máy tính")
                }
            }
            Load::Ready => {
                if prod_count > 0 {
                    format!(
                        "{count} {} · {prod_count} Production",
                        if count == 1 { "PC" } else { "PCs" }
                    )
                } else {
                    format!("{count} {}", if count == 1 { "PC" } else { "PCs" })
                }
            }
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
                    button("library-add", t("+ Add PC", "+ Thêm máy tính"), true)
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
                .child(page_header(
                    t("Remote desktops", "Máy tính từ xa"),
                    subtitle,
                    actions,
                ))
                .when(ready && home.inventory_busy(), |view| {
                    view.child(
                        div()
                            .text_color(rgb(theme::muted()))
                            .child(t("Saving inventory…", "Đang lưu danh sách…")),
                    )
                })
                .when_some(home.load_error(), |view, error| {
                    view.child(div().text_color(rgb(theme::prod())).child(error))
                })
                .when(home.load_state() == Load::Failed, |view| {
                    view.child(div().child(
                        button("library-retry", t("Reload", "Tải lại"), false).on_click(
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
                                    .child(t("Environment", "Môi trường")),
                            )
                            .children(environments().map(|environment| {
                                let id = environment_id(environment);
                                let label = environment_label(environment);
                                control(
                                    id,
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
                                t("Starred", "Yêu thích"),
                                self.favorites_only,
                                cx,
                                |screen, _, _| {
                                    screen.filter(screen.environment, !screen.favorites_only);
                                },
                            )),
                    )
                })
                .when(home.load_state() == Load::Loading, |view| {
                    view.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .p_4()
                            .rounded(px(theme::RADIUS_LG))
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .bg(rgb(theme::surface()))
                            .child(ShellIcon::Refresh.sized(16., theme::accent()))
                            .child(div().text_color(rgb(theme::muted())).child(t(
                                "Loading remote desktops…",
                                "Đang tải danh sách máy tính từ xa…",
                            ))),
                    )
                })
                .when(ready && count == 0, |view| {
                    view.child(if total == 0 {
                        empty_state(
                            ShellIcon::Pc,
                            t("No remote desktops", "Chưa có máy tính từ xa"),
                            t(
                                "Add a PC to launch RDP sessions from your workspace.",
                                "Thêm máy tính để khởi chạy phiên RDP từ không gian làm việc.",
                            ),
                            Some(
                                button("library-empty-add", t("+ Add PC", "+ Thêm máy tính"), true)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.add_pc(window, cx)),
                                    ),
                            ),
                        )
                    } else {
                        empty_state(
                            ShellIcon::Pc,
                            t("No matching PCs", "Không có máy tính phù hợp"),
                            t(
                                "No remote desktops match the current filters.",
                                "Không có máy tính từ xa nào khớp với bộ lọc hiện tại.",
                            ),
                            Some(control(
                                "clear-library-filters",
                                t("Clear filters", "Xóa bộ lọc"),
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
                                    t("Previous", "Trước"),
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
                            .child(if theme::is_vi() {
                                format!("Trang {} / {pages}", page + 1)
                            } else {
                                format!("Page {} of {pages}", page + 1)
                            })
                            .when(page + 1 < pages, |controls| {
                                controls.child(control(
                                    "library-next",
                                    t("Next", "Tiếp"),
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
                .when(count > 0, |view| {
                    let ring = focus_ring();
                    view.child(
                        div()
                            .id("library-items-container")
                            .when_some(self.list_focus.clone(), |el, focus| {
                                el.track_focus(&focus)
                                    .focus(move |style| style.shadow(ring.clone()))
                            })
                            .rounded_md()
                            .flex()
                            .flex_wrap()
                            .gap_4()
                            .children(
                                visible
                                    .into_iter()
                                    .skip(page * PAGE_SIZE)
                                    .take(PAGE_SIZE)
                                    .map(|pc| self.card(pc, ready, home.rdp_pending(), cx)),
                            ),
                    )
                });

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
                                    t("Hide details", "Ẩn chi tiết")
                                } else {
                                    t("Show details", "Hiện chi tiết")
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
        let is_prod = environment == Environment::Production;
        let selection_id = pc.id.clone();
        let launch_id = pc.id.clone();
        let favorite_id = pc.id.clone();
        let ring = focus_ring();
        let surface_bg = if selected {
            theme::selected()
        } else if is_prod {
            theme::prod_row_bg()
        } else {
            theme::surface()
        };
        let tile = div()
            .id("library-tile")
            .flex()
            .min_w_0()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(rgb(surface_bg))
            .shadow(vec![outline(
                if selected {
                    theme::accent()
                } else if is_prod {
                    theme::prod()
                } else {
                    theme::border()
                },
                if selected || is_prod { 1.5 } else { 1. },
            )])
            .focus({
                let ring = ring.clone();
                move |style| style.shadow(ring.clone())
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.library.select(&selection_id);
                if let Some(focus) = &this.library.list_focus {
                    window.focus(focus);
                }
                if event.click_count() >= 2
                    && !this.home.inventory_busy()
                    && !this.home.rdp_pending()
                {
                    if cfg!(target_os = "macos") {
                        this.launch_pc(&launch_id, cx);
                    } else {
                        this.copy_pc_endpoint(&launch_id, cx);
                    }
                } else {
                    cx.notify();
                }
            }))
            .when(self.list, |tile| tile.flex_1().items_center())
            .when(!self.list, |tile| {
                tile.flex_col().w_full().child(wallpaper(environment))
            })
            .child(if self.list {
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .min_h(px(46.))
                    .when(is_prod, |row| {
                        row.border_l(px(3.)).border_color(rgb(theme::prod()))
                    })
                    .child(monitor(16.))
                    .child({
                        let full_name = pc.profile.name.clone();
                        div()
                            .id(SharedString::from(format!("library-list-name-{}", pc.id)))
                            .flex_1()
                            .min_w_0()
                            .tooltip(move |_, cx| text_tooltip(full_name.clone(), cx))
                            .child(ellipsis_text(
                                pc.profile.name.clone(),
                                theme::text(),
                                14.,
                                FontWeight::MEDIUM,
                                false,
                            ))
                    })
                    .child({
                        let full_endpoint = endpoint(pc);
                        let tooltip_endpoint = full_endpoint.clone();
                        div()
                            .id(SharedString::from(format!(
                                "library-list-endpoint-{}",
                                pc.id
                            )))
                            .flex_1()
                            .min_w_0()
                            .tooltip(move |_, cx| text_tooltip(tooltip_endpoint.clone(), cx))
                            .child(ellipsis_text(
                                full_endpoint,
                                theme::muted(),
                                12.,
                                FontWeight::NORMAL,
                                true,
                            ))
                    })
                    .child(badge(environment))
                    .when(ready, |row| {
                        row.child(
                            connect_button(
                                "library-list-connect",
                                t("Connect", "Kết nối"),
                                &pc.id,
                                launching,
                                cx,
                            )
                            .min_h(px(26.))
                            .h(px(26.))
                            .py_0()
                            .px(px(10.))
                            .text_size(px(12.)),
                        )
                    })
            } else {
                div()
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(if is_prod {
                        theme::prod()
                    } else {
                        theme::border()
                    }))
                    .bg(rgb(surface_bg))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .pr(px(28.))
                            .child(monitor(15.))
                            .child({
                                let full_name = pc.profile.name.clone();
                                div()
                                    .id(SharedString::from(format!("library-tile-name-{}", pc.id)))
                                    .flex_1()
                                    .min_w_0()
                                    .tooltip(move |_, cx| text_tooltip(full_name.clone(), cx))
                                    .child(ellipsis_text(
                                        pc.profile.name.clone(),
                                        theme::text(),
                                        13.,
                                        FontWeight::SEMIBOLD,
                                        false,
                                    ))
                            })
                            .child(badge(environment)),
                    )
                    .child(div().flex().w_full().min_w_0().pr(px(28.)).child({
                        let full_endpoint = endpoint(pc);
                        let tooltip_endpoint = full_endpoint.clone();
                        div()
                            .id(SharedString::from(format!(
                                "library-tile-endpoint-{}",
                                pc.id
                            )))
                            .flex_1()
                            .min_w_0()
                            .tooltip(move |_, cx| text_tooltip(tooltip_endpoint.clone(), cx))
                            .child(ellipsis_text(
                                full_endpoint,
                                theme::muted(),
                                11.,
                                FontWeight::NORMAL,
                                true,
                            ))
                    }))
            });

        div()
            .id(SharedString::from(pc.id.clone()))
            .relative()
            .flex()
            .when(self.list, |card| card.w_full().items_center().gap_2())
            .when(!self.list, |card| card.flex_col().w(px(278.)).max_w_full())
            .rounded_md()
            .child(tile)
            .when(!self.list && selected && ready, |card| {
                card.child(
                    div()
                        .absolute()
                        .top(px(56.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(
                            connect_button(
                                "library-tile-connect",
                                t("Connect", "Kết nối"),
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
                    .when(!self.list, |star| star.absolute().right_2().bottom_2())
                    .child(if ready {
                        div()
                            .id(SharedString::from(format!("library-star-{}", pc.id)))
                            .tab_index(0)
                            .cursor_pointer()
                            .block_mouse_except_scroll()
                            .size(px(26.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(15.))
                            .text_color(rgb(if favorite {
                                theme::prod()
                            } else {
                                theme::muted()
                            }))
                            .hover(|style| style.bg(rgb(theme::surface_elevated())))
                            .focus(move |style| style.shadow(ring.clone()))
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
                            .child(if favorite { "★" } else { "☆" })
                            .into_any_element()
                    } else {
                        div()
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(15.))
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

fn environment_id(environment: Option<Environment>) -> &'static str {
    environment.map_or("All environments", Environment::label)
}

fn environment_label(environment: Option<Environment>) -> &'static str {
    environment.map_or(
        t("All environments", "Tất cả môi trường"),
        Environment::display_label,
    )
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
    div().w_full().h(px(140.)).overflow_hidden().child(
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
    let (icon, label, background, foreground, border) = match environment {
        Environment::Production => (
            Some(ShellIcon::AlertTriangle),
            "Prod",
            theme::warning_bg(),
            theme::prod(),
            theme::prod(),
        ),
        Environment::Development => (
            None,
            "Dev",
            theme::muted_pill_bg(),
            theme::muted(),
            theme::border(),
        ),
        Environment::Staging => (
            None,
            "Staging",
            theme::info_bg(),
            theme::accent(),
            theme::border(),
        ),
    };
    status_pill(icon, label, foreground, background, border).flex_shrink_0()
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
            t("Opening…", "Đang mở…")
        } else if cfg!(target_os = "macos") {
            label
        } else {
            t("Copy endpoint", "Sao chép địa chỉ")
        },
        true,
    )
    .on_click(cx.listener(move |this, _, window, cx| {
        cx.stop_propagation();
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
                .child(heading(t("PC details", "Chi tiết máy tính")))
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
                (t("Endpoint", "Địa chỉ"), endpoint(pc)),
                (
                    t("Environment", "Môi trường"),
                    environment.display_label().into(),
                ),
                (
                    t("Client", "Ứng dụng"),
                    if cfg!(target_os = "macos") {
                        "Windows App"
                    } else {
                        t(
                            "Enter the endpoint in your RDP client.",
                            "Nhập địa chỉ này vào ứng dụng RDP của bạn.",
                        )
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
                    .child(button("library-edit", t("Edit", "Sửa"), false).on_click(
                        cx.listener(move |this, _, window, cx| this.edit_pc(&id, window, cx)),
                    ))
                    .child(connect_button(
                        "library-connect",
                        t("Open in Windows App", "Mở trong Windows App"),
                        &pc.id,
                        home.rdp_pending(),
                        cx,
                    ))
                    .when(cfg!(target_os = "macos"), |actions| {
                        actions.child(
                            button(
                                "library-copy",
                                t("Copy endpoint", "Sao chép địa chỉ"),
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.copy_pc_endpoint(&copy_id, cx),
                            )),
                        )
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
            options: Default::default(),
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

    #[test]
    fn library_keyboard_navigation_reaches_items_beyond_100_and_syncs_page() {
        let ids: Vec<String> = (0..120).map(|i| format!("pc-{i:03}")).collect();
        let mut screen = Screen::default();
        // Wrap backward to 120th PC (index 119 -> page 2).
        assert_eq!(
            screen.move_selection_in_ids(&ids, -1).as_deref(),
            Some("pc-119")
        );
        assert_eq!(screen.page, 119 / PAGE_SIZE);
        // Step from index 47 (end of page 0) -> index 48 (start of page 1).
        screen.selected = Some("pc-047".into());
        screen.page = 0;
        assert_eq!(
            screen.move_selection_in_ids(&ids, 1).as_deref(),
            Some("pc-048")
        );
        assert_eq!(screen.page, 1);
    }
}
