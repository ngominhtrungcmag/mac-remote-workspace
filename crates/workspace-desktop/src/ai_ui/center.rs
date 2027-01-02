//! Presentation-only Agent review center. It never authorizes or dispatches a
//! provider request, shell command, transfer, or background agent task.
use super::{State, TerminalPanel};
use crate::{
    Desktop, MONO,
    components::{ShellIcon, callout_box, status_pill, text_tooltip},
    home::{Environment, Host},
    terminal_ui::Session,
    theme::{self, t},
};
use gpui::{Div, FontWeight, div, prelude::*, px, rgb};

pub(super) const MAX_CENTER_HEIGHT: f32 = 240.;
const FIELD_MIN_WIDTH: f32 = 160.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Scope {
    tab: u64,
    host_label: String,
    endpoint: Option<String>,
    account: Option<String>,
    environment: Option<Environment>,
    route: Option<String>,
    saved_identity: Option<(String, i64)>,
    remote: bool,
}

impl Scope {
    fn from_parts(
        tab: u64,
        host_label: Option<&str>,
        host: Option<&Host>,
        account: Option<&str>,
        environment: Option<Environment>,
    ) -> Self {
        let endpoint = host.map(|host| {
            let profile = &host.profile;
            if profile.address.contains(':') {
                format!("[{}]:{}", profile.address, profile.port)
            } else {
                format!("{}:{}", profile.address, profile.port)
            }
        });
        let remote = host_label.is_some() || host.is_some();
        Self {
            tab,
            host_label: host_label
                .or_else(|| host.map(|host| host.profile.name.as_str()))
                .unwrap_or("Local shell")
                .to_owned(),
            endpoint,
            account: account.filter(|value| !value.is_empty()).map(str::to_owned),
            environment,
            route: host.and_then(|host| host.options.proxy_jump.clone()),
            saved_identity: host.map(|host| (host.id.clone(), host.revision)),
            remote,
        }
    }

    pub(super) fn current(desktop: &Desktop) -> Option<Self> {
        let tab = desktop.sessions.selected()?;
        let session: &Session = desktop.sessions.get(tab)?;
        Some(Self::from_parts(
            tab,
            session.host.as_deref(),
            session.retry_host.as_ref(),
            session.ssh_user.as_deref(),
            session.environment,
        ))
    }

    fn production(&self) -> bool {
        self.environment == Some(Environment::Production)
    }

    fn environment_label(&self, vi: bool) -> &'static str {
        if !self.remote {
            if vi { "Cục bộ" } else { "Local" }
        } else {
            match self.environment {
                Some(Environment::Production) => "Production",
                Some(Environment::Development) => {
                    if vi {
                        "Phát triển"
                    } else {
                        "Development"
                    }
                }
                Some(Environment::Staging) => {
                    if vi {
                        "Tiền sản xuất"
                    } else {
                        "Staging"
                    }
                }
                None => {
                    if vi {
                        "Chưa rõ môi trường"
                    } else {
                        "Environment unknown"
                    }
                }
            }
        }
    }

    fn account_label(&self, vi: bool) -> String {
        self.account.clone().unwrap_or_else(|| {
            if self.remote {
                if vi {
                    "Chưa xác định".into()
                } else {
                    "Unknown".into()
                }
            } else if vi {
                "Không áp dụng".into()
            } else {
                "Not applicable".into()
            }
        })
    }

    fn route_label(&self, vi: bool) -> String {
        match (&self.route, &self.endpoint) {
            (Some(route), _) => format!("ProxyJump · {route}"),
            (None, Some(_)) => {
                if vi {
                    "Trực tiếp".into()
                } else {
                    "Direct".into()
                }
            }
            _ if self.remote => {
                if vi {
                    "Chưa xác định".into()
                } else {
                    "Unknown".into()
                }
            }
            _ => {
                if vi {
                    "Không áp dụng".into()
                } else {
                    "Not applicable".into()
                }
            }
        }
    }
}

/// Captures rendered identity, not just a display name. A stale button cannot
/// discard a new draft even on the same named or same selected terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CancelToken {
    activity: u64,
    scope: Scope,
}

