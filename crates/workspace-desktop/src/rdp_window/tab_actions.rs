use super::*;

// Tab ids are local to a window. A drag must neither own the session nor resolve
// a coincidentally equal id in another strip.
#[derive(Clone)]
pub(super) struct TabDrag {
    owner: gpui::EntityId,
    id: u64,
    pinned: bool,
    label: String,
}

impl TabDrag {
    pub(super) fn new(owner: gpui::EntityId, id: u64, pinned: bool, label: String) -> Self {
        Self {
            owner,
            id,
            pinned,
            label,
        }
    }

    pub(super) fn accepted_by(&self, owner: gpui::EntityId, target: u64, pinned: bool) -> bool {
        self.owner == owner && self.id != target && self.pinned == pinned
    }
}

impl Render for TabDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(176.))
            .p_2()
            .rounded_md()
            .bg(rgb(theme::selected()))
            .text_color(rgb(theme::text()))
            .truncate()
            .child(self.label.clone())
    }
}

impl RdpTabs {
    pub(super) fn drop_tab(
        &mut self,
        drag: &TabDrag,
        target: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if drag.accepted_by(cx.entity_id(), target, self.sessions.is_pinned(target))
            && self.sessions.reorder(drag.id, target)
        {
            self.restore_strip_focus(window, cx);
        }
    }

    fn restore_strip_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick.open {
            window.focus(&self.quick.input.read(cx).focus);
            cx.notify();
        } else if self
            .sessions
            .current()
            .is_some_and(|d| d.read(cx).focus.contains_focused(window, cx))
        {
            // Preserve a focused credential field and its composition.
            self.scroll_to_current();
            cx.notify();
        } else {
            self.enter_current(window, cx);
        }
    }

    pub(super) fn pin_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.quick.open
            && let Some(id) = self.sessions.selected()
            && self.sessions.toggle_pin(id)
        {
            self.restore_strip_focus(window, cx);
        }
    }

    pub(super) fn detach_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.sessions.selected() else {
            return;
        };
        let Some(desktop) = self.sessions.get(id).cloned() else {
            return;
        };
        // Sign-in, folder selection and retry dialogs stay with their original window.
        if self.quick.open
            || desktop.read(cx).stage != Stage::Live
            || desktop.read(cx).options.microphone()
        {
            return;
        }
        let pinned = self.sessions.is_pinned(id);
        let previews = self.previews.get();
        // GPUI calls the initializer only after native window creation succeeds.
        // Transfer synchronously before its first draw; never call close()/start().
        let result = new_window(cx, |tabs, destination, cx| {
            self.sessions.close(id);
            tabs.previews.set(previews);
            desktop.update(cx, |view, cx| {
                view.deactivate(window, cx);
                view.options.clipboard.detach();
                view.focus_subscriptions = None;
                view.close_subscription = None;
                view.previews = tabs.previews.clone();
                view.refresh_preview(window);
                // Old canvas callbacks can still have references to these cells.
                view.fit.measured = Rc::default();
                view.bounds = Rc::default();
            });
            tabs.attach(desktop, pinned, destination, cx);
        });
        match result {
            Err(message) => {
                self.enter_current(window, cx);
                self.detach_error = Some(message);
            }
            Ok(_) if self.sessions.selected().is_none() => window.remove_window(),
            Ok(_) => {
                self.quick.compact = false;
                self.enter_current(window, cx);
            }
        }
    }

    pub(super) fn tab_actions(&self, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let pinned = self
            .sessions
            .selected()
            .is_some_and(|id| self.sessions.is_pinned(id));
        let label = if pinned {
            t("Unpin", "Bỏ ghim")
        } else {
            t("Pin", "Ghim")
        };
        let mut actions = vec![
            button("rdp-pin", label, pinned)
                .px_2()
                .tooltip(move |_, cx| text_tooltip(format!("{label} · ⌘⇧I"), cx))
                .on_click(cx.listener(|this, _, window, cx| this.pin_current(window, cx))),
        ];
        if self
            .sessions
            .current()
            .is_some_and(|d| d.read(cx).stage == Stage::Live && !d.read(cx).options.microphone())
        {
            actions.push(
                button("rdp-detach", t("Detach", "Tách tab"), false)
                    .px_2()
                    .tooltip(|_, cx| {
                        text_tooltip(
                            t(
                                "Move tab to a new window · ⌘⇧D",
                                "Chuyển tab sang cửa sổ mới · ⌘⇧D",
                            ),
                            cx,
                        )
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.detach_current(window, cx))),
            );
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_rejects_foreign_strips_and_pin_boundaries() {
        let drag = TabDrag::new(1u64.into(), 2, true, String::new());
        assert!(drag.accepted_by(1u64.into(), 3, true));
        assert!(!drag.accepted_by(2u64.into(), 3, true));
        assert!(!drag.accepted_by(1u64.into(), 2, true));
        assert!(!drag.accepted_by(1u64.into(), 3, false));
    }

    #[test]
    fn moving_tabs_keeps_input_and_transfers_the_same_item_once() {
        let mut tabs = Tabs::default();
        let [a, b, c, d] = [1, 2, 3, 4].map(|v| tabs.push(Box::new(v), true));
        let token = tabs.input.get();
        assert!(tabs.toggle_pin(c));
        assert!(tabs.toggle_pin(a));
        assert!(tabs.reorder(a, c));
        assert!(tabs.reorder(b, d));
        assert!(!tabs.reorder(d, c));
        assert!(!tabs.reorder(d, 99));
        assert!(!tabs.reorder(99, d));
        assert!(!tabs.toggle_pin(99));
        assert_eq!(
            tabs.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            [a, c, d, b]
        );
        assert_eq!(tabs.selected(), Some(d));
        assert_eq!(tabs.input.get(), token);
        assert!(tabs.toggle_pin(d));
        let original = tabs.current().unwrap().as_ref() as *const i32;
        let mut other = Tabs::default();
        let moved = other.push(tabs.close(d).unwrap(), true);
        assert!(other.toggle_pin(moved));
        assert!(other.is_pinned(moved));
        assert_eq!(other.current().unwrap().as_ref() as *const i32, original);
        assert!(tabs.close(d).is_none());
        assert_eq!(tabs.selected(), Some(b));
        assert!(!tabs.is_pinned(b));
        assert!(other.toggle_pin(moved));
        assert!(!other.is_pinned(moved));
    }
}
