use gpui::{Context, Div, PathPromptOptions, div, prelude::*, px, rgb};

use super::metadata::{self, ConflictPolicy, Preview};
use super::{Desktop, Screen, action, heading, note};
use crate::theme::{self, t};

#[derive(Default)]
pub(super) struct State {
    pub(super) review: Option<Preview>,
    status: Option<String>,
}

enum Outcome {
    Cancelled,
    Review(Preview),
    Exported(usize),
}

impl Screen {
    pub(super) fn choose_metadata(&mut self, import: bool, cx: &mut Context<Desktop>) {
        if self.inventory_busy() || self.editor.is_some() || self.deleting.is_some() {
            return;
        }
        let directory = dirs::document_dir().or_else(dirs::home_dir);
        if !import && directory.is_none() {
            self.error = Some(t(
                "Couldn’t find a starting location for the save dialog.",
                "Không tìm thấy thư mục mặc định cho hộp thoại lưu tệp.",
            ));
            return;
        }
        self.saving = true;
        self.error = None;
        self.metadata.status = Some(if import {
            t("Reading host metadata…", "Đang đọc siêu dữ liệu máy chủ…").into()
        } else {
            t(
                "Exporting host metadata…",
                "Đang xuất siêu dữ liệu máy chủ…",
            )
            .into()
        });
        let executor = cx.background_executor().clone();
        let task = if import {
            let selected = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(
                    t(
                        "Choose a host metadata JSON file",
                        "Chọn tệp JSON siêu dữ liệu máy chủ",
                    )
                    .into(),
                ),
            });
            cx.spawn(async move |_, _| match selected.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    executor
                        .spawn(async move { metadata::preview(&paths[0]).map(Outcome::Review) })
                        .await
                }
                Ok(Ok(None)) => Ok(Outcome::Cancelled),
                _ => Err("Couldn’t open the host metadata file picker."),
            })
        } else {
            let directory = directory.expect("a save directory was checked above");
            let selected = cx.prompt_for_new_path(&directory, Some("remote-workspace-hosts.json"));
            cx.spawn(async move |_, _| match selected.await {
                Ok(Ok(Some(path))) => {
                    executor
                        .spawn(async move { metadata::export(&path).map(Outcome::Exported) })
                        .await
                }
                Ok(Ok(None)) => Ok(Outcome::Cancelled),
                _ => Err("Couldn’t open the host metadata save dialog."),
            })
        };
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let home = &mut desktop.home;
                home.saving = false;
                home.metadata.status = None;
                match result {
                    Ok(Outcome::Cancelled) => {}
                    Ok(Outcome::Review(review)) => home.metadata.review = Some(review),
                    Ok(Outcome::Exported(count)) => {
                        home.metadata.status = Some(if theme::is_vi() {
                            format!("Đã xuất {count} hồ sơ máy chủ.")
                        } else {
                            format!("Exported {count} host profiles.")
                        });
                    }
                    Err(error) => home.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_metadata(&mut self, policy: ConflictPolicy, cx: &mut Context<Desktop>) {
        let Some(review) = self.metadata.review.take() else {
            return;
        };
        self.saving = true;
        self.error = None;
        self.metadata.status = Some(
            t(
                "Importing host metadata…",
                "Đang nhập siêu dữ liệu máy chủ…",
            )
            .into(),
        );
        let task = cx
            .background_executor()
            .spawn(async move { metadata::apply(review, policy) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let home = &mut desktop.home;
                home.saving = false;
                home.metadata.status = None;
                match result {
                    Ok((hosts, result)) => {
                        home.hosts = hosts;
                        home.keep_visible_selection();
                        home.metadata.status = Some(if theme::is_vi() {
                            format!(
                                "Đã thêm {}, cập nhật {}, bỏ qua {}.",
                                result.added, result.updated, result.skipped
                            )
                        } else {
                            format!(
                                "Added {}, updated {}, skipped {}.",
                                result.added, result.updated, result.skipped
                            )
                        });
                    }
                    Err(error) => home.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn metadata_banner(&self, cx: &mut Context<Desktop>) -> Option<Div> {
        if let Some(review) = &self.metadata.review {
            let summary = review.summary();
            let mut controls = div().flex().flex_wrap().gap_2().child(action(
                "cancel-import",
                t("Cancel", "Hủy"),
                false,
                cx,
                |home, _, _| home.metadata.review = None,
            ));
            if summary.duplicates == 0 {
                controls = controls.child(action(
                    "confirm-import",
                    t("Import hosts", "Nhập máy chủ"),
                    true,
                    cx,
                    |home, _, cx| {
                        home.apply_metadata(ConflictPolicy::Skip, cx);
                    },
                ));
            } else {
                for (id, label, policy) in [
                    (
                        "import-skip",
                        t("Skip existing", "Bỏ qua mục trùng"),
                        ConflictPolicy::Skip,
                    ),
                    (
                        "import-keep",
                        t("Keep both", "Giữ cả hai"),
                        ConflictPolicy::KeepBoth,
                    ),
                    (
                        "import-overwrite",
                        t("Overwrite existing", "Ghi đè mục trùng"),
                        ConflictPolicy::Overwrite,
                    ),
                ] {
                    controls = controls.child(action(id, label, false, cx, move |home, _, cx| {
                        home.apply_metadata(policy, cx);
                    }));
                }
            }
            let summary_text = if theme::is_vi() {
                format!(
                    "{} hồ sơ · {} mới · {} đã tồn tại",
                    summary.total, summary.new, summary.duplicates
                )
            } else {
                format!(
                    "{} profiles · {} new · {} existing",
                    summary.total, summary.new, summary.duplicates
                )
            };
            return Some(
                div()
                    .p_3()
                    .rounded(px(theme::RADIUS_MD))
                    .border_1()
                    .border_color(rgb(theme::accent()))
                    .bg(rgb(theme::surface()))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(heading(t("Review import", "Xem lại dữ liệu nhập")))
                    .child(note(summary_text))
                    .child(controls),
            );
        }
        self.metadata.status.clone().map(|status| {
            note(status)
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
        })
    }
}
