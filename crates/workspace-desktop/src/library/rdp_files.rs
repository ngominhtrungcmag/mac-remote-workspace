use super::{Desktop, Host, button, t};
use crate::Tab;
use gpui::{Context, Div, PathPromptOptions, PromptButton, PromptLevel, Window, div, prelude::*};
use workspace_core::rdp::{
    Endpoint,
    files::{self, Error},
};

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    pub(super) busy: bool,
    pub(super) notice: Option<&'static str>,
}

pub(super) fn controls(state: &State, selected: Option<&Host>, cx: &mut Context<Desktop>) -> Div {
    if state.busy {
        return div()
            .text_sm()
            .child(t("Processing .rdp…", "Đang xử lý tệp .rdp…"));
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            button("rdp-import", t("Import .rdp", "Nhập .rdp"), false)
                .border_0()
                .justify_start()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.library.files.open = false;
                    choose_import(this, window, cx);
                    cx.notify();
                })),
        )
        .when_some(selected, |row, pc| {
            let id = pc.id.clone();
            row.child(
                button("rdp-export", t("Export .rdp", "Xuất .rdp"), false)
                    .border_0()
                    .justify_start()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.library.files.open = false;
                        choose_export(this, &id, window, cx);
                        cx.notify();
                    })),
            )
        })
}

fn message(error: Error) -> &'static str {
    match error {
        Error::Invalid => t(
            "Choose a valid .rdp file with one PC address (UTF-8 or UTF-16LE with BOM).",
            "Chọn tệp .rdp hợp lệ với một địa chỉ máy tính (UTF-8 hoặc UTF-16LE có BOM).",
        ),
        Error::Unsupported => t(
            "Unsupported or unsafe .rdp settings. Choose an endpoint-only file.",
            "Tệp .rdp chứa tùy chọn không hỗ trợ hoặc không an toàn. Chọn tệp chỉ chứa địa chỉ và cổng.",
        ),
        Error::TooLarge => t(
            "The .rdp file exceeds 64 KiB, 128 lines or 512 bytes per line.",
            "Tệp .rdp vượt quá 64 KiB, 128 dòng hoặc 512 byte mỗi dòng.",
        ),
        Error::Exists => t(
            "File already exists. Export again with a new name.",
            "Tệp đã tồn tại. Hãy xuất lại với tên mới.",
        ),
        Error::Io => t(
            "Couldn’t access the .rdp file. Check the location and permissions.",
            "Không thể truy cập tệp .rdp. Kiểm tra vị trí và quyền truy cập.",
        ),
    }
}

fn begin(this: &mut Desktop, cx: &mut Context<Desktop>) -> bool {
    if this.library.files.busy || this.home.inventory_busy() {
        return false;
    }
    this.library.files = State {
        open: false,
        busy: true,
        notice: None,
    };
    cx.notify();
    true
}

fn choose_import(this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>) {
    if !begin(this, cx) {
        return;
    }
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(t("Review .rdp", "Xem trước .rdp").into()),
    });
    let executor = cx.background_executor().clone();
    cx.spawn_in(window, async move |view, cx| {
        let result = match picker.await {
            Ok(Ok(Some(paths))) if paths.len() == 1 => {
                executor
                    .spawn(async move { files::read(&paths[0]).map(Some) })
                    .await
            }
            Ok(Ok(None)) => Ok(None),
            _ => Err(Error::Io),
        };
        let _ = view.update_in(cx, |this, window, cx| {
            this.library.files.busy = false;
            match result {
                Ok(Some(endpoint)) => {
                    if this.tab == Tab::Library {
                        this.select(Tab::Home, window, cx);
                        if this.home.preview_rdp_file(endpoint, window, cx) {
                            cx.notify();
                            return;
                        }
                        this.select(Tab::Library, window, cx);
                    }
                    this.library.files.notice = Some(t(
                        "Import canceled. Close other edits and choose the file again.",
                        "Đã hủy nhập. Đóng các mục đang sửa và chọn lại tệp.",
                    ));
                }
                Ok(None) => (),
                Err(error) => this.library.files.notice = Some(message(error)),
            }
            cx.notify();
        });
    })
    .detach();
}

fn choose_export(this: &mut Desktop, id: &str, window: &mut Window, cx: &mut Context<Desktop>) {
    let Some(pc) = this.home.rdp_hosts().find(|pc| pc.id == id) else {
        return;
    };
    let Ok(endpoint) = Endpoint::new(&pc.profile.address, pc.profile.port) else {
        this.library.files.notice = Some(t(
            "Check the saved PC address and port.",
            "Kiểm tra địa chỉ và cổng đã lưu.",
        ));
        cx.notify();
        return;
    };
    let preview = super::endpoint(pc);
    let Some(directory) = dirs::document_dir().or_else(dirs::home_dir) else {
        this.library.files.notice = Some(message(Error::Io));
        cx.notify();
        return;
    };
    if !begin(this, cx) {
        return;
    }
    let answer = window.prompt(
        PromptLevel::Warning,
        &preview,
        Some(t(
            "Export only this address and port with sharing disabled? Choose a new .rdp filename.",
            "Chỉ xuất địa chỉ và cổng này, tắt chia sẻ? Chọn tên tệp .rdp mới.",
        )),
        &[
            PromptButton::cancel(t("Cancel", "Hủy")),
            PromptButton::ok(t("Export .rdp", "Xuất .rdp")),
        ],
        cx,
    );
    let executor = cx.background_executor().clone();
    cx.spawn_in(window, async move |view, cx| {
        let result = if answer.await == Ok(1) {
            let Ok(picker) = view.update_in(cx, |_, _, cx| {
                cx.prompt_for_new_path(&directory, Some("remote-desktop.rdp"))
            }) else {
                return;
            };
            match picker.await {
                Ok(Ok(Some(path))) => {
                    executor
                        .spawn(async move { files::export(&path, &endpoint).map(|_| true) })
                        .await
                }
                Ok(Ok(None)) => Ok(false),
                _ => Err(Error::Io),
            }
        } else {
            Ok(false)
        };
        let _ = view.update_in(cx, |this, _, cx| {
            this.library.files.busy = false;
            this.library.files.notice = match result {
                Ok(true) => Some(t(
                    "Saved .rdp without credentials.",
                    "Đã lưu tệp .rdp không chứa thông tin đăng nhập.",
                )),
                Ok(false) => None,
                Err(error) => Some(message(error)),
            };
            cx.notify();
        });
    })
    .detach();
}
