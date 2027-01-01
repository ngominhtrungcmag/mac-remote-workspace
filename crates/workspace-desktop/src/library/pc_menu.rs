use gpui::{
    Context, Deferred, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point,
    Stateful, Subscription, Window, anchored, deferred, div, prelude::*, px, rgb,
};

use super::{Desktop, Host, Screen, ShellIcon, focus_ring, home, theme};
use crate::{NextControl, PreviousControl, Tab};

#[derive(Clone, Copy)]
enum Action {
    Connect,
    Edit,
    #[cfg(target_os = "macos")]
    Settings,
    Favorite,
}

impl Action {
    #[cfg(target_os = "macos")]
    const ALL: [Self; 4] = [Self::Connect, Self::Edit, Self::Settings, Self::Favorite];
    #[cfg(not(target_os = "macos"))]
    const ALL: [Self; 3] = [Self::Connect, Self::Edit, Self::Favorite];

    fn presentation(self, favorite: bool, vietnamese: bool) -> (ShellIcon, &'static str) {
        let (icon, en, vi) = match self {
            Self::Connect => (ShellIcon::Pc, "Connect", "Kết nối"),
            Self::Edit => (ShellIcon::Settings, "Edit…", "Chỉnh sửa…"),
            #[cfg(target_os = "macos")]
            Self::Settings => (ShellIcon::Settings, "Settings", "Cài đặt"),
            Self::Favorite if favorite => (
                ShellIcon::Star,
                "Remove from favorites",
                "Bỏ khỏi mục yêu thích",
            ),
            Self::Favorite => (
                ShellIcon::Star,
                "Add to favorites",
                "Thêm vào mục yêu thích",
            ),
        };
        (icon, if vietnamese { vi } else { en })
    }
}

struct Target {
    id: String,
    revision: i64,
}

impl Target {
    fn resolve<'a>(&self, pcs: &[&'a Host]) -> Option<&'a Host> {
        pcs.iter()
            .copied()
            .find(|pc| pc.id == self.id && pc.revision == self.revision)
    }
}

pub(super) struct Menu {
    target: Target,
    position: Point<Pixels>,
    focus: FocusHandle,
    items: [FocusHandle; Action::ALL.len()],
    _blur: Subscription,
}

fn actions_enabled(inventory_busy: bool, files_busy: bool) -> bool {
    !inventory_busy && !files_busy
}

pub(super) fn trigger(card: Stateful<Div>, id: &str, cx: &mut Context<Desktop>) -> Stateful<Div> {
    let id = id.to_owned();
    card.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            this.open_pc_menu(&id, event.position, window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }),
    )
}

impl Screen {
    fn pc_on_page<'a>(&self, home: &'a home::Screen, id: &str) -> Option<&'a Host> {
        let visible = self.ordered_pcs(home.rdp_hosts());
        self.page_items(&visible)
            .iter()
            .copied()
            .find(|pc| pc.id == id)
    }
}

impl Desktop {
    fn open_pc_menu(
        &mut self,
        id: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab != Tab::Library || self.home.has_overlay() {
            return;
        }
        let Some(pc) = self.library.pc_on_page(&self.home, id) else {
            return;
        };
        let target = Target {
            id: pc.id.clone(),
            revision: pc.revision,
        };
        let focus = cx.focus_handle();
        let items = std::array::from_fn(|_| cx.focus_handle());
        let blur = cx.on_focus_out(&focus, window, |this, _, window, cx| {
            let Some(menu) = &this.library.pc_menu else {
                return;
            };
            if menu.focus.is_focused(window)
                || menu.items.iter().any(|item| item.is_focused(window))
            {
                // Deactivation or a disappearing target can leave focus on a removed item.
                this.dismiss_pc_menu(window, cx);
            } else {
                this.library.pc_menu = None;
                cx.notify();
            }
        });
        self.library.select(id);
        window.focus(
            if actions_enabled(self.home.inventory_busy(), self.library.files.busy) {
                &items[0]
            } else {
                &focus
            },
        );
        self.library.pc_menu = Some(Menu {
            target,
            position,
            focus,
            items,
            _blur: blur,
        });
        cx.notify();
    }

    pub(super) fn dismiss_pc_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.library.pc_menu.take().is_some() {
            if let Some(focus) = &self.library.list_focus {
                window.focus(focus);
            }
            cx.notify();
        }
    }

    fn run_pc_menu_action(
        &mut self,
        focus: &FocusHandle,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self
            .library
            .pc_menu
            .as_ref()
            .filter(|menu| &menu.focus == focus)
        else {
            return;
        };
        let screen = &self.library;
        let visible = screen.ordered_pcs(self.home.rdp_hosts());
        let target = menu
            .target
            .resolve(screen.page_items(&visible))
            .map(|pc| (pc.id.clone(), pc.favorite));
        self.dismiss_pc_menu(window, cx);
        if self.tab != Tab::Library
            || self.home.has_overlay()
            || !actions_enabled(self.home.inventory_busy(), self.library.files.busy)
        {
            return;
        }
        let Some((id, favorite)) = target else {
            return;
        };
        match action {
            Action::Connect => self.launch_pc(&id, cx),
            Action::Edit => self.edit_pc(&id, window, cx),
            #[cfg(target_os = "macos")]
            Action::Settings => self.open_pc_settings(&id, cx),
            Action::Favorite => self.set_pc_favorite(&id, !favorite, window, cx),
        }
    }
}

