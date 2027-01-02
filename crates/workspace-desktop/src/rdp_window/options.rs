use super::*;
use crate::rdp_session::{ADAPTIVE_QUALITY, LOST, MICROPHONE, OFFLINE, TIMEOUT};
use zeroize::Zeroizing;

pub(super) const AUDIO: u8 = 2;
pub(super) const H264: u8 = 8;

#[derive(Default)]
pub(super) struct Options {
    pub folder: Option<std::path::PathBuf>,
    picker: Option<Task<()>>,
    pub flags: u8,
    channel_draft: Option<u8>,
    pub print_job: Option<Zeroizing<Vec<u8>>>,
    print_busy: bool,
    pub auto: bool,
    confirming_mic: bool,
    pub account: Option<Credentials>,
    pub attempt: u8,
    pub pending: Option<Task<()>>,
    pub dual: bool,
    pub clipboard: clipboard::Clipboard,
    open: bool,
    pub(super) popover: bool,
    devices_expanded: bool,
}

impl Options {
    pub(super) fn dismiss_popover(&mut self) {
        self.popover = false;
        self.channel_draft = None;
        self.confirming_mic = false;
        self.devices_expanded = false;
    }
    fn toggle_channel(&mut self, bit: u8) {
        let flags = self.channel_draft.unwrap_or(self.flags) ^ bit;
        self.channel_draft = (flags != self.flags).then_some(flags);
    }
    pub(super) fn microphone(&self) -> bool {
        self.flags & MICROPHONE != 0
    }
    pub(super) fn begin_connection(&mut self, consent: bool) {
        self.dismiss_popover();
        self.flags &= !MICROPHONE;
        if consent {
            self.clear_retry();
            self.auto = false;
            self.flags |= MICROPHONE;
        }
    }
    pub(super) fn can_retry(&self) -> bool {
        self.auto && !self.microphone() && self.folder.is_none()
    }
    pub(super) fn deactivate(&mut self) {
        self.dismiss_popover();
        self.picker = None;
    }
    pub fn clear_retry(&mut self) {
        self.account = None;
        self.attempt = 0;
        self.pending = None;
    }
    pub fn reset(&mut self) {
        self.begin_connection(false);
        self.flags &= !PRINT_OPTION;
        self.print_job = None;
        self.print_busy = false;
        self.clear_retry();
        self.clipboard = Default::default();
        self.flags &= !1;
        self.dual = false;
        self.open = false;
        self.folder = None;
        self.picker = None;
    }
}

fn section(label: &'static str) -> Div {
    div()
        .pt_2()
        .px_2()
        .text_size(px(12.))
        .text_color(rgb(theme::muted()))
        .child(label)
}

fn switch(id: &'static str, label: &'static str, enabled: bool) -> Stateful<Div> {
    button(id, label, false)
        .w_full()
        .justify_between()
        .border_0()
        .px_2()
        .py_1()
        .child(
            div()
                .flex()
                .items_center()
                .w(px(32.))
                .h(px(19.))
                .p(px(2.))
                .rounded_full()
                .bg(rgb(if enabled { theme::BLUE } else { theme::muted() }))
                .when(enabled, |track| track.justify_end())
                .child(div().size(px(15.)).rounded_full().bg(rgb(0xffffff))),
        )
}

fn retry_delay(stage: Stage, message: &str, attempt: u8) -> Option<u64> {
    let interrupted = stage == Stage::Live && message == LOST;
    let unavailable =
        stage == Stage::Connecting && attempt > 0 && matches!(message, OFFLINE | TIMEOUT);
    (interrupted || unavailable)
        .then(|| [2, 5, 10].get(attempt as usize).copied())
        .flatten()
}

impl Desktop {
    fn dismiss_job(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.options.print_job.take().is_some() {
            self.options.print_busy = false;
            self.send(RemoteInput::ReleasePrint, window, cx);
            cx.notify();
        }
    }

