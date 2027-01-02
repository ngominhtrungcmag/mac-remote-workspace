use super::{
    Desktop, Environment, Host, Screen, SftpClient, button, ellipsis_text, heading, local,
    modal_overlay, route, t, text_tooltip, theme,
};
use gpui::{
    Context, Div, FontWeight, PathPromptOptions, Stateful, div, prelude::*, px, rgb, uniform_list,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use workspace_core::sftp::{
    self, TransferQueue, TransferStatus,
    plan::{ItemStatus, Progress, Scope, UploadPlan},
};

/// Capture the same route options selected by the existing connection
/// boundary, without probing a host or reading credential/private-key data.
struct RouteReview {
    scope: Scope,
    client: Arc<SftpClient>,
    saved: Option<Host>,
    options: crate::home::ConnectionOptions,
}
impl RouteReview {
    fn capture(scope: Scope, client: Arc<SftpClient>) -> Result<Self, &'static str> {
        let hosts = crate::home::saved_hosts()?;
        let saved = scope
            .host_id
            .as_deref()
            .and_then(|id| hosts.iter().find(|host| host.id == id))
            .cloned();
        if let Some(host) = &saved
            && host.profile.environment.label() != scope.environment
        {
            return Err("The saved host environment changed. Review the connection again.");
        }
        let endpoint =
            workspace_core::ssh::Endpoint::new(&scope.endpoint.address, scope.endpoint.port)?;
        let planned = route::plan(
            Ok(hosts),
            scope.host_id.as_deref(),
            scope.host_id.is_some(),
            &endpoint,
            &scope.username,
        )?;
        if !client.matches_metadata_route(
            &scope.endpoint,
            &scope.username,
            planned.identity.as_deref(),
            planned.chain.as_ref(),
        ) {
            return Err(
                "The active SFTP route no longer matches the saved host. Reconnect before uploading.",
            );
        }
        Ok(Self {
            scope,
            client,
            saved,
            options: planned.options,
        })
    }
    fn current(&self) -> bool {
        Self::capture(self.scope.clone(), self.client.clone())
            .is_ok_and(|fresh| fresh.saved == self.saved && fresh.options == self.options)
    }
}

