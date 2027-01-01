use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::{
    Context, Div, FocusHandle, FontWeight, ScrollStrategy, Stateful, Subscription,
    UniformListScrollHandle, Window, anchored, deferred, div, point, prelude::*, px, rgb,
    uniform_list,
};

use super::{
    Desktop, Host, Screen, ShellIcon, button, ellipsis_text, focus_ring, t, text_tooltip, theme,
};

const ROW_HEIGHT: f32 = 32.;

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    #[default]
    All,
    Folder(String),
    Tag(String),
    Ungrouped,
}

impl Group {
    pub(super) fn matches(&self, tags: &str) -> bool {
        match self {
            Self::All => true,
            Self::Ungrouped => memberships(tags).next().is_none(),
            _ => memberships(tags).any(|(folder, name)| self.matches_membership(folder, name)),
        }
    }

    fn matches_membership(&self, folder: bool, name: &str) -> bool {
        match (self, folder) {
            (Self::Folder(key), true) | (Self::Tag(key), false) => name.to_lowercase() == *key,
            _ => false,
        }
    }

    fn icon(&self, color: u32) -> Div {
        let icon = match self {
            Self::All => ShellIcon::Layers,
            Self::Folder(_) => ShellIcon::Folder,
            Self::Tag(_) => {
                return div()
                    .w(px(14.))
                    .flex_shrink_0()
                    .text_color(rgb(color))
                    .child("#");
            }
            Self::Ungrouped => ShellIcon::Pc,
        };
        div().flex_shrink_0().child(icon.sized(14., color))
    }

    fn label<'a>(&self, name: &'a str) -> &'a str {
        match self {
            Self::All => t("All PCs", "Tất cả máy tính"),
            Self::Ungrouped => t("Ungrouped", "Chưa phân nhóm"),
            _ => name,
        }
    }
}

// Folders use the existing comma-separated Tags field and round-trip with saved profiles.
fn memberships(tags: &str) -> impl Iterator<Item = (bool, &str)> {
    tags.split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(|tag| {
            if let Some((prefix, name)) = tag.split_once(':')
                && prefix.eq_ignore_ascii_case("folder")
                && !name.trim().is_empty()
            {
                return (true, name.trim());
            }
            (false, tag)
        })
}

fn membership_key(folder: bool, name: &str) -> Group {
    if folder {
        Group::Folder(name.to_lowercase())
    } else {
        Group::Tag(name.to_lowercase())
    }
}

#[derive(Clone)]
struct OptionRow {
    group: Group,
    name: String,
    count: usize,
}

fn options<'a>(pcs: impl Iterator<Item = (&'a Host, bool)>) -> Vec<OptionRow> {
    let mut groups = BTreeMap::<Group, (String, usize)>::new();
    let mut total = 0;
    for (pc, matches_filters) in pcs {
        let mut seen = BTreeSet::new();
        for (folder, name) in memberships(&pc.profile.tags) {
            let group = membership_key(folder, name);
            let first = seen.insert(group.clone());
            let (label, count) = groups.entry(group).or_insert_with(|| (name.to_owned(), 0));
            if name < label.as_str() {
                *label = name.to_owned();
            }
            *count += usize::from(first && matches_filters);
        }
        if seen.is_empty() {
            groups.entry(Group::Ungrouped).or_default().1 += usize::from(matches_filters);
        }
        total += usize::from(matches_filters);
    }
    groups.insert(Group::All, (String::new(), total));
    groups
        .into_iter()
        .map(|(group, (name, count))| OptionRow { group, name, count })
        .collect()
}

