use gpui::{
    BoxShadow, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, Image, ImageFormat,
    ScrollHandle, SharedString, Stateful, Subscription, Window, anchored, deferred, div, img,
    point, prelude::*, px, rgb,
};
use std::cmp::Reverse;
use std::sync::{Arc, LazyLock};

use super::{
    Desktop,
    components::{
        ShellIcon, button, ellipsis_text, empty_state, field_error, focus_ring, heading,
        page_header, sidebar_group, sidebar_item, sidebar_section_label, status_pill, text_tooltip,
    },
    home::{self, Environment, Host, Input, Load},
    theme::{self, t},
};

mod groups;
mod pc_menu;
mod rdp_files;
use groups::{Group, GroupPicker};

const PAGE_SIZE: usize = 48;
const INSPECTOR_BREAKPOINT: f32 = 1100.;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SortOrder {
    #[default]
    NameAscending,
    NameDescending,
    FavoritesFirst,
    Address,
}

impl SortOrder {
    const ALL: [Self; 4] = [
        Self::NameAscending,
        Self::NameDescending,
        Self::FavoritesFirst,
        Self::Address,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::NameAscending => t("Name (A–Z)", "Tên (A–Z)"),
            Self::NameDescending => t("Name (Z–A)", "Tên (Z–A)"),
            Self::FavoritesFirst => t("Favorites first", "Ưu tiên yêu thích"),
            Self::Address => t("Address", "Địa chỉ"),
        }
    }
}

struct SortFocus {
    group: FocusHandle,
    trigger: FocusHandle,
    options: [FocusHandle; SortOrder::ALL.len()],
}

#[derive(Default)]
pub(super) struct Screen {
    files: rdp_files::State,
    list: bool,
    details_open: bool,
    environment: Option<Environment>,
    favorites_only: bool,
    group: Group,
    group_picker: Option<GroupPicker>,
    search: Option<Entity<Input>>,
    query: String,
    sort: SortOrder,
    sort_focus: Option<SortFocus>,
    sort_menu: Option<Subscription>,
    pc_menu: Option<pc_menu::Menu>,
    selected: Option<String>,
    page: usize,
    scroll: ScrollHandle,
    list_focus: Option<FocusHandle>,
}

