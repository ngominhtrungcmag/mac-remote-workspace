use super::*;
use crate::rdp_session::{FileShare, Share};
use gpui::{ExternalPaths, PromptButton, PromptLevel};
use workspace_core::rdp::snapshot::{MAX_DROP_FILES, Selection};

#[derive(Default)]
pub(super) struct Drops {
    task: Option<Task<()>>,
    note: Option<&'static str>,
    pub(super) shared: bool,
    pub(super) approved_names: Vec<String>,
}

impl Drops {
    pub(super) fn cancel(&mut self) {
        self.task = None;
        self.note = None;
    }

    pub(super) fn begin(&mut self, share: &Option<Share>) {
        self.cancel();
        self.shared = matches!(share, Some(Share::Files(_)));
        self.approved_names = match share {
            Some(Share::Files(files)) => files.names().to_vec(),
            _ => Vec::new(),
        };
    }
}

fn eligible(selected: bool, stage: Stage, view_only: bool) -> bool {
    selected && !view_only && matches!(stage, Stage::Login | Stage::Live)
}

fn invalid_drop() -> &'static str {
    t(
        "Drop 1–16 visible files with distinct names, up to 64 MiB total. No folders or links.",
        "Thả 1–16 tệp không ẩn, khác tên, tổng tối đa 64 MiB. Không nhận thư mục hoặc liên kết.",
    )
}

impl Desktop {
    pub(super) fn drop_options(
        &self,
        bar: Div,
        live: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        // A prepared share belongs to exactly one helper. Changing channels would discard it.
        if self.drops.shared && self.stage == Stage::Login {
            return bar.child(
                button(
                    "remove-dropped-files",
                    t("Remove share and reconnect", "Bỏ chia sẻ và kết nối lại"),
                    false,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.drops.shared && this.stage == Stage::Login {
                        this.clear_connection(cx, Some(window));
                        this.start(window, cx);
                    }
                })),
            );
        }
        self.options_bar(bar, live, window, cx)
    }

    pub(super) fn drop_notice(&self) -> Option<Div> {
        let notice = div().px_4().py_1().bg(rgb(theme::surface()));
        if self.drops.shared {
            return Some(notice.child(div().child(t(
                r"Read-only files · After sign-in, open \\tsclient\Share in Windows Explorer. Disconnect to stop sharing.",
                r"Tệp chỉ đọc · Sau khi đăng nhập, mở \\tsclient\Share trong Windows Explorer. Ngắt kết nối để dừng chia sẻ.",
            ))).children(self.drops.note));
        }
        let note =
            self.drops.note.or_else(|| {
                (self.stage == Stage::Live && !self.view_only).then(|| t(
                "Drop Finder files here to share read-only. Approval and reconnect required.",
                "Thả tệp Finder vào đây để chia sẻ chỉ đọc. Cần xác nhận và kết nối lại.",
            ))
            })?;
        Some(notice.child(note))
    }

    pub(super) fn drop_files(
        &mut self,
        drop: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.share_paths(drop.paths().to_vec(), window, cx);
    }

    pub(super) fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let generation = self.generation.0;
        let stage = self.stage;
        let request = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("Review files", "Xem lại tệp").into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(Ok(Some(paths))) = request.await {
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.generation.is_current(generation) && this.stage == stage {
                        this.share_paths(paths, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn share_paths(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !eligible(self.selected, self.stage, self.view_only) || self.drops.task.is_some() {
            return;
        }
        self.release(window, cx);
        if !(1..=MAX_DROP_FILES).contains(&paths.len()) {
            self.drops.note = Some(invalid_drop());
            cx.notify();
            return;
        }
        let generation = self.generation.0;
        let stage = self.stage;
        self.drops.note = Some(t("Checking files…", "Đang kiểm tra tệp…"));
        let inspect = cx
            .background_executor()
            .spawn(async move { Selection::inspect(&paths) });
        self.drops.task = Some(cx.spawn_in(window, async move |view, cx| {
            let current = |this: &Desktop| this.generation.is_current(generation)
                && this.stage == stage && eligible(this.selected, this.stage, this.view_only);
            let files = inspect.await;
            let Ok(Some((files, answer))) = view.update_in(cx, |this, window, cx| {
                if !current(this) {
                    this.drops.cancel();
                    cx.notify();
                    return None;
                }
                let Ok(files) = files else {
                    this.drops.cancel();
                    this.drops.note = Some(invalid_drop());
                    cx.notify();
                    return None;
                };
                let title = format!("{} {}?", t("Share read-only copies with", "Chia sẻ bản sao chỉ đọc với"), this.endpoint);
                let detail = format!("{}\n\n{}", t(
                    r"This reconnects, replaces any current share and requires sign-in again. The PC can read and retain these files via \\tsclient\Share. Copy them manually in Explorer.",
                    r"Kết nối sẽ mở lại, thay chia sẻ hiện tại và yêu cầu đăng nhập lại. Máy đích có thể đọc và lưu các tệp qua \\tsclient\Share. Hãy sao chép thủ công trong Explorer."),
                    files.names().collect::<Vec<_>>().join("\n"));
                let answer = window.prompt(PromptLevel::Warning, &title, Some(&detail), &[
                    PromptButton::cancel(t("Cancel", "Hủy")),
                    PromptButton::ok(t("Share and reconnect", "Chia sẻ và kết nối lại")),
                ], cx);
                Some((files, answer))
            }) else { return };
            let approved = answer.await == Ok(1);
            if view.update_in(cx, |this, _, cx| {
                let proceed = approved && current(this);
                if proceed {
                    this.drops.note = Some(t("Preparing read-only copies…", "Đang tạo bản sao chỉ đọc…"));
                } else { this.drops.cancel(); }
                cx.notify();
                proceed
            }).ok() != Some(true) { return; }
            let prepared = cx.background_executor().spawn(async move { FileShare::prepare(files) }).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.drops.cancel();
                cx.notify();
                if !current(this) { return; }
                let Ok(share) = prepared else {
                    this.drops.note = Some(t("Could not copy files. Check for changes or name conflicts and drop again.",
                        "Không thể sao chép. Kiểm tra thay đổi hoặc trùng tên và thả lại."));
                    return;
                };
                this.release(window, cx);
                if !current(this) { return; }
                this.clear_connection(cx, Some(window));
                this.options.auto = false;
                this.start_with_share(Some(Share::Files(share)), window, cx);
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_helper_clears_previous_approved_name_metadata() {
        let mut drops = Drops {
            shared: true,
            approved_names: vec!["synthetic-a.txt".into(), "synthetic-b.txt".into()],
            ..Default::default()
        };
        drops.begin(&None);
        assert!(!drops.shared && drops.approved_names.is_empty());
    }

    #[test]
    fn drops_require_selected_interactive_login_or_live_tab() {
        for stage in [Stage::Login, Stage::Live] {
            assert!(eligible(true, stage, false));
            assert!(!eligible(false, stage, false));
            assert!(!eligible(true, stage, true));
        }
        for stage in [
            Stage::Connecting,
            Stage::Verify,
            Stage::GatewayLogin,
            Stage::SigningIn,
            Stage::Stopped("closed"),
        ] {
            assert!(!eligible(true, stage, false));
        }
    }
}
