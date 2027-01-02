//! Explicit synthetic preview. No real session is observed or navigated.
use super::{Desktop, Screen, button_sm, key_value_row, t, theme};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, rgb};
use std::time::Instant;
use workspace_core::sftp::cwd_sync::{
    self, Confirmation, Context as CwdContext, Gate, Observation, Source, TerminalState,
};

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    sequence: u64,
    gate: Gate,
    context: Option<CwdContext>,
    result: Option<String>,
}
impl State {
    pub(super) fn clear(&mut self) {
        self.open = false;
        self.gate.cancel();
        self.context = None;
        self.result = None;
    }
    fn begin(&mut self) {
        self.gate = Gate::default();
        self.sequence = self.sequence.wrapping_add(1).max(1);
        self.open = true;
        self.result = None;
        let (context, directory) = cwd_sync::preview_context(self.sequence);
        let now = Instant::now();
        let observation = Observation {
            terminal: context.terminal,
            attachment: context.attachment.expect("fixed fixture attachment"),
            target: context.terminal_target.clone(),
            source: Source::Fixture,
            sequence: self.sequence,
            observed_at: now,
            directory,
        };
        if self.gate.offer(observation, &context, now).is_err() {
            self.result = Some(
                t(
                    "Synthetic review unavailable.",
                    "Không thể tạo xem lại mô phỏng.",
                )
                .into(),
            );
        }
        self.context = Some(context);
    }
    fn confirm(&mut self, stale: bool) {
        let Some(mut context) = self.context.clone() else {
            return;
        };
        // Deliberately demonstrate that a nested/changed terminal is rejected.
        if stale {
            context.terminal_state = TerminalState::Nested;
        }
        let result = match self.gate.confirm(&context, Instant::now()) {
            Ok(Confirmation::Fixture { directory }) => format!(
                "{}: {directory}. {}",
                t(
                    "Would navigate the matching fixture pane",
                    "Sẽ mở ngăn mô phỏng phù hợp"
                ),
                t(
                    "No connection or file operation ran.",
                    "Không thực hiện kết nối hoặc thao tác tệp."
                )
            ),
            Ok(Confirmation::Navigation(_)) => t(
                "Blocked: this demo never permits live navigation.",
                "Đã chặn: mô phỏng không cho phép duyệt thực.",
            )
            .into(),
            Err(_) if stale => t(
                "Refused: the terminal became nested. No file operation ran.",
                "Từ chối: terminal đã vào phiên lồng. Không thực hiện thao tác tệp.",
            )
            .into(),
            Err(_) => t(
                "Review expired or context changed. Start a fresh synthetic preview.",
                "Xem lại đã hết hạn hoặc ngữ cảnh đổi. Mở mô phỏng mới.",
            )
            .into(),
        };
        self.result = Some(result);
    }
}
impl Screen {
    fn cwd_demo_allowed(&self) -> bool {
        !self.transfers
            && !self.remote_loading
            && !self.has_safety_dialog()
            && self.active_transfer_count() == 0
    }
    pub(super) fn cwd_sync_controls(&self, cx: &mut Context<Desktop>) -> Div {
        let allowed = self.cwd_demo_allowed();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface()));
        let start = button_sm(
            "files-cwd-preview",
            if self.cwd_sync.open {
                t("Restart demo", "Chạy lại mô phỏng")
            } else {
                t("Preview safety review", "Xem mô phỏng an toàn")
            },
            false,
        );
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t(
                    "Terminal folder sync · Unavailable",
                    "Đồng bộ thư mục terminal · Chưa hỗ trợ",
                )))
                .child(if allowed {
                    start.on_click(cx.listener(|this, _, _, cx| {
                        if this.tab == super::super::Tab::Files && this.files.cwd_demo_allowed() {
                            this.files.cwd_sync.begin();
                            cx.notify();
                        }
                    }))
                } else {
                    start.opacity(0.45).cursor_default()
                }),
        );
        panel=panel.child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(t("No isolated remote working-directory source is available. Use the Files address and Go manually. No terminal input, prompt parsing, periodic probes or reverse cd action.","Chưa có nguồn thư mục làm việc từ xa được cách ly. Dùng ô đường dẫn và Đi thủ công. Không nhập terminal, phân tích prompt, dò định kỳ hoặc lệnh cd ngược.")));
        if !self.cwd_sync.open {
            return panel;
        }
        let sequence = self.cwd_sync.sequence;
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::prod()))
                        .child(t(
                            "SYNTHETIC DEMO ONLY — no actual host",
                            "CHỈ MÔ PHỎNG — không có máy chủ thật",
                        )),
                )
                .child(
                    button_sm("files-cwd-close", t("Close demo", "Đóng mô phỏng"), false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if this.files.cwd_sync.sequence == sequence {
                                this.files.cwd_sync.clear();
                                cx.notify();
                            }
                        }),
                    ),
                ),
        );
        if let Some(review) = self.cwd_sync.gate.pending() {
            let context = review.context();
            let target = &context.files_target;
            panel=panel.child(key_value_row(t("Demo terminal / pane","Terminal / ngăn mô phỏng"),format!("{} / {}",context.terminal.session,context.files.generation),true)).child(key_value_row(t("Demo host / account","Máy chủ / tài khoản mô phỏng"),format!("{}@{}:{}",target.username,target.endpoint.address,target.endpoint.port),true)).child(key_value_row(t("Environment / route","Môi trường / tuyến"),"Development / fixture route",false)).child(key_value_row(t("Current folder","Thư mục hiện tại"),context.current_directory.clone(),true)).child(key_value_row(t("Proposed folder","Thư mục đề xuất"),review.directory().to_owned(),true)).child(div().text_size(px(11.)).text_color(rgb(theme::muted())).child(t("Review expires after 15 seconds. Demo buttons never navigate your Files pane.","Xem lại hết hạn sau 15 giây. Nút mô phỏng không duyệt ngăn Files thật.")));
            let mut actions = div().flex().flex_wrap().gap_2();
            for (label, id, nested) in [
                (
                    t("Confirm simulated folder", "Xác nhận thư mục mô phỏng"),
                    "files-cwd-confirm",
                    false,
                ),
                (
                    t("Simulate nested session", "Mô phỏng phiên lồng"),
                    "files-cwd-nested",
                    true,
                ),
            ] {
                let mut btn = button_sm(id, label, !nested);
                if allowed {
                    btn = btn.on_click(cx.listener(move |this, _, _, cx| {
                        if this.tab == super::super::Tab::Files
                            && this.files.cwd_demo_allowed()
                            && this.files.cwd_sync.open
                            && this.files.cwd_sync.sequence == sequence
                        {
                            this.files.cwd_sync.confirm(nested);
                            cx.notify();
                        }
                    }));
                } else {
                    btn = btn.opacity(0.45).cursor_default();
                }
                actions = actions.child(btn);
            }
            panel = panel.child(actions);
        }
        if let Some(result) = &self.cwd_sync.result {
            panel = panel.child(div().text_size(px(12.)).child(result.clone()));
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demo_is_one_shot_refuses_nested_and_clears_without_live_state() {
        let mut state = State::default();
        state.begin();
        assert_eq!(
            state.gate.pending().unwrap().context().source,
            Source::Fixture
        );
        state.confirm(true);
        assert!(state.gate.pending().is_none());
        assert!(state.result.is_some());
        state.clear();
        assert!(!state.open);
        assert!(state.context.is_none());
        assert!(state.result.is_none());
        state.begin();
        state.confirm(false);
        assert!(state.gate.pending().is_none());
        assert!(state.result.is_some());
    }
}
