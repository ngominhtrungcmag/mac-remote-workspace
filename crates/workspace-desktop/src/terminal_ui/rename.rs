use super::{Context, Desktop, Div, Window, button, div, px, rgb, theme};
use crate::home::Input;
use gpui::{Entity, EntityId, prelude::*};

// Input measures UTF-8 bytes, including the marked span while composing.
const MAX_BYTES: usize = 96;

fn alias(value: &str) -> Option<String> {
    let mut name = String::new();
    for ch in value.trim().chars() {
        // Strip line breaks, direction overrides and invisible formatting controls.
        if ch.is_control()
            || matches!(ch, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            continue;
        }
        if name.len() + ch.len_utf8() > MAX_BYTES {
            break;
        }
        name.push(ch);
    }
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

pub(super) fn action(id: u64, cx: &Context<Desktop>) -> impl IntoElement {
    button("tab-rename", theme::t("Rename", "Đổi tên"), false)
        .px(px(7.))
        .py(px(5.))
        .on_click(cx.listener(move |this, _, window, cx| {
            if !this.terminal_can_take_focus()
                || this.sessions.selected() != Some(id)
                || this.preedit.is_some()
            {
                return;
            }
            let Some(session) = this.sessions.get_mut(id) else {
                return;
            };
            if session.view.pending.is_some() {
                return;
            }
            let view = &mut session.view;
            let input = view.rename.get_or_insert_with(|| {
                cx.new(|cx| {
                    Input::new(
                        "Blank resets the name",
                        view.alias.clone().unwrap_or_default(),
                        MAX_BYTES,
                        cx,
                    )
                    .with_placeholder_vi("Để trống để đặt lại tên")
                })
            });
            let focus = input.read(cx).focus.clone();
            this.invalidate_terminal_input();
            window.focus(&focus);
            cx.notify();
        }))
}

#[derive(Clone, Copy)]
struct Edit {
    tab: u64,
    field: EntityId,
}

impl Edit {
    fn matches(self, selected: Option<u64>, field: EntityId) -> bool {
        selected == Some(self.tab) && self.field == field
    }

    fn finish(
        self,
        desktop: &mut Desktop,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if !desktop.terminal_can_take_focus() || desktop.preedit.is_some() {
            return;
        }
        let selected = desktop.sessions.selected();
        let Some(session) = desktop.sessions.current_mut() else {
            return;
        };
        let view = &mut session.view;
        // A delayed click from a previous edit of this same tab is stale too.
        let Some(input) = view
            .rename
            .as_ref()
            .filter(|input| self.matches(selected, input.entity_id()))
        else {
            return;
        };
        if save {
            let field = input.read(cx);
            if field.has_marked_text() {
                window.focus(&field.focus);
                return;
            }
            view.alias = alias(&field.value);
        }
        view.rename = None;
        desktop.invalidate_terminal_input();
        window.focus(&desktop.terminal_focus);
        cx.notify();
    }
}

fn key_action(key: &str, composing: bool, held: bool) -> Option<bool> {
    match key {
        _ if composing || held => None,
        "enter" => Some(true),
        "escape" => Some(false),
        _ => None,
    }
}

pub(super) fn editor(tab: u64, input: &Entity<Input>, cx: &Context<Desktop>) -> Div {
    let edit = Edit {
        tab,
        field: input.entity_id(),
    };
    let field = input.clone();
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .bg(rgb(theme::surface()))
        .text_color(rgb(theme::text()))
        .text_sm()
        .child(theme::t("Tab name", "Tên tab"))
        .child(
            div()
                .w(px(220.))
                .min_w_0()
                .child(input.clone())
                .on_key_down(
                    cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                        let input = field.read(cx);
                        if !input.focus.is_focused(window) || event.keystroke.modifiers.modified() {
                            return;
                        }
                        if let Some(save) =
                            key_action(&event.keystroke.key, input.has_marked_text(), event.is_held)
                        {
                            window.prevent_default();
                            cx.stop_propagation();
                            edit.finish(this, save, window, cx);
                        }
                    }),
                ),
        )
        .child(
            button("tab-rename-save", theme::t("Save", "Lưu"), true).on_click(
                cx.listener(move |this, _, window, cx| edit.finish(this, true, window, cx)),
            ),
        )
        .child(
            button("tab-rename-cancel", theme::t("Cancel", "Hủy"), false).on_click(
                cx.listener(move |this, _, window, cx| edit.finish(this, false, window, cx)),
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_are_single_line_bounded_and_clearable() {
        assert_eq!(
            alias("  Máy\r\n chủ\u{202e}\u{2066}\u{2028}\x1b  ").as_deref(),
            Some("Máy chủ")
        );
        assert_eq!(alias(" \u{200b} \u{feff}\t"), None);
        let prefix = "x".repeat(MAX_BYTES - 1);
        assert_eq!(alias(&format!("{prefix}界")), Some(prefix));
    }

    #[test]
    fn delayed_actions_require_the_original_selected_tab_and_field() {
        let edit = Edit {
            tab: 3,
            field: EntityId::from(7_u64),
        };
        assert!(edit.matches(Some(3), edit.field));
        assert!(!edit.matches(None, edit.field));
        assert!(!edit.matches(Some(4), edit.field));
        assert!(!edit.matches(Some(3), EntityId::from(8_u64)));
    }

    #[test]
    fn composition_and_repeat_never_finish_an_edit() {
        for key in ["enter", "escape"] {
            assert_eq!(key_action(key, true, false), None);
            assert_eq!(key_action(key, false, true), None);
        }
        assert_eq!(key_action("enter", false, false), Some(true));
        assert_eq!(key_action("escape", false, false), Some(false));
    }
}
