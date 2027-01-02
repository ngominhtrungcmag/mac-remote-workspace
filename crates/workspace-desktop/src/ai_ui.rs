//! Explicit, transient on-device actions. No background prompts or history.
mod center;
mod draft_scope;
use super::{
    Desktop, MONO,
    components::{button, field_error},
    home::Input,
    theme::{self, t},
};
use draft_scope::{DraftScope, draft_scope_matches};
use gpui::{Context, Div, Entity, Window, div, prelude::*, px, rgb};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use workspace_core::ai::{
    AiAvailability, AiContext, AiRequest, AiResponse, AiTask, CommandDraft, CommandDraftReview,
    ContextLimits, OnDeviceProvider, TerminalSelectionContext,
};

pub(super) struct Job(Arc<AtomicBool>);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl Job {
    pub(super) fn start(
        request: AiRequest,
        cx: &mut Context<Desktop>,
        finish: impl FnOnce(&mut Desktop, Result<AiResponse, AiAvailability>, &mut Context<Desktop>)
        + 'static,
    ) -> Self {
        let job = Self(Arc::default());
        let cancelled = job.0.clone();
        let worker = cancelled.clone();
        let task = cx
            .background_executor()
            .spawn(async move { OnDeviceProvider::respond(request, &worker) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                // The old job is dropped when the report, tab or PTY changes.
                if !cancelled.load(Ordering::Acquire) {
                    finish(desktop, result, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        job
    }
}

pub(super) fn availability_message(reason: AiAvailability) -> &'static str {
    match reason {
        AiAvailability::UnsupportedOs => t(
            "On-device AI requires macOS 26 or later.",
            "AI trên thiết bị yêu cầu macOS 26 trở lên.",
        ),
        AiAvailability::IneligibleDevice => t(
            "This device does not support Apple Intelligence.",
            "Thiết bị này không hỗ trợ Apple Intelligence.",
        ),
        AiAvailability::Disabled => t(
            "Apple Intelligence is off. You can enable it in System Settings.",
            "Apple Intelligence đang tắt. Bạn có thể bật trong Cài đặt hệ thống.",
        ),
        AiAvailability::ModelNotReady => t(
            "Apple Intelligence is preparing the model. Try again later.",
            "Apple Intelligence đang chuẩn bị mô hình. Hãy thử lại sau.",
        ),
        AiAvailability::HelperMissing => t(
            "This build has no signed AI helper. Use the macOS app bundle.",
            "Bản dựng này chưa có helper AI có chữ ký. Hãy dùng gói ứng dụng macOS.",
        ),
        AiAvailability::Timeout => t(
            "The local model timed out. Try again.",
            "Mô hình cục bộ hết thời gian chờ. Hãy thử lại.",
        ),
        AiAvailability::Cancelled => t("AI request cancelled.", "Đã hủy yêu cầu AI."),
        AiAvailability::MalformedResponse => t(
            "AI returned no supported result. Try a simpler request.",
            "AI không trả về kết quả hợp lệ. Hãy thử yêu cầu đơn giản hơn.",
        ),
        AiAvailability::ProtocolError => t(
            "Could not verify the AI helper or its response.",
            "Không thể xác minh helper AI hoặc phản hồi.",
        ),
        _ => t(
            "The on-device model is unavailable.",
            "Mô hình trên thiết bị hiện không khả dụng.",
        ),
    }
}

#[derive(Default)]
pub(super) struct TerminalPanel {
    /// The session the request was made from; a draft is never inserted elsewhere.
    session: Option<u64>,
    activity_id: u64,
    request_scope: Option<center::Scope>,
    center_open: bool,
    state: State,
    error: Option<&'static str>,
}

#[derive(Default)]
enum State {
    #[default]
    Closed,
    Ask(AiTask, Entity<Input>),
    Loading {
        _job: Job,
    },
    Explanation(String),
    Edit(Entity<Input>),
    Review(CommandDraftReview, u64),
    Production(CommandDraftReview, u64),
    Failed(&'static str),
}

fn next_activity() -> u64 {
    // Activities are created only on the GPUI thread. Never reuse an identity
    // after the panel is reset or a new goal is composed.
    thread_local! { static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }
    NEXT.with(|next| {
        let id = next
            .get()
            .checked_add(1)
            .expect("AI activity identity exhausted");
        next.set(id);
        id
    })
}

impl TerminalPanel {
    fn scope_matches(&self, scope: Option<center::Scope>) -> bool {
        self.request_scope.is_some() && self.request_scope == scope
    }

    pub(super) fn center_open(&self) -> bool {
        self.center_open
    }

    pub(super) fn toggle_center(&mut self) {
        self.center_open = !self.center_open;
    }

    fn clear_draft(&mut self) {
        let center_open = self.center_open;
        *self = Self {
            center_open,
            ..Self::default()
        };
        // Dropping a loading state signals its actual on-device job to cancel.
    }

    pub(super) fn invalidate_preview(&mut self) {
        if matches!(self.state, State::Review(..) | State::Production(..)) {
            self.state = State::Failed(
                "Terminal input changed. Review a new draft at an empty shell prompt.",
            );
        }
    }

    pub(super) fn selecting(&self) -> bool {
        matches!(self.state, State::Ask(AiTask::ExplainTerminalSelection, _))
    }

    pub(super) fn open(&self) -> bool {
        !matches!(self.state, State::Closed)
    }
}

fn request(task: AiTask, text: &str) -> Result<AiRequest, &'static str> {
    let invalid = "Use a short, non-empty line without secrets or control characters.";
    let context = match task {
        AiTask::DraftCommand => AiContext::CommandRequest(text.into()),
        AiTask::ExplainTerminalSelection => {
            AiContext::TerminalSelection(TerminalSelectionContext::new(text).map_err(|_| invalid)?)
        }
        _ => return Err(invalid),
    };
    let request = AiRequest::new(task, context, ContextLimits::default()).map_err(|_| invalid)?;
    if request.prompt().contains("[REDACTED]") {
        return Err(invalid);
    }
    Ok(request)
}

fn insertion(review: &mut CommandDraftReview, production: bool) -> Option<Vec<u8>> {
    CommandDraft::inspection(review.command()).ok()?;
    let mut bytes = if production {
        review.confirm_production()
    } else {
        review.confirm()
    }
    .ok()?;
    // Never submit a line. Enter is a separate operator action in the PTY.
    if bytes.pop() != Some(b'\r') || bytes != review.command().as_bytes() {
        return None;
    }
    Some(bytes)
}

impl Desktop {
    pub(super) fn ai_eligible(&self) -> bool {
        self.accepts_terminal_input()
            && self.sessions.current().is_some_and(|s| {
                let remote = s.host.is_some() || s.retry_host.is_some();
                s.terminal.accepts_input()
                    && (!remote
                        || (s.host.is_some()
                            && s.retry_host.as_ref().is_some_and(|host| {
                                s.environment == Some(host.profile.environment)
                            })
                            && s.ssh_user.as_ref().is_some_and(|user| !user.is_empty())))
            })
    }

    pub(super) fn ask_ai(
        &mut self,
        task: AiTask,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ai_eligible() {
            return;
        }
        let (hint, hint_vi, limit) = if task == AiTask::DraftCommand {
            (
                "Describe a check, e.g. show free disk space",
                "Mô tả yêu cầu, ví dụ kiểm tra dung lượng trống",
                1024,
            )
        } else {
            (
                "Click a terminal row or paste one line of output",
                "Chọn một dòng terminal hoặc dán một dòng kết quả",
                8192,
            )
        };
        let input = cx.new(|cx| Input::new(hint, text, limit, cx).with_placeholder_vi(hint_vi));
        window.focus(&input.read(cx).focus);
        self.terminal_ai = TerminalPanel {
            session: self.sessions.selected(),
            activity_id: next_activity(),
            request_scope: center::Scope::current(self),
            center_open: self.terminal_ai.center_open,
            state: State::Ask(task, input),
            error: None,
        };
        cx.notify();
    }

    pub(super) fn select_ai_line(
        &mut self,
        revision: u64,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.terminal_ai.selecting() {
            return;
        }
        let line = self
            .sessions
            .current()
            .and_then(|s| s.snapshot.as_ref())
            .filter(|s| s.revision == revision)
            .and_then(|s| s.lines.get(row))
            .map(|s| s.trim_end());
        let Some(text) = line.filter(|s| request(AiTask::ExplainTerminalSelection, s).is_ok())
        else {
            self.terminal_ai.error = Some("Select a stable, non-empty row without sensitive data.");
            cx.notify();
            return;
        };
        self.ask_ai(
            AiTask::ExplainTerminalSelection,
            text.to_owned(),
            window,
            cx,
        );
    }

    fn generate(&mut self, cx: &mut Context<Self>) {
        if !self.ai_eligible() {
            return;
        }
        if !self.terminal_ai.scope_matches(center::Scope::current(self)) {
            self.terminal_ai.state = State::Failed(t(
                "Terminal context changed. Review a new draft.",
                "Ngữ cảnh terminal đã đổi. Hãy kiểm tra lệnh nháp mới.",
            ));
            cx.notify();
            return;
        }
        let State::Ask(task, field) = &self.terminal_ai.state else {
            return;
        };
        let request = match request(*task, &field.read(cx).value) {
            Ok(value) => value,
            Err(message) => {
                self.terminal_ai.error = Some(message);
                cx.notify();
                return;
            }
        };
        let activity = self.terminal_ai.activity_id;
        let job = Job::start(request, cx, move |this, result, cx| {
            if this.terminal_ai.activity_id != activity {
                return;
            }
            if !this.terminal_ai.scope_matches(center::Scope::current(this)) {
                this.terminal_ai.state = State::Failed(t(
                    "Terminal context changed. Review a new draft.",
                    "Ngữ cảnh terminal đã đổi. Hãy kiểm tra lệnh nháp mới.",
                ));
                return;
            }
            this.terminal_ai.state = match result {
                Ok(AiResponse::Explanation(text)) => State::Explanation(text),
                Ok(AiResponse::CommandDraft(draft)) => State::Edit(cx.new(|cx| {
                    Input::new("Inspection command", draft.as_str().to_owned(), 128, cx)
                        .with_placeholder_vi("Lệnh kiểm tra")
                })),
                Ok(_) => State::Failed("Unexpected AI reply."),
                Err(reason) => State::Failed(availability_message(reason)),
            };
        });
        self.terminal_ai = TerminalPanel {
            session: self.sessions.selected(),
            activity_id: self.terminal_ai.activity_id,
            request_scope: self.terminal_ai.request_scope.clone(),
            center_open: self.terminal_ai.center_open,
            state: State::Loading { _job: job },
            error: None,
        };
        cx.notify();
    }

    fn ai_target(&self) -> (&str, &str) {
        let session = self.sessions.current();
        (
            session
                .and_then(|s| s.host.as_deref())
                .unwrap_or("Local shell"),
            session
                .and_then(|s| s.environment)
                .map_or("Local", |e| e.label()),
        )
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        if !self.ai_eligible() {
            return;
        }
        if !self.terminal_ai.scope_matches(center::Scope::current(self)) {
            self.terminal_ai.state = State::Failed(t(
                "Terminal context changed. Review a new draft.",
                "Ngữ cảnh terminal đã đổi. Hãy kiểm tra lệnh nháp mới.",
            ));
            cx.notify();
            return;
        }
        let State::Edit(input) = &self.terminal_ai.state else {
            return;
        };
        let (target, environment) = self.ai_target();
        let review = CommandDraft::inspection(&input.read(cx).value)
            .and_then(|draft| CommandDraftReview::new(draft, target, environment));
        match review {
            Ok(review) => {
                self.terminal_ai.error = None;
                if let Some(revision) = self
                    .sessions
                    .current()
                    .and_then(|s| s.snapshot.as_ref())
                    .map(|s| s.revision)
                {
                    self.terminal_ai.state = State::Review(review, revision);
                }
            }
            Err(_) => {
                self.terminal_ai.error = Some(
                    "Unsupported command or target. Use an inspection command such as df -h or ls -la.",
                )
            }
        }
        cx.notify();
    }

    fn insert(&mut self, production: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ai_eligible() || self.palette_open || self.preedit.is_some() {
            return;
        }
        if !self.terminal_ai.scope_matches(center::Scope::current(self)) {
            self.terminal_ai.state = State::Failed(t(
                "Terminal context changed. Review a new draft.",
                "Ngữ cảnh terminal đã đổi. Hãy kiểm tra lệnh nháp mới.",
            ));
            cx.notify();
            return;
        }
        let (mut review, revision) = match (&self.terminal_ai.state, production) {
            (State::Review(review, revision), false)
            | (State::Production(review, revision), true) => (review.clone(), *revision),
            _ => return,
        };
        let reviewed = DraftScope {
            session: self.terminal_ai.session,
            target: (review.target(), review.environment()),
            revision,
        };
        let current = self.sessions.current().and_then(|session| {
            Some(DraftScope {
                session: self.sessions.selected(),
                target: self.ai_target(),
                revision: session.snapshot.as_ref()?.revision,
            })
        });
        // Check identity and displayed revision before reading any live snapshot.
        // A different selected session must not be probed for a previous review.
        if !draft_scope_matches(reviewed, current)
            || !self
                .sessions
                .current()
                .is_some_and(|session| session.terminal.snapshot(revision).is_none())
        {
            self.terminal_ai.state =
                State::Failed("Terminal changed. Review a new draft at an empty shell prompt.");
        } else if review.environment() == "Production" && !production {
            self.terminal_ai.state = State::Production(review, revision);
        } else if let Some(bytes) = insertion(&mut review, production) {
            self.terminal_ai.clear_draft();
            self.send_terminal_input(&bytes, cx);
            window.focus(&self.terminal_focus);
        } else {
            self.terminal_ai.state = State::Failed("Command rejected.");
        }
        cx.notify();
    }

    pub(super) fn ai_panel(&self, cx: &mut Context<Self>) -> Div {
        let center_open = self.terminal_ai.center_open();
        let stage = center::stage(self);
        let center_stage = center_open.then_some(stage);
        let cancel_token =
            center::CancelToken::current(&self.terminal_ai, center::Scope::current(self));
        let scope_at_render = center::Scope::current(self);
        let stale_dismiss = (cancel_token.is_none()
            && self.terminal_ai.open()
            && self.terminal_ai.activity_id != 0)
            .then_some((self.terminal_ai.activity_id, self.terminal_ai.session));
        let activity = self.terminal_ai.activity_id;
        let review_token =
            center::ReviewToken::current(&self.terminal_ai, center::Scope::current(self));
        let state = &self.terminal_ai.state;
        let row = div().flex().flex_wrap().items_center().gap_2();
        let body = match state {
            State::Closed if !center_open => return div(),
            State::Closed => div(),
            State::Ask(task, input) => {
                let draft = *task == AiTask::DraftCommand;
                div().flex().flex_col().gap_1()
                    .child(if draft {
                        t(
                            "Only your request goes to Apple Intelligence. Use a read-only check.",
                            "Chỉ yêu cầu của bạn được gửi tới Apple Intelligence. Hãy dùng lệnh chỉ đọc.",
                        )
                    } else {
                        t(
                            "Only this line goes to Apple Intelligence. Remove any secrets before sharing.",
                            "Chỉ dòng này được gửi tới Apple Intelligence. Xóa thông tin nhạy cảm trước khi chia sẻ.",
                        )
                    })
                    .child(row.child(div().flex_1().min_w(px(180.)).child(input.clone()))
                    .child(button("ai-submit", if draft { t("Generate draft", "Tạo lệnh nháp") } else { t("Explain line", "Giải thích dòng") }, true).on_click(cx.listener(move |this, _, _, cx| { if this.terminal_ai.activity_id == activity { this.generate(cx); } }))))
            }
            State::Loading { .. } => {
                row.child(t("Working on this Mac…", "Đang xử lý trên máy Mac…"))
            }
            State::Failed(message) => row.child(field_error(*message)),
            State::Explanation(text) => div().child(
                div()
                    .id("ai-explanation")
                    .max_h(px(112.))
                    .overflow_y_scroll()
                    .child(text.clone()),
            ),
            State::Edit(input) => row
                .child(t("Edit draft", "Sửa lệnh nháp"))
                .child(div().flex_1().min_w(px(180.)).child(input.clone()))
                .child(
                    button("ai-preview", t("Preview", "Xem trước"), true).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if this.terminal_ai.activity_id == activity {
                                this.preview(cx);
                            }
                        },
                    )),
                ),
            State::Review(review, _) | State::Production(review, _) => {
                let insert_token = review_token.clone();
                let edit_token = review_token;
                let production = matches!(state, State::Production(..));
                let is_prod = review.environment() == "Production";
                div().flex().flex_col().gap_1()
                    .child(div().text_color(rgb(if is_prod { theme::prod() } else { theme::text() }))
                        .child(if theme::is_vi() {
                            format!("{} · {} · Kiểm tra dấu nhắc trống. Tự nhấn Enter để chạy.", review.target(), review.environment())
                        } else {
                            format!("{} · {} · Check for an empty shell prompt. Press Enter yourself to run.", review.target(), review.environment())
                        }))
                    .child(row.child(div().font_family(MONO).flex_1().child(review.command().to_owned()))
                        .child(button("ai-edit", t("Edit", "Sửa"), false).on_click(cx.listener(move |this, _, window, cx| {
                            if !edit_token.as_ref().is_some_and(|token| token.matches(&this.terminal_ai, center::Scope::current(this))) {
                                return;
                            }
                            if let State::Review(review, _) | State::Production(review, _) = &this.terminal_ai.state {
                                let input = cx.new(|cx| Input::new("Inspection command", review.command().into(), 128, cx).with_placeholder_vi("Lệnh kiểm tra"));
                                window.focus(&input.read(cx).focus);
                                this.terminal_ai.state = State::Edit(input);
                                cx.notify();
                            }
                        })))
                        .child(button(
                            if production { "ai-production" } else { "ai-confirm" },
                            if production {
                                t("Confirm production insert", "Xác nhận chèn lên Production")
                            } else if is_prod {
                                t("Review production", "Xem lại Production")
                            } else {
                                t("Insert without Enter", "Chèn không nhấn Enter")
                            },
                            !is_prod,
                        )
                            .on_click(cx.listener(move |this, _, window, cx| { if insert_token.as_ref().is_some_and(|token| token.matches(&this.terminal_ai, center::Scope::current(this))) { this.insert(production, window, cx); } }))))
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface()))
            .text_color(rgb(theme::text()))
            .text_size(px(13.))
            .line_height(px(19.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(if center_open {
                                t("Agent review center", "Trung tâm kiểm tra Agent")
                            } else {
                                t("On-device AI", "AI trên thiết bị")
                            }),
                    )
                    .when(center_open, |header| {
                        header.children(center::production_badge(self))
                    })
                    .when_some(cancel_token, |header, token| {
                        header.child(
                            button(
                                "close-ai",
                                match state {
                                    State::Loading { .. } => t("Cancel request", "Hủy yêu cầu"),
                                    State::Explanation(_) => {
                                        t("Close explanation", "Đóng giải thích")
                                    }
                                    State::Failed(_) => t("Dismiss", "Bỏ qua"),
                                    State::Ask(..) => t("Discard request", "Bỏ yêu cầu"),
                                    _ => t("Discard draft", "Bỏ lệnh nháp"),
                                },
                                false,
                            )
                            .id(("close-ai", token.activity()))
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    if token
                                        .matches(&this.terminal_ai, center::Scope::current(this))
                                    {
                                        this.terminal_ai.clear_draft();
                                        if this.accepts_terminal_input() {
                                            window.focus(&this.terminal_focus);
                                        } else {
                                            window.focus(
                                                &this.route_focus[super::Tab::Terminal as usize],
                                            );
                                        }
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                    })
                    .when_some(stale_dismiss, |header, (activity, session)| {
                        header.child(
                            button(
                                "dismiss-stale-draft",
                                t("Dismiss expired draft", "Bỏ lệnh nháp hết hiệu lực"),
                                false,
                            )
                            .id(("dismiss-stale-draft", activity))
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    if this.terminal_ai.activity_id == activity
                                        && this.terminal_ai.session == session
                                    {
                                        this.terminal_ai.clear_draft();
                                        if this.accepts_terminal_input() {
                                            window.focus(&this.terminal_focus);
                                        } else {
                                            window.focus(
                                                &this.route_focus[super::Tab::Terminal as usize],
                                            );
                                        }
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                    })
                    .when(center_open, |header| {
                        header.child(
                            button("hide-agent-center", t("Hide center", "Ẩn trung tâm"), false)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if this.terminal_ai.center_open
                                        && center::Scope::current(this) == scope_at_render
                                    {
                                        this.terminal_ai.center_open = false;
                                        if this.accepts_terminal_input() {
                                            window.focus(&this.terminal_focus);
                                        } else {
                                            window.focus(
                                                &this.route_focus[super::Tab::Terminal as usize],
                                            );
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .when_some(center_stage, |panel, stage| {
                panel.child(
                    div()
                        .id("agent-review-center-scroll")
                        .max_h(px(center::MAX_CENTER_HEIGHT))
                        .overflow_y_scroll()
                        .child(center::view(self, stage)),
                )
            })
            .when(
                self.terminal_ai.open() && stage != center::Stage::Stale,
                |panel| panel.child(body),
            )
            .when(!center_open && stage == center::Stage::Stale, |panel| {
                panel.child(field_error(t(
                    "Review expired. Discard this draft and review a new one.",
                    "Kiểm tra đã hết hiệu lực. Bỏ lệnh nháp này và tạo kiểm tra mới.",
                )))
            })
            .children(self.terminal_ai.error.map(field_error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_center_toggle_starts_no_job_and_discard_signals_existing_job() {
        let mut panel = TerminalPanel::default();
        panel.toggle_center();
        assert!(panel.center_open());
        assert!(!panel.open());
        assert_eq!(panel.activity_id, 0);
        assert!(panel.session.is_none());

        let cancelled = Arc::new(AtomicBool::new(false));
        let first = next_activity();
        panel.activity_id = first;
        panel.session = Some(7);
        panel.state = State::Loading {
            _job: Job(cancelled.clone()),
        };
        panel.clear_draft();
        assert!(cancelled.load(Ordering::Acquire));
        assert!(panel.center_open());
        assert!(!panel.open());
        assert_eq!(panel.activity_id, 0);
        assert_ne!(first, next_activity());
    }

    #[test]
    fn insertion_requires_production_approval_and_never_submits() {
        let mut review =
            CommandDraftReview::new(CommandDraft::new("df -h").unwrap(), "demo", "Production")
                .unwrap();
        assert!(insertion(&mut review, false).is_none());
        assert_eq!(insertion(&mut review, true).unwrap(), b"df -h");
        review.edit("date 01010101").unwrap();
        assert!(insertion(&mut review, true).is_none());
    }

    #[test]
    fn only_explicit_safe_input_can_start_a_job() {
        for task in [AiTask::ExplainTerminalSelection, AiTask::DraftCommand] {
            assert!(request(task, "token = canary").is_err());
            assert!(request(task, "").is_err());
            assert!(request(task, "disk space").is_ok());
        }
        assert!(request(AiTask::SearchHosts, "demo").is_err());
    }

    #[test]
    fn typing_or_dropping_the_panel_revokes_pending_work() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut panel = TerminalPanel {
            session: None,
            state: State::Loading {
                _job: Job(cancelled.clone()),
            },
            error: None,
            ..Default::default()
        };
        let review = CommandDraftReview::new(
            CommandDraft::inspection("df").unwrap(),
            "demo",
            "Production",
        )
        .unwrap();
        panel.state = State::Production(review, 3);
        assert!(cancelled.load(Ordering::Acquire));
        panel.invalidate_preview();
        assert!(matches!(panel.state, State::Failed(_)));
    }
}