impl CancelToken {
    pub(super) fn current(panel: &TerminalPanel, scope: Option<Scope>) -> Option<Self> {
        let scope = scope?;
        if panel.activity_id == 0
            || !panel.open()
            || panel.session != Some(scope.tab)
            || panel.request_scope.as_ref() != Some(&scope)
        {
            return None;
        }
        Some(Self {
            activity: panel.activity_id,
            scope,
        })
    }

    pub(super) fn matches(&self, panel: &TerminalPanel, scope: Option<Scope>) -> bool {
        Self::current(panel, scope).as_ref() == Some(self)
    }

    pub(super) fn activity(&self) -> u64 {
        self.activity
    }
}

/// An approval is the exact rendered command, stage and observed revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReviewToken {
    activity: CancelToken,
    command: String,
    target: String,
    environment: String,
    revision: u64,
    production_step: bool,
}

impl ReviewToken {
    pub(super) fn current(panel: &TerminalPanel, scope: Option<Scope>) -> Option<Self> {
        let activity = CancelToken::current(panel, scope)?;
        let (review, revision, production_step) = match &panel.state {
            State::Review(review, revision) => (review, revision, false),
            State::Production(review, revision) => (review, revision, true),
            _ => return None,
        };
        Some(Self {
            activity,
            command: review.command().into(),
            target: review.target().into(),
            environment: review.environment().into(),
            revision: *revision,
            production_step,
        })
    }

    pub(super) fn matches(&self, panel: &TerminalPanel, scope: Option<Scope>) -> bool {
        Self::current(panel, scope).as_ref() == Some(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Idle,
    Compose,
    LocalRequest,
    ExplanationReady,
    DraftReady,
    ReviewPending,
    ProductionReviewPending,
    Unavailable,
    Stale,
}

impl Stage {
    fn from_state(state: &State, same_session: bool, review_current: bool) -> Self {
        if matches!(state, State::Closed) {
            return Self::Idle;
        }
        if !same_session {
            return Self::Stale;
        }
        match state {
            State::Closed => Self::Idle,
            State::Ask(..) => Self::Compose,
            State::Loading { .. } => Self::LocalRequest,
            State::Explanation(_) => Self::ExplanationReady,
            State::Edit(_) => Self::DraftReady,
            State::Review(..) if review_current => Self::ReviewPending,
            State::Production(..) if review_current => Self::ProductionReviewPending,
            State::Review(..) | State::Production(..) => Self::Stale,
            State::Failed(_) => Self::Unavailable,
        }
    }

    fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Idle, false) => "No active draft",
            (Self::Idle, true) => "Không có lệnh nháp",
            (Self::Compose, false) => "Composing",
            (Self::Compose, true) => "Đang soạn yêu cầu",
            (Self::LocalRequest, false) => "Local request in progress",
            (Self::LocalRequest, true) => "Đang xử lý yêu cầu cục bộ",
            (Self::ExplanationReady, false) => "Explanation ready",
            (Self::ExplanationReady, true) => "Đã có giải thích",
            (Self::DraftReady, false) => "Draft ready for editing",
            (Self::DraftReady, true) => "Lệnh nháp chờ chỉnh sửa",
            (Self::ReviewPending, false) => "Human review pending",
            (Self::ReviewPending, true) => "Chờ người dùng kiểm tra",
            (Self::ProductionReviewPending, false) => "Production confirmation pending",
            (Self::ProductionReviewPending, true) => "Chờ xác nhận Production",
            (Self::Unavailable, false) => "Draft unavailable",
            (Self::Unavailable, true) => "Không có lệnh nháp hợp lệ",
            (Self::Stale, false) => "Review expired",
            (Self::Stale, true) => "Kiểm tra đã hết hiệu lực",
        }
    }

    fn evidence(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::ReviewPending | Self::ProductionReviewPending, false) => {
                "No insertion approval recorded. Review the exact command below; only the existing draft workflow can insert without Enter."
            }
            (Self::ReviewPending | Self::ProductionReviewPending, true) => {
                "Chưa ghi nhận xác nhận chèn lệnh. Kiểm tra đúng lệnh bên dưới; chỉ luồng nháp hiện có mới có thể chèn mà không nhấn Enter."
            }
            (Self::Stale, false) => {
                "The target or terminal revision changed. This review is not valid."
            }
            (Self::Stale, true) => {
                "Đích hoặc phiên bản terminal đã đổi. Kiểm tra này không còn hợp lệ."
            }
            (_, false) => "No action approval or remote execution is recorded by this panel.",
            (_, true) => "Bảng này không ghi nhận phê duyệt thao tác hoặc thực thi từ xa.",
        }
    }
}

