//! Human text proposal UI; no remote content read or write is authorized by it.
use super::{
    Desktop, Input, Screen, button, button_sm, focus_ring, key_value_row, modal_overlay,
    navigation, review, t, theme,
};
use gpui::{
    Context, Div, Entity, FontWeight, PathPromptOptions, Stateful, div, prelude::*, px, rgb,
    uniform_list,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use workspace_core::sftp::{
    metadata::Metadata,
    text::{self, Proposal, TextError},
};

#[derive(Clone, Debug, Eq, PartialEq)]
struct Target {
    scope: navigation::RemoteScope,
    listing_revision: u64,
    row: review::Target,
    reported: Metadata,
}

struct Reference {
    label: String,
    model: Proposal,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    loading: bool,
    generation: u64,
    target: Option<Target>,
    lease: Option<Arc<AtomicBool>>,
    reference: Option<Reference>,
    selected: Option<usize>,
    pub(super) edit: Option<Entity<Input>>,
    error: Option<String>,
    diff_only: bool,
}
impl State {
    pub(super) fn dismiss(&mut self) -> bool {
        let open = self.open;
        if let Some(lease) = self.lease.take() {
            lease.store(true, Ordering::Release);
        }
        self.open = false;
        self.loading = false;
        self.generation = self.generation.wrapping_add(1);
        self.reference = None;
        self.target = None;
        self.selected = None;
        self.edit = None;
        self.error = None;
        self.diff_only = false;
        open
    }
    fn open_for(&mut self, target: Target) {
        self.dismiss();
        self.open = true;
        self.target = Some(target);
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.dismiss();
    }
}

impl Screen {
    fn text_target(&self) -> Option<Target> {
        let row = self.mutation_target()?;
        if row.kind != review::ItemKind::File
            || row.size > text::MAX_BYTES as u64
            || navigation::safe_path(&row.path).as_deref() != Some(row.path.as_str())
        {
            return None;
        }
        let reported = self.selected_remote_metadata()?.clone();
        Some(Target {
            scope: self.navigation_scope()?,
            listing_revision: self.navigation.revision,
            row,
            reported,
        })
    }
    pub(super) fn text_proposal_action(&self, cx: &mut Context<Desktop>) -> Div {
        let target = self.text_target();
        let mut btn = button_sm(
            "files-text-proposal-open",
            t("Review text proposal…", "Xem đề xuất văn bản…"),
            false,
        );
        if let Some(target) = target.filter(|_| !self.has_safety_dialog()) {
            btn = btn.on_click(cx.listener(move |this, _, _, cx| {
                if !this.files.has_safety_dialog()
                    && this.files.text_target().as_ref() == Some(&target)
                {
                    this.files.text_proposal.open_for(target.clone());
                    cx.notify();
                }
            }));
        } else {
            btn = btn.opacity(0.45).cursor_default();
        }
        let hint = if self.text_target().is_none() {
            t(
                "Select a representable listed regular file up to 64 KiB.",
                "Chọn tệp thường được liệt kê, tên hợp lệ và tối đa 64 KiB.",
            )
        } else {
            t(
                "Uses an explicitly chosen local UTF-8 reference; remote read and save unavailable.",
                "Dùng bản sao UTF-8 cục bộ đã chọn; chưa hỗ trợ đọc hoặc lưu từ xa.",
            )
        };
        div().flex().flex_col().gap_1().child(btn).child(
            div()
                .text_size(px(11.))
                .text_color(rgb(theme::muted()))
                .child(hint),
        )
    }
    fn text_target_current(&self) -> bool {
        self.text_proposal.open
            && self
                .text_proposal
                .target
                .as_ref()
                .is_some_and(|target| self.text_target().as_ref() == Some(target))
    }
    fn choose_text_reference(&mut self, cx: &mut Context<Desktop>) {
        if !self.text_target_current()
            || self.text_proposal.loading
            || self.text_proposal.reference.is_some()
        {
            return;
        }
        let (Some(target), Some(client)) = (self.text_proposal.target.clone(), self.sftp.clone())
        else {
            return;
        };
        let generation = self.text_proposal.generation;
        let lease = Arc::new(AtomicBool::new(false));
        self.text_proposal.lease = Some(lease.clone());
        self.text_proposal.loading = true;
        self.text_proposal.error = None;
        cx.notify();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                t(
                    "Choose the local reference copy (not remote bytes)",
                    "Chọn bản sao tham chiếu cục bộ (không phải dữ liệu từ xa)",
                )
                .into(),
            ),
        });
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let load_target = target.clone();
            let result = match picker.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                    let path = paths.remove(0);
                    executor
                        .spawn(async move {
                            if lease.load(Ordering::Acquire) {
                                return Ok(None);
                            }
                            // Only inspect saved metadata; do not issue stat, get or probe.
                            load_target.scope.validate_route(&client)?;
                            let model =
                                text::load_local_reference(&path, || lease.load(Ordering::Acquire))
                                    .map_err(text_error)?;
                            if lease.load(Ordering::Acquire) {
                                return Ok(None);
                            }
                            load_target.scope.validate_route(&client)?;
                            let label = path
                                .to_str()
                                .ok_or_else(|| text_error(TextError::UnsafePath))?
                                .to_owned();
                            Ok(Some(Reference { label, model }))
                        })
                        .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(t(
                    "Could not open the selected reference.",
                    "Không thể mở bản sao đã chọn.",
                )
                .into()),
            };
            let _ = view.update(cx, move |desktop, cx| {
                let files = &mut desktop.files;
                if files.text_proposal.generation != generation
                    || !files.text_target_current()
                    || files.text_proposal.target.as_ref() != Some(&target)
                {
                    if files.text_proposal.generation == generation {
                        files.text_proposal.dismiss();
                        cx.notify();
                    }
                    return;
                }
                files.text_proposal.lease = None;
                files.text_proposal.loading = false;
                match result {
                    Ok(reference) => files.text_proposal.reference = reference,
                    Err(error) => files.text_proposal.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn select_text_line(
        &mut self,
        generation: u64,
        index: usize,
        window: &mut gpui::Window,
        cx: &mut Context<Desktop>,
    ) {
        if self.text_proposal.generation != generation || !self.text_target_current() {
            return;
        }
        if self.text_proposal.selected.is_some() {
            self.text_proposal.error = Some(
                t(
                    "Apply or cancel the active line edit before selecting another.",
                    "Áp dụng hoặc hủy sửa dòng hiện tại trước khi chọn dòng khác.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(line) = self
            .text_proposal
            .reference
            .as_ref()
            .and_then(|reference| reference.model.candidate(index))
        else {
            return;
        };
        let value = line.text.clone();
        let input = cx.new(|cx| {
            Input::new("Line candidate", value, text::MAX_LINE_BYTES, cx)
                .with_placeholder_vi("Nội dung dòng đề xuất")
        });
        window.focus(&input.read(cx).focus);
        self.text_proposal.edit = Some(input);
        self.text_proposal.selected = Some(index);
        self.text_proposal.error = None;
        cx.notify();
    }
    fn apply_text_line(&mut self, generation: u64, index: usize, cx: &mut Context<Desktop>) {
        if self.text_proposal.generation != generation
            || !self.text_target_current()
            || self.text_proposal.selected != Some(index)
        {
            return;
        }
        let Some(input) = &self.text_proposal.edit else {
            return;
        };
        let input = input.read(cx);
        if input.has_marked_text() {
            self.text_proposal.error = Some(
                t(
                    "Finish composing the line first.",
                    "Hãy nhập xong dòng trước.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let value = input.value.clone();
        let Some(reference) = &mut self.text_proposal.reference else {
            return;
        };
        match reference.model.replace_line(index, &value) {
            Ok(()) => {
                self.text_proposal.selected = None;
                self.text_proposal.edit = None;
                self.text_proposal.error = None;
            }
            Err(error) => self.text_proposal.error = Some(text_error(error)),
        }
        cx.notify();
    }
    fn cancel_text_line(&mut self, generation: u64, cx: &mut Context<Desktop>) {
        if self.text_proposal.generation == generation {
            self.text_proposal.selected = None;
            self.text_proposal.edit = None;
            self.text_proposal.error = None;
            cx.notify();
        }
    }
    fn reset_proposal(&mut self, generation: u64, cx: &mut Context<Desktop>) {
        if self.text_proposal.generation != generation || !self.text_target_current() {
            return;
        }
        if let Some(reference) = &mut self.text_proposal.reference {
            reference.model.reset();
        }
        self.cancel_text_line(generation, cx);
    }
    pub(super) fn text_proposal_modal(&self, cx: &mut Context<Desktop>) -> Option<Stateful<Div>> {
        if !self.text_proposal.open {
            return None;
        }
        let mut body = div().flex().flex_col().gap_3().p_4().min_w_0();
        let generation = self.text_proposal.generation;
        let close = button_sm(
            "text-proposal-close",
            t("Close / discard draft", "Đóng / bỏ bản nháp"),
            false,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            if this.files.text_proposal.generation == generation {
                this.files.text_proposal.dismiss();
                cx.notify();
            }
        }));
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("Review text proposal", "Xem đề xuất văn bản")),
                )
                .child(close),
        );
        if !self.text_target_current() {
            return Some(modal_overlay(
                "files-text-proposal-modal",
                800.,
                body.child(div().text_color(rgb(theme::prod())).child(t(
                    "The selected file or connection changed. Close this draft and review again.",
                    "Tệp hoặc kết nối đã thay đổi. Đóng bản nháp và xem lại.",
                ))),
            ));
        }
        let target = self.text_proposal.target.as_ref()?;
        let mut context = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface()));
        context = context
            .child(key_value_row(
                t("Remote target", "Đích từ xa"),
                target.row.host_label.clone(),
                true,
            ))
            .child(key_value_row(
                t("Account", "Tài khoản"),
                target.row.username.clone(),
                true,
            ))
            .child(key_value_row(
                t("Environment", "Môi trường"),
                target.row.environment.label(theme::is_vi()),
                false,
            ))
            .child(key_value_row(
                t("Exact path", "Đường dẫn chính xác"),
                target.row.path.clone(),
                true,
            ))
            .child(key_value_row(
                t("Listed bytes / mode", "Số byte / quyền liệt kê"),
                format!("{} / {}", target.row.size, target.reported.mode_text),
                true,
            ));
        if target.row.environment.is_production() {
            context = context.child(div().text_color(rgb(theme::prod())).child(t(
                "Production target — no remote mutation is enabled.",
                "Đích Production — không cho phép sửa đổi từ xa.",
            )));
        }
        body=body.child(context).child(div().text_size(px(12.)).text_color(rgb(theme::prod())).child(t("Remote bytes and identity have NOT been verified. The current SFTP batch adapter cannot guarantee a bounded no-follow read or an atomic conditional replacement. No remote content is fetched or saved.","CHƯA xác minh dữ liệu và định danh tệp từ xa. Bộ SFTP theo lô chưa đảm bảo đọc có giới hạn, không theo liên kết hoặc thay thế nguyên tử có điều kiện. Không tải hoặc lưu nội dung từ xa.")));
        if let Some(reference) = &self.text_proposal.reference {
            let model = &reference.model;
            body = body
                .child(key_value_row(
                    t("Local reference only", "Chỉ bản sao cục bộ"),
                    reference.label.clone(),
                    true,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_size(px(12.)).child(format!(
                            "{} → {} bytes · {} {}",
                            model.original_size(),
                            model.candidate_size(),
                            model.changed_lines(),
                            t("changed lines", "dòng đã đổi")
                        )))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    button_sm(
                                        "text-diff-only",
                                        if self.text_proposal.diff_only {
                                            t("Show all", "Hiện tất cả")
                                        } else {
                                            t("Changed only", "Chỉ dòng đã đổi")
                                        },
                                        self.text_proposal.diff_only,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if this.files.text_proposal.generation == generation
                                                && this.files.text_target_current()
                                            {
                                                this.files.text_proposal.diff_only =
                                                    !this.files.text_proposal.diff_only;
                                                cx.notify();
                                            }
                                        },
                                    )),
                                )
                                .child(
                                    button_sm(
                                        "text-reset",
                                        t("Reset draft", "Đặt lại nháp"),
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.files.reset_proposal(generation, cx)
                                        },
                                    )),
                                ),
                        ),
                );
            body = body
                .child(key_value_row(
                    t("Local SHA-256", "SHA-256 cục bộ"),
                    hex_digest(model.original_hash()),
                    true,
                ))
                .child(key_value_row(
                    t("Draft SHA-256", "SHA-256 bản nháp"),
                    hex_digest(model.candidate_hash()),
                    true,
                ));
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(div().w(px(54.)).child(t("Line", "Dòng")))
                    .child(div().flex_1().child(t("LOCAL REFERENCE", "BẢN SAO CỤC BỘ")))
                    .child(div().flex_1().child(t("DRAFT", "BẢN NHÁP")))
                    .child(div().w(px(56.)).child("EOL")),
            );
            let visible: Vec<_> = (0..model.lines())
                .filter(|&i| !self.text_proposal.diff_only || model.line_changed(i))
                .collect();
            if visible.is_empty() {
                body = body.child(
                    div()
                        .p_3()
                        .text_color(rgb(theme::muted()))
                        .child(t("No changed lines.", "Không có dòng đã đổi.")),
                );
            } else {
                let list = uniform_list(
                    "files-text-diff-lines",
                    visible.len(),
                    cx.processor(move |desktop, range: std::ops::Range<usize>, _, cx| {
                        if desktop.files.text_proposal.generation != generation
                            || !desktop.files.text_target_current()
                        {
                            return Vec::new();
                        }
                        let Some(reference) = &desktop.files.text_proposal.reference else {
                            return Vec::new();
                        };
                        range
                            .filter_map(|row| {
                                let index = *visible.get(row)?;
                                let original = reference.model.original(index)?;
                                let draft = reference.model.candidate(index)?;
                                let changed = reference.model.line_changed(index);
                                let ring = focus_ring();
                                Some(
                                    div()
                                        .id(("text-proposal-line", index))
                                        .tab_index(0)
                                        .h(px(29.))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .min_w_0()
                                        .px_2()
                                        .text_size(px(12.))
                                        .border_b_1()
                                        .border_color(rgb(theme::border()))
                                        .bg(rgb(if changed {
                                            theme::selected()
                                        } else {
                                            theme::surface()
                                        }))
                                        .hover(|s| s.bg(rgb(theme::surface_elevated())))
                                        .focus(move |s| s.shadow(ring.clone()))
                                        .cursor_pointer()
                                        .child(
                                            div()
                                                .w(px(54.))
                                                .flex_shrink_0()
                                                .text_color(rgb(theme::muted()))
                                                .child((index + 1).to_string()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .font_family(super::super::MONO)
                                                .child(text::display_line(&original.text)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .font_family(super::super::MONO)
                                                .font_weight(if changed {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .child(text::display_line(&draft.text)),
                                        )
                                        .child(
                                            div()
                                                .w(px(56.))
                                                .flex_shrink_0()
                                                .text_color(rgb(theme::muted()))
                                                .child(draft.ending.label()),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.files
                                                .select_text_line(generation, index, window, cx)
                                        })),
                                )
                            })
                            .collect()
                    }),
                )
                .h(px(245.))
                .w_full();
                body = body.child(list);
            }
            if let Some(index) = self.text_proposal.selected {
                if let Some(original) = model.original(index) {
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .child(div().font_weight(FontWeight::MEDIUM).child(format!(
                                "{} {}",
                                t("Replace line", "Thay dòng"),
                                index + 1
                            )))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_family(super::super::MONO)
                                    .id("text-proposal-full-original-line")
                                    .overflow_x_scroll()
                                    .whitespace_nowrap()
                                    .child(text::display_line(&original.text)),
                            )
                            .child(div().children(self.text_proposal.edit.clone()))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        button(
                                            "text-apply-line",
                                            t("Apply to draft", "Áp dụng vào nháp"),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.files.apply_text_line(generation, index, cx)
                                            }),
                                        ),
                                    )
                                    .child(
                                        button_sm(
                                            "text-cancel-line",
                                            t("Cancel line edit", "Hủy sửa dòng"),
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.files.cancel_text_line(generation, cx)
                                            }),
                                        ),
                                    ),
                            ),
                    );
                }
            } else {
                body=body.child(div().text_size(px(11.)).text_color(rgb(theme::muted())).child(t("Select a line to replace it in memory. ␣ marks trailing spaces; tabs display as \\t. Line endings stay unchanged.","Chọn dòng để thay đổi trong bộ nhớ. ␣ là khoảng trắng cuối dòng; tab hiện \\t. Giữ nguyên dấu kết thúc dòng.")));
            }
        } else if self.text_proposal.loading {
            body = body.child(div().p_3().child(t(
                "Loading explicit local reference…",
                "Đang tải bản sao cục bộ đã chọn…",
            )));
        } else {
            body=body.child(button("files-choose-text-reference",t("Choose local UTF-8 reference…","Chọn bản sao UTF-8 cục bộ…"),true).on_click(cx.listener(|this,_,_,cx|this.files.choose_text_reference(cx)))).child(div().text_size(px(12.)).text_color(rgb(theme::muted())).child(t("Up to 64 KiB, 2,000 lines and 4 KiB per line. Binary/invalid UTF-8/ambiguous control text is refused. Original and draft remain only in this session's memory.","Tối đa 64 KiB, 2.000 dòng và 4 KiB mỗi dòng. Từ chối dữ liệu nhị phân/UTF-8 lỗi/ký tự điều khiển mơ hồ. Bản gốc và nháp chỉ nằm trong bộ nhớ phiên này.")));
        }
        if let Some(error) = &self.text_proposal.error {
            body = body.child(
                div()
                    .text_color(rgb(theme::prod()))
                    .text_size(px(12.))
                    .child(error.clone()),
            );
        }
        body=body.child(div().border_t_1().border_color(rgb(theme::border())).pt_2().flex().items_center().gap_3().child(button("text-proposal-save-blocked",t("Save remote (unavailable)","Lưu từ xa (chưa hỗ trợ)"),false).opacity(0.45).cursor_default()).child(div().flex_1().text_size(px(11.)).text_color(rgb(theme::muted())).child(t("No write, upload, sudo or external-editor handoff. Close discards this local proposal.","Không ghi, tải lên, sudo hoặc chuyển trình sửa ngoài. Đóng sẽ bỏ đề xuất cục bộ."))));
        Some(modal_overlay("files-text-proposal-modal", 880., body))
    }
}

