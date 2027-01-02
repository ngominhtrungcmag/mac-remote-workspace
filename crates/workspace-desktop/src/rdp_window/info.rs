//! Session facts displayed above the remote surface while the inspector is open.
use std::time::{Duration, Instant};

use gpui::{
    ClipboardItem, Context, Div, FocusHandle, FontWeight, Stateful, Task, Window, div, prelude::*,
    px, rgb,
};

use super::{Desktop, Stage, button, t, text_tooltip, theme};
use crate::{
    components::{ShellIcon, callout_box, status_pill},
    rdp_capabilities::{
        self as capabilities, LocalState, Observations, Phase, RequestState, Requests, Snapshot,
    },
};

// Bounded rolling window of approximately two seconds, with no per-frame allocation.
const FRAME_BUCKETS: usize = 20;
const BUCKET_MILLIS: u64 = 100;
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Default)]
struct FrameBucket {
    index: u64,
    count: u64,
}

struct FrameTraffic {
    connected_at: Instant,
    buckets: [FrameBucket; FRAME_BUCKETS],
}

impl FrameTraffic {
    fn new(connected_at: Instant) -> Self {
        Self {
            connected_at,
            buckets: [FrameBucket::default(); FRAME_BUCKETS],
        }
    }

    fn bucket_index(elapsed: Duration) -> u64 {
        (elapsed.as_millis() / u128::from(BUCKET_MILLIS)) as u64
    }

    fn record(&mut self, now: Instant) {
        let index = Self::bucket_index(now.duration_since(self.connected_at));
        let bucket = &mut self.buckets[(index % FRAME_BUCKETS as u64) as usize];
        if bucket.index != index {
            *bucket = FrameBucket { index, count: 0 };
        }
        bucket.count += 1;
    }

    fn reading(&self, now: Instant) -> Reading {
        let elapsed = now.duration_since(self.connected_at);
        let newest = Self::bucket_index(elapsed);
        let oldest = newest.saturating_sub((FRAME_BUCKETS - 1) as u64);
        let count: u64 = self
            .buckets
            .iter()
            .filter(|bucket| (oldest..=newest).contains(&bucket.index))
            .map(|bucket| bucket.count)
            .sum();
        // Use the measured duration of the included buckets, including the current partial bucket.
        let span = elapsed - Duration::from_millis(oldest * BUCKET_MILLIS);
        Reading {
            elapsed,
            received_per_second: if span >= REFRESH_INTERVAL {
                Some(count as f64 / span.as_secs_f64())
            } else {
                None
            },
        }
    }
}

struct Reading {
    elapsed: Duration,
    received_per_second: Option<f64>,
}

pub(super) struct ConnectionInfo {
    button_focus: FocusHandle,
    close_focus: FocusHandle,
    visible: bool,
    observed: Observations,
    account: Option<String>,
    traffic: Option<FrameTraffic>,
    reading: Option<Reading>,
    timer: Option<Task<()>>,
    copied: bool,
}

impl ConnectionInfo {
    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        Self {
            button_focus: cx.focus_handle().tab_stop(true),
            close_focus: cx.focus_handle().tab_stop(true),
            visible: false,
            observed: Observations::default(),
            account: None,
            traffic: None,
            reading: None,
            timer: None,
            copied: false,
        }
    }

    pub(super) fn connected(&mut self) {
        self.observed = Observations::default();
        self.traffic = Some(FrameTraffic::new(Instant::now()));
    }

    pub(super) fn signing_in(&mut self, user: &str, domain: &str) {
        self.hide();
        // Account metadata only, from the actual sign-in; never read password.
        self.account = Some(if domain.is_empty() {
            user.to_owned()
        } else {
            format!("{domain}\\{user}")
        });
    }

    pub(super) fn observed_clipboard_change(&mut self) {
        self.observed.clipboard_change = true;
    }

    pub(super) fn observed_print_event(&mut self) {
        self.observed.print_event = true;
    }

    pub(super) fn receive_frame(&mut self) {
        if let Some(traffic) = &mut self.traffic {
            traffic.record(Instant::now());
        }
    }

    pub(super) fn hide(&mut self) {
        self.visible = false;
        self.timer = None;
        self.reading = None;
        self.copied = false;
    }

    pub(super) fn clear(&mut self) {
        self.hide();
        self.traffic = None;
        self.observed = Observations::default();
        self.account = None;
    }

    pub(super) fn is_visible(&self) -> bool {
        self.visible
    }

    fn refresh(&mut self) {
        self.reading = self
            .traffic
            .as_ref()
            .map(|traffic| traffic.reading(Instant::now()));
    }
}