pub(super) fn labels(tags: &str) -> (String, String) {
    let mut seen = BTreeSet::new();
    let (folders, tags): (Vec<_>, Vec<_>) = memberships(tags)
        .filter(|&(folder, name)| seen.insert(membership_key(folder, name)))
        .partition(|&(folder, _)| folder);
    let names = |entries: Vec<(bool, &str)>| {
        entries
            .into_iter()
            .map(|(_, name)| name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    (names(folders), names(tags))
}

pub(super) fn summary(id: &'static str, tags: &str) -> Option<Stateful<Div>> {
    let (folders, tags) = labels(tags);
    if folders.is_empty() && tags.is_empty() {
        return None;
    }
    let has_folder = !folders.is_empty();
    let text = match (has_folder, tags.is_empty()) {
        (true, true) => folders,
        (true, false) => format!("{folders} · #{tags}"),
        (false, _) => tags,
    };
    let tooltip = text.clone();
    let color = if has_folder {
        theme::cyan_accent()
    } else {
        theme::muted()
    };
    Some(
        div()
            .id(id)
            .flex()
            .items_center()
            .min_w_0()
            .gap_1()
            .text_size(px(11.))
            .tooltip(move |_, cx| text_tooltip(tooltip.clone(), cx))
            .child(if has_folder {
                div()
                    .flex_shrink_0()
                    .child(ShellIcon::Folder.sized(12., color))
            } else {
                div().flex_shrink_0().text_color(rgb(color)).child("#")
            })
            .child(div().min_w_0().child(ellipsis_text(
                text,
                color,
                11.,
                FontWeight::NORMAL,
                false,
            ))),
    )
}

pub(super) struct GroupPicker {
    focus: FocusHandle,
    trigger: FocusHandle,
    list: FocusHandle,
    scroll: UniformListScrollHandle,
    scroll_to_cursor: Cell<bool>,
    subscription: Option<Subscription>,
    cursor: Group,
}

impl GroupPicker {
    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        Self {
            focus: cx.focus_handle(),
            trigger: cx.focus_handle().tab_stop(true),
            list: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            scroll_to_cursor: Cell::new(false),
            subscription: None,
            cursor: Group::All,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.subscription.is_some()
    }

    fn open(&mut self, group: &Group, window: &mut Window, cx: &mut Context<Desktop>) {
        if !self.is_open() {
            self.cursor = group.clone();
            self.scroll_to_cursor.set(true);
            self.subscription = Some(cx.on_focus_out(&self.focus, window, |this, _, _, cx| {
                if let Some(picker) = &mut this.library.group_picker {
                    picker.subscription = None;
                }
                cx.notify();
            }));
        }
        window.focus(&self.list);
    }

    pub(super) fn close(&mut self, window: &mut Window) {
        self.subscription = None;
        window.focus(&self.trigger);
    }
}

fn step(key: &str, active: usize, count: usize) -> Option<usize> {
    match key {
        "up" => Some(if active == 0 { count - 1 } else { active - 1 }),
        "down" => Some((active + 1) % count),
        "home" => Some(0),
        "end" => Some(count - 1),
        _ => None,
    }
}

impl Screen {
    fn open_group_picker(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if let Some(picker) = &mut self.group_picker {
            picker.open(&self.group, window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_group_picker(&mut self, window: &mut Window) {
        if let Some(picker) = &mut self.group_picker {
            picker.close(window);
        }
    }

    pub(super) fn group_control<'a>(
        &self,
        picker: &GroupPicker,
        pcs: impl Iterator<Item = &'a Host>,
        cx: &mut Context<Desktop>,
    ) -> Stateful<Div> {
        let open = picker.is_open();
        let (rows, name) = if open {
            let rows = options(pcs.map(|pc| (pc, self.matches_filters(pc))));
            let name = rows
                .iter()
                .find(|row| row.group == self.group)
                .map(|row| row.name.clone());
            (rows, name)
        } else if matches!(self.group, Group::Folder(_) | Group::Tag(_)) {
            let name = pcs
                .flat_map(|pc| memberships(&pc.profile.tags))
                .filter(|&(folder, value)| self.group.matches_membership(folder, value))
                .map(|(_, name)| name)
                .min()
                .map(str::to_owned);
            (Vec::new(), name)
        } else {
            (Vec::new(), None)
        };
        let name = name.as_deref().unwrap_or(match &self.group {
            Group::Folder(name) | Group::Tag(name) => name.as_str(),
            _ => "",
        });
        let title = self.group.label(name).to_owned();
        let tooltip = format!("{}: {title}", t("Group", "Nhóm"));
        let color = if open {
            theme::button_selected_fg()
        } else {
            theme::text()
        };
        div()
            .id("library-group-control")
            .track_focus(&picker.focus)
            .relative()
            .child(
                button("library-group-trigger", "", open)
                    .track_focus(&picker.trigger)
                    .h_8()
                    .py_0()
                    .max_w(px(122.))
                    .px_2().gap_1()
                    .tooltip(move |_, cx| text_tooltip(tooltip.clone(), cx))
                    .child(self.group.icon(color))
                    .child(div().min_w_0().truncate().child(title))
                    .child(div().flex_shrink_0().child(ShellIcon::Down.sized(12., color)))
                    .on_click(cx.listener(|this, _, window, cx| this.library.open_group_picker(window, cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if !event.keystroke.modifiers.modified() && event.keystroke.key == "down" {
                            this.library.open_group_picker(window, cx);
                            cx.stop_propagation();
                            window.prevent_default();
                        }
                    })),
            )
            .when(open, |control| {
                let active = rows.iter().position(|row| row.group == picker.cursor).unwrap_or(0);
                if picker.scroll_to_cursor.replace(false) {
                    picker.scroll.scroll_to_item(active, ScrollStrategy::Top);
                }
                let rows: Rc<[_]> = rows.into();
                let navigation = rows.clone();
                let choices = rows.clone();
                let selected = self.group.clone();
                let count = rows.len();
                let menu = div()
                    .id("library-group-menu")
                    .block_mouse_except_scroll()
                    .w(px(300.))
                    .p_1()
                    .rounded(px(theme::RADIUS_MD))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::surface_elevated()))
                    .shadow_md()
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(t("Switch group", "Chuyển nhóm")),
                    )
                    .child(
                        div()
                            .id("library-group-options")
                            .track_focus(&picker.list)
                            .on_action(cx.listener(|this, _: &super::super::NextControl, window, cx| {
                                this.library.close_group_picker(window);
                                window.focus_next();
                                cx.stop_propagation();
                                cx.notify();
                            }))
                            .on_action(cx.listener(|this, _: &super::super::PreviousControl, window, cx| {
                                this.library.close_group_picker(window);
                                window.focus_prev();
                                cx.stop_propagation();
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                                if event.keystroke.modifiers.modified() {
                                    return;
                                }
                                let library = &mut this.library;
                                match event.keystroke.key.as_str() {
                                    "escape" => library.close_group_picker(window),
                                    key => {
                                        if let Some(picker) = &mut library.group_picker {
                                            let current = navigation.iter().position(|row| row.group == picker.cursor).unwrap_or(0);
                                            let Some(next) = step(key, current, navigation.len()) else { return };
                                            picker.cursor = navigation[next].group.clone();
                                            picker.scroll.scroll_to_item(next, ScrollStrategy::Top);
                                        }
                                    }
                                }
                                cx.stop_propagation();
                                window.prevent_default();
                                cx.notify();
                            }))
                            .on_key_up(cx.listener(move |this, event: &gpui::KeyUpEvent, window, cx| {
                                let library = &mut this.library;
                                if !event.keystroke.modifiers.modified()
                                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                    && let Some(picker) = &library.group_picker
                                {
                                    let group = choices.iter().find(|row| row.group == picker.cursor).map_or(&Group::All, |row| &row.group);
                                    library.set_group(group.clone());
                                    library.close_group_picker(window);
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    cx.notify();
                                }
                            }))
                            .child(uniform_list(
                                "library-group-rows",
                                count,
                                cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                                    range.map(|index| {
                                        option_row(rows[index].clone(), index, index == active, &selected, cx)
                                    }).collect()
                                }),
                            )
                            .w_full()
                            .h(px(count.min(7) as f32 * ROW_HEIGHT))
                            .track_scroll(picker.scroll.clone())),
                    )
                    .child(
                        div()
                            .mx_2()
                            .pt_2()
                            .pb_1()
                            .border_t_1()
                            .border_color(rgb(theme::border()))
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(t(
                                "Edit a PC’s tags under Advanced. Add folder:Name to place it in a folder.",
                                "Sửa thẻ của máy tính trong Nâng cao. Thêm folder:Tên để đưa máy tính vào thư mục.",
                            )),
                    );
                control.child(
                    div().absolute().top_full().left_0().child(
                        deferred(
                            anchored()
                                .anchor(gpui::Corner::TopLeft)
                                .offset(point(px(0.), px(4.)))
                                .snap_to_window_with_margin(px(8.))
                                .child(menu),
                        )
                        .with_priority(1),
                    ),
                )
            })
    }
}