pub(super) fn production_badge(desktop: &Desktop) -> Option<Div> {
    if !Scope::current(desktop).is_some_and(|scope| scope.production()) {
        return None;
    }
    Some(status_pill(
        Some(ShellIcon::AlertTriangle),
        "Production",
        theme::prod(),
        theme::warning_bg(),
        theme::prod(),
    ))
}

fn identity_field(label: &'static str, value: String, mono: bool) -> Div {
    let full = value.clone();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgb(theme::muted()))
                .child(label),
        )
        .child(
            div()
                .id(label)
                .min_w_0()
                .text_size(px(13.))
                .when(mono, |text| text.font_family(MONO))
                .tooltip(move |_, cx| text_tooltip(full.clone(), cx))
                .text_color(rgb(theme::text()))
                .child(value),
        )
}

pub(super) fn stage(desktop: &Desktop) -> Stage {
    let panel = &desktop.terminal_ai;
    let scope = Scope::current(desktop);
    let same_session = scope.as_ref().is_some_and(|scope| {
        panel.session == Some(scope.tab) && panel.request_scope.as_ref() == Some(scope)
    });
    let review_current = if let State::Review(review, revision)
    | State::Production(review, revision) = &panel.state
    {
        let (target, environment) = desktop.ai_target();
        review.target() == target
            && review.environment() == environment
            && desktop
                .sessions
                .current()
                .is_some_and(|session| session.terminal.state().0 == *revision)
    } else {
        false
    };
    Stage::from_state(&panel.state, same_session, review_current)
}