struct Review {
    plan: UploadPlan,
    route: RouteReview,
    selected: Vec<bool>,
    listing: Vec<sftp::RemoteEntry>,
}
#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    submitting: bool,
    generation: u64,
    lease: Option<Arc<AtomicBool>>,
    review: Option<Review>,
    error: Option<String>,
    ids: Vec<u64>,
}
impl Drop for State {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.as_ref() {
            lease.store(true, Ordering::Release);
        }
    }
}
impl State {
    fn active(&self, queue: &TransferQueue) -> bool {
        queue.snapshot().iter().any(|row| {
            self.ids.contains(&row.id)
                && matches!(row.status, TransferStatus::Queued | TransferStatus::Running)
        })
    }
    pub(super) fn invalidate(&mut self, queue: &TransferQueue) {
        if let Some(lease) = self.lease.take() {
            lease.store(true, Ordering::Release);
        }
        for id in &self.ids {
            queue.cancel(*id);
        }
        self.open = false;
        self.submitting = false;
        self.review = None;
        self.error = None;
        self.generation = self.generation.wrapping_add(1);
    }
    pub(super) fn dismiss(&mut self, queue: &TransferQueue) -> bool {
        if !self.open {
            return false;
        }
        self.invalidate(queue);
        true
    }
    fn progress(&self, rows: &[sftp::TransferSnapshot]) -> Option<Progress> {
        (!self.ids.is_empty()).then(|| {
            Progress::from_snapshots(
                &rows
                    .iter()
                    .filter(|row| self.ids.contains(&row.id))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
    }
}

impl Screen {
    fn upload_scope(&self) -> Option<Scope> {
        let host = self.active_host.as_ref()?;
        let directory = sftp::sanitize_remote_path(&self.remote_path).ok()?;
        if !directory.starts_with('/') || self.sftp.is_none() || self.remote_entries.is_none() {
            return None;
        }
        Some(Scope {
            generation: self.host_generation,
            host_id: self.host_id.clone(),
            endpoint: sftp::Endpoint::new(&host.address, host.port).ok()?,
            username: self.session_user.clone()?,
            environment: host
                .environment
                .map_or("Unclassified", Environment::label)
                .into(),
            remote_directory: directory,
        })
    }
    pub(super) fn can_plan_upload(&self) -> bool {
        !self.remote_loading
            && !self.upload_plan.open
            && !self.upload_plan.active(&self.transfer_queue)
            && self.safety_dialog.is_none()
            && self.upload_scope().is_some()
    }
    pub(super) fn invalidate_upload_scope(&mut self) {
        self.upload_plan.invalidate(&self.transfer_queue);
    }

    pub(super) fn choose_upload_plan(&mut self, cx: &mut Context<Desktop>) {
        if !self.can_plan_upload() {
            return;
        }
        let (Some(scope), Some(client), Some(listing)) = (
            self.upload_scope(),
            self.sftp.clone(),
            self.remote_entries.clone(),
        ) else {
            return;
        };
        self.upload_plan.invalidate(&self.transfer_queue);
        self.upload_plan.ids.clear();
        self.upload_plan.open = true;
        let generation = self.upload_plan.generation;
        let lease = Arc::new(AtomicBool::new(false));
        self.upload_plan.lease = Some(lease.clone());
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some(
                t(
                    "Choose files for a reviewed upload plan",
                    "Chọn tệp để xem lại kế hoạch tải lên",
                )
                .into(),
            ),
        });
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    executor
                        .spawn(async move {
                            if lease.load(Ordering::Acquire) {
                                return Ok(None);
                            }
                            let route = RouteReview::capture(scope.clone(), client)
                                .map_err(str::to_owned)?;
                            let plan = UploadPlan::review(scope, paths, &listing)
                                .map_err(|error| super::format_sftp_error(error).to_owned())?;
                            let selected = plan.default_selection();
                            Ok(Some(Review {
                                plan,
                                route,
                                selected,
                                listing,
                            }))
                        })
                        .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(t(
                    "Could not open the selected files.",
                    "Không thể mở các tệp đã chọn.",
                )
                .into()),
            };
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                if !files.upload_plan.open || files.upload_plan.generation != generation {
                    return;
                }
                match result {
                    Ok(Some(review)) => {
                        if files.upload_scope().as_ref() == Some(review.plan.scope())
                            && files
                                .sftp
                                .as_ref()
                                .is_some_and(|client| Arc::ptr_eq(client, &review.route.client))
                        {
                            files.upload_plan.review = Some(review);
                        } else {
                            files.invalidate_upload_scope();
                        }
                    }
                    Ok(None) => files.invalidate_upload_scope(),
                    Err(error) => files.upload_plan.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn submit_upload_plan(&mut self, cx: &mut Context<Desktop>) {
        if !self.upload_plan.open || self.upload_plan.submitting {
            return;
        }
        let Some(scope) = self.upload_scope() else {
            self.invalidate_upload_scope();
            cx.notify();
            return;
        };
        let Some(review) = self.upload_plan.review.take() else {
            return;
        };
        let current = self
            .sftp
            .as_ref()
            .is_some_and(|client| Arc::ptr_eq(client, &review.route.client));
        if scope != *review.plan.scope()
            || !current
            || self.remote_entries.as_ref() != Some(&review.listing)
            || self.remote_loading
        {
            self.upload_plan.error = Some(
                t(
                    "The reviewed remote folder changed. Cancel and create a new plan.",
                    "Thư mục từ xa đã thay đổi. Hãy hủy và tạo kế hoạch mới.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(lease) = self.upload_plan.lease.clone() else {
            return;
        };
        let Some(host) = self.active_host.clone() else {
            return;
        };
        let generation = self.upload_plan.generation;
        self.upload_plan.submitting = true;
        let queue = self.transfer_queue.clone();
        let worker_queue = queue.clone();
        let task = cx.background_executor().spawn(async move {
            if lease.load(Ordering::Acquire) || !review.route.current() {
                return Err(sftp::Error::Cancelled);
            }
            let batch = review.plan.confirm(&scope, &review.selected)?;
            let client = review.route.client.clone();
            let review_cancellation = lease.clone();
            let guard = move || !lease.load(Ordering::Acquire) && review.route.current();
            worker_queue.enqueue_reviewed_uploads(client, batch, review_cancellation, guard)
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                let stale = files.upload_plan.generation != generation || !files.upload_plan.open;
                if let Ok(ids) = &result {
                    for &id in ids {
                        files.transfer_hosts.insert(id, host.clone());
                        // Plan collisions must never reopen the legacy
                        // replacing prompt or supply replayable contexts.
                        files.prompted_collisions.insert(id);
                        if stale {
                            queue.cancel(id);
                        }
                    }
                    files.schedule_queue_refresh(cx);
                }
                if stale {
                    cx.notify();
                    return;
                }
                files.upload_plan.submitting = false;
                match result {
                    Ok(ids) => {
                        let count = ids.len();
                        files.upload_plan.ids = ids;
                        files.upload_plan.open = false;
                        files.upload_plan.error = None;
                        files.transfers = true;
                        files.remote_notice = Some(if theme::is_vi() {
                            format!("Đã xếp hàng {count} tệp; không ghi đè.")
                        } else {
                            format!("Queued {count} reviewed files; no overwrite.")
                        });
                    }
                    Err(error) => {
                        files.upload_plan.error = Some(super::format_sftp_error(error).into())
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn upload_plan_modal(&self, cx: &mut Context<Desktop>) -> Option<Stateful<Div>> {
        if !self.upload_plan.open {
            return None;
        }
        let mut body = div()
            .max_h(px(620.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .p_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(t("Review upload plan", "Xem lại kế hoạch tải lên")))
                    .child(
                        button("upload-plan-cancel", t("Cancel", "Hủy"), false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.files.invalidate_upload_scope();
                                cx.notify();
                            }),
                        ),
                    ),
            );
        if self.upload_plan.submitting {
            body = body.child(div().p_4().child(t(
                "Rechecking source identities and queued destination…",
                "Đang kiểm tra lại tệp nguồn và đích…",
            )));
        } else if let Some(review) = &self.upload_plan.review {
            let selected = review.selected.iter().filter(|s| **s).count();
            let total = review
                .plan
                .items()
                .iter()
                .zip(&review.selected)
                .filter(|(_, selected)| **selected)
                .try_fold(0u64, |count, (item, _)| count.checked_add(item.size?));
            let scope = review.plan.scope();
            let endpoint = route::machine(
                &scope.username,
                &scope.endpoint.address,
                scope.endpoint.port,
            );
            let label = review
                .route
                .saved
                .as_ref()
                .map(|host| local::display(&host.profile.name))
                .unwrap_or_else(|| t("Direct connection", "Kết nối trực tiếp").into());
            let header = format!(
                "{label} · {endpoint} · {} · {}",
                scope.environment,
                local::display(&scope.remote_directory)
            );

            let header_panel=div().px_4().pb_3().flex().flex_col().gap_2()
                .child(ellipsis_text(header,theme::text(),13.,FontWeight::SEMIBOLD,true))
                .when(scope.environment=="Production",|panel|panel.child(div().text_color(rgb(theme::prod())).text_size(px(12.)).child(t("Production target — verify the reviewed destination.","Đích Production — kiểm tra đích đã xem lại."))))
                .child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(t(
                    "Only selected ordinary files are queued. Existing targets are kept; folders, links and collisions are skipped. Files are copied to a private local stage before upload, using extra temporary disk space.",
                    "Chỉ xếp hàng tệp thường đã chọn. Giữ tệp đích hiện có; bỏ qua thư mục, liên kết và mục trùng. Tệp được sao chép vào vùng tạm cục bộ riêng trước khi tải lên, cần thêm dung lượng đĩa.")));
            let list = uniform_list(
                "reviewed-upload-rows",
                review.plan.items().len(),
                cx.processor(|desktop, range: std::ops::Range<usize>, _, cx| {
                    range
                        .filter_map(|index| {
                            let review = desktop.files.upload_plan.review.as_ref()?;
                            let row = review.plan.items().get(index)?;
                            Some(render_row(
                                index,
                                row,
                                review.selected.get(index).copied().unwrap_or(false),
                                cx,
                            ))
                        })
                        .collect()
                }),
            )
            .h(px(350.))
            .w_full();
            let confirm = button(
                "upload-plan-submit",
                t(
                    "Queue selected (keep existing)",
                    "Xếp hàng mục đã chọn (giữ tệp đích)",
                ),
                true,
            )
            .when(selected == 0, |btn| btn.opacity(0.45).cursor_default())
            .when(selected > 0, |btn| {
                btn.on_click(cx.listener(|this, _, _, cx| this.files.submit_upload_plan(cx)))
            });
            let summary = format!(
                "{selected} {} · {}",
                t("selected", "đã chọn"),
                total.map_or_else(
                    || t("size unknown", "chưa rõ kích thước").into(),
                    super::format_size
                )
            );
            let footer = div()
                .p_4()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().text_size(px(12.)).child(summary))
                .child(confirm);
            body = body.child(header_panel).child(list).child(footer);
        } else if self.upload_plan.error.is_none() {
            body = body.child(div().p_4().child(t(
                "Choose files. Reviewing local metadata and the connected route…",
                "Chọn tệp. Đang xem lại siêu dữ liệu và tuyến kết nối…",
            )));
        }
        if let Some(error) = &self.upload_plan.error {
            body=body.child(div().p_4().text_color(rgb(theme::prod())).child(error.clone())
                .child(t("No new plan was authorized by the failed review. Create a new plan to retry.","Không xác nhận kế hoạch mới khi xem lại thất bại. Hãy tạo kế hoạch mới để thử lại.")));
        }
        Some(modal_overlay("reviewed-upload-modal", 780., body))
    }

    pub(super) fn upload_batch_progress(
        &self,
        rows: &[sftp::TransferSnapshot],
        cx: &mut Context<Desktop>,
    ) -> Option<Div> {
        let progress = self.upload_plan.progress(rows)?;
        let known = progress.known_bytes.map_or_else(
            || t("remote bytes unknown", "chưa rõ byte từ xa").into(),
            super::format_size,
        );
        let total = progress
            .total_bytes
            .map_or_else(|| "—".into(), super::format_size);
        let text = if theme::is_vi() {
            format!(
                "Kế hoạch tải lên: {}/{} hoàn tất · {} lỗi · {} hủy · {} byte đã xác nhận / {} · {} chưa rõ tiến độ",
                progress.succeeded,
                progress.files,
                progress.failed,
                progress.canceled,
                known,
                total,
                progress.unknown_progress
            )
        } else {
            format!(
                "Reviewed upload batch: {}/{} complete · {} failed · {} canceled · {} confirmed / {} total · {} with unknown progress",
                progress.succeeded,
                progress.files,
                progress.failed,
                progress.canceled,
                known,
                total,
                progress.unknown_progress
            )
        };
        Some(
            div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().flex_1().text_size(px(12.)).child(text))
                .when(progress.active > 0, |panel| {
                    panel.child(
                        button(
                            "cancel-reviewed-upload-batch",
                            t("Cancel batch", "Hủy nhóm"),
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.files.invalidate_upload_scope();
                            this.files.schedule_queue_refresh(cx);
                            cx.notify();
                        })),
                    )
                }),
        )
    }
}

fn render_row(
    index: usize,
    item: &sftp::plan::Item,
    selected: bool,
    cx: &mut Context<Desktop>,
) -> Div {
    let source = local::display(&item.source.to_string_lossy());
    let destination = item
        .destination
        .as_deref()
        .map(local::display)
        .unwrap_or_else(|| "—".into());
    let status = match item.status {
        ItemStatus::Eligible => t("Ready; no overwrite", "Sẵn sàng; không ghi đè"),
        ItemStatus::ExistingDestination => {
            t("Keep existing target (skip)", "Giữ tệp đích (bỏ qua)")
        }
        ItemStatus::DuplicateDestination => t(
            "Duplicate destination in this selection (skip)",
            "Trùng đích trong lựa chọn (bỏ qua)",
        ),
        ItemStatus::DirectoryUnsupported => t(
            "Folder upload requires a separate reviewed recursive plan",
            "Chưa hỗ trợ tải thư mục đệ quy",
        ),
        ItemStatus::Symlink => t(
            "Symbolic link or linked ancestor (blocked)",
            "Liên kết tượng trưng hoặc thư mục liên kết (chặn)",
        ),
        ItemStatus::Unreadable => t(
            "Cannot read ordinary file metadata",
            "Không thể đọc siêu dữ liệu tệp thường",
        ),
        ItemStatus::InvalidPath => t(
            "Unsupported source or destination path",
            "Đường dẫn nguồn hoặc đích chưa hỗ trợ",
        ),
    };
    let detail = format!("{source}\n→ {destination}\n{status}");
    let selectable = item.status == ItemStatus::Eligible;
    div()
        .h(px(74.))
        .px_4()
        .gap_3()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(rgb(theme::border()))
        .child(
            div()
                .id(("upload-plan-row", index))
                .tab_index(0)
                .w(px(30.))
                .h(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .child(if !selectable {
                    "—"
                } else if selected {
                    "✓"
                } else {
                    "□"
                })
                .when(selectable, |row| {
                    row.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(value) = this
                                .files
                                .upload_plan
                                .review
                                .as_mut()
                                .and_then(|review| review.selected.get_mut(index))
                            {
                                *value = !*value;
                                cx.notify();
                            }
                        }))
                        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                && !event.keystroke.modifiers.modified()
                                && let Some(value) = this
                                    .files
                                    .upload_plan
                                    .review
                                    .as_mut()
                                    .and_then(|review| review.selected.get_mut(index))
                            {
                                *value = !*value;
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                }),
        )
        .child(
            div()
                .id(("upload-plan-details", index))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(ellipsis_text(
                    source,
                    theme::text(),
                    12.,
                    FontWeight::SEMIBOLD,
                    true,
                ))
                .child(ellipsis_text(
                    format!("→ {destination}"),
                    theme::muted(),
                    12.,
                    FontWeight::NORMAL,
                    true,
                ))
                .child(ellipsis_text(
                    format!(
                        "{status} · {}",
                        item.size.map_or_else(|| "—".into(), super::format_size)
                    ),
                    if selectable {
                        theme::muted()
                    } else {
                        theme::prod()
                    },
                    11.,
                    FontWeight::NORMAL,
                    false,
                ))
                .tooltip(move |_, cx| text_tooltip(detail.clone(), cx)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dismiss_and_drop_invalidate_pending_review_lease_without_network() {
        let queue = TransferQueue::new();
        let lease = Arc::new(AtomicBool::new(false));
        let mut state = State::default();
        state.open = true;
        state.lease = Some(lease.clone());
        let generation = state.generation;
        assert!(state.dismiss(&queue));
        assert!(lease.load(Ordering::Acquire));
        assert!(!state.open);
        assert_ne!(state.generation, generation);
        assert!(!state.dismiss(&queue));
        let lease = Arc::new(AtomicBool::new(false));
        let mut state = State::default();
        state.open = true;
        state.lease = Some(lease.clone());
        drop(state);
        assert!(lease.load(Ordering::Acquire));
    }
}