fn option_row(
    row: OptionRow,
    index: usize,
    active: bool,
    selected: &Group,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let name = row.group.label(&row.name).to_owned();
    let title = match &row.group {
        Group::Folder(_) => format!("{}: {name}", t("Folder", "Thư mục")),
        Group::Tag(_) => format!("{}: {name}", t("Tag", "Thẻ")),
        _ => name,
    };
    let tooltip = title.clone();
    let ring = focus_ring();
    div()
        .id(("library-group-option", index))
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(px(ROW_HEIGHT))
        .px_2()
        .gap_2()
        .rounded_sm()
        .cursor_pointer()
        .when(active, |row| row.bg(rgb(theme::selected())).shadow(ring))
        .hover(|style| style.bg(rgb(theme::selected())))
        .tooltip(move |_, cx| text_tooltip(tooltip.clone(), cx))
        .child(row.group.icon(if matches!(row.group, Group::Folder(_)) {
            theme::cyan_accent()
        } else {
            theme::muted()
        }))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_size(px(13.))
                .truncate()
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(row.count.to_string()),
        )
        .child(div().w(px(14.)).when(&row.group == selected, |slot| {
            slot.child(ShellIcon::CheckCircle.sized(14., theme::cyan_accent()))
        }))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.library.set_group(row.group.clone());
            this.library.close_group_picker(window);
            cx.stop_propagation();
            cx.notify();
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::saved_pc;

    #[test]
    fn groups_derive_from_saved_metadata_without_duplicate_counts() {
        let mut a = saved_pc("a", "Alpha", "a.example.test", 3389, true);
        a.profile.tags = "FoLdEr: Hà Nội, folder:HÀ NỘI, QA, qa, QA tools, folder:".into();
        let mut b = saved_pc("b", "Beta", "b.example.test", 3389, false);
        b.profile.tags = "folder:Hà Nội, qa, offscreen".into();
        let c = saved_pc("c", "Gamma", "c.example.test", 3389, true);
        let groups = options([(&a, true), (&b, false), (&c, true)].into_iter());

        let actual: Vec<_> = groups.iter().map(|row| (&row.group, row.count)).collect();
        assert_eq!(
            actual,
            [
                (&Group::All, 2),
                (&Group::Folder("hà nội".into()), 1),
                (&Group::Tag("folder:".into()), 1),
                (&Group::Tag("offscreen".into()), 0),
                (&Group::Tag("qa".into()), 1),
                (&Group::Tag("qa tools".into()), 1),
                (&Group::Ungrouped, 1),
            ]
        );
        assert_eq!(
            labels(&a.profile.tags),
            ("Hà Nội".into(), "QA, QA tools, folder:".into())
        );
        assert!(Group::Tag("qa".into()).matches(&a.profile.tags));
        assert!(!Group::Tag("qa".into()).matches("QA tools"));
        assert!(!Group::Tag("hà nội".into()).matches(&b.profile.tags));
        assert!(Group::Ungrouped.matches(" , "));
    }

    #[test]
    fn picker_navigation_wraps_and_supports_home_and_end() {
        assert_eq!(step("up", 0, 5), Some(4));
        assert_eq!(step("down", 4, 5), Some(0));
        assert_eq!(step("home", 2, 5), Some(0));
        assert_eq!(step("end", 2, 5), Some(4));
        assert_eq!(step("tab", 2, 5), None);
    }
}
