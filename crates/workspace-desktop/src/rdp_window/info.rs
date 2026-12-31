//! Session facts displayed above the remote surface while the inspector is open.
use std::time::{Duration, Instant};

use gpui::{
    ClipboardItem, Context, Div, FocusHandle, FontWeight, Stateful, Task, Window, div, prelude::*,
    px, rgb,
};

use super::{Desktop, Stage, button, t, text_tooltip, theme};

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
    traffic: Option<FrameTraffic>,
    reading: Option<Reading>,
    timer: Option<Task<()>>,
    copied: bool,
}

impl ConnectionInfo {
    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        Self {
            button_focus: cx.focus_handle().tab_stop(true),
            traffic: None,
            reading: None,
            timer: None,
            copied: false,
        }
    }

    pub(super) fn connected(&mut self) {
        self.traffic = Some(FrameTraffic::new(Instant::now()));
    }

    pub(super) fn receive_frame(&mut self) {
        if let Some(traffic) = &mut self.traffic {
            traffic.record(Instant::now());
        }
    }

    pub(super) fn hide(&mut self) {
        self.timer = None;
        self.reading = None;
        self.copied = false;
    }

    pub(super) fn clear(&mut self) {
        self.hide();
        self.traffic = None;
    }

    pub(super) fn is_visible(&self) -> bool {
        self.reading.is_some()
    }

    pub(super) fn focus_button(&self, window: &mut Window) {
        window.focus(&self.button_focus);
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

fn requested_options(flags: u8, read_only_share: bool) -> Vec<&'static str> {
    [
        (flags & 1 != 0, t("Clipboard", "Bảng nhớ")),
        (flags & 2 != 0, t("Audio", "Âm thanh")),
        (flags & 8 != 0, "H.264"),
        (
            flags & crate::rdp_session::MICROPHONE != 0,
            t("Microphone", "Micrô"),
        ),
        (
            crate::rdp_session::ADAPTIVE_QUALITY & flags != 0,
            t("Adaptive quality", "Chất lượng tự động"),
        ),
        (
            flags & super::PRINT_OPTION != 0,
            t("PDF printer", "Máy in PDF"),
        ),
        (read_only_share, t("Read-only folder", "Thư mục chỉ đọc")),
    ]
    .into_iter()
    .filter_map(|(enabled, name)| enabled.then_some(name))
    .collect()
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
        .min_w_0()
        .child(label(name))
        .child(div().truncate().child(value.into()))
}

fn address_fact(id: &'static str, name: &'static str, value: String) -> Stateful<Div> {
    fact(name, value.clone())
        .id(id)
        .tooltip(move |_, cx| text_tooltip(value.clone(), cx))
}

impl Desktop {
    fn toggle_connection_info(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected || self.stage != Stage::Live {
            return;
        }
        self.release(window, cx);
        if self.info.is_visible() {
            self.info.hide();
        } else {
            self.info.refresh();
            self.fit.cancel_pending();
            self.info.timer = Some(cx.spawn_in(window, async move |view, cx| {
                loop {
                    cx.background_executor().timer(REFRESH_INTERVAL).await;
                    if !matches!(
                        view.update_in(cx, |this, _, cx| {
                            if !this.info.is_visible() {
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

    pub(super) fn connection_info_button(
        &self,
        status: &'static str,
        color: u32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = self.info.is_visible();
        button("rdp-connection-info", "", false)
            .track_focus(&self.info.button_focus)
            .gap_1()
            .whitespace_nowrap()
            .border_color(rgb(if open {
                theme::accent()
            } else {
                theme::border()
            }))
            .child(div().size(px(7.)).rounded_full().bg(rgb(color)))
            .child(status)
            .child(
                div()
                    .text_color(rgb(theme::muted()))
                    .child(if open { "▴" } else { "▾" }),
            )
            .tooltip(move |_, cx| {
                let label = if open {
                    t("Hide connection info", "Ẩn thông tin kết nối")
                } else {
                    t("Show connection info", "Hiện thông tin kết nối")
                };
                text_tooltip(format!("{label} · ⇧Esc"), cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_connection_info(window, cx)))
    }

    pub(super) fn connection_info(&self, cx: &mut Context<Self>) -> Option<Div> {
        let reading = self.info.reading.as_ref()?;
        let waiting = t("Waiting…", "Đang chờ…");
        let unavailable = t("Unavailable", "Không có dữ liệu");
        let resolution = self.frame.as_ref().map_or_else(
            || waiting.to_owned(),
            |frame| {
                let size = frame.size(0);
                format!("{} × {}", size.width.0, size.height.0)
            },
        );
        let rate = reading.received_per_second.map_or_else(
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
        let requested = requested_options(
            self.options.flags,
            self.options.folder.is_some() || self.drops.shared,
        );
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
            .when(self.fingerprint.is_some(), |row| {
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
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.selected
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
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("Connection info", "Thông tin kết nối")),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(address_fact(
                            "rdp-info-target",
                            t("Remote PC", "Máy tính từ xa"),
                            self.endpoint.clone(),
                        ))
                        .child(address_fact(
                            "rdp-info-route",
                            t("Route", "Đường kết nối"),
                            route,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        // The live helper emits Connected only after selecting HYBRID (CredSSP over TLS).
                        .child(fact(t("Security", "Bảo mật"), "TLS + NLA"))
                        .child(fact(t("Resolution", "Độ phân giải"), resolution))
                        .child(fact(
                            t("Elapsed", "Thời gian kết nối"),
                            elapsed_label(reading.elapsed),
                        ))
                        .child(fact(t("Received frames/s", "Khung hình nhận/giây"), rate)),
                )
                .child(certificate)
                .child(
                    fact(
                        t("Requested options", "Tùy chọn đã yêu cầu"),
                        if requested.is_empty() {
                            t("None", "Không có").to_owned()
                        } else {
                            requested.join(" · ")
                        },
                    )
                    .flex_shrink_0(),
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
    fn requested_options_only_include_configured_channels() {
        assert!(requested_options(0, false).is_empty());
        assert_eq!(requested_options(8, false), ["H.264"]);
        assert_eq!(requested_options(32, false).len(), 1);
        assert_eq!(requested_options(1 | 2 | 8, true).len(), 4);
    }
}
