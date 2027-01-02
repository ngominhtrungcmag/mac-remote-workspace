//! Settings for deliberately opened local PTYs; never SSH or snippet replay.
mod store;

use gpui::{
    Context, Div, ParentElement, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
    px, rgb,
};
use std::path::PathBuf;
use workspace_core::terminal::{LocalShell, LocalShellOptions};

use crate::{
    Desktop,
    components::{button, field_error, section_card},
    theme::{self, t},
};

const LOADING: &str = "Local shell preferences are still loading. Retry shortly.";
const INVALID: &str =
    "Choose and save supported local shell settings before opening a local terminal.";

pub(super) struct Screen {
    saved: Option<LocalShellOptions>,
    shell: LocalShell,
    directory: Option<PathBuf>,
    available: Vec<LocalShell>,
    loading: bool,
    busy: bool,
    error: Option<&'static str>,
    notice: Option<&'static str>,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            saved: Some(LocalShellOptions::default()),
            shell: LocalShell::System,
            directory: None,
            available: vec![LocalShell::System],
            loading: false,
            busy: false,
            error: None,
            notice: None,
        }
    }
}

fn label(shell: LocalShell) -> &'static str {
    match shell {
        LocalShell::System => {
            #[cfg(unix)]
            {
                t("Existing default (sh)", "Mặc định hiện tại (sh)")
            }
            #[cfg(windows)]
            {
                t("Existing default (cmd)", "Mặc định hiện tại (cmd)")
            }
        }
        #[cfg(unix)]
        LocalShell::Bash => "Bash",
        #[cfg(unix)]
        LocalShell::Zsh => "Zsh",
    }
}

impl Screen {
    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        let task = cx.background_executor().spawn(async {
            let available: Vec<_> = LocalShell::ALL
                .iter()
                .copied()
                .filter(|choice| choice.available())
                .collect();
            let loaded = store::load();
            let invalid = loaded
                .as_ref()
                .ok()
                .and_then(|options| options.validated().err());
            (available, loaded, invalid)
        });
        cx.spawn(async move |view, cx| {
            let (available, loaded, invalid) = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let state = &mut desktop.settings.local_shell;
                state.loading = false;
                state.available = available;
                match loaded {
                    Ok(options) => {
                        state.shell = options.shell();
                        state.directory = options.directory().map(|path| path.to_owned());
                        state.saved = Some(options);
                        state.error = invalid;
                    }
                    Err(error) => {
                        state.saved = None;
                        state.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            saved: None,
            loading: true,
            ..Default::default()
        }
    }

    pub(super) fn options(&self) -> Result<LocalShellOptions, &'static str> {
        if self.loading {
            return Err(LOADING);
        }
        self.saved.clone().ok_or(INVALID)
    }

    fn draft(&self) -> Result<LocalShellOptions, &'static str> {
        LocalShellOptions::new(self.shell, self.directory.clone())
    }