impl Screen {
    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        let search = cx.new(|cx| {
            Input::new("Search PCs", String::new(), 320, cx).with_placeholder_vi("Tìm máy tính")
        });
        cx.observe(&search, |desktop, search, cx| {
            desktop.library.set_query(&search.read(cx).value);
            cx.notify();
        })
        .detach();
        Self {
            search: Some(search),
            group_picker: Some(GroupPicker::new(cx)),
            sort_focus: Some(SortFocus {
                group: cx.focus_handle(),
                trigger: cx.focus_handle().tab_stop(true),
                options: std::array::from_fn(|_| cx.focus_handle()),
            }),
            list_focus: Some(cx.focus_handle().tab_stop(true)),
            ..Self::default()
        }
    }

    pub(super) fn list_focused(&self, window: &Window) -> bool {
        self.list_focus
            .as_ref()
            .is_some_and(|focus| focus.is_focused(window))
    }

    fn set_query(&mut self, text: &str) {
        let query = text.trim().to_lowercase();
        if self.query != query {
            self.query = query;
            self.set_page(0);
        }
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if let Some(search) = &self.search {
            search.update(cx, |input, cx| {
                window.focus(&input.focus);
                input.prefill(String::new());
                cx.notify();
            });
        }
        self.set_query("");
    }

    fn matches_search(&self, pc: &Host) -> bool {
        let profile = &pc.profile;
        self.query.is_empty()
            || [&profile.name, &profile.address, &profile.tags]
                .iter()
                .any(|field| field.to_lowercase().contains(&self.query))
    }

    fn matches_filters(&self, pc: &Host) -> bool {
        self.environment
            .is_none_or(|environment| environment == pc.profile.environment)
            && (!self.favorites_only || pc.favorite)
            && self.matches_search(pc)
    }

    fn shows(&self, pc: &Host) -> bool {
        self.matches_filters(pc) && self.group.matches(&pc.profile.tags)
    }

    fn set_group(&mut self, group: Group) {
        if self.group != group {
            self.group = group;
            self.set_page(0);
        }
    }

    fn ordered_pcs<'a>(&self, pcs: impl Iterator<Item = &'a Host>) -> Vec<&'a Host> {
        let mut visible: Vec<_> = pcs.filter(|pc| self.shows(pc)).collect();
        match self.sort {
            SortOrder::NameAscending => {
                visible.sort_by_cached_key(|&pc| (pc.profile.name.to_lowercase(), pc.id.as_str()));
            }
            SortOrder::NameDescending => visible.sort_by_cached_key(|&pc| {
                (Reverse(pc.profile.name.to_lowercase()), pc.id.as_str())
            }),
            SortOrder::FavoritesFirst => visible.sort_by_cached_key(|&pc| {
                (!pc.favorite, pc.profile.name.to_lowercase(), pc.id.as_str())
            }),
            SortOrder::Address => visible.sort_by_cached_key(|&pc| {
                (
                    pc.profile.address.to_lowercase(),
                    pc.profile.port,
                    pc.profile.name.to_lowercase(),
                    pc.id.as_str(),
                )
            }),
        }
        visible
    }

    fn set_sort<'a>(&mut self, sort: SortOrder, pcs: impl Iterator<Item = &'a Host>) {
        if self.sort == sort {
            return;
        }
        self.sort = sort;
        let page = self
            .ordered_pcs(pcs)
            .iter()
            .position(|pc| self.selected.as_deref() == Some(pc.id.as_str()))
            .map_or(0, |index| index / PAGE_SIZE);
        self.set_page(page);
    }

    pub(super) fn select(&mut self, id: &str) {
        self.selected = Some(id.to_owned());
    }

    pub(super) fn reveal_saved(
        &mut self,
        id: &str,
        home: &home::Screen,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        let Some(pc) = home.rdp_hosts().find(|pc| pc.id == id) else {
            return;
        };
        if !self.matches_search(pc) {
            self.clear_search(window, cx);
        }
        self.relax_filters_for(pc);
        if let Some(index) = self
            .ordered_pcs(home.rdp_hosts())
            .iter()
            .position(|pc| pc.id == id)
        {
            self.set_page(index / PAGE_SIZE);
            self.select(id);
        }
    }

    fn relax_filters_for(&mut self, pc: &Host) {
        if self
            .environment
            .is_some_and(|env| env != pc.profile.environment)
        {
            self.environment = None;
        }
        self.favorites_only &= pc.favorite;
        if !self.group.matches(&pc.profile.tags) {
            self.set_group(Group::All);
        }
    }

    pub(super) fn selected_host_id(&self, home: &home::Screen) -> Option<String> {
        self.selected.as_ref()?;
        let visible = self.ordered_pcs(home.rdp_hosts());
        self.selected(self.page_items(&visible).iter().copied())
            .map(|pc| pc.id.clone())
    }

    pub(super) fn move_selection(&mut self, home: &home::Screen, delta: isize) -> Option<String> {
        let ids: Vec<String> = self
            .ordered_pcs(home.rdp_hosts())
            .into_iter()
            .map(|pc| pc.id.clone())
            .collect();
        self.move_selection_in_ids(&ids, delta)
    }

    fn move_selection_in_ids(&mut self, ids: &[String], delta: isize) -> Option<String> {
        if ids.is_empty() {
            self.selected = None;
            return None;
        }
        let start = self.page_start(ids.len());
        let end = (start + PAGE_SIZE).min(ids.len());
        let next_idx = match self
            .selected
            .as_deref()
            .and_then(|id| ids.iter().position(|item| item == id))
            .filter(|index| (start..end).contains(index))
        {
            Some(current) => ((current as isize + delta).rem_euclid(ids.len() as isize)) as usize,
            None if delta >= 0 => start,
            None if start == 0 => ids.len() - 1,
            None => end - 1,
        };
        let next = ids[next_idx].clone();
        self.selected = Some(next.clone());
        let target_page = next_idx / PAGE_SIZE;
        if self.page != target_page {
            self.set_page(target_page);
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
        self.set_page(0);
    }

    fn page_start(&self, count: usize) -> usize {
        self.page.min(count.saturating_sub(1) / PAGE_SIZE) * PAGE_SIZE
    }

    fn page_items<'a, T>(&self, items: &'a [T]) -> &'a [T] {
        let start = self.page_start(items.len());
        &items[start..(start + PAGE_SIZE).min(items.len())]
    }

    fn set_page(&mut self, page: usize) {
        self.page = page;
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn close_sort_menu(&mut self, window: &mut Window) {
        self.sort_menu = None;
        if let Some(focus) = &self.sort_focus {
            window.focus(&focus.trigger);
        }
    }

    fn open_sort_menu(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        let Some(focus) = &self.sort_focus else {
            return;
        };
        let index = SortOrder::ALL
            .iter()
            .position(|&sort| sort == self.sort)
            .unwrap_or(0);
        self.sort_menu = Some(cx.on_focus_out(&focus.group, window, |this, _, _, cx| {
            this.library.sort_menu = None;
            cx.notify();
        }));
        window.focus(&focus.options[index]);
    }

    fn sort_control(&self, focus: &SortFocus, cx: &mut Context<Desktop>) -> Stateful<Div> {
        let open = self.sort_menu.is_some();
        let title = format!("{}: {}", t("Sort by", "Sắp xếp theo"), self.sort.label());
        let icon_color = if open {
            theme::button_selected_fg()
        } else {
            theme::muted()
        };
        let ring = focus_ring();
        div()
            .id("library-sort")
            .track_focus(&focus.group)
            .relative()
            .flex()
            .child(
                button("library-sort-trigger", "", open)
                    .tooltip(move |_, cx| text_tooltip(title.clone(), cx))
                    .max_w(px(122.))
                    .px_2()
                    .child(div().min_w_0().truncate().child(self.sort.label()))
                    .track_focus(&focus.trigger)
                    .h_8()
                    .py_0()
                    .gap_2()
                    .child(ShellIcon::Down.sized(12., icon_color))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.library.open_sort_menu(window, cx);
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if !event.keystroke.modifiers.modified() && event.keystroke.key == "down" {
                            this.library.open_sort_menu(window, cx);
                            cx.stop_propagation();
                            window.prevent_default();
                            cx.notify();
                        }
                    })),
            )
            .when(open, |control| {
                let menu = div()
                    .id("library-sort-menu")
                    .block_mouse_except_scroll()
                    .w(px(192.))
                    .p_1()
                    .rounded(px(theme::RADIUS_MD))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::surface_elevated()))
                    .shadow_md()
                    .flex()
                    .flex_col()
                    .on_action(cx.listener(|this, _: &super::NextControl, window, cx| {
                        this.library.close_sort_menu(window);
                        window.focus_next();
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .on_action(cx.listener(|this, _: &super::PreviousControl, window, cx| {
                        this.library.close_sort_menu(window);
                        window.focus_prev();
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .children(SortOrder::ALL.into_iter().enumerate().map(|(index, sort)| {
                        let ring = ring.clone();
                        div()
                            .id(("library-sort-option", index))
                            .track_focus(&focus.options[index])
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .min_h_8()
                            .rounded_sm()
                            .hover(|style| style.bg(rgb(theme::selected())))
                            .focus(move |style| style.shadow(ring.clone()))
                            .child(div().w(px(14.)).when(sort == self.sort, |slot| {
                                slot.child(ShellIcon::CheckCircle.sized(14., theme::accent()))
                            }))
                            .child(sort.label())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.library.set_sort(sort, this.home.rdp_hosts());
                                this.library.close_sort_menu(window);
                                cx.stop_propagation();
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(
                                move |this, event: &gpui::KeyDownEvent, window, cx| {
                                    if event.keystroke.modifiers.modified() {
                                        return;
                                    }
                                    let count = SortOrder::ALL.len();
                                    let next = match event.keystroke.key.as_str() {
                                        "up" => Some((index + count - 1) % count),
                                        "down" => Some((index + 1) % count),
                                        "home" => Some(0),
                                        "end" => Some(count - 1),
                                        "escape" => {
                                            this.library.close_sort_menu(window);
                                            None
                                        }
                                        _ => return,
                                    };
                                    if let Some(next) = next
                                        && let Some(focus) = &this.library.sort_focus
                                    {
                                        window.focus(&focus.options[next]);
                                    }
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    cx.notify();
                                },
                            ))
                    }));
                control.child(
                    div().absolute().top_full().right_0().child(
                        deferred(
                            anchored()
                                .anchor(gpui::Corner::TopRight)
                                .offset(point(px(0.), px(4.)))
                                .snap_to_window_with_margin(px(8.))
                                .child(menu),
                        )
                        .with_priority(1),
                    ),
                )
            })
    }

    pub(super) fn sidebar(&self, home: &home::Screen, cx: &mut Context<Desktop>) -> Stateful<Div> {
        let matches: Vec<_> = home
            .rdp_hosts()
            .filter(|pc| self.matches_search(pc) && self.group.matches(&pc.profile.tags))
            .collect();
        let favorite_count = matches
            .iter()
            .filter(|pc| {
                pc.favorite
                    && self
                        .environment
                        .is_none_or(|env| env == pc.profile.environment)
            })
            .count();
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
                        div().child(ShellIcon::Star.sized(
                            14.,
                            if self.favorites_only {
                                theme::accent()
                            } else {
                                theme::muted()
                            },
                        )),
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
                let count = matches
                    .iter()
                    .filter(|pc| !self.favorites_only || pc.favorite)
                    .filter(|pc| environment.is_none_or(|value| value == pc.profile.environment))
                    .count();
                let active = self.environment == environment;
                let icon = environment.map_or_else(
                    || {
                        div().child(ShellIcon::Layers.sized(
                            14.,
                            if active {
                                theme::accent()
                            } else {
                                theme::muted()
                            },
                        ))
                    },
                    environment_dot,
                );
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
        let visible = self.ordered_pcs(home.rdp_hosts());
        let count = visible.len();
        let prod_count = visible
            .iter()
            .filter(|pc| pc.profile.environment == Environment::Production)
            .count();
        let pages = count.div_ceil(PAGE_SIZE).max(1);
        let page = self.page_start(count) / PAGE_SIZE;
        let ready = home.load_state() == Load::Ready;
        let items = self.page_items(&visible);
        let selected = self.selected(items.iter().copied());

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
                    format!("{count} máy tính · {prod_count} Vận hành")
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
                button("library-grid", "", false)
                    .when(!self.list, |item| item.bg(rgb(theme::selected())))
                    .tooltip(|_, cx| text_tooltip(t("Grid", "Lưới"), cx))
                    .min_h(px(26.))
                    .h(px(26.))
                    .px_2()
                    .py_0()
                    .border_0()
                    .child(ShellIcon::Grid.sized(
                        14.,
                        if !self.list {
                            theme::accent()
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
                button("library-list", "", false)
                    .when(self.list, |item| item.bg(rgb(theme::selected())))
                    .tooltip(|_, cx| text_tooltip(t("List", "Danh sách"), cx))
                    .min_h(px(26.))
                    .h(px(26.))
                    .px_2()
                    .py_0()
                    .border_0()
                    .child(ShellIcon::List.sized(
                        14.,
                        if self.list {
                            theme::accent()
                        } else {
                            theme::muted()
                        },
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.library.list = true;
                        cx.notify();
                    })),
            );

        let filters = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .when_some(
                self.group_picker
                    .as_ref()
                    .filter(|picker| total > 0 || picker.is_open()),
                |actions, picker| actions.child(self.group_control(picker, home.rdp_hosts(), cx)),
            )
            .when_some(self.sort_focus.as_ref(), |actions, focus| {
                actions.child(self.sort_control(focus, cx))
            })
            .child(view_toggle);

        let library = div()
            .flex()
            .flex_col()
            .min_w_0()
            .p_5()
            .gap_4()
            .child(page_header(
                t("Remote desktops", "Máy tính từ xa"),
                subtitle,
                div(),
            ))
            .when_some(self.search.as_ref(), |view, search| {
                let has_text = !search.read(cx).value.is_empty();
                view.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .whitespace_nowrap()
                        .child(filters)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .relative()
                                .child(search.clone())
                                .id("pc-search-field")
                                .tooltip(|_, cx| {
                                    text_tooltip(
                                        t(
                                            "Search PCs by name, address or tag",
                                            "Tìm theo tên, địa chỉ hoặc thẻ",
                                        ),
                                        cx,
                                    )
                                })
                                .on_key_down(cx.listener(
                                    |this, event: &gpui::KeyDownEvent, window, cx| {
                                        let screen = &mut this.library;
                                        if event.keystroke.modifiers.modified()
                                            || screen.search.as_ref().is_some_and(|input| {
                                                input.read(cx).has_marked_text()
                                            })
                                        {
                                            return;
                                        }
                                        match event.keystroke.key.as_str() {
                                            "escape" => screen.clear_search(window, cx),
                                            "down" | "enter" => {
                                                if screen.selected_host_id(&this.home).is_none() {
                                                    screen.move_selection(&this.home, 1);
                                                }
                                                if screen.selected.is_some()
                                                    && let Some(focus) = &screen.list_focus
                                                {
                                                    window.focus(focus);
                                                }
                                            }
                                            _ => return,
                                        }
                                        cx.stop_propagation();
                                        window.prevent_default();
                                        cx.notify();
                                    },
                                )),
                        )
                        .when(has_text, |row| {
                            row.child(control(
                                "library-clear-search",
                                "×",
                                false,
                                cx,
                                Screen::clear_search,
                            ))
                        })
                        .when(ready && !home.inventory_busy() && !self.files.busy, |row| {
                            row.child(
                                div()
                                    .relative()
                                    .child(
                                        button("library-files", "•••", false)
                                            .px_2()
                                            .py_0()
                                            .tooltip(|_, cx| {
                                                text_tooltip(
                                                    t(
                                                        "Import or export .rdp",
                                                        "Nhập hoặc xuất .rdp",
                                                    ),
                                                    cx,
                                                )
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.library.files.open = !this.library.files.open;
                                                cx.notify();
                                            })),
                                    )
                                    .when(self.files.open, |el| {
                                        el.child(
                                            div().absolute().top_full().right_0().child(
                                                deferred(
                                                    anchored()
                                                        .anchor(gpui::Corner::TopRight)
                                                        .offset(point(px(0.), px(4.)))
                                                        .snap_to_window_with_margin(px(8.))
                                                        .child(
                                                            div()
                                                                .id("pc-file-menu")
                                                                .occlude()
                                                                .p_1()
                                                                .rounded_md()
                                                                .border_1()
                                                                .border_color(rgb(theme::border()))
                                                                .bg(rgb(theme::surface()))
                                                                .shadow_md()
                                                                .w(px(162.))
                                                                .child(rdp_files::controls(
                                                                    &self.files,
                                                                    selected,
                                                                    cx,
                                                                )),
                                                        ),
                                                )
                                                .with_priority(1),
                                            ),
                                        )
                                    }),
                            )
                        })
                        .when(ready, |row| {
                            row.child(
                                button("library-add", t("+ Add PC", "+ Thêm PC"), true)
                                    .py_0()
                                    .px_2()
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.add_pc(window, cx)),
                                    ),
                            )
                        }),
                )
            })
            .when(self.files.busy, |view| {
                view.child(
                    div()
                        .text_sm()
                        .text_color(rgb(theme::muted()))
                        .child(t("Processing .rdp…", "Đang xử lý tệp .rdp…")),
                )
            })
            .when_some(self.files.notice, |view, notice| {
                view.child(
                    div()
                        .text_sm()
                        .text_color(rgb(theme::muted()))
                        .child(notice),
                )
            })
            .when(ready && home.inventory_busy(), |view| {
                view.child(
                    div()
                        .text_color(rgb(theme::muted()))
                        .child(t("Saving inventory…", "Đang lưu danh sách…")),
                )
            })
            .when_some(home.load_error(), |view, error| {
                view.child(field_error(error))
            })
            .when(home.load_state() == Load::Failed, |view| {
                view.child(
                    div().child(
                        button("library-retry", t("Reload", "Tải lại"), false).on_click(
                            cx.listener(|this, _, window, cx| this.reload_pcs(window, cx)),
                        ),
                    ),
                )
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
                            .gap_2()
                            .when_some(environment, |button, environment| {
                                button.child(environment_dot(environment))
                            })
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
                        if !self.query.is_empty() {
                            t(
                                "Try another name, address or tag, or clear the filters.",
                                "Thử tên, địa chỉ hoặc thẻ khác, hoặc xóa bộ lọc.",
                            )
                        } else {
                            t(
                                "No remote desktops match the current filters.",
                                "Không có máy tính từ xa nào khớp với bộ lọc hiện tại.",
                            )
                        },
                        Some(control(
                            "clear-library-filters",
                            t("Clear filters", "Xóa bộ lọc"),
                            false,
                            cx,
                            |screen, window, cx| {
                                screen.clear_search(window, cx);
                                screen.filter(None, false);
                                screen.set_group(Group::All);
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
                                    screen.set_page(page - 1);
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
                                    screen.set_page(page + 1);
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
                        .children(items.iter().copied().map(|pc| self.card(pc, ready, cx))),
                )
            });

        div()
            .relative()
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
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if this.library.files.open && event.keystroke.key == "escape" {
                            this.library.files.open = false;
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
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
            .when(
                self.files.open
                    || self.sort_menu.is_some()
                    || self.group_picker.as_ref().is_some_and(GroupPicker::is_open),
                |view| {
                    view.child(
                        div()
                            .id("library-menu-backdrop")
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .left_0()
                            .block_mouse_except_scroll()
                            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                                if this.library.files.open {
                                    this.library.files.open = false;
                                } else if this.library.sort_menu.is_some() {
                                    this.library.close_sort_menu(window);
                                } else {
                                    this.library.close_group_picker(window);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    )
                },
            )
            .when_some(self.pc_menu.as_ref(), |view, menu| {
                view.on_scroll_wheel(cx.listener(|this, _, window, cx| {
                    this.dismiss_pc_menu(window, cx);
                }))
                .children(menu.view(items, home, self.files.busy, cx))
            })
    }

    fn card(&self, pc: &Host, ready: bool, cx: &mut Context<Desktop>) -> Stateful<Div> {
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
                if ready && event.click_count() == 2 && !this.home.inventory_busy() {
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
                            .flex_1()
                            .min_w_0()
                            .py_1()
                            .child(
                                div()
                                    .id("library-list-name")
                                    .tooltip(move |_, cx| text_tooltip(full_name.clone(), cx))
                                    .child(ellipsis_text(
                                        pc.profile.name.clone(),
                                        theme::text(),
                                        14.,
                                        FontWeight::MEDIUM,
                                        false,
                                    )),
                            )
                            .children(groups::summary("library-list-group", &pc.profile.tags))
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
                    .children(
                        groups::summary("library-tile-group", &pc.profile.tags)
                            .map(|row| row.pr(px(28.))),
                    )
            });

        div()
            .id(SharedString::from(pc.id.clone()))
            .group("pc-card")
            .relative()
            .flex()
            .when(cfg!(target_os = "macos"), |card| {
                pc_menu::trigger(card, &pc.id, cx)
            })
            .when(self.list, |card| card.w_full().items_center().gap_2())
            .when(!self.list, |card| card.flex_col().w(px(278.)).max_w_full())
            .rounded_md()
            .child(tile)
            .when(!self.list && ready, |card| {
                card.child(
                    div()
                        .absolute()
                        .top(px(56.))
                        .opacity(0.)
                        .group_hover("pc-card", |style| style.opacity(1.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(
                            connect_button(
                                "library-tile-connect",
                                t("Connect", "Kết nối"),
                                &pc.id,
                                cx,
                            )
                            .tab_stop(false),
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
                            .when(cfg!(target_os = "macos"), |star| {
                                pc_menu::trigger(star, &pc.id, cx)
                            })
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
    match environment {
        None => t("All environments", "Tất cả môi trường"),
        Some(Environment::Development) => t("Development", "Phát triển"),
        Some(Environment::Staging) => t("Staging", "Tiền sản xuất"),
        Some(Environment::Production) => t("Production", "Vận hành"),
    }
}

fn environment_dot(environment: Environment) -> Div {
    let color = match environment {
        Environment::Development => theme::status_success(),
        Environment::Staging => theme::cyan_accent(),
        Environment::Production => theme::prod(),
    };
    div().size(px(8.)).rounded(px(999.)).bg(rgb(color))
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
            t("Prod", "Vận hành"),
            theme::warning_bg(),
            theme::prod(),
            theme::prod(),
        ),
        Environment::Development => (
            None,
            t("Dev", "Phát triển"),
            theme::success_bg(),
            theme::status_success(),
            theme::border(),
        ),
        Environment::Staging => (
            None,
            t("Staging", "Tiền SX"),
            theme::info_bg(),
            theme::cyan_accent(),
            theme::border(),
        ),
    };
    status_pill(icon, label, foreground, background, border).flex_shrink_0()
}

fn endpoint(pc: &Host) -> String {
    super::rdp_launch::endpoint(&pc.profile.address, pc.profile.port)
        .unwrap_or_else(|_| pc.profile.address.clone())
}

#[cfg(target_os = "macos")]
impl Desktop {
    fn open_pc_settings(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.tab != super::Tab::Library
            || self.home.has_overlay()
            || self.home.load_state() != Load::Ready
            || self.home.inventory_busy()
            || self.library.files.busy
        {
            return;
        }
        let Some(host) = self.home.rdp_hosts().find(|host| host.id == id) else {
            return;
        };
        if let Err(error) =
            crate::rdp_window::open_settings(host.profile.address.clone(), host.profile.port, cx)
        {
            self.show_toast(error, cx);
        }
    }
}

fn connect_button(
    id: &'static str,
    label: &'static str,
    host_id: &str,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let host_id = host_id.to_owned();
    button(
        id,
        if cfg!(target_os = "macos") {
            label
        } else {
            t("Copy endpoint", "Sao chép địa chỉ")
        },
        id == "library-connect",
    )
    .on_click(cx.listener(move |this, _, window, cx| {
        cx.stop_propagation();
        if this.home.inventory_busy() || this.home.load_state() != Load::Ready {
            return;
        }
        this.library.select(&host_id);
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
    let copied = home.rdp_status(pc) == Some(t("RDP endpoint copied.", "Đã sao chép địa chỉ RDP."));
    let environment = pc.profile.environment;
    let (folders, tags) = groups::labels(&pc.profile.tags);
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
                    environment_label(Some(environment)).into(),
                ),
                (
                    t("Client", "Ứng dụng"),
                    if cfg!(target_os = "macos") {
                        "Remote Workspace · RDP"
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
            .chain(
                [(t("Folders", "Thư mục"), folders), (t("Tags", "Thẻ"), tags)]
                    .into_iter()
                    .filter(|(_, value)| !value.is_empty()),
            )
            .enumerate()
            .map(|(index, (label, value))| {
                let copy_id = pc.id.clone();
                div()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .pt_2()
                    .child(div().text_sm().text_color(rgb(theme::muted())).child(label))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().min_w_0().text_sm().truncate().child(value))
                            .when(
                                index == 0
                                    && cfg!(target_os = "macos")
                                    && home.load_state() == Load::Ready,
                                |line| {
                                    line.child(
                                        button("library-copy", "", false)
                                            .border_0()
                                            .p_0()
                                            .min_h(px(24.))
                                            .size(px(24.))
                                            .child(if copied {
                                                ShellIcon::CheckCircle
                                                    .sized(15., theme::status_success())
                                            } else {
                                                ShellIcon::Copy.sized(15., theme::muted())
                                            })
                                            .tooltip(move |_, cx| {
                                                text_tooltip(
                                                    if copied {
                                                        t("Copied", "Đã sao chép")
                                                    } else {
                                                        t("Copy endpoint", "Sao chép địa chỉ")
                                                    },
                                                    cx,
                                                )
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_pc_endpoint(&copy_id, cx)
                                            })),
                                    )
                                },
                            ),
                    )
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
                    .when(cfg!(target_os = "macos"), |row| {
                        #[cfg(target_os = "macos")]
                        {
                            let settings_id = pc.id.clone();
                            row.child(
                                button("library-pc-settings", t("Settings", "Cài đặt"), false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_pc_settings(&settings_id, cx)
                                    })),
                            )
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            row
                        }
                    })
                    .child(connect_button(
                        "library-connect",
                        t("Connect", "Kết nối"),
                        &pc.id,
                        cx,
                    )),
            )
        })
        .when_some(home.rdp_status(pc).filter(|_| !copied), |panel, message| {
            panel.child(
                div()
                    .text_sm()
                    .text_color(rgb(theme::muted()))
                    .child(message),
            )
        })
}

pub(crate) fn host_tag_accent(tags: &[String]) -> Option<u32> {
    for tag in tags {
        let lower = tag.trim().to_ascii_lowercase();
        if let Some(color) = lower.strip_prefix("color:") {
            return match color {
                "blue" => Some(0x3b82f6),
                "green" => Some(0x22c55e),
                "purple" => Some(0xa855f7),
                "amber" => Some(0xf59e0b),
                "rose" => Some(0xf43f5e),
                _ => None,
            };
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn saved_pc(id: &str, name: &str, address: &str, port: u16, favorite: bool) -> Host {
        Host {
            id: id.into(),
            revision: 1,
            favorite,
            options: Default::default(),
            profile: home::Profile {
                name: name.into(),
                address: address.into(),
                port,
                protocol: home::Protocol::Rdp,
                environment: Environment::Development,
                tags: String::new(),
            },
        }
    }

    #[test]
    fn sort_modes_use_case_insensitive_fields_and_deterministic_ties() {
        let pcs = [
            saved_pc("z", "alpha", "Desk-B", 3390, false),
            saved_pc("b", "Beta", "desk-b", 3389, true),
            saved_pc("a", "ALPHA", "desk-b", 3390, true),
            saved_pc("m", "middle", "DESK-C", 3389, false),
        ];
        for (sort, expected) in [
            (SortOrder::NameAscending, ["a", "z", "b", "m"]),
            (SortOrder::NameDescending, ["m", "b", "a", "z"]),
            (SortOrder::FavoritesFirst, ["a", "b", "z", "m"]),
            (SortOrder::Address, ["b", "a", "z", "m"]),
        ] {
            let screen = Screen {
                sort,
                ..Screen::default()
            };
            let ids: Vec<_> = screen
                .ordered_pcs(pcs.iter())
                .iter()
                .map(|pc| pc.id.as_str())
                .collect();
            assert_eq!(ids, expected);
        }
    }

    #[test]
    fn sort_applies_before_paging_and_keyboard_navigation_keeps_the_selected_pc() {
        let mut pcs: Vec<_> = (0..PAGE_SIZE + 2)
            .map(|i| {
                let name = format!("PC {i:02}");
                saved_pc(&name, &name, "work.example.test", 3389, true)
            })
            .collect();
        pcs.push(saved_pc("excluded", "ZZ", "other.example.test", 3389, true));
        let mut screen = Screen::default();
        screen.set_query("work");
        screen.select("PC 00");
        screen.set_sort(SortOrder::NameDescending, pcs.iter());
        assert_eq!(screen.page, 1);

        let ordered = screen.ordered_pcs(pcs.iter());
        let items = screen.page_items(&ordered);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "PC 01");
        assert_eq!(screen.selected(items.iter().copied()).unwrap().id, "PC 00");

        let ids: Vec<_> = ordered.iter().map(|pc| pc.id.clone()).collect();
        assert_eq!(
            screen.move_selection_in_ids(&ids, -1).as_deref(),
            Some("PC 01")
        );
        assert_eq!(
            screen.move_selection_in_ids(&ids, -1).as_deref(),
            Some("PC 02")
        );
        assert_eq!(screen.page, 0);
        assert_eq!(screen.page_items(&ordered).last().unwrap().id, "PC 02");
    }

    #[test]
    fn switching_groups_keeps_filters_sort_and_cross_page_keyboard_order() {
        let mut pcs: Vec<_> = (0..PAGE_SIZE + 2)
            .map(|i| {
                let name = format!("Desk {i:02}");
                let mut pc = saved_pc(&name, &name, "work.example.test", 3389, true);
                pc.profile.tags = "folder:Support, QA".into();
                pc.profile.environment = Environment::Staging;
                pc
            })
            .collect();
        for (id, name, environment, favorite, tags) in [
            ("no-group", "Desk other", Environment::Staging, true, "QA"),
            (
                "no-search",
                "Other",
                Environment::Staging,
                true,
                "folder:Support",
            ),
            (
                "no-env",
                "Desk dev",
                Environment::Development,
                true,
                "folder:Support",
            ),
            (
                "no-favorite",
                "Desk personal",
                Environment::Staging,
                false,
                "folder:Support",
            ),
        ] {
            let mut pc = saved_pc(id, name, "work.example.test", 3389, favorite);
            pc.profile.environment = environment;
            pc.profile.tags = tags.into();
            pcs.push(pc);
        }

        let mut screen = Screen::default();
        screen.set_sort(SortOrder::NameDescending, pcs.iter());
        screen.set_query("desk");
        screen.filter(Some(Environment::Staging), true);
        screen.select("Desk 02");
        screen.set_page(1);
        screen.set_group(Group::Folder("support".into()));
        assert_eq!(screen.page, 0);

        let ordered = screen.ordered_pcs(pcs.iter());
        assert_eq!(ordered.len(), PAGE_SIZE + 2);
        assert_eq!(screen.page_items(&ordered).last().unwrap().id, "Desk 02");
        let ids: Vec<_> = ordered.iter().map(|pc| pc.id.clone()).collect();
        assert_eq!(
            screen.move_selection_in_ids(&ids, 1).as_deref(),
            Some("Desk 01")
        );
        assert_eq!(screen.page, 1);
        assert_eq!(
            screen
                .selected(screen.page_items(&ordered).iter().copied())
                .unwrap()
                .id,
            "Desk 01"
        );
        screen.set_group(Group::Tag("qa".into()));
        assert_eq!(screen.page, 0);
        assert_eq!(screen.ordered_pcs(pcs.iter()).len(), PAGE_SIZE + 3);
        assert_eq!(screen.query, "desk");
        assert_eq!(screen.environment, Some(Environment::Staging));
        assert!(screen.favorites_only);
    }

    #[test]
    fn saving_a_pc_after_changing_its_folder_can_reveal_it_without_resetting_other_filters() {
        let mut pc = saved_pc("edited", "Desk", "work.example.test", 3389, true);
        pc.profile.tags = "folder:Support".into();
        let mut screen = Screen::default();
        screen.filter(Some(Environment::Development), true);
        screen.set_query("desk");
        screen.set_group(Group::Folder("support".into()));
        screen.relax_filters_for(&pc);
        assert_eq!(screen.group, Group::Folder("support".into()));

        pc.profile.tags = "folder:Operations".into();
        assert!(!screen.shows(&pc));
        screen.relax_filters_for(&pc);
        assert_eq!(screen.group, Group::All);
        assert_eq!(screen.environment, Some(Environment::Development));
        assert!(screen.favorites_only);
        assert_eq!(screen.query, "desk");
        assert!(screen.shows(&pc));
    }

    #[test]
    fn live_search_combines_with_filters_and_only_matches_public_pc_fields() {
        let pc = Host {
            id: "internal-id".into(),
            revision: 1,
            favorite: true,
            options: Default::default(),
            profile: home::Profile {
                name: "Máy Kế Toán".into(),
                address: "Desk-12.example.test".into(),
                port: 3389,
                protocol: home::Protocol::Rdp,
                environment: Environment::Production,
                tags: "Finance, Hà Nội".into(),
            },
        };
        let mut screen = Screen::default();
        screen.filter(Some(Environment::Production), true);
        for query in ["  KẾ TOÁN ", "12.EXAMPLE", "hà nội", "fin", "  "] {
            screen.set_query(query);
            assert!(screen.shows(&pc));
        }
        for query in ["internal-id", "3389", "missing"] {
            screen.set_query(query);
            assert!(!screen.shows(&pc));
        }
        screen.filter(Some(Environment::Staging), true);
        assert_eq!(screen.query, "missing");
        screen.set_query("");
        assert!(!screen.shows(&pc));
        assert!(screen.favorites_only);
    }

    #[test]
    fn search_and_navigation_keep_selection_on_the_displayed_page() {
        let ids: Vec<_> = (0..PAGE_SIZE + 2).map(|i| i.to_string()).collect();
        let mut screen = Screen::default();
        screen.select(&ids[0]);
        screen.set_page(1);
        assert_eq!(screen.page_items(&ids), &ids[PAGE_SIZE..]);
        assert_eq!(
            screen.move_selection_in_ids(&ids, 1).as_ref(),
            Some(&ids[PAGE_SIZE])
        );
        screen.set_query("desk");
        assert_eq!(screen.page, 0);
        assert!(
            !screen
                .page_items(&ids)
                .contains(screen.selected.as_ref().unwrap())
        );
        screen.set_page(1);
        screen.set_query(" DESK ");
        assert_eq!(screen.page, 1);
        screen.set_query("");
        assert_eq!(screen.page, 0);
        assert!(screen.move_selection_in_ids(&[], 1).is_none());
        assert!(screen.selected.is_none());
    }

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
