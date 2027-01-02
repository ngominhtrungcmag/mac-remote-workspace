use gpui::{
    Context, Div, FontWeight, PathPromptOptions, Stateful, div, prelude::*, px, rgb, uniform_list,
};
use workspace_core::importers::preview::{Finding, FindingKind, SourceFormat};

use super::{
    Desktop, Environment, Screen, button, ellipsis_text, heading,
    migration::{self, Disposition, Review},
    modal_overlay, note, store, t, text_tooltip, theme,
};

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    committing: bool,
    generation: u64,
    review: Option<Review>,
    selected: Vec<bool>,
    environment: Option<Environment>,
    error: Option<String>,
    pub(super) notice: Option<String>,
}

impl Screen {
    pub(super) fn choose_client_export(&mut self, cx: &mut Context<Desktop>) {
        if self.inventory_busy()
            || self.editor.is_some()
            || self.deleting.is_some()
            || self.has_overlay()
        {
            return;
        }
        self.close_menus();
        self.migration.open = true;
        self.migration.generation = self.migration.generation.saturating_add(1);
        self.migration.error = None;
        self.migration.notice = None;
        self.saving = true;
        self.error = None;
        let generation = self.migration.generation;
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                t(
                    "Choose an OpenSSH, PuTTY, mRemoteNG or MobaXterm export",
                    "Chọn tệp xuất OpenSSH, PuTTY, mRemoteNG hoặc MobaXterm",
                )
                .into(),
            ),
        });
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let result = match selected.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    executor
                        .spawn(async move {
                            let inventory = store::path().ok_or_else(|| {
                                "The local inventory directory is unavailable.".to_owned()
                            })?;
                            migration::review(&paths[0], &inventory).map(Some)
                        })
                        .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err("Couldn’t open the selected export.".into()),
            };
            let _ = view.update(cx, |desktop, cx| {
                let home = &mut desktop.home;
                if !home.migration.open || home.migration.generation != generation {
                    return;
                }
                home.saving = false;
                match result {
                    Ok(Some(review)) => {
                        home.migration.selected = review.default_selection();
                        home.migration.review = Some(review);
                        home.migration.environment = None;
                    }
                    Ok(None) => {
                        home.migration.open = false;
                    }
                    Err(error) => home.migration.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn dismiss_client_export(&mut self, cx: &mut Context<Desktop>) -> bool {
        if !self.migration.open || self.migration.committing {
            return false;
        }
        // Cancel pure file read/preview by generation. A late picker or worker
        // cannot reopen the dismissed modal or affect a later mutation.
        self.migration.open = false;
        self.migration.generation = self.migration.generation.saturating_add(1);
        self.migration.review = None;
        self.migration.selected.clear();
        self.migration.environment = None;
        self.migration.error = None;
        self.saving = false;
        cx.notify();
        true
    }

    fn add_client_export(&mut self, cx: &mut Context<Desktop>) {
        if self.saving || !self.migration.open {
            return;
        }
        let Some(environment) = self.migration.environment else {
            return;
        };
        if !self.migration.selected.iter().any(|selected| *selected) {
            return;
        }
        let Some(review) = self.migration.review.take() else {
            return;
        };
        self.saving = true;
        self.migration.committing = true;
        self.migration.error = None;
        let selected = self.migration.selected.clone();
        let generation = self.migration.generation;
        let task = cx.background_executor().spawn(async move {
            let result = store::path()
                .ok_or("The local inventory directory is unavailable.")
                .and_then(|path| review.apply(&path, &selected, environment));
            (review, result)
        });
        cx.spawn(async move |view, cx| {
            let (review, result) = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let home = &mut desktop.home;
                if home.migration.generation != generation {
                    return;
                }
                home.saving = false;
                home.migration.committing = false;
                match result {
                    Ok((hosts, summary)) => {
                        home.hosts = hosts;
                        home.keep_visible_selection();
                        home.migration.review = None;
                        home.migration.selected.clear();
                        home.migration.open = false;
                        home.migration.environment = None;
                        home.migration.notice = Some(if theme::is_vi() {
                            format!("Đã thêm {} hồ sơ. Không tự kết nối.", summary.added)
                        } else {
                            format!(
                                "Added {} profiles. No connections were opened.",
                                summary.added
                            )
                        });
                    }
                    Err(error) => {
                        home.migration.review = Some(review);
                        home.migration.error = Some(error.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn client_export_modal(&self, cx: &mut Context<Desktop>) -> Stateful<Div> {
        let state = &self.migration;
        let mut body = div()
            .max_h(px(650.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .p_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(t(
                        "Import from another client",
                        "Nhập từ ứng dụng khác",
                    )))
                    .child(
                        button("migration-close", t("Cancel", "Hủy"), false)
                            .when(state.committing, |b| b.opacity(0.45).cursor_default())
                            .when(!state.committing, |b| {
                                b.on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.home.dismiss_client_export(cx);
                                }))
                            }),
                    ),
            );
        if state.committing {
            body = body.child(div().p_4().child(note(t(
                "Adding selected hosts in one transaction…",
                "Đang thêm máy chủ đã chọn trong một giao dịch…",
            ))));
        } else if let Some(review) = state.review.as_ref() {
            let addable = review
                .rows
                .iter()
                .filter(|r| r.disposition == Disposition::Addable)
                .count();
            let duplicate = review
                .rows
                .iter()
                .filter(|r| r.disposition == Disposition::Duplicate)
                .count();
            let blocked = review.rows.len() - addable - duplicate;
            let selected = state.selected.iter().filter(|s| **s).count();
            let summary = format!(
                "{} · {} {} · {} {} · {} {}",
                source_name(review.source),
                review.rows.len(),
                t("entries", "mục"),
                duplicate,
                t("duplicates", "trùng"),
                blocked,
                t("blocked", "bị chặn")
            );
            let global = findings_text(&review.findings);
            body=body
                .child(div().flex_shrink_0().px_4().pb_2().flex().flex_col().gap_1()
                    .child(note(summary))
                    .when(!global.is_empty(),|panel|panel.child(div().id("migration-global-warnings").child(ellipsis_text(global.clone(),theme::muted(),12.,FontWeight::NORMAL,false)).tooltip(move |_,cx|text_tooltip(global.clone(),cx))))
                    .child(note(t("Only reviewed endpoint/route metadata will be added. Accounts, domains and key links requiring mapping stay blocked. Existing profiles are never overwritten.","Chỉ thêm địa chỉ và tuyến đã xem lại. Tài khoản, domain và liên kết khóa cần ánh xạ sẽ bị chặn. Không ghi đè hồ sơ.")))
                    .child(note(t("Folder paths become one folder tag. Choose the environment explicitly before adding.","Đường dẫn thư mục được lưu thành một thẻ thư mục. Chọn môi trường trước khi thêm."))))
                .child(div().flex_shrink_0().px_4().py_2().flex().items_center().gap_2()
                    .child(button("migration-select-all",t("Select eligible","Chọn mục hợp lệ"),false)
                        .when(addable>0,|b|b.on_click(cx.listener(|desktop,_,_,cx|{
                            if let Some(review)=desktop.home.migration.review.as_ref(){desktop.home.migration.selected=review.default_selection();cx.notify();}
                        }))))
                    .child(button("migration-clear",t("Clear selection","Bỏ chọn"),false).on_click(cx.listener(|desktop,_,_,cx|{desktop.home.migration.selected.fill(false);cx.notify();}))))
                .child(uniform_list("migration-review-rows",review.rows.len(),cx.processor(|desktop,range:std::ops::Range<usize>,_,cx|{
                    range.filter_map(|index|{
                        let state=&desktop.home.migration;
                        let row=state.review.as_ref()?.rows.get(index)?;
                        Some(render_row(index,row,state.selected.get(index).copied().unwrap_or(false),cx))
                    }).collect()
                })).h(px(280.)).min_h(px(140.)).w_full())
                .child(div().flex_shrink_0().px_4().py_3().flex().flex_col().gap_2()
                    .child(note(t("Target environment","Môi trường đích")))
                    .child(div().flex().gap_2().children(Environment::ALL.into_iter().map(|environment|{
                        let id=match environment{Environment::Development=>"migration-dev",Environment::Staging=>"migration-staging",Environment::Production=>"migration-prod"};
                        button(id,environment.display_label(),state.environment==Some(environment))
                            .on_click(cx.listener(move |desktop,_,_,cx|{desktop.home.migration.environment=Some(environment);cx.notify();}))
                    })))
                    .child(div().flex().items_center().justify_end().gap_2()
                        .child(note(format!("{selected} {}",t("selected","đã chọn"))))
                        .child(button("migration-add",t("Add selected","Thêm mục đã chọn"),true)
                            .when(selected==0||state.environment.is_none(),|b|b.opacity(0.45).cursor_default())
                            .when(selected>0&&state.environment.is_some(),|b|b.on_click(cx.listener(|desktop,_,_,cx|desktop.home.add_client_export(cx)))))));
        } else if state.error.is_none() {
            body = body.child(div().p_4().child(note(t(
                "Choose an explicit export file. Reading metadata…",
                "Chọn tệp xuất cụ thể. Đang đọc siêu dữ liệu…",
            ))));
        }
        if let Some(error) = state.error.as_ref() {
            body=body.child(div().flex_shrink_0().px_4().pb_4().text_color(rgb(theme::prod())).child(error.clone())
                .child(note(t("No hosts were added. Cancel and choose the export again to refresh the review.","Chưa thêm máy chủ. Hủy và chọn lại tệp để làm mới bản xem lại."))));
        }
        modal_overlay("client-migration-modal", 820., body)
    }
}

fn source_name(source: SourceFormat) -> &'static str {
    match source {
        SourceFormat::OpenSsh => "OpenSSH",
        SourceFormat::PuttyRegistry => "PuTTY",
        SourceFormat::MRemoteNgXml => "mRemoteNG",
        SourceFormat::MobaXtermSessions => "MobaXterm",
    }
}
fn findings_text(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|finding| {
            let meaning = match finding.kind {
                FindingKind::InvalidField | FindingKind::InvalidRecord => {
                    t("Invalid", "Không hợp lệ")
                }
                FindingKind::UnsupportedField | FindingKind::UnsupportedProtocol => {
                    t("Unsupported", "Chưa hỗ trợ")
                }
                FindingKind::CommandIgnored => t("Command ignored", "Bỏ qua lệnh"),
                FindingKind::RouteRequiresReview => t("Route needs review", "Cần xem lại tuyến"),
                FindingKind::ContextNotEvaluated => {
                    t("Context not evaluated", "Chưa đánh giá cấu hình chung")
                }
                FindingKind::CredentialIgnored => {
                    t("Credentials omitted", "Không nhập thông tin xác thực")
                }
                FindingKind::TrustIgnored => {
                    t("Trust not imported", "Không nhập quyết định tin cậy")
                }
                FindingKind::KeyReferenceRequiresReview => {
                    t("Key must be relinked", "Cần liên kết lại khóa")
                }
                FindingKind::AccountRequiresReview => {
                    t("Choose account later", "Cần chọn tài khoản")
                }
                FindingKind::DuplicateField => t("Conflicting fields", "Trường bị trùng"),
            };
            format!("{}: {}", finding.field, meaning)
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn render_row(
    index: usize,
    row: &migration::ReviewedRow,
    selected: bool,
    cx: &mut Context<Desktop>,
) -> Div {
    let summary = row
        .source
        .profile
        .as_ref()
        .map(|p| {
            let endpoint = if p.address.contains(':') {
                format!("[{}]:{}", p.address, p.port)
            } else {
                format!("{}:{}", p.address, p.port)
            };
            let protocol = match p.protocol {
                workspace_core::importers::preview::Protocol::Ssh => "SSH",
                workspace_core::importers::preview::Protocol::Rdp => "RDP",
            };
            let mut details = format!(
                "{protocol} · {endpoint} · {}={} · {}={}",
                t("account", "tài khoản"),
                p.account.as_deref().unwrap_or("—"),
                t("route", "tuyến"),
                p.proxy_jump.as_deref().unwrap_or(t("direct", "trực tiếp")),
            );
            if let Some(domain) = p.domain.as_deref() {
                details.push_str(&format!(" · domain={domain}"));
            }
            if p.key_reference.is_some() {
                details.push_str(t(" · key reference", " · có tham chiếu khóa"));
            }
            if !p.groups.is_empty() {
                details.push_str(&format!(" · {}", p.groups.join(" / ")));
            }
            details
        })
        .unwrap_or_else(|| t("No valid endpoint", "Không có địa chỉ hợp lệ").into());
    let detail = findings_text(&row.source.findings);
    let reason = match row.disposition {
        Disposition::Addable => t("Eligible", "Hợp lệ"),
        Disposition::Duplicate => t(
            "Possible duplicate; skipped (stored account unavailable)",
            "Có thể trùng; bỏ qua (chưa có tài khoản đã lưu)",
        ),
        Disposition::Blocked(reason) => reason,
    };
    let warning = if detail.is_empty() {
        reason.to_owned()
    } else {
        format!("{reason} · {detail}")
    };
    let tooltip = format!("{}\n{summary}\n{warning}", row.source.label);
    let enabled = row.disposition == Disposition::Addable;
    div()
        .h(px(76.))
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::border()))
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .id(("migration-select", index))
                .tab_index(0)
                .w(px(30.))
                .h(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(theme::border()))
                .text_color(rgb(theme::text()))
                .child(if enabled && selected {
                    "✓"
                } else if !enabled {
                    "—"
                } else {
                    "□"
                })
                .when(!enabled, |b| b.opacity(0.5))
                .when(enabled, |b| {
                    b.cursor_pointer()
                        .on_click(cx.listener(move |desktop, _, _, cx| {
                            if let Some(value) = desktop.home.migration.selected.get_mut(index) {
                                *value = !*value;
                                cx.notify();
                            }
                        }))
                        .on_key_down(cx.listener(
                            move |desktop, event: &gpui::KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                    && !event.keystroke.modifiers.modified()
                                {
                                    if let Some(value) =
                                        desktop.home.migration.selected.get_mut(index)
                                    {
                                        *value = !*value;
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                }
                            },
                        ))
                }),
        )
        .child(
            div()
                .id(("migration-row-detail", index))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(ellipsis_text(
                    row.source.label.clone(),
                    theme::text(),
                    13.,
                    FontWeight::SEMIBOLD,
                    false,
                ))
                .child(ellipsis_text(
                    summary,
                    theme::muted(),
                    12.,
                    FontWeight::NORMAL,
                    true,
                ))
                .child(ellipsis_text(
                    warning,
                    if enabled {
                        theme::muted()
                    } else {
                        theme::prod()
                    },
                    11.,
                    FontWeight::NORMAL,
                    false,
                ))
                .tooltip(move |_, cx| text_tooltip(tooltip.clone(), cx)),
        )
}