fn elapsed_label(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn phase(stage: Stage) -> Option<Phase> {
    match stage {
        Stage::Login => Some(Phase::Login),
        Stage::Live => Some(Phase::Live),
        Stage::Stopped(_) => Some(Phase::Stopped),
        _ => None,
    }
}

fn capability_rows(snapshot: Snapshot) -> Div {
    let vi = theme::is_vi();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(snapshot.rows().map(|row| {
            let informed = matches!(
                row.request,
                RequestState::Requested
                    | RequestState::DualRequested
                    | RequestState::RetryArmed
                    | RequestState::RetryPending
            );
            let reported = row.evidence.reported();
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(theme::surface()))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(capabilities::FEATURE_MIN_WIDTH))
                                .font_weight(FontWeight::MEDIUM)
                                .child(row.feature.label(vi)),
                        )
                        .child(status_pill(
                            None,
                            row.request.label(vi),
                            if informed {
                                theme::cyan_accent()
                            } else {
                                theme::muted()
                            },
                            if informed {
                                theme::info_bg()
                            } else {
                                theme::muted_pill_bg()
                            },
                            theme::border(),
                        ))
                        .child(status_pill(
                            reported.then_some(ShellIcon::CheckCircle),
                            row.evidence.label(vi),
                            if reported {
                                theme::status_success()
                            } else {
                                theme::muted()
                            },
                            if reported {
                                theme::success_bg()
                            } else {
                                theme::muted_pill_bg()
                            },
                            theme::border(),
                        )),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(snapshot.detail(row.feature, vi)),
                )
        }))
}

fn label(text: &'static str) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(theme::muted()))
        .child(text)
}

fn fact(name: &'static str, value: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex_1()
        .min_w(px(capabilities::FACT_MIN_WIDTH))
        .child(label(name))
        .child(div().truncate().child(value.into()))
}

fn address_fact(id: &'static str, name: &'static str, value: String) -> Stateful<Div> {
    fact(name, value.clone())
        .id(id)
        .tooltip(move |_, cx| text_tooltip(value.clone(), cx))
}

impl Desktop {
    pub(super) fn capabilities_available(&self) -> bool {
        phase(self.stage).is_some()
    }

    pub(super) fn close_connection_info(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected && self.owner.get() == window.window_handle() && self.info.is_visible() {
            self.info.hide();
            self.focus_tab(window, cx);
            cx.notify();
        }
    }