    fn choose_directory(desktop: &mut Desktop, cx: &mut Context<Desktop>) {
        let state = &mut desktop.settings.local_shell;
        if state.busy || state.loading {
            return;
        }
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            directories: true,
            files: false,
            multiple: false,
            prompt: Some(t("Choose starting folder", "Chọn thư mục bắt đầu").into()),
        });
        state.busy = true;
        state.notice = None;
        cx.spawn(async move |view, cx| {
            let selection = picker.await;
            let _ = view.update(cx, |desktop, cx| {
                let state = &mut desktop.settings.local_shell;
                state.busy = false;
                match selection {
                    Ok(Ok(Some(paths))) if paths.len() == 1 => {
                        match LocalShellOptions::new(state.shell, Some(paths[0].clone())) {
                            Ok(options) => {
                                state.directory = options.directory().map(|path| path.to_owned());
                                state.error = None;
                            }
                            Err(error) => state.error = Some(error),
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => state.error = Some("Could not open the starting-folder picker."),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save(desktop: &mut Desktop, cx: &mut Context<Desktop>) {
        let state = &mut desktop.settings.local_shell;
        if state.busy || state.loading {
            return;
        }
        let options = match state.draft() {
            Ok(options) => options,
            Err(error) => {
                state.error = Some(error);
                cx.notify();
                return;
            }
        };
        state.busy = true;
        state.error = None;
        state.notice = None;
        let task = cx
            .background_executor()
            .spawn(async move { store::save(&options) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let state = &mut desktop.settings.local_shell;
                state.busy = false;
                match result {
                    Ok(options) => {
                        state.shell = options.shell();
                        state.directory = options.directory().map(|path| path.to_owned());
                        state.saved = Some(options);
                        state.notice = Some(t(
                            "Saved for future local terminals.",
                            "Đã lưu cho các terminal cục bộ tiếp theo.",
                        ));
                    }
                    Err(error) => state.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let enabled = !self.loading && !self.busy;
        let saved = self.saved.as_ref();
        let dirty = self.draft().ok().as_ref() != saved;
        let choices =
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(LocalShell::ALL.iter().copied().map(|shell| {
                    let available = self.available.contains(&shell);
                    let title = if available {
                        label(shell).to_owned()
                    } else {
                        format!("{} · {}", label(shell), t("Unavailable", "Không khả dụng"))
                    };
                    button(shell.id(), title, self.shell == shell)
                        .when(enabled && available, |button| {
                            button.on_click(cx.listener(move |this, _, _, cx| {
                                let state = &mut this.settings.local_shell;
                                if !state.busy && !state.loading && state.available.contains(&shell)
                                {
                                    state.shell = shell;
                                    state.error = None;
                                    state.notice = None;
                                    cx.notify();
                                }
                            }))
                        })
                        .when(!available, |button| button.opacity(0.45))
                }));
        let location = self
            .directory
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                t(
                    "Disposable working folder (default)",
                    "Thư mục tạm (mặc định)",
                )
                .into()
            });
        let body = div().flex().flex_col().gap_3()
            .child(t("Shell executable", "Trình thông dịch lệnh"))
            .child(choices)
            .child(t("Starting folder", "Thư mục bắt đầu"))
            .child(div().text_color(rgb(theme::muted())).child(location))
            .child(div().flex().flex_wrap().gap_2()
                .child(button("local-shell-folder", t("Choose folder…", "Chọn thư mục…"), false)
                    .when(enabled, |button| button.on_click(cx.listener(|this, _, _, cx| Self::choose_directory(this, cx)))))
                .child(button("local-shell-disposable", t("Use disposable folder", "Dùng thư mục tạm"), self.directory.is_none())
                    .when(enabled, |button| button.on_click(cx.listener(|this, _, _, cx| {
                        let state = &mut this.settings.local_shell;
                        if !state.busy && !state.loading { state.directory = None; state.notice = None; cx.notify(); }
                    })))))
            .child(button("local-shell-save", t("Save local shell", "Lưu terminal cục bộ"), dirty)
                .when(enabled, |button| button.on_click(cx.listener(|this, _, _, cx| Self::save(this, cx)))))
            .when(self.loading || self.busy, |panel| panel.child(div().text_color(rgb(theme::muted())).child(t("Working…", "Đang xử lý…"))))
            .children(self.error.map(field_error))
            .children(self.notice.map(|text| div().text_color(rgb(theme::status_success())).child(text)))
            .child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(t(
                "Only newly opened local terminals use these settings. Existing sessions, SSH and snippet fallback keep their current context. HOME remains disposable, without inherited user shell configuration or history.",
                "Chỉ terminal cục bộ mở mới dùng cài đặt này. Phiên hiện tại, SSH và phiên lệnh dự phòng giữ nguyên ngữ cảnh. HOME vẫn là thư mục tạm, không kế thừa cấu hình/lịch sử shell người dùng.",
            )));
        section_card(
            t("Local shell", "Terminal cục bộ"),
            Some(t(
                "Per-device settings; saving never starts a terminal.",
                "Cài đặt riêng trên máy; lưu không khởi chạy terminal.",
            )),
            body,
        )
    }
}