impl Menu {
    pub(super) fn view(
        &self,
        pcs: &[&Host],
        home: &home::Screen,
        files_busy: bool,
        cx: &mut Context<Desktop>,
    ) -> Option<Deferred> {
        let pc = self.target.resolve(pcs)?;
        let enabled = actions_enabled(home.inventory_busy(), files_busy);
        let vietnamese = theme::is_vi();
        let panel = div()
            .id("library-pc-context-menu")
            .track_focus(&self.focus)
            .block_mouse_except_scroll()
            .w(px(208.))
            .p_1()
            .rounded(px(theme::RADIUS_MD))
            .border_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface_elevated()))
            .shadow_md()
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.dismiss_pc_menu(window, cx)))
            .on_action(cx.listener(|this, _: &NextControl, window, cx| {
                this.dismiss_pc_menu(window, cx);
                window.focus_next();
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &PreviousControl, window, cx| {
                this.dismiss_pc_menu(window, cx);
                window.focus_prev();
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let delta = match event.keystroke.key.as_str() {
                    "up" if enabled => -1,
                    "down" if enabled => 1,
                    "escape" => {
                        this.dismiss_pc_menu(window, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                        return;
                    }
                    _ => return,
                };
                if let Some(menu) = &this.library.pc_menu {
                    let count = menu.items.len();
                    let next = menu
                        .items
                        .iter()
                        .position(|item| item.is_focused(window))
                        .map_or(0, |index| {
                            (index as isize + delta).rem_euclid(count as isize) as usize
                        });
                    window.focus(&menu.items[next]);
                }
                cx.stop_propagation();
                window.prevent_default();
            }))
            .children(Action::ALL.into_iter().enumerate().map(|(index, action)| {
                let (icon, label) = action.presentation(pc.favorite, vietnamese);
                let color = if enabled {
                    theme::text()
                } else {
                    theme::muted()
                };
                div()
                    .id(("library-pc-menu-action", index))
                    .track_focus(&self.items[index])
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .min_h_8()
                    .rounded_sm()
                    .text_color(rgb(color))
                    .child(icon.sized(14., color))
                    .child(label)
                    .when(enabled, |item| {
                        let ring = focus_ring();
                        let focus = self.focus.clone();
                        item.cursor_pointer()
                            .hover(|style| style.bg(rgb(theme::selected())))
                            .focus(move |style| style.shadow(ring.clone()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.run_pc_menu_action(&focus, action, window, cx);
                                cx.stop_propagation();
                            }))
                    })
            }));
        Some(
            deferred(
                anchored()
                    .position(self.position)
                    .snap_to_window_with_margin(px(8.))
                    .child(panel),
            )
            .with_priority(2),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::saved_pc;

    #[test]
    fn targets_only_the_clicked_pc_on_the_current_page_and_revision() {
        let mut clicked = saved_pc("clicked", "Shared name", "pc.test", 3389, false);
        let other = saved_pc("other", "Shared name", "pc.test", 3389, false);
        let target = Target {
            id: clicked.id.clone(),
            revision: clicked.revision,
        };
        assert_eq!(
            target.resolve(&[&other, &clicked]).map(|pc| pc.id.as_str()),
            Some("clicked")
        );
        assert!(target.resolve(&[&other]).is_none());
        clicked.revision += 1;
        assert!(target.resolve(&[&clicked]).is_none());
    }

    #[test]
    fn either_inventory_or_file_operations_disable_menu_actions() {
        assert!(actions_enabled(false, false));
        assert!(!actions_enabled(true, false));
        assert!(!actions_enabled(false, true));
    }

    #[test]
    fn menu_labels_include_both_languages_and_favorite_states() {
        #[cfg(target_os = "macos")]
        {
            assert_eq!(Action::Settings.presentation(false, false).1, "Settings");
            assert_eq!(Action::Settings.presentation(false, true).1, "Cài đặt");
            assert_eq!(Action::ALL.len(), 4);
        }
        for (vietnamese, expected) in [
            (
                false,
                [
                    "Connect",
                    "Edit…",
                    "Add to favorites",
                    "Remove from favorites",
                ],
            ),
            (
                true,
                [
                    "Kết nối",
                    "Chỉnh sửa…",
                    "Thêm vào mục yêu thích",
                    "Bỏ khỏi mục yêu thích",
                ],
            ),
        ] {
            assert_eq!(
                [
                    Action::Connect.presentation(false, vietnamese).1,
                    Action::Edit.presentation(false, vietnamese).1,
                    Action::Favorite.presentation(false, vietnamese).1,
                    Action::Favorite.presentation(true, vietnamese).1,
                ],
                expected
            );
        }
    }
}
