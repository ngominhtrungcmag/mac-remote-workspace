//! Pure presentation model for RDP session capabilities. Inputs are the actual
//! requested flags and typed helper observations, never inferred negotiation
//! from last-used settings. No transport/device dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Login,
    Live,
    Stopped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Requests {
    pub clipboard: bool,
    pub audio: bool,
    pub microphone: bool,
    pub printer: bool,
    pub share: bool,
    pub h264: bool,
    pub adaptive: bool,
    pub dual_display: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Observations {
    pub resize_supported: bool,
    pub dual_supported: bool,
    pub clipboard_change: bool,
    pub print_event: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct LocalState {
    pub auto_text: bool,
    pub auto_text_ready: bool,
    pub print_pending: bool,
    pub second_screen: bool,
    pub retry_armed: bool,
    pub retry_pending: bool,
    pub retry_preference: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Feature {
    Clipboard,
    Audio,
    Microphone,
    Printer,
    ReadOnlyShare,
    H264,
    Adaptive,
    Resize,
    DualDisplay,
    Reconnect,
}

impl Feature {
    pub(super) fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Clipboard, false) => "Clipboard",
            (Self::Clipboard, true) => "Bộ nhớ tạm",
            (Self::Audio, false) => "Remote audio",
            (Self::Audio, true) => "Âm thanh từ xa",
            (Self::Microphone, false) => "Microphone",
            (Self::Microphone, true) => "Micrô",
            (Self::Printer, false) => "PDF printer",
            (Self::Printer, true) => "Máy in PDF",
            (Self::ReadOnlyShare, false) => "Read-only snapshot",
            (Self::ReadOnlyShare, true) => "Bản sao chỉ đọc",
            (Self::H264, _) => "H.264",
            (Self::Adaptive, false) => "Adaptive quality",
            (Self::Adaptive, true) => "Chất lượng tự động",
            (Self::Resize, false) => "Dynamic resolution",
            (Self::Resize, true) => "Độ phân giải động",
            (Self::DualDisplay, false) => "Multiple displays",
            (Self::DualDisplay, true) => "Nhiều màn hình",
            (Self::Reconnect, false) => "Auto reconnect",
            (Self::Reconnect, true) => "Tự kết nối lại",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RequestState {
    Off,
    Requested,
    Preference,
    Cleared,
    IfAdvertised,
    SingleDisplay,
    DualRequested,
    RetryArmed,
    RetryPending,
}

impl RequestState {
    pub(super) fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Off, false) => "Off",
            (Self::Off, true) => "Tắt",
            (Self::Requested, false) => "Requested",
            (Self::Requested, true) => "Đã yêu cầu",
            (Self::Preference, false) => "Preference only",
            (Self::Preference, true) => "Chỉ tùy chọn",
            (Self::Cleared, false) => "Consent cleared",
            (Self::Cleared, true) => "Đã bỏ quyền chia sẻ",
            (Self::IfAdvertised, false) => "If advertised",
            (Self::IfAdvertised, true) => "Nếu máy chủ báo hỗ trợ",
            (Self::SingleDisplay, false) => "No dual display request",
            (Self::SingleDisplay, true) => "Chưa yêu cầu hai màn hình",
            (Self::DualRequested, false) => "Two displays requested",
            (Self::DualRequested, true) => "Yêu cầu hai màn hình",
            (Self::RetryArmed, false) => "Retry armed",
            (Self::RetryArmed, true) => "Đã sẵn sàng thử lại",
            (Self::RetryPending, false) => "Retry scheduled",
            (Self::RetryPending, true) => "Đã lên lịch thử lại",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Evidence {
    NotRequested,
    BeforeSignIn,
    NoLiveSession,
    NoReport,
    Advertised,
    ClipboardChangeObserved,
    PrintEventObserved,
    LocalPolicy,
}

impl Evidence {
    pub(super) fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::NotRequested, false) => "Not requested",
            (Self::NotRequested, true) => "Chưa yêu cầu",
            (Self::BeforeSignIn, false) => "Before sign-in",
            (Self::BeforeSignIn, true) => "Trước đăng nhập",
            (Self::NoLiveSession, false) => "No live session",
            (Self::NoLiveSession, true) => "Không có phiên đang chạy",
            (Self::NoReport, false) => "No helper report",
            (Self::NoReport, true) => "Helper chưa báo trạng thái",
            (Self::Advertised, false) => "Support advertised",
            (Self::Advertised, true) => "Đã báo hỗ trợ",
            (Self::ClipboardChangeObserved, false) => "Remote change observed",
            (Self::ClipboardChangeObserved, true) => "Đã nhận thông báo thay đổi",
            (Self::PrintEventObserved, false) => "Print event received",
            (Self::PrintEventObserved, true) => "Đã nhận sự kiện in",
            (Self::LocalPolicy, false) => "Local policy",
            (Self::LocalPolicy, true) => "Chính sách cục bộ",
        }
    }

    pub(super) fn reported(self) -> bool {
        matches!(
            self,
            Self::Advertised | Self::ClipboardChangeObserved | Self::PrintEventObserved
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub feature: Feature,
    pub request: RequestState,
    pub evidence: Evidence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub phase: Phase,
    pub requested: Requests,
    pub observed: Observations,
    pub local: LocalState,
}

impl Snapshot {
    fn requested_row(
        self,
        feature: Feature,
        enabled: bool,
        sensitive: bool,
        evidence: Evidence,
    ) -> Row {
        use {Evidence as E, RequestState as R};
        let (request, evidence) = match self.phase {
            Phase::Stopped if sensitive => (R::Cleared, E::NoLiveSession),
            Phase::Stopped => (
                if enabled { R::Preference } else { R::Off },
                E::NoLiveSession,
            ),
            _ if !enabled => (R::Off, E::NotRequested),
            Phase::Login => (R::Requested, E::BeforeSignIn),
            Phase::Live => (R::Requested, evidence),
        };
        Row {
            feature,
            request,
            evidence,
        }
    }

    fn display_row(self, feature: Feature, request: RequestState, supported: bool) -> Row {
        use Evidence as E;
        Row {
            feature,
            request: if self.phase == Phase::Stopped {
                RequestState::Off
            } else {
                request
            },
            evidence: match self.phase {
                Phase::Stopped => E::NoLiveSession,
                Phase::Login => E::BeforeSignIn,
                Phase::Live if supported => E::Advertised,
                Phase::Live => E::NoReport,
            },
        }
    }

    pub(super) fn rows(self) -> [Row; 10] {
        use {Evidence as E, Feature as F, RequestState as R};
        let (r, o, l) = (self.requested, self.observed, self.local);
        [
            self.requested_row(
                F::Clipboard,
                r.clipboard,
                true,
                if o.clipboard_change {
                    E::ClipboardChangeObserved
                } else {
                    E::NoReport
                },
            ),
            self.requested_row(F::Audio, r.audio, false, E::NoReport),
            self.requested_row(F::Microphone, r.microphone, true, E::NoReport),
            self.requested_row(
                F::Printer,
                r.printer,
                true,
                if o.print_event {
                    E::PrintEventObserved
                } else {
                    E::NoReport
                },
            ),
            self.requested_row(F::ReadOnlyShare, r.share, true, E::NoReport),
            self.requested_row(F::H264, r.h264, false, E::NoReport),
            self.requested_row(F::Adaptive, r.adaptive, false, E::NoReport),
            self.display_row(F::Resize, R::IfAdvertised, o.resize_supported),
            self.display_row(
                F::DualDisplay,
                if r.dual_display {
                    R::DualRequested
                } else {
                    R::SingleDisplay
                },
                o.dual_supported,
            ),
            Row {
                feature: F::Reconnect,
                request: if l.retry_pending {
                    R::RetryPending
                } else if self.phase == Phase::Live && l.retry_armed {
                    R::RetryArmed
                } else if l.retry_preference {
                    R::Preference
                } else {
                    R::Off
                },
                evidence: E::LocalPolicy,
            },
        ]
    }

    pub(super) fn detail(self, feature: Feature, vi: bool) -> &'static str {
        let l = self.local;
        match (feature, vi) {
            (Feature::Clipboard, false)
                if self.phase == Phase::Live
                    && self.requested.clipboard
                    && l.auto_text
                    && l.auto_text_ready =>
            {
                "Auto text armed while the interactive surface is focused. Manual image commands remain separate."
            }
            (Feature::Clipboard, true)
                if self.phase == Phase::Live
                    && self.requested.clipboard
                    && l.auto_text
                    && l.auto_text_ready =>
            {
                "Đã bật tự đồng bộ chữ khi vùng tương tác có tiêu điểm. Lệnh ảnh thủ công vẫn riêng biệt."
            }
            (Feature::Clipboard, false)
                if self.phase == Phase::Live && self.requested.clipboard && l.auto_text =>
            {
                "Auto text enabled locally; paused until the interactive remote surface is focused."
            }
            (Feature::Clipboard, true)
                if self.phase == Phase::Live && self.requested.clipboard && l.auto_text =>
            {
                "Đã bật tự đồng bộ chữ cục bộ; tạm dừng đến khi vùng điều khiển từ xa có tiêu điểm."
            }
            (Feature::Clipboard, false) => {
                "Per-connection opt-in. Manual text/image; automatic text requires separate consent."
            }
            (Feature::Clipboard, true) => {
                "Bật riêng cho mỗi kết nối. Chữ/ảnh thủ công; tự đồng bộ chữ cần xác nhận riêng."
            }
            (Feature::Microphone, false) => {
                "Session-only consent. Capture activity is not reported. Disconnect or switch tabs to stop."
            }
            (Feature::Microphone, true) => {
                "Chỉ cấp quyền cho phiên này. Helper không báo trạng thái thu âm. Ngắt kết nối hoặc đổi thẻ để dừng."
            }
            (Feature::Printer, false)
                if self.phase == Phase::Live && self.requested.printer && l.print_pending =>
            {
                "A print event awaits local review; PDF only, up to 8 MiB."
            }
            (Feature::Printer, true)
                if self.phase == Phase::Live && self.requested.printer && l.print_pending =>
            {
                "Có sự kiện in chờ kiểm tra cục bộ; chỉ PDF, tối đa 8 MiB."
            }
            (Feature::Printer, false) => {
                "Per-connection opt-in. Review every PDF job locally; 8 MiB maximum."
            }
            (Feature::Printer, true) => {
                "Bật riêng cho mỗi kết nối. Kiểm tra từng PDF cục bộ; tối đa 8 MiB."
            }
            (Feature::ReadOnlyShare, false) => {
                "Read-only copies, 64 MiB total. Disconnect removes local sharing permission; remote copies may remain."
            }
            (Feature::ReadOnlyShare, true) => {
                "Bản sao chỉ đọc, tổng tối đa 64 MiB. Ngắt kết nối bỏ quyền chia sẻ cục bộ; máy từ xa có thể giữ bản sao."
            }
            (Feature::DualDisplay, false) if self.phase == Phase::Live && l.second_screen => {
                "Second Mac view is open, view-only."
            }
            (Feature::DualDisplay, true) if self.phase == Phase::Live && l.second_screen => {
                "Đã mở cửa sổ màn hình Mac thứ hai, chỉ xem."
            }
            (Feature::DualDisplay, false) => {
                "A supported remote layout is required before opening a second local view."
            }
            (Feature::DualDisplay, true) => {
                "Cần bố cục từ xa được hỗ trợ trước khi mở chế độ xem cục bộ thứ hai."
            }
            (Feature::Resize, false) => {
                "Fit controls appear only after the helper advertises support; View only pauses changes."
            }
            (Feature::Resize, true) => {
                "Chỉ hiện chỉnh độ phân giải sau khi helper báo hỗ trợ; Chỉ xem tạm dừng thay đổi."
            }
            (Feature::Reconnect, false) => {
                "Eligible direct connections only; up to three network retries with credentials held in memory."
            }
            (Feature::Reconnect, true) => {
                "Chỉ kết nối trực tiếp đủ điều kiện; tối đa ba lần thử lại mạng với tài khoản giữ trong bộ nhớ."
            }
            (_, false) => {
                "A PC preference; the current helper does not report whether the server activated this channel."
            }
            (_, true) => {
                "Tùy chọn PC; helper hiện không báo máy chủ đã kích hoạt kênh này hay chưa."
            }
        }
    }
}

pub(super) const FACT_MIN_WIDTH: f32 = 140.;
pub(super) const FEATURE_MIN_WIDTH: f32 = 112.;

pub(super) fn body_height(viewport: f32) -> f32 {
    (viewport * 0.44).clamp(156., 360.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(phase: Phase) -> Snapshot {
        Snapshot {
            phase,
            requested: Requests::default(),
            observed: Observations::default(),
            local: LocalState::default(),
        }
    }

    #[test]
    fn requests_are_not_negotiated_support() {
        let mut state = snapshot(Phase::Live);
        state.requested = Requests {
            clipboard: true,
            audio: true,
            microphone: true,
            printer: true,
            share: true,
            h264: true,
            adaptive: true,
            dual_display: true,
        };
        let rows = state.rows();
        for row in &rows[..7] {
            assert_eq!(row.request, RequestState::Requested);
            assert_eq!(row.evidence, Evidence::NoReport);
        }
        state.observed = Observations {
            resize_supported: true,
            dual_supported: true,
            clipboard_change: true,
            print_event: true,
        };
        let rows = state.rows();
        assert_eq!(rows[0].evidence, Evidence::ClipboardChangeObserved);
        assert_eq!(rows[1].evidence, Evidence::NoReport);
        assert_eq!(rows[2].evidence, Evidence::NoReport);
        assert_eq!(rows[3].evidence, Evidence::PrintEventObserved);
        assert_eq!(rows[4].evidence, Evidence::NoReport);
        assert_eq!(rows[7].evidence, Evidence::Advertised);
        assert_eq!(rows[8].evidence, Evidence::Advertised);
    }

    #[test]
    fn stopped_session_never_reuses_sensitive_consent_or_stale_evidence() {
        let mut state = snapshot(Phase::Stopped);
        state.requested = Requests {
            clipboard: true,
            microphone: true,
            printer: true,
            share: true,
            audio: true,
            h264: true,
            adaptive: true,
            dual_display: true,
        };
        state.observed = Observations {
            resize_supported: true,
            dual_supported: true,
            clipboard_change: true,
            print_event: true,
        };
        state.local = LocalState {
            auto_text: true,
            auto_text_ready: true,
            second_screen: true,
            retry_armed: true,
            print_pending: true,
            retry_preference: true,
            retry_pending: false,
        };
        let rows = state.rows();
        for index in [0, 2, 3, 4] {
            assert_eq!(rows[index].request, RequestState::Cleared);
            assert_eq!(rows[index].evidence, Evidence::NoLiveSession);
        }
        for index in [1, 5, 6] {
            assert_eq!(rows[index].request, RequestState::Preference);
        }
        assert_eq!(rows[7].evidence, Evidence::NoLiveSession);
        assert_eq!(rows[8].evidence, Evidence::NoLiveSession);
        assert_eq!(rows[9].request, RequestState::Preference);
        assert!(
            !state
                .detail(Feature::DualDisplay, false)
                .contains("is open")
        );
        state.local.retry_pending = true;
        assert_eq!(state.rows()[9].request, RequestState::RetryPending);
    }

    #[test]
    fn default_off_login_and_bilingual_status() {
        let mut state = snapshot(Phase::Login);
        let rows = state.rows();
        for index in [0, 2, 3, 4] {
            assert_eq!(rows[index].request, RequestState::Off);
            assert_eq!(rows[index].evidence, Evidence::NotRequested);
        }
        state.requested.clipboard = true;
        state.observed.clipboard_change = true;
        assert_eq!(state.rows()[0].evidence, Evidence::BeforeSignIn);
        assert_eq!(RequestState::Cleared.label(false), "Consent cleared");
        assert_eq!(RequestState::Cleared.label(true), "Đã bỏ quyền chia sẻ");
        assert!(Evidence::Advertised.reported());
        assert!(!Evidence::NoReport.reported());
        assert!(!Evidence::NoReport.label(true).contains("hỗ trợ"));
        for row in state.rows() {
            assert!(!row.feature.label(false).is_empty());
            assert!(!row.feature.label(true).is_empty());
            assert!(!row.request.label(true).is_empty());
            assert!(!row.evidence.label(false).is_empty());
            assert!(!state.detail(row.feature, true).is_empty());
        }
    }

    #[test]
    fn logical_width_allows_facts_and_wrapped_status_labels() {
        // Actual renderer wraps facts/status rows; this is a logical budget,
        // not a measured native screenshot.
        for width in [720., 960., 1280., 1440.] {
            let content = width - 32.; // panel px_4 on both sides
            assert!(content >= FACT_MIN_WIDTH * 3. + 24.);
            assert!(content - 16. >= FEATURE_MIN_WIDTH + 240.);
        }
    }

    #[test]
    fn automatic_clipboard_status_does_not_claim_activity_when_unfocused() {
        let mut state = snapshot(Phase::Live);
        state.requested.clipboard = true;
        state.local.auto_text = true;
        assert!(state.detail(Feature::Clipboard, false).contains("paused"));
        state.local.auto_text_ready = true;
        assert!(state.detail(Feature::Clipboard, true).contains("tiêu điểm"));
        assert_eq!(state.rows()[0].evidence, Evidence::NoReport);
        for height in [480., 620., 800., 1200.] {
            assert!(body_height(height) <= height * 0.45);
            assert!(body_height(height) <= 360.);
        }
    }
}