    pub(super) fn remember_mode(&self) {
        if let Some(session) = &self.session {
            session.send(RemoteInput::DisplayMode {
                fit: self.fit.enabled,
                retina: self.fit.retina,
            });
        }
    }
    pub(super) fn handle_failure(
        &mut self,
        message: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.options.can_retry()
            && self.gateway.route().is_none()
            && self.options.account.is_some()
            && let Some(delay) = retry_delay(self.stage, message, self.options.attempt)
        {
            let attempt = self.options.attempt + 1;
            let account = self.options.account.take();
            self.stop(
                t("Network lost. Retrying…", "Mất mạng. Đang thử lại…"),
                window,
                cx,
            );
            self.options.account = account;
            self.options.attempt = attempt;
            self.options.pending = Some(cx.spawn_in(window, async move |view, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(delay))
                    .await;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.options.attempt == attempt && this.options.pending.is_some() {
                        this.start(window, cx);
                    }
                });
            }));
        } else {
            self.stop(message, window, cx);
        }
    }

    #[allow(unsafe_code, reason = "Main-thread PDF print review bridge")]
    pub(super) fn options_bar(
        &self,
        bar: gpui::Div,
        live: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let bar = bar.when(self.options.microphone(), |bar| {
            bar.child(
                div()
                    .text_color(rgb(theme::status_danger()))
                    .child(t("Mic sharing requested", "Đã yêu cầu chia sẻ mic")),
            )
            .child(
                button(
                    "rdp-mic-stop",
                    t("Stop & disconnect", "Dừng và ngắt kết nối"),
                    false,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.options.microphone() {
                        this.stop(
                            t("Microphone sharing stopped.", "Đã dừng chia sẻ mic."),
                            window,
                            cx,
                        );
                    }
                })),
            )
        });
        if self.stage == Stage::Login && !self.options.microphone() {
            if self.options.confirming_mic {
                return bar.child(t(
                    "This PC can listen until you disconnect or switch tabs. Auto reconnect will turn off.",
                    "Máy này có thể nghe đến khi ngắt kết nối hoặc đổi thẻ. Tự kết nối lại sẽ tắt.",
                ))
                .child(button("rdp-mic-cancel", t("Keep off", "Không chia sẻ"), false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.options.confirming_mic = false;
                        cx.notify();
                    })))
                .child(button("rdp-mic-confirm", t("Share for this session", "Chia sẻ cho phiên này"), true)
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.selected && this.stage == Stage::Login && this.options.confirming_mic {
                            this.take_password(cx).zeroize();
                            this.start_connection(true, window, cx);
                        }
                    })));
            }
            let direct = self.options.folder.is_none() && self.gateway.route().is_none();
            let flags = self.options.channel_draft.unwrap_or(self.options.flags);
            let mut row = bar.child(section(t("Connection", "Kết nối")))
                .child(div().px_2().text_size(px(12.)).text_color(rgb(theme::muted())).child(t(
                    "Clipboard, microphone, printer and sharing are opt-in for this connection and clear on disconnect.",
                    "Bộ nhớ tạm, mic, máy in và chia sẻ cần bật riêng cho kết nối này và được bỏ khi ngắt kết nối.")))
                .when(direct, |bar| {
                let auto = switch("rdp-auto",t("Auto reconnect","Tự kết nối lại"),self.options.auto)
                    .tooltip(|_,cx|text_tooltip(t(
                        "Keep credentials in memory for up to three network retries.",
                        "Giữ tài khoản trong bộ nhớ phiên để thử lại tối đa ba lần khi mất mạng."
                    ),cx))
                    .on_click(cx.listener(|this,_,_,cx|{
                        this.options.auto = !this.options.auto;
                        cx.notify();
                    }));
                bar.child(auto)
            });
            for (bit, id, label) in [
                (1, "rdp-clip", t("Clipboard", "Bảng nhớ")),
                (AUDIO, "rdp-audio", t("Audio", "Âm thanh")),
                (H264, "rdp-avc", "H.264"),
                (
                    ADAPTIVE_QUALITY,
                    "rdp-adaptive",
                    t("Adaptive quality", "Chất lượng tự động"),
                ),
                (PRINT_OPTION, "rdp-print", t("PDF printer", "Máy in PDF")),
            ] {
                if bit == H264 {
                    row = row.child(section(t("Display", "Hiển thị")));
                }
                if bit == PRINT_OPTION {
                    // Both channels are negotiated before authentication. Keep them
                    // available on explicit request without showing live controls.
                    let expanded = self.options.devices_expanded;
                    row = row.child(
                        button(
                            "rdp-device-options",
                            if expanded {
                                t("Printer & microphone ▴", "Máy in và mic ▴")
                            } else if flags & PRINT_OPTION != 0 {
                                t("PDF printer on · Microphone ▾", "Đã bật máy in PDF · Mic ▾")
                            } else {
                                t("Set up printer & microphone ▾", "Thiết lập máy in và mic ▾")
                            },
                            false,
                        )
                        .border_0()
                        .px_2()
                        .justify_start()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.options.devices_expanded = !this.options.devices_expanded;
                            cx.notify();
                        })),
                    );
                    if !expanded {
                        continue;
                    }
                }
                let hint = if bit == 1 {
                    t(
                        "Per-connection clipboard. Reconnect before sign-in; automatic text requires separate consent.",
                        "Bộ nhớ tạm riêng cho mỗi kết nối. Kết nối lại trước đăng nhập; tự đồng bộ chữ cần xác nhận riêng.",
                    )
                } else if bit == PRINT_OPTION {
                    t(
                        "Per-connection printer. Requires Microsoft Print to PDF. Review each job locally (8 MiB maximum).",
                        "Máy in riêng cho mỗi kết nối. Cần Microsoft Print to PDF. Xác nhận từng tài liệu cục bộ (tối đa 8 MiB).",
                    )
                } else if bit == ADAPTIVE_QUALITY {
                    t(
                        "Let supported servers adjust quality using RDP network measurements. Reopens the connection.",
                        "Cho phép máy chủ hỗ trợ điều chỉnh chất lượng theo số đo mạng RDP. Kết nối sẽ mở lại.",
                    )
                } else {
                    t(
                        "Reopens the secure connection before sign-in.",
                        "Mở lại kết nối bảo mật trước khi đăng nhập.",
                    )
                };
                row = row.child(
                    switch(id, label, flags & bit != 0)
                        .tooltip(move |_, cx| text_tooltip(hint, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.selected || this.stage != Stage::Login || !this.options.popover
                            {
                                return;
                            }
                            this.options.toggle_channel(bit);
                            cx.notify();
                        })),
                );
            }
            if self.options.channel_draft.is_some() {
                return row.child(div().text_sm().text_color(rgb(theme::muted())).child(t(
                    "Applying these changes reconnects once and clears the password. Esc discards them.",
                    "Áp dụng thay đổi sẽ kết nối lại một lần và xóa mật khẩu đã nhập. Nhấn Esc để bỏ thay đổi.",
                )))
                .child(button("rdp-apply-channels", t("Apply and reconnect", "Áp dụng và kết nối lại"), true)
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.selected && this.stage == Stage::Login && !this.accounts.busy()
                            && let Some(flags) = this.options.channel_draft.take() {
                            this.options.flags = flags;
                            this.take_password(cx).zeroize();
                            this.session = None;
                            this.reader = None;
                            this.start(window, cx);
                        }
                    })));
            }
            row = row.when(self.options.devices_expanded, |row| {
                row.child(
                    switch("rdp-mic", t("Share microphone…", "Chia sẻ mic…"), false).on_click(
                        cx.listener(|this, _, _, cx| {
                            if this.selected
                                && this.stage == Stage::Login
                                && !this.options.microphone()
                            {
                                this.options.confirming_mic = true;
                                cx.notify();
                            }
                        }),
                    ),
                )
            });
            return row.child(
                switch(
                    "rdp-folder",
                    if self.options.folder.is_some() {
                        t("Remove share", "Bỏ chia sẻ")
                    } else {
                        t("Share read-only…", "Chia sẻ chỉ đọc…")
                    },
                    self.options.folder.is_some(),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.options.folder.take().is_some() {
                        this.take_password(cx).zeroize();
                        this.start(window, cx);
                        return;
                    }
                    let generation = this.generation.0;
                    let request = cx.prompt_for_paths(gpui::PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some(
                            t(
                                "Share read-only copy (64 MiB max)",
                                "Chia sẻ bản sao chỉ đọc (tối đa 64 MiB)",
                            )
                            .into(),
                        ),
                    });
                    this.options.picker = Some(cx.spawn_in(window, async move |view, cx| {
                        if let Ok(Ok(Some(paths))) = request.await
                            && let Some(path) = paths.into_iter().next()
                        {
                            let _ = view.update_in(cx, |this, window, cx| {
                                if this.selected
                                    && this.stage == Stage::Login
                                    && this.generation.is_current(generation)
                                {
                                    this.options.folder = Some(path);
                                    this.options.auto = false;
                                    this.take_password(cx).zeroize();
                                    this.start(window, cx);
                                }
                            });
                        }
                    }));
                })),
            );
        }
        let bar = if live && let Some(job) = &self.options.print_job {
            let generation = self.generation.0;
            let mut row = bar.child(if job.is_empty() {
                t(
                    "Rejected: PDF only, up to 8 MiB",
                    "Đã từ chối: chỉ PDF tối đa 8 MiB",
                )
            } else if self.options.print_busy {
                t("Print panel busy", "Hộp thoại in đang bận")
            } else {
                t("Remote PDF ready", "Đã nhận PDF từ xa")
            });
            if !job.is_empty() && !self.view_only {
                row = row.child(
                    button("rdp-review-pdf", t("Review & print…", "Xem và in…"), true).on_click(
                        cx.listener(move |this, event, window, cx| {
                            if !keyboard_menu_click(event)
                                || !window.is_window_active()
                                || !this.selected
                                || this.view_only
                                || !this.generation.is_current(generation)
                                || this.stage != Stage::Live
                            {
                                return;
                            }
                            this.release(window, cx);
                            let Some(job) =
                                this.options.print_job.as_ref().filter(|j| !j.is_empty())
                            else {
                                return;
                            };
                            unsafe extern "C" {
                                fn rw_review_pdf(bytes: *const u8, length: usize) -> i32;
                            }
                            // SAFETY: the main-thread bridge copies the slice before returning.
                            if unsafe { rw_review_pdf(job.as_ptr(), job.len()) } == 0 {
                                this.options.print_busy = true;
                            } else {
                                this.dismiss_job(window, cx);
                            }
                            cx.notify();
                        }),
                    ),
                );
            }
            row.child(
                button("rdp-discard-pdf", t("Discard", "Bỏ qua"), false).on_click(cx.listener(
                    move |this, event, window, cx| {
                        if this.selected
                            && this.generation.is_current(generation)
                            && keyboard_menu_click(event)
                        {
                            this.dismiss_job(window, cx);
                        }
                    },
                )),
            )
        } else {
            bar
        };
        if !live
            || self.view_only
            || self.frame.is_none()
            || (!self.options.dual && self.options.flags & 1 == 0)
        {
            return bar;
        }
        let mut row = bar.child(
            button(
                "rdp-tools",
                if self.options.clipboard.auto {
                    t("More · Auto text ↔", "Thêm · Tự đồng bộ chữ ↔")
                } else {
                    t("More", "Thêm")
                },
                self.options.open,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.release(window, cx);
                this.options.open = !this.options.open;
                cx.notify();
            })),
        );
        if !self.options.open {
            return row;
        }
        if self.options.dual {
            for (dual, id, label) in [
                (true, "rdp-dual", t("2 displays", "2 màn hình")),
                (false, "rdp-single", t("1 display", "1 màn hình")),
            ] {
                row = row.child(button(id, label, false).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.release(window, cx);
                        this.close_screen(cx);
                        if !this.input_ready(window) || !this.options.dual {
                            return;
                        }
                        this.fit.enabled = false;
                        this.remember_mode();
                        this.fit.cancel_pending();
                        this.fit.requested = None;
                        let (width, height) = this.resolution;
                        let input = if dual {
                            RemoteInput::Dual {
                                width: 1280,
                                height: 800,
                            }
                        } else {
                            RemoteInput::Resize { width, height }
                        };
                        this.screens.requested = this.send(input, window, cx) && dual;
                        this.options.dismiss_popover();
                        window.focus(&this.focus);
                        cx.notify();
                    },
                )));
            }
            row = self.screen_control(row, window, cx);
        }
        if self.options.flags & 1 != 0 {
            row = self.clipboard_bar(row, cx);
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channel_edits_are_batched_and_discarded_on_dismissal() {
        let mut options = Options {
            flags: AUDIO,
            ..Default::default()
        };
        options.toggle_channel(1);
        options.toggle_channel(H264);
        assert_eq!(options.flags, AUDIO);
        assert_eq!(options.channel_draft, Some(AUDIO | 1 | H264));
        options.dismiss_popover();
        assert_eq!(options.channel_draft, None);
        assert_eq!(options.flags, AUDIO);
        options.toggle_channel(PRINT_OPTION);
        options.toggle_channel(PRINT_OPTION);
        assert_eq!(options.channel_draft, None);
    }

    #[test]
    fn closing_options_discards_pending_consent_without_changing_channels() {
        let mut options = Options {
            popover: true,
            confirming_mic: true,
            devices_expanded: true,
            flags: AUDIO,
            ..Default::default()
        };
        options.dismiss_popover();
        assert!(!options.popover && !options.confirming_mic && !options.devices_expanded);
        assert_eq!(options.flags, AUDIO);
    }
    #[test]
    fn mic_consent_expires_on_stop_or_a_new_connection() {
        let mut options = Options::default();
        assert!(!options.microphone());
        options.flags = 11;
        options.auto = true;
        options.attempt = 2;
        options.begin_connection(true);
        assert_eq!(options.flags, 43);
        assert!(!options.auto);
        assert_eq!(options.attempt, 0);
        options.auto = true;
        assert!(!options.can_retry());
        options.begin_connection(false);
        assert_eq!(options.flags, 11);
        options.begin_connection(true);
        options.reset();
        assert_eq!(options.flags, AUDIO | H264);
        assert!(!options.can_retry());
    }
    #[test]
    fn printer_is_opt_in_for_each_connection() {
        let mut options = Options::default();
        assert_eq!(options.flags & PRINT_OPTION, 0);
        options.flags |= PRINT_OPTION;
        options.print_job = Some(Zeroizing::new(b"%PDF-".to_vec()));
        options.reset();
        assert_eq!(options.flags & PRINT_OPTION, 0);
        assert!(options.print_job.is_none());
    }

    #[test]
    fn session_reset_revokes_clipboard_permission_only() {
        let mut options = Options::default();
        assert_eq!(options.flags & 1, 0);
        options.flags = 11;
        options.reset();
        assert_eq!(options.flags, 10);
    }
    #[test]
    fn disconnect_clears_one_time_resources_but_retains_audio_display_preferences() {
        let mut options = Options {
            flags: 1 | AUDIO | H264 | MICROPHONE | PRINT_OPTION | ADAPTIVE_QUALITY,
            folder: Some(std::path::PathBuf::from("/synthetic/share")),
            dual: true,
            print_job: Some(Zeroizing::new(b"%PDF-".to_vec())),
            ..Default::default()
        };
        options.clipboard.auto = true;
        options.reset();
        assert_eq!(options.flags, AUDIO | H264 | ADAPTIVE_QUALITY);
        assert!(options.folder.is_none());
        assert!(!options.dual && !options.clipboard.auto && !options.microphone());
        assert!(
            options.print_job.is_none() && options.account.is_none() && options.pending.is_none()
        );
    }

    #[test]
    fn only_transient_transport_failures_can_retry() {
        assert_eq!(retry_delay(Stage::Live, LOST, 0), Some(2));
        assert_eq!(retry_delay(Stage::Connecting, OFFLINE, 1), Some(5));
        assert_eq!(retry_delay(Stage::Connecting, TIMEOUT, 2), Some(10));
        assert_eq!(retry_delay(Stage::Connecting, OFFLINE, 3), None);
        assert_eq!(retry_delay(Stage::Connecting, OFFLINE, 0), None);
        assert_eq!(retry_delay(Stage::SigningIn, LOST, 1), None);
        assert_eq!(retry_delay(Stage::Live, "authentication failed", 0), None);
        assert_eq!(
            retry_delay(Stage::Connecting, "certificate changed", 1),
            None
        );
    }
}
