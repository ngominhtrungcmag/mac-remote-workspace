//! Focused, explicit note editor. It is pinned to a reviewed saved profile
//! even if the inventory selection or filter changes during a background load.
use gpui::{
    Context, Div, Entity, EntityId, FocusHandle, FontWeight, Window, div, prelude::*, px, rgb,
};

use super::{DismissOutcome, Host, Input, Screen, environment_badge, note, store};
use crate::{
    Desktop,
    components::{button, disabled_button, field_error, heading},
    theme::{self, t},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Confirm {
    Discard,
    Clear,
}

fn cancellation(saving: bool, dirty: bool) -> DismissOutcome {
    if saving || dirty {
        DismissOutcome::KeptOpen
    } else {
        DismissOutcome::Dismissed
    }
}

fn needs_clear_confirmation(original: &str, draft: &str) -> bool {
    !original.is_empty() && draft.trim().is_empty()
}

pub(super) struct Editor {
    target: Host,
    input: Entity<Input>,
    original: Option<String>,
    loading: bool,
    saving: bool,
    confirm: Option<Confirm>,
    error: Option<&'static str>,
    cancel_focus: FocusHandle,
}

impl Editor {
    pub(super) fn has_marked_text(&self, cx: &Context<Desktop>) -> bool {
        self.input.read(cx).has_marked_text()
    }

    fn id(&self) -> EntityId {
        self.input.entity_id()
    }

    fn dirty(&self, cx: &Context<Desktop>) -> bool {
        self.original
            .as_ref()
            .is_some_and(|original| original != &self.input.read(cx).value)
    }

    fn focus_input(&self, window: &mut Window, cx: &Context<Desktop>) {
        if self.original.is_some() {
            window.focus(&self.input.read(cx).focus);
        } else {
            window.focus(&self.cancel_focus);
        }
    }
}

impl Screen {
    pub(crate) fn note_open(&self) -> bool {
        self.note_editor.is_some()
    }

    fn note_matches(&self, id: EntityId) -> bool {
        self.note_editor
            .as_ref()
            .is_some_and(|editor| editor.id() == id)
    }

    pub(super) fn open_note(&mut self, id: &str, window: &mut Window, cx: &mut Context<Desktop>) {
        if self.inventory_busy() || self.has_overlay() {
            return;
        }
        let Some(target) = self
            .hosts
            .iter()
            .find(|host| host.id == id && self.matches_inventory(host))
            .cloned()
        else {
            return;
        };
        let input = cx.new(|cx| {
            Input::new(
                "e.g. Maintenance window: Sunday 02:00",
                String::new(),
                store::notes::LIMIT,
                cx,
            )
            .with_placeholder_vi("Ví dụ: Bảo trì Chủ nhật lúc 02:00")
        });
        // Re-render the byte count and Save state without persisting keystrokes.
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        let editor = Editor {
            target: target.clone(),
            input,
            original: None,
            loading: true,
            saving: false,
            confirm: None,
            error: None,
            cancel_focus: cx.focus_handle().tab_stop(true),
        };
        let id = editor.id();
        window.focus(&editor.cancel_focus);
        self.note_editor = Some(editor);
        let task = cx.background_executor().spawn(async move {
            let path =
                store::path().ok_or("The OS did not provide a local inventory directory.")?;
            store::notes::load(&path, &target)
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |desktop, window, cx| {
                let Some(editor) = desktop
                    .home
                    .note_editor
                    .as_mut()
                    .filter(|editor| editor.id() == id)
                else {
                    return;
                };
                editor.loading = false;
                match result {
                    Ok(value) => {
                        editor.input.update(cx, |field, cx| {
                            field.prefill(value.clone());
                            cx.notify();
                        });
                        editor.original = Some(value);
                        editor.focus_input(window, cx);
                    }
                    Err(error) => editor.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn dismiss_note(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> DismissOutcome {
        let Some(editor) = self.note_editor.as_mut() else {
            return DismissOutcome::None;
        };
        // IME composition may still be underway; never destroy it in response
        // to Escape, route changes or the Quit command.
        if editor.has_marked_text(cx) {
            window.focus(&editor.input.read(cx).focus);
            return DismissOutcome::KeptOpen;
        }
        // Escape cancels the visible confirmation; it never acts as approval.
        if editor.confirm.is_some() && !editor.saving {
            editor.confirm = None;
            editor.focus_input(window, cx);
            cx.notify();
            return DismissOutcome::KeptOpen;
        }
        let result = cancellation(editor.saving, editor.dirty(cx));
        if result == DismissOutcome::KeptOpen {
            if !editor.saving {
                editor.confirm = Some(Confirm::Discard);
                window.focus(&editor.cancel_focus);
            }
            cx.notify();
        } else {
            self.note_editor = None;
            self.focus_search(window);
            cx.notify();
        }
        result
    }

    fn discard_note(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if self
            .note_editor
            .as_ref()
            .is_some_and(|editor| !editor.saving && editor.confirm == Some(Confirm::Discard))
        {
            self.note_editor = None;
            self.focus_search(window);
            cx.notify();
        }
    }

    fn back_to_note(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if let Some(editor) = self.note_editor.as_mut().filter(|editor| !editor.saving) {
            editor.confirm = None;
            editor.focus_input(window, cx);
            cx.notify();
        }
    }

    fn request_note_clear(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if let Some(editor) = self.note_editor.as_mut().filter(|editor| {
            !editor.saving
                && !editor.has_marked_text(cx)
                && editor
                    .original
                    .as_ref()
                    .is_some_and(|text| !text.is_empty())
        }) {
            editor.confirm = Some(Confirm::Clear);
            window.focus(&editor.cancel_focus);
            cx.notify();
        }
    }

    fn save_note(&mut self, clear: bool, window: &mut Window, cx: &mut Context<Desktop>) {
        let Some(editor) = self.note_editor.as_mut() else {
            return;
        };
        if editor.loading || editor.saving || editor.has_marked_text(cx) {
            return;
        }
        let Some(original) = editor.original.as_ref() else {
            return;
        };
        let draft = if clear {
            // The clear action is callable only from its current challenge.
            if original.is_empty() || editor.confirm != Some(Confirm::Clear) {
                return;
            }
            String::new()
        } else {
            if editor.confirm.is_some() {
                return;
            }
            let field = editor.input.read(cx);
            let Ok(text) = store::notes::validate(&field.value) else {
                return;
            };
            if text == original {
                return;
            }
            if needs_clear_confirmation(original, text) {
                self.request_note_clear(window, cx);
                return;
            }
            text.to_owned()
        };
        editor.saving = true;
        editor.error = None;
        editor.confirm = None;
        let editor_id = editor.id();
        let target = editor.target.clone();
        let task = cx.background_executor().spawn(async move {
            let path =
                store::path().ok_or("The OS did not provide a local inventory directory.")?;
            store::notes::save(&path, &target, &draft)
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |desktop, window, cx| {
                let home = &mut desktop.home;
                let Some(editor) = home
                    .note_editor
                    .as_mut()
                    .filter(|editor| editor.id() == editor_id)
                else {
                    return;
                };
                editor.saving = false;
                match result {
                    Ok(hosts) => {
                        home.hosts = hosts;
                        home.note_editor = None;
                        home.keep_visible_selection();
                        home.focus_search(window);
                    }
                    Err(error) => {
                        editor.error = Some(error);
                        editor.focus_input(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

pub(super) fn view(panel: Div, editor: &Editor, cx: &mut Context<Desktop>) -> Div {
    let id = editor.id();
    let profile = &editor.target.profile;
    let title = panel
        .child(heading(t("Host note", "Ghi chú máy chủ")))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(profile.name.clone()),
                )
                .child(environment_badge(profile.environment)),
        )
        .child(note(format!(
            "{} · {}:{}",
            profile.protocol.label(),
            profile.address,
            profile.port
        )));
    let body = div()
        .id("host-note-body")
        .flex()
        .flex_col()
        .gap_3()
        .min_h_0()
        .overflow_y_scroll();
    let body = if editor.loading {
        body.child(note(t("Loading local note…", "Đang tải ghi chú…")))
    } else if editor.saving {
        body.child(note(t("Saving note…", "Đang lưu ghi chú…")))
    } else if let Some(confirm) = editor.confirm {
        body.child(div().font_weight(FontWeight::MEDIUM).child(match confirm {
            Confirm::Discard => t("Discard unsaved changes?", "Bỏ thay đổi chưa lưu?"),
            Confirm::Clear => t("Clear the saved note?", "Xóa ghi chú đã lưu?"),
        }))
        .child(note(match confirm {
            Confirm::Discard => t(
                "The saved note will stay unchanged.",
                "Ghi chú đã lưu sẽ không thay đổi.",
            ),
            Confirm::Clear => t(
                "This removes the saved note and any draft for this profile.",
                "Ghi chú đã lưu và bản nháp của cấu hình này sẽ bị xóa.",
            ),
        }))
    } else if let Some(original) = &editor.original {
        let field = editor.input.read(cx);
        body.child(note(t(
            "Saved only on this device for this profile, across its workspace memberships. Not tied to a sign-in account.",
            "Chỉ lưu trên thiết bị này cho cấu hình này, ở mọi workspace chứa nó. Không gắn riêng tài khoản đăng nhập.",
        )))
        .child(note(t(
            "Do not put passwords, keys, tokens or confidential information in notes. Plain text is not a credential vault.",
            "Không nhập mật khẩu, khóa, token hoặc thông tin bí mật. Ghi chú văn bản không phải kho thông tin xác thực.",
        )))
        .child(div().flex().flex_col().gap_1()
            .child(div().flex().justify_between().gap_2()
                .child(div().font_weight(FontWeight::MEDIUM).child(t("Note (one line)", "Ghi chú (một dòng)")))
                .child(note(format!("{} / {} bytes", field.value.len(), store::notes::LIMIT)).text_size(px(11.))))
            .child(editor.input.clone()))
        .when(store::notes::validate(&field.value).is_err(), |body| {
            body.child(field_error(t("Use one line without control characters.", "Chỉ dùng một dòng, không chứa ký tự điều khiển.")))
        })
        .when(!field.value.is_empty(), |body| body.child(div()
            .p_2().rounded_md().bg(rgb(theme::bg()))
            .border_1().border_color(rgb(theme::border_subtle()))
            .child(div().text_size(px(11.)).text_color(rgb(theme::muted())).child(t("Preview", "Xem trước")))
            .child(div().text_sm().child(field.value.clone()))))
        .when(original.is_empty() && field.value.is_empty(), |body| {
            body.child(note(t("No saved note yet.", "Chưa có ghi chú đã lưu.")))
        })
    } else {
        body.child(note(t(
            "Close and reload the inventory before retrying.",
            "Đóng và tải lại danh sách rồi thử lại.",
        )))
    };
    let body = body.children(editor.error.map(field_error));

    let buttons = div().flex().flex_wrap().items_center().gap_2();
    let buttons = if editor.saving {
        buttons.child(disabled_button(
            "host-note-saving",
            t("Saving…", "Đang lưu…"),
        ))
    } else if let Some(confirm) = editor.confirm {
        buttons
            .child(
                button("host-note-keep", t("Keep editing", "Tiếp tục sửa"), true)
                    .track_focus(&editor.cancel_focus)
                    .on_click(cx.listener(move |desktop, _, window, cx| {
                        if desktop.home.note_matches(id) {
                            desktop.home.back_to_note(window, cx);
                        }
                    })),
            )
            .child(
                button(
                    "host-note-confirm",
                    match confirm {
                        Confirm::Discard => t("Discard changes", "Bỏ thay đổi"),
                        Confirm::Clear => t("Clear note", "Xóa ghi chú"),
                    },
                    false,
                )
                .on_click(cx.listener(move |desktop, _, window, cx| {
                    if desktop.home.note_matches(id) {
                        match confirm {
                            Confirm::Discard => desktop.home.discard_note(window, cx),
                            Confirm::Clear => desktop.home.save_note(true, window, cx),
                        }
                    }
                })),
            )
    } else {
        let can_save = editor.original.as_ref().is_some_and(|original| {
            store::notes::validate(&editor.input.read(cx).value)
                .is_ok_and(|draft| draft != original)
        }) && !editor.has_marked_text(cx)
            && !editor.loading;
        let can_clear = !editor.has_marked_text(cx)
            && editor
                .original
                .as_ref()
                .is_some_and(|text| !text.is_empty());
        buttons
            .child(
                button("host-note-cancel", t("Close", "Đóng"), false)
                    .track_focus(&editor.cancel_focus)
                    .on_click(cx.listener(move |desktop, _, window, cx| {
                        if desktop.home.note_matches(id) {
                            desktop.home.dismiss_note(window, cx);
                        }
                    })),
            )
            .when(can_clear, |bar| {
                bar.child(
                    button("host-note-clear", t("Clear note…", "Xóa ghi chú…"), false).on_click(
                        cx.listener(move |desktop, _, window, cx| {
                            if desktop.home.note_matches(id) {
                                desktop.home.request_note_clear(window, cx);
                            }
                        }),
                    ),
                )
            })
            .child(div().flex_1())
            .when(can_save, |bar| {
                bar.child(
                    button("host-note-save", t("Save note", "Lưu ghi chú"), true).on_click(
                        cx.listener(move |desktop, _, window, cx| {
                            if desktop.home.note_matches(id) {
                                desktop.home.save_note(false, window, cx);
                            }
                        }),
                    ),
                )
            })
            .when(!can_save, |bar| {
                bar.child(disabled_button(
                    "host-note-save-disabled",
                    t("Save note", "Lưu ghi chú"),
                ))
            })
    };
    title.child(body).child(buttons)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_implicit_dismissal_of_dirty_or_saving_note() {
        assert_eq!(cancellation(false, false), DismissOutcome::Dismissed);
        assert_eq!(cancellation(false, true), DismissOutcome::KeptOpen);
        assert_eq!(cancellation(true, false), DismissOutcome::KeptOpen);
    }

    #[test]
    fn clearing_saved_note_requires_separate_confirmation() {
        assert!(needs_clear_confirmation("keep", ""));
        assert!(needs_clear_confirmation("keep", "   "));
        assert!(!needs_clear_confirmation("", ""));
        assert!(!needs_clear_confirmation("old", "new"));
    }
}