    fn toggle_connection_info(
        &mut self,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selected
            || self.owner.get() != window.window_handle()
            || !self.generation.is_current(generation)
            || !self.capabilities_available()
        {
            return;
        }
        self.options.dismiss_popover();
        if self.info.is_visible() {
            self.close_connection_info(window, cx);
            return;
        }
        // Existing key release moves focus safely off the remote surface.
        // No channel requests, clipboard reads or device activation occur here.
        if self.stage == Stage::Live {
            self.release(window, cx);
        }
        self.info.visible = true;
        window.focus(&self.info.close_focus);
        if self.stage == Stage::Live {
            self.info.refresh();
            self.fit.cancel_pending();
            self.info.timer = Some(cx.spawn_in(window, async move |view, cx| {
                loop {
                    cx.background_executor().timer(REFRESH_INTERVAL).await;
                    if !matches!(
                        view.update_in(cx, |this, _, cx| {
                            if !this.info.is_visible()
                                || !this.generation.is_current(generation)
                                || this.stage != Stage::Live
                            {
                                return false;
                            }
                            this.info.refresh();
                            cx.notify();
                            true
                        }),
                        Ok(true)
                    ) {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    pub(super) fn connection_info_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.info.is_visible();
        let generation = self.generation.0;
        button(
            "rdp-connection-info",
            t("Capabilities", "Khả năng phiên"),
            open,
        )
        .track_focus(&self.info.button_focus)
        .whitespace_nowrap()
        .tooltip(move |_, cx| {
            text_tooltip(
                if open {
                    t("Hide session capabilities", "Ẩn khả năng phiên")
                } else {
                    t(
                        "Show session capabilities · ⇧Esc, then Tab",
                        "Hiện khả năng phiên · ⇧Esc rồi Tab",
                    )
                },
                cx,
            )
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            this.toggle_connection_info(generation, window, cx)
        }))
    }

    fn capability_snapshot(&self, phase: Phase, window: &Window) -> Snapshot {
        let flags = self.options.flags;
        Snapshot {
            phase,
            requested: Requests {
                clipboard: flags & 1 != 0,
                audio: flags & super::options::AUDIO != 0,
                microphone: self.options.microphone(),
                printer: flags & super::PRINT_OPTION != 0,
                share: self.options.folder.is_some() || self.drops.shared,
                h264: flags & super::options::H264 != 0,
                adaptive: flags & crate::rdp_session::ADAPTIVE_QUALITY != 0,
                dual_display: self.screens.requested,
            },
            observed: Observations {
                resize_supported: self.fit.supported,
                dual_supported: self.options.dual,
                ..self.info.observed
            },
            local: LocalState {
                auto_text: self.options.clipboard.auto,
                auto_text_ready: flags & 1 != 0
                    && self.input_ready(window)
                    && self.focus.is_focused(window),
                print_pending: self.options.print_job.is_some(),
                second_screen: self.screens.is_open(),
                retry_armed: self.options.can_retry()
                    && self.gateway.route().is_none()
                    && !self.drops.shared
                    && self.options.account.is_some(),
                retry_pending: self.options.pending.is_some(),
                retry_preference: self.options.auto,
            },
        }
    }

    pub(super) fn connection_info(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.info.is_visible() {
            return None;
        }
        let phase = phase(self.stage)?;
        let reading = self.info.reading.as_ref();
        let snapshot = self.capability_snapshot(phase, window);
        let waiting = t("Waiting…", "Đang chờ…");
        let unavailable = t("Unavailable", "Không có dữ liệu");
        let resolution = self.frame.as_ref().map_or_else(
            || waiting.to_owned(),
            |frame| {
                let size = frame.size(0);
                format!("{} × {}", size.width.0, size.height.0)
            },
        );
        let rate = reading
            .and_then(|reading| reading.received_per_second)
            .map_or_else(
                || waiting.to_owned(),
                |rate| {
                    let text = format!("{rate:.1}");
                    if theme::is_vi() {
                        text.replace('.', ",")
                    } else {
                        text
                    }
                },
            );
        let route = self.gateway.route().map_or_else(
            || t("Direct", "Trực tiếp").to_owned(),
            |(host, port)| match crate::rdp_launch::endpoint(&host, port) {
                Ok(endpoint) => format!("RD Gateway · {endpoint}"),
                Err(_) => "RD Gateway".to_owned(),
            },
        );
        let generation = self.generation.0;
        let certificate = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(label(t(
                        "Server certificate · SHA-256",
                        "Chứng chỉ máy chủ · SHA-256",
                    )))
                    .child(
                        if let Some((first, second)) = self
                            .fingerprint
                            .as_deref()
                            .and_then(|hash| hash.split_at_checked(47))
                        {
                            div()
                                .font_family(crate::MONO)
                                .text_size(px(12.))
                                .child(div().child(first.to_owned()))
                                .child(div().child(second.trim_start_matches(':').to_owned()))
                        } else {
                            div().child(unavailable)
                        },
                    ),
            )
            .when(phase == Phase::Live && self.fingerprint.is_some(), |row| {
                row.child(
                    button(
                        "rdp-copy-fingerprint",
                        if self.info.copied {
                            t("Copied", "Đã sao chép")
                        } else {
                            t("Copy fingerprint", "Sao chép dấu vân tay")
                        },
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.selected
                            && this.generation.is_current(generation)
                            && this.stage == Stage::Live
                            && this.info.is_visible()
                            && let Some(hash) = &this.fingerprint
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()));
                            this.info.copied = true;
                            cx.notify();
                        }
                    })),
                )
            });