pub(super) fn view(desktop: &Desktop, stage: Stage) -> Div {
    let scope = Scope::current(desktop);
    let vi = theme::is_vi();

    let mut body = div().flex().flex_col().min_w_0().gap_2()
        .child(div().flex().flex_wrap().items_center().gap_2()
            .child(status_pill(Some(ShellIcon::Lock), t("Draft only", "Chỉ lệnh nháp"), theme::cyan_accent(),
                theme::info_bg(), theme::border()))
            .child(status_pill(None, t("Human control", "Người dùng điều khiển"), theme::text(),
                theme::surface_elevated(), theme::border()))
            .child(status_pill(None, stage.label(vi), theme::text(), theme::muted_pill_bg(), theme::border())))
        .child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(t(
            "Delegated execution is unavailable. Opening this center never starts a model, connection or command.",
            "Chưa hỗ trợ thực thi ủy quyền. Mở bảng này không khởi chạy mô hình, kết nối hoặc lệnh.",
        )));

    if let Some(scope) = &scope {
        body =
            body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border_subtle()))
                    .bg(rgb(theme::bg()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("Current terminal", "Terminal hiện tại")),
                            )
                            .child(status_pill(
                                scope.production().then_some(ShellIcon::AlertTriangle),
                                scope.environment_label(vi),
                                if scope.production() {
                                    theme::prod()
                                } else {
                                    theme::muted()
                                },
                                if scope.production() {
                                    theme::warning_bg()
                                } else {
                                    theme::muted_pill_bg()
                                },
                                if scope.production() {
                                    theme::prod()
                                } else {
                                    theme::border()
                                },
                            )),
                    )
                    .child(identity_field(
                        t("Host", "Máy chủ"),
                        if scope.remote {
                            scope.host_label.clone()
                        } else {
                            t("Local shell", "Shell cục bộ").into()
                        },
                        false,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(FIELD_MIN_WIDTH))
                                    .child(identity_field(
                                        t("Endpoint", "Địa chỉ"),
                                        scope.endpoint.clone().unwrap_or_else(|| {
                                            if scope.remote {
                                                t("Unknown", "Chưa xác định").into()
                                            } else {
                                                t("Not applicable", "Không áp dụng").into()
                                            }
                                        }),
                                        true,
                                    )),
                            )
                            .child(div().flex_1().min_w(px(FIELD_MIN_WIDTH)).child(
                                identity_field(
                                    t("SSH account", "Tài khoản SSH"),
                                    scope.account_label(vi),
                                    true,
                                ),
                            )),
                    )
                    .when(scope.remote, |card| {
                        card.child(identity_field(
                            t("Profile identity", "Định danh hồ sơ"),
                            match &scope.saved_identity {
                                Some((id, revision)) if *revision != 0 => {
                                    format!("{id} · {} {revision}", t("rev", "bản"))
                                }
                                _ => t("Not saved", "Chưa lưu").into(),
                            },
                            true,
                        ))
                    })
                    .child(identity_field(
                        t("Route snapshot", "Tuyến của phiên"),
                        scope.route_label(vi),
                        true,
                    )),
            );
    } else {
        body = body.child(div().text_sm().text_color(rgb(theme::muted())).child(t(
            "Select a terminal session to review its context.",
            "Chọn một phiên terminal để kiểm tra ngữ cảnh.",
        )));
    }

    body = body.child(div().flex().flex_col().gap_1()
        .child(identity_field(t("Provider / model", "Nhà cung cấp / mô hình"), if cfg!(target_os = "macos") {
            t("Apple Intelligence · system model; availability is checked only on explicit request.",
              "Apple Intelligence · mô hình hệ thống; chỉ kiểm tra khả dụng khi gửi yêu cầu.")
        } else {
            t("Apple Intelligence · unavailable on this OS.", "Apple Intelligence · không khả dụng trên hệ điều hành này.")
        }.into(), false))
        .child(identity_field(t("Request scope", "Phạm vi yêu cầu"), t(
            "One explicit short request or selected line. No unattended steps or task history.",
            "Một yêu cầu ngắn hoặc một dòng được chọn rõ ràng. Không chạy ngầm và không lưu lịch sử tác vụ.",
        ).into(), false))
        .child(callout_box(
            if stage == Stage::Stale { ShellIcon::AlertTriangle } else { ShellIcon::Info },
            if stage == Stage::Stale { theme::prod() } else { theme::cyan_accent() },
            if stage == Stage::Stale { theme::warning_bg() } else { theme::info_bg() },
            theme::border(), t("Review evidence", "Bằng chứng kiểm tra"), stage.evidence(vi),
        )));
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::{Profile, Protocol};
    use workspace_core::ai::{CommandDraft, CommandDraftReview};

    fn host(id: &str, jump: &str, env: Environment) -> Host {
        let mut host = Host {
            id: id.into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: "same-name".into(),
                address: "2001:db8::10".into(),
                port: 2222,
                protocol: Protocol::Ssh,
                environment: env,
                tags: String::new(),
            },
            options: Default::default(),
        };
        host.options.proxy_jump = Some(jump.into());
        host
    }

    #[test]
    fn selected_scope_distinguishes_same_names_accounts_and_routes() {
        let a = host("1", "jump-a.example.test", Environment::Production);
        let b = host("2", "jump-b.example.test", Environment::Staging);
        let first = Scope::from_parts(
            7,
            Some("same-name"),
            Some(&a),
            Some("deploy"),
            Some(Environment::Production),
        );
        let second = Scope::from_parts(
            8,
            Some("same-name"),
            Some(&b),
            Some("ops"),
            Some(Environment::Staging),
        );
        assert_ne!(first, second);
        assert_eq!(first.endpoint.as_deref(), Some("[2001:db8::10]:2222"));
        assert_eq!(second.account_label(true), "ops");
        assert_eq!(first.route_label(false), "ProxyJump · jump-a.example.test");
        assert_eq!(first.environment_label(false), "Production");
        assert_eq!(first.environment_label(true), "Production");
        assert!(first.production());
        assert!(!second.production());

        let unknown = Scope::from_parts(9, Some("ad-hoc"), None, None, None);
        assert_eq!(unknown.environment_label(false), "Environment unknown");
        assert_eq!(unknown.account_label(true), "Chưa xác định");
    }

    #[test]
    fn stale_cancel_cannot_discard_a_new_activity_or_another_target() {
        let host = host("one", "jump-a.example.test", Environment::Production);
        let scope = Scope::from_parts(
            7,
            Some("same-name"),
            Some(&host),
            Some("deploy"),
            Some(Environment::Production),
        );
        let mut panel = TerminalPanel {
            activity_id: 1,
            request_scope: Some(scope.clone()),
            session: Some(7),
            state: State::Failed("synthetic"),
            ..Default::default()
        };
        let token = CancelToken::current(&panel, Some(scope.clone())).unwrap();
        assert!(token.matches(&panel, Some(scope.clone())));
        panel.activity_id = 2;
        assert!(!token.matches(&panel, Some(scope.clone())));
        panel.activity_id = 1;
        let mut changed = scope.clone();
        changed.account = Some("other".into());
        assert!(!token.matches(&panel, Some(changed)));
        let mut changed = scope.clone();
        changed.route = Some("jump-b.example.test".into());
        assert!(!token.matches(&panel, Some(changed)));
        panel.session = Some(8);
        assert!(CancelToken::current(&panel, Some(scope)).is_none());
    }

    #[test]
    fn review_click_is_bound_to_exact_command_revision_stage_and_scope() {
        let host = host("one", "jump-a.example.test", Environment::Production);
        let scope = Scope::from_parts(
            7,
            Some("same-name"),
            Some(&host),
            Some("deploy"),
            Some(Environment::Production),
        );
        let review = |command| {
            CommandDraftReview::new(
                CommandDraft::inspection(command).unwrap(),
                "same-name",
                "Production",
            )
            .unwrap()
        };
        let mut panel = TerminalPanel {
            activity_id: 7,
            session: Some(7),
            request_scope: Some(scope.clone()),
            state: State::Review(review("df -h"), 5),
            ..Default::default()
        };
        let token = ReviewToken::current(&panel, Some(scope.clone())).unwrap();
        assert!(token.matches(&panel, Some(scope.clone())));
        panel.state = State::Review(review("ls -la"), 5);
        assert!(!token.matches(&panel, Some(scope.clone())));
        panel.state = State::Review(review("df -h"), 6);
        assert!(!token.matches(&panel, Some(scope.clone())));
        panel.state = State::Production(review("df -h"), 5);
        assert!(!token.matches(&panel, Some(scope.clone())));
        panel.state = State::Review(review("df -h"), 5);
        let mut changed = scope.clone();
        changed.account = Some("other".into());
        assert!(!token.matches(&panel, Some(changed)));
        panel.activity_id = 8;
        assert!(!token.matches(&panel, Some(scope)));
    }

    #[test]
    fn logical_width_budget_keeps_identity_controls_readable() {
        // Expanded sidebar, terminal padding, AI card padding and identity
        // card padding. Narrower panes are explicitly flex-wrap containers.
        for width in [720., 960., 1280., 1440.] {
            let inner = width - crate::theme::SIDEBAR_WIDTH - 16. - 24. - 16.;
            assert!(inner >= FIELD_MIN_WIDTH * 2. + 12.);
        }
    }

    #[test]
    fn draft_stages_never_invent_an_approval_or_remote_execution() {
        let review = || {
            CommandDraftReview::new(
                CommandDraft::inspection("df -h").unwrap(),
                "same-name",
                "Production",
            )
            .unwrap()
        };
        assert_eq!(Stage::from_state(&State::Closed, false, false), Stage::Idle);
        assert_eq!(
            Stage::from_state(&State::Review(review(), 5), true, true),
            Stage::ReviewPending
        );
        assert_eq!(
            Stage::from_state(&State::Production(review(), 5), true, true),
            Stage::ProductionReviewPending
        );
        assert_eq!(
            Stage::from_state(&State::Review(review(), 5), true, false),
            Stage::Stale
        );
        assert_eq!(
            Stage::from_state(&State::Review(review(), 5), false, true),
            Stage::Stale
        );
        assert!(
            Stage::ReviewPending
                .evidence(false)
                .contains("No insertion approval")
        );
        assert!(
            Stage::ProductionReviewPending
                .evidence(true)
                .contains("Chưa ghi nhận")
        );
        assert!(
            Stage::ProductionReviewPending
                .label(true)
                .contains("Production")
        );
    }
}