fn text_error(error: TextError) -> String {
    match error {
        TextError::Cancelled=>t("Reference load cancelled.","Đã hủy tải bản sao."),
        TextError::UnsafePath|TextError::NotRegular=>t("Choose a directly represented regular local file, not a link, directory or special file.","Chọn tệp cục bộ thường, không phải liên kết, thư mục hoặc tệp đặc biệt."),
        TextError::Changed=>t("The local reference changed while opening. Choose it again.","Bản sao cục bộ thay đổi khi mở. Hãy chọn lại."),
        TextError::Io=>t("Could not read the selected local reference.","Không thể đọc bản sao cục bộ đã chọn."),
        TextError::TooLarge|TextError::TooManyLines|TextError::LongLine=>t("The reference or draft exceeds the text size limits.","Bản sao hoặc nháp vượt giới hạn văn bản."),
        TextError::UnsupportedEncoding|TextError::UnsupportedControl=>t("Unsupported text encoding or control characters. Nothing was decoded lossily.","Mã hóa hoặc ký tự điều khiển không hỗ trợ. Không giải mã mất dữ liệu."),
        TextError::InvalidLine=>t("The selected draft line is no longer available.","Dòng nháp đã chọn không còn khả dụng."),
    }.into()
}

fn hex_digest(digest: [u8; 32]) -> String {
    let mut result = String::with_capacity(64);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in digest {
        result.push(char::from(HEX[(byte >> 4) as usize]));
        result.push(char::from(HEX[(byte & 15) as usize]));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use workspace_core::sftp::{self, metadata::Visit};
    #[test]
    fn selected_file_scope_is_exact_and_closing_revokes_the_proposal() {
        let mut screen = Screen::default();
        screen.active_host = Some(super::super::HostTarget::from_endpoint(
            "fixture.invalid",
            22,
        ));
        screen.session_user = Some("fixture".into());
        let client = || {
            Arc::new(
                sftp::SftpClient::new(
                    sftp::Endpoint::new("fixture.invalid", 22).unwrap(),
                    "fixture",
                    "/nonexistent",
                )
                .unwrap(),
            )
        };
        screen.sftp = Some(client());
        let rows=sftp::parse_detailed_listing("-rw-r--r-- 1 1000 1000 14 Jan 1 00:00 app.conf\nlrwxrwxrwx 1 1000 1000 7 Jan 1 00:00 link\n-rw-r--r-- 1 1000 1000 65537 Jan 1 00:00 big\n","/fixture").unwrap();
        screen.finish_listing(rows, "/fixture".into(), Visit::New, true);
        screen.select_fixture_remote_row(1);
        assert!(screen.text_target().is_none());
        screen.select_fixture_remote_row(2);
        assert!(screen.text_target().is_none());
        screen.select_fixture_remote_row(0);
        let target = screen.text_target().unwrap();
        screen.text_proposal.open_for(target.clone());
        assert!(screen.text_target_current());
        let lease = Arc::new(AtomicBool::new(false));
        screen.text_proposal.lease = Some(lease.clone());
        screen.text_proposal.reference = Some(Reference {
            label: "fixture".into(),
            model: Proposal::from_bytes(b"a=1\n").unwrap(),
        });
        screen.navigation.revision += 1;
        assert!(!screen.text_target_current());
        screen.reset_remote_session_for_host(super::super::HostTarget::from_endpoint(
            "else.invalid",
            22,
        ));
        assert!(lease.load(Ordering::Acquire));
        assert!(!screen.text_proposal.open);
        assert!(screen.text_proposal.reference.is_none());
        assert!(screen.text_target().is_none());
    }
}