        let details = div().flex().flex_col().gap_2()
            .child(div().flex().flex_wrap().gap_3()
                .child(address_fact("rdp-info-target", t("Remote PC", "Máy tính từ xa"), self.endpoint.clone()))
                .child(address_fact("rdp-info-route", if phase == Phase::Stopped {
                    t("Configured route", "Tuyến đã cấu hình")
                } else { t("Route", "Đường kết nối") }, route))
                .child(address_fact("rdp-info-account", t("Windows account", "Tài khoản Windows"),
                    if phase == Phase::Live {
                        self.info.account.as_deref().unwrap_or(unavailable)
                    } else { t("Not signed in", "Chưa đăng nhập") }.to_owned())))
            .when(phase == Phase::Live, |details| details.child(
                div().flex().flex_wrap().gap_3()
                    // Only the Connected event establishes this fact.
                    .child(fact(t("Security", "Bảo mật"), "TLS + NLA"))
                    .child(fact(t("Resolution", "Độ phân giải"), resolution))
                    .child(fact(t("Elapsed", "Thời gian kết nối"), reading.map_or_else(
                        || waiting.to_owned(), |reading| elapsed_label(reading.elapsed))))
                    .child(fact(t("Received frames/s", "Khung hình nhận/giây"), rate))))
            .when(phase != Phase::Stopped, |details| details.child(certificate))
            .child(callout_box(ShellIcon::Info, theme::cyan_accent(), theme::info_bg(), theme::border(),
                t("Requested ≠ negotiated", "Yêu cầu ≠ đã thương lượng"),
                t("Only explicit helper events are reported. Missing reports do not prove support or failure.", "Chỉ hiển thị sự kiện helper báo rõ. Không có báo cáo không chứng minh hỗ trợ hay lỗi.")))
            .child(capability_rows(snapshot))
            .when(phase != Phase::Stopped && snapshot.requested.share, |details| {
                let mut share = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(theme::surface()))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(t("Approved snapshot selection", "Lựa chọn bản sao đã xác nhận")));
                if self.drops.shared {
                    share = share.child(div().text_size(px(12.)).child(if theme::is_vi() {
                        format!("{} tệp đã xác nhận · tối đa 16 tệp, tổng 64 MiB. Windows có thể giữ bản sao.", self.drops.approved_names.len())
                    } else {
                        format!("{} approved files · max 16, 64 MiB total. Windows may retain copies.", self.drops.approved_names.len())
                    }))
                    .children(self.drops.approved_names.iter().enumerate().map(|(index, name)| {
                        let full = name.clone();
                        div().id(("rdp-approved-share-file", index)).text_size(px(12.)).min_w_0()
                            .tooltip(move |_, cx| text_tooltip(full.clone(), cx)).child(name.clone())
                    }));
                } else if let Some(folder) = &self.options.folder {
                    let path = folder.display().to_string();
                    let full = path.clone();
                    share = share.child(div().id("rdp-approved-share-folder").text_size(px(12.)).min_w_0()
                        .tooltip(move |_, cx| text_tooltip(full.clone(), cx)).child(path))
                        .child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(t(
                            "Selected folder; contents are not enumerated here. Read-only snapshot: 64 MiB total, 1,024 inspected entries, depth 12; hidden entries excluded.",
                            "Thư mục đã chọn; không liệt kê nội dung tại đây. Bản sao chỉ đọc: tổng 64 MiB, kiểm tra tối đa 1.024 mục, độ sâu 12; bỏ mục ẩn.")));
                }
                details.child(share)
            })
            .child(callout_box(ShellIcon::Lock, theme::prod(), theme::warning_bg(), theme::prod(),
                if phase == Phase::Stopped {
                    t("Connection stopped · one-time consent cleared", "Kết nối đã dừng · đã bỏ quyền một lần")
                } else { t("One connection at a time", "Chỉ cho kết nối này") },
                if phase == Phase::Stopped {
                    t("Clipboard, microphone, printer and sharing permission were cleared and helper cleanup was requested. Audio/display preferences may remain. Remote copies are not deleted.",
                        "Đã bỏ quyền bộ nhớ tạm, mic, máy in và chia sẻ, và yêu cầu helper dọn dẹp. Tùy chọn âm thanh/hiển thị có thể còn. Không xóa bản sao từ xa.")
                } else {
                    t("One-time sharing defaults off. Apply channel changes before sign-in; reconnect clears the password. Disconnect ends local sharing; remote copies may remain.",
                        "Chia sẻ một lần mặc định tắt. Áp dụng thay đổi kênh trước đăng nhập; kết nối lại xóa mật khẩu. Ngắt kết nối kết thúc chia sẻ cục bộ; bản sao từ xa có thể còn.")
                }))
            .child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(t(
                "Direct send/receive transfers are not part of this read-only snapshot workflow.",
                "Luồng bản sao chỉ đọc này chưa hỗ trợ gửi/nhận tệp trực tiếp.")));

        Some(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap_2()
                .px_4()
                .py_2()
                .bg(rgb(theme::surface_elevated()))
                .border_b_1()
                .border_color(rgb(theme::border()))
                .text_size(px(13.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("Session capabilities", "Khả năng phiên")),
                        )
                        .child(status_pill(
                            None,
                            self.stage.indicator().0,
                            theme::text(),
                            theme::muted_pill_bg(),
                            theme::border(),
                        ))
                        .child(
                            button("rdp-close-capabilities", t("Close", "Đóng"), false)
                                .track_focus(&self.info.close_focus)
                                .id(("rdp-close-capabilities", generation))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if this.generation.is_current(generation) {
                                        this.close_connection_info(window, cx);
                                    }
                                })),
                        ),
                )
                .child(
                    div()
                        .id("rdp-capabilities-scroll")
                        .max_h(px(capabilities::body_height(f32::from(
                            window.viewport_size().height,
                        ))))
                        .overflow_y_scroll()
                        .child(details),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_rate_uses_recent_arrivals_and_decays_when_idle() {
        let start = Instant::now();
        let mut frames = FrameTraffic::new(start);
        let at = |ms| start + Duration::from_millis(ms);
        frames.record(at(100));
        frames.record(at(200));
        assert_eq!(frames.reading(at(900)).received_per_second, None);
        assert_eq!(frames.reading(at(1000)).received_per_second, Some(2.0));
        frames.record(at(2200));
        frames.record(at(2201));
        assert_eq!(
            frames.reading(at(2300)).received_per_second,
            Some(2.0 / 1.9)
        );
        assert_eq!(frames.reading(at(4300)).received_per_second, Some(0.0));
    }

    #[test]
    fn elapsed_time_preserves_hours_beyond_one_day() {
        assert_eq!(elapsed_label(Duration::from_secs(0)), "00:00:00");
        assert_eq!(elapsed_label(Duration::from_secs(90_061)), "25:01:01");
    }

    #[test]
    fn capability_center_does_not_interrupt_trust_or_authentication() {
        assert_eq!(phase(Stage::Login), Some(Phase::Login));
        assert_eq!(phase(Stage::Live), Some(Phase::Live));
        assert_eq!(phase(Stage::Stopped("closed")), Some(Phase::Stopped));
        assert_eq!(phase(Stage::Verify), None);
        assert_eq!(phase(Stage::GatewayVerify), None);
        assert_eq!(phase(Stage::SigningIn), None);
    }
}
