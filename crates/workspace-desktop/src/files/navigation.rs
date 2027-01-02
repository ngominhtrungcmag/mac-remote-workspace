//! Explicit folder navigation and read-only metadata; no automatic probes.
use super::{
    Desktop, FilesPin, Host, HostTarget, Pane, Screen, SftpClient, ShellIcon, button, button_sm,
    columns_with_icon, focus_ring, format_size, key_value_row, local, route, t, text_tooltip,
    theme,
};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, rgb, uniform_list};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use workspace_core::sftp::{
    self, EntryKind,
    metadata::{self, ListedEntry, Metadata, Paths, Sort, Visit},
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct RemoteScope {
    generation: u64,
    host_id: Option<String>,
    host: HostTarget,
    user: String,
    dock_pin: Option<FilesPin>,
    /// The live immutable client owns the exact trusted hop chain. A replacement
    /// client cannot reuse these paths even if all display labels are identical.
    client_identity: usize,
}

impl std::fmt::Debug for RemoteScope {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The pin contains key-path metadata, not appropriate for diagnostics.
        formatter
            .debug_struct("RemoteScope")
            .field("generation", &self.generation)
            .field("host_id", &self.host_id)
            .field("host", &self.host)
            .field("user", &self.user)
            .field("pinned", &self.dock_pin.is_some())
            .finish_non_exhaustive()
    }
}
impl RemoteScope {
    pub(super) fn validate_route(&self, client: &SftpClient) -> Result<(), String> {
        let hosts = super::super::home::saved_hosts().map_err(str::to_owned)?;
        self.plan_route(hosts, client)
            .map(|_| ())
            .map_err(str::to_owned)
    }
    /// One inventory snapshot drives both the dock pin validation and route
    /// resolution. Browsing and reviewed uploads share the same preflight.
    pub(super) fn plan_route(
        &self,
        hosts: Vec<Host>,
        client: &SftpClient,
    ) -> Result<route::Plan, &'static str> {
        if std::ptr::from_ref(client) as usize != self.client_identity {
            return Err(t(
                "The active SFTP client changed. Reconnect first.",
                "Phiên SFTP đã thay đổi. Kết nối lại.",
            ));
        }
        if let Some(id) = &self.host_id {
            let saved = hosts.iter().find(|h| h.id == *id).ok_or_else(|| {
                t(
                    "Saved host changed; reconnect first.",
                    "Máy chủ đã thay đổi; kết nối lại.",
                )
            })?;
            if HostTarget::from_host(saved) != self.host {
                return Err(t(
                    "Saved host context changed; reconnect first.",
                    "Ngữ cảnh máy chủ đã thay đổi. Kết nối lại.",
                ));
            }
        } else {
            let mut candidates = hosts.iter().filter(|h| {
                h.profile.protocol == super::Protocol::Ssh
                    && h.profile.port == self.host.port
                    && h.profile.address.eq_ignore_ascii_case(&self.host.address)
            });
            match candidates.next() {
                Some(saved)
                    if HostTarget::from_host(saved) == self.host && candidates.next().is_none() => {
                }
                None if self.host.environment.is_none() => {}
                _ => {
                    return Err(t(
                        "Open the exact saved host before navigating a shared endpoint.",
                        "Mở đúng máy chủ đã lưu trước khi duyệt địa chỉ dùng chung.",
                    ));
                }
            }
        }
        let target = workspace_core::ssh::Endpoint::new(&self.host.address, self.host.port)?;
        let plan = super::remote_plan(
            Ok(hosts),
            self.host_id.as_deref(),
            &target,
            &self.user,
            self.dock_pin.as_ref(),
        )?;
        let endpoint = sftp::Endpoint::new(&self.host.address, self.host.port)
            .map_err(|_| "Invalid endpoint")?;
        if !client.matches_metadata_route(
            &endpoint,
            &self.user,
            plan.identity.as_deref(),
            plan.chain.as_ref(),
        ) {
            return Err(t(
                "Saved SSH route changed; reconnect before navigating.",
                "Tuyến SSH đã thay đổi; kết nối lại trước khi duyệt.",
            ));
        }
        Ok(plan)
    }
    pub(super) fn matches_upload_scope(&self, scope: &sftp::plan::Scope) -> bool {
        self.generation == scope.generation
            && self.host_id == scope.host_id
            && self.user == scope.username
            && self
                .host
                .environment
                .map_or("Unclassified", super::Environment::label)
                == scope.environment
            && sftp::Endpoint::new(&self.host.address, self.host.port).as_ref()
                == Ok(&scope.endpoint)
    }
}

#[derive(Default)]
pub(super) struct State {
    remote: Paths<RemoteScope, String>,
    local: Paths<PathBuf, PathBuf>,
    pub(super) revision: u64,
    metadata: Vec<Metadata>,
    selected: Option<usize>,
    sort: Sort,
    hide_dotfiles: bool,
    pub(super) retry: Option<(String, Visit)>,
    lease: Option<Arc<AtomicBool>>,
}
impl State {
    pub(super) fn clear_remote(&mut self) {
        self.cancel_loading();
        self.remote = Paths::default();
        self.clear_observation();
        self.retry = None;
    }
    pub(super) fn cancel_loading(&mut self) {
        if let Some(token) = self.lease.take() {
            token.store(true, Ordering::Release);
        }
    }
    pub(super) fn begin_loading(&mut self) -> Arc<AtomicBool> {
        self.cancel_loading();
        let token = Arc::new(AtomicBool::new(false));
        self.lease = Some(token.clone());
        token
    }
    pub(super) fn clear_observation(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.metadata.clear();
        self.selected = None;
    }
    pub(super) fn deselect(&mut self) {
        self.selected = None;
    }
    pub(super) fn local_loaded(&mut self, listing: &local::Listing, explicit_root: bool) {
        if explicit_root || !self.local.matches(&listing.root) {
            self.local.reset(listing.root.clone(), listing.path.clone());
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel_loading();
    }
}
pub(super) use metadata::literal_absolute_path as safe_path;

impl Screen {
    pub(super) fn navigation_scope(&self) -> Option<RemoteScope> {
        Some(RemoteScope {
            generation: self.host_generation,
            host_id: self.host_id.clone(),
            host: self.active_host.clone()?,
            user: self.session_user.clone()?,
            dock_pin: self.dock_pin.clone(),
            client_identity: Arc::as_ptr(self.sftp.as_ref()?) as usize,
        })
    }
    pub(super) fn finish_listing(
        &mut self,
        rows: Vec<ListedEntry>,
        path: String,
        visit: Visit,
        fresh: bool,
    ) {
        let (entries, details): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .map(|row| (row.entry, row.metadata))
            .unzip();
        self.text_proposal.dismiss();
        self.navigation.clear_observation();
        self.navigation.metadata = details;
        self.remote_entries = Some(entries);
        self.remote_selected = None;
        self.remote_path = path.clone();
        self.navigation.retry = None;
        if let Some(scope) = self.navigation_scope() {
            if fresh || !self.navigation.remote.matches(&scope) {
                self.navigation.remote.reset(scope, path);
            } else {
                self.navigation.remote.visit(&scope, path, visit);
            }
        }
    }
    fn explicit_scope(&self, scope: &RemoteScope) -> bool {
        !self.remote_loading
            && !self.has_safety_dialog()
            && self.navigation_scope().as_ref() == Some(scope)
    }
    fn click_nav(
        &mut self,
        scope: &RemoteScope,
        path: String,
        visit: Visit,
        cx: &mut Context<Desktop>,
    ) {
        if self.explicit_scope(scope)
            && (visit == Visit::New
                || self.navigation.remote.destination(scope, visit) == Some(&path))
        {
            self.navigate_remote(path, visit, cx);
        }
    }
    pub(super) fn remote_navigation(&self, cx: &mut Context<Desktop>) -> Div {
        let Some(scope) = self.navigation_scope() else {
            return div();
        };
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(rgb(theme::border()));
        let enabled = !self.remote_loading && !self.has_safety_dialog();
        let mut actions = div().flex().flex_wrap().items_center().gap_1();
        for (label, id, visit) in [
            (t("Back", "Quay lại"), "files-nav-back", Visit::Back),
            (t("Forward", "Tiến"), "files-nav-forward", Visit::Forward),
        ] {
            let path = self.navigation.remote.destination(&scope, visit).cloned();
            let mut btn = button_sm(id, label, false);
            if let Some(path) = path.filter(|_| enabled) {
                let scope = scope.clone();
                btn = btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.files.click_nav(&scope, path.clone(), visit, cx)
                }));
            } else {
                btn = btn.opacity(0.45).cursor_default();
            }
            actions = actions.child(btn);
        }
        let input_scope = scope.clone();
        let mut go = button_sm("files-nav-go", t("Go", "Đi"), false);
        if enabled {
            go = go.on_click(cx.listener(move |this, _, _, cx| {
                let path = this.files.sftp_path.as_ref().and_then(|input| {
                    let input = input.read(cx);
                    (!input.has_marked_text()).then(|| input.value.clone())
                });
                if let Some(path) = path {
                    this.files.click_nav(&input_scope, path, Visit::New, cx);
                }
            }));
        } else {
            go = go.opacity(0.45).cursor_default();
        }
        let bookmarked = self
            .navigation
            .remote
            .bookmarks(&scope)
            .contains(&self.remote_path);
        let current = self.remote_path.clone();
        let bookmark_scope = scope.clone();
        let mut bookmark = button_sm(
            "files-nav-bookmark",
            if bookmarked {
                t("★ Saved", "★ Đã lưu")
            } else {
                t("☆ Bookmark", "☆ Đánh dấu")
            },
            bookmarked,
        );
        if enabled && safe_path(&current).is_some() && self.remote_entries.is_some() {
            bookmark = bookmark.on_click(cx.listener(move |this, _, _, cx| {
                if this.files.explicit_scope(&bookmark_scope) && this.files.remote_path == current {
                    if !this
                        .files
                        .navigation
                        .remote
                        .toggle(&bookmark_scope, current.clone())
                    {
                        this.files.remote_error = Some(
                            t(
                                "Up to 32 bookmarks per connection.",
                                "Tối đa 32 dấu trang mỗi kết nối.",
                            )
                            .into(),
                        );
                    }
                    cx.notify();
                }
            }));
        } else {
            bookmark = bookmark.opacity(0.45).cursor_default();
        }
        actions = actions
            .child(
                div()
                    .flex_1()
                    .min_w(px(110.))
                    .children(self.sftp_path.clone()),
            )
            .child(go)
            .child(bookmark);
        if enabled && let Some((path, visit)) = &self.navigation.retry {
            let path = path.clone();
            let visit = *visit;
            let scope = scope.clone();
            actions = actions.child(
                button_sm("files-nav-retry", t("Retry", "Thử lại"), false).on_click(cx.listener(
                    move |this, _, _, cx| this.files.click_nav(&scope, path.clone(), visit, cx),
                )),
            );
        }
        panel = panel.child(actions);
        let mut marks = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .text_size(px(11.))
            .text_color(rgb(theme::muted()))
            .child(t(
                "Bookmarks • this connection only",
                "Dấu trang • chỉ kết nối này",
            ));
        for (index, path) in self.navigation.remote.bookmarks(&scope).iter().enumerate() {
            let path = path.clone();
            let scope = scope.clone();
            let label = local::display(&path);
            let tip = label.clone();
            let btn = button_sm("remote-bookmark", label, false)
                .max_w(px(220.))
                .truncate()
                .tooltip(move |_, cx| text_tooltip(tip.clone(), cx));
            marks = marks.child(
                div()
                    .id(("remote-bookmark-container", index))
                    .child(if enabled {
                        btn.on_click(cx.listener(move |this, _, _, cx| {
                            if this
                                .files
                                .navigation
                                .remote
                                .bookmarks(&scope)
                                .contains(&path)
                            {
                                this.files.click_nav(&scope, path.clone(), Visit::New, cx);
                            }
                        }))
                    } else {
                        btn.opacity(0.45).cursor_default()
                    }),
            );
        }
        panel.child(marks)
    }
    pub(super) fn local_bookmarks(&self, cx: &mut Context<Desktop>) -> Div {
        let Some(listing) = &self.local else {
            return div();
        };
        let root = listing.root.clone();
        let path = listing.path.clone();
        let saved = self.navigation.local.bookmarks(&root).contains(&path);
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_size(px(11.))
            .text_color(rgb(theme::muted()))
            .child(t(
                "Bookmarks • selected local root",
                "Dấu trang • thư mục gốc cục bộ đã chọn",
            ));
        if !self.loading
            && path.starts_with(&root)
            && path
                .to_str()
                .is_some_and(|path| metadata::display_text(path) == path)
        {
            let root = root.clone();
            let path = path.clone();
            bar = bar.child(
                button_sm(
                    "local-bookmark-add",
                    if saved {
                        t("★ Saved", "★ Đã lưu")
                    } else {
                        t("☆ Bookmark", "☆ Đánh dấu")
                    },
                    saved,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.files.loading
                        && this
                            .files
                            .local
                            .as_ref()
                            .is_some_and(|l| l.root == root && l.path == path)
                    {
                        if !this.files.navigation.local.toggle(&root, path.clone()) {
                            this.files.error = Some("Up to 32 bookmarks per selected folder.");
                        }
                        cx.notify();
                    }
                })),
            );
        }
        for (index, path) in self.navigation.local.bookmarks(&root).iter().enumerate() {
            let root = root.clone();
            let path = path.clone();
            let label = local::display(&path.to_string_lossy());
            let tip = label.clone();
            let btn = button_sm("local-bookmark", label, false)
                .max_w(px(220.))
                .truncate()
                .tooltip(move |_, cx| text_tooltip(tip.clone(), cx));
            bar = bar.child(
                div()
                    .id(("local-bookmark-container", index))
                    .child(if self.loading {
                        btn.opacity(0.45).cursor_default()
                    } else {
                        btn.on_click(cx.listener(move |this, _, _, cx| {
                            if !this.files.loading
                                && this.files.local.as_ref().is_some_and(|l| l.root == root)
                                && this.files.navigation.local.bookmarks(&root).contains(&path)
                            {
                                this.files.load_folder(
                                    local::Request::Browse {
                                        root: root.clone(),
                                        path: path.clone(),
                                    },
                                    cx,
                                );
                            }
                        }))
                    }),
            );
        }
        bar
    }
    pub(super) fn filtered_remote_rows(&self, cx: &mut Context<Desktop>) -> Vec<usize> {
        let query = self
            .remote_filter
            .as_ref()
            .map(|f| f.read(cx).value.as_str())
            .unwrap_or("");
        self.remote_entries
            .as_ref()
            .map(|entries| {
                metadata::visible_indices(
                    entries,
                    query,
                    !self.navigation.hide_dotfiles,
                    self.navigation.sort,
                )
            })
            .unwrap_or_default()
    }
    pub(super) fn remote_sort_controls(&self, cx: &mut Context<Desktop>) -> Div {
        let sorts = [
            (Sort::Name, t("Name ↑", "Tên ↑"), "files-sort-name"),
            (Sort::Size, t("Size ↑", "Kích thước ↑"), "files-sort-size"),
            (Sort::Type, t("Type", "Loại"), "files-sort-type"),
        ];
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_3()
            .py_1();
        for (sort, label, id) in sorts {
            row = row.child(button_sm(id, label, self.navigation.sort == sort).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.files.navigation.sort = sort;
                    cx.notify();
                }),
            ));
        }
        row.child(
            button_sm(
                "files-hidden-toggle",
                if self.navigation.hide_dotfiles {
                    t("Show hidden", "Hiện tệp ẩn")
                } else {
                    t("Hide hidden", "Ẩn tệp ẩn")
                },
                self.navigation.hide_dotfiles,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.files.navigation.hide_dotfiles = !this.files.navigation.hide_dotfiles;
                this.files.navigation.deselect();
                this.files.remote_selected = None;
                cx.notify();
            })),
        )
    }
    pub(super) fn remote_rows(&self, visible: Vec<usize>, cx: &mut Context<Desktop>) -> Div {
        let revision = self.navigation.revision;
        let count = visible.len();
        div().child(
            uniform_list(
                "remote-files-virtual-rows",
                count,
                cx.processor(move |desktop, range: std::ops::Range<usize>, _, cx| {
                    let files = &desktop.files;
                    if files.navigation.revision != revision {
                        return Vec::new();
                    }
                    range
                        .filter_map(|row| {
                            let index = *visible.get(row)?;
                            let entry = files.remote_entries.as_ref()?.get(index)?.clone();
                            let selected = files.navigation.selected == Some(index);
                            let valid = safe_path(&entry.path).is_some();
                            let name = metadata::display_text(&entry.name);
                            let icon = if entry.kind == EntryKind::Directory {
                                ShellIcon::Folder.sized(14., theme::accent())
                            } else {
                                ShellIcon::File.sized(14., theme::muted())
                            };
                            let label = if !valid {
                                t("Unsupported name", "Tên không hỗ trợ")
                            } else {
                                match entry.kind {
                                    EntryKind::Directory => t("Folder", "Thư mục"),
                                    EntryKind::File => t("File", "Tệp"),
                                    EntryKind::Symlink => t("Link", "Liên kết"),
                                    EntryKind::Other => t("Other", "Khác"),
                                }
                            };
                            let ring = focus_ring();
                            Some(
                                columns_with_icon(
                                    icon,
                                    name,
                                    if entry.kind == EntryKind::Directory {
                                        "—".into()
                                    } else {
                                        format_size(entry.size)
                                    },
                                    label,
                                )
                                .h(px(32.))
                                .id(("sftp-remote-entry", index))
                                .tab_index(0)
                                .cursor_pointer()
                                .bg(rgb(if selected {
                                    theme::selected()
                                } else {
                                    theme::surface()
                                }))
                                .border_1()
                                .border_color(rgb(if selected {
                                    theme::accent()
                                } else {
                                    theme::surface()
                                }))
                                .hover(|s| s.bg(rgb(theme::surface_elevated())))
                                .focus(move |s| s.shadow(ring.clone()))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let files = &mut this.files;
                                        let matches_query =
                                            files.remote_filter.as_ref().is_none_or(|f| {
                                                let query = f.read(cx).value.trim().to_lowercase();
                                                query.is_empty()
                                                    || entry.name.to_lowercase().contains(&query)
                                            });
                                        if !matches_query
                                            || (files.navigation.hide_dotfiles
                                                && entry.name.starts_with('.'))
                                            || files.remote_loading
                                            || files.has_safety_dialog()
                                            || files.navigation.revision != revision
                                            || files
                                                .remote_entries
                                                .as_ref()
                                                .and_then(|entries| entries.get(index))
                                                != Some(&entry)
                                        {
                                            return;
                                        }
                                        files.navigation.selected = Some(index);
                                        // Inspect first; opening a directory is a separate explicit action.
                                        files.remote_selected = (valid
                                            && entry.kind != EntryKind::Directory)
                                            .then(|| entry.clone());
                                        files.pane = Pane::Remote;
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .collect()
                }),
            )
            .h(px(320.))
            .w_full(),
        )
    }
    #[cfg(test)]
    pub(super) fn select_fixture_remote_row(&mut self, index: usize) {
        self.navigation.selected = Some(index);
        self.remote_selected = self
            .remote_entries
            .as_ref()
            .and_then(|rows| rows.get(index))
            .cloned();
    }
    pub(super) fn selected_remote_metadata(&self) -> Option<&Metadata> {
        let index = self.navigation.selected?;
        let selected = self.remote_selected.as_ref()?;
        if self.remote_entries.as_ref()?.get(index) != Some(selected) {
            return None;
        }
        self.navigation.metadata.get(index)
    }
    pub(super) fn remote_inspector(&self, cx: &mut Context<Desktop>) -> Div {
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(rgb(theme::border()));
        if self.remote_loading {
            return panel.child(t("Listing in progress…", "Đang tải danh sách…"));
        }
        let Some(index) = self.navigation.selected else {
            return panel.child(t(
                "Select an item to inspect its listing metadata.",
                "Chọn một mục để xem siêu dữ liệu.",
            ));
        };
        let Some(entry) = self
            .remote_entries
            .as_ref()
            .and_then(|rows| rows.get(index))
        else {
            return panel;
        };
        let Some(scope) = self.navigation_scope() else {
            return panel;
        };
        panel = panel
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("Read-only metadata", "Siêu dữ liệu chỉ đọc")),
            )
            .child(key_value_row(
                t("Target", "Đích"),
                format!("{} · {}", scope.user, scope.host.display_label()),
                true,
            ))
            .child(key_value_row(
                t("Environment", "Môi trường"),
                scope
                    .host
                    .environment
                    .map_or("Unclassified", super::Environment::label),
                false,
            ));
        let path = safe_path(&entry.path);
        panel = panel.child(key_value_row(
            t("Path", "Đường dẫn"),
            path.as_deref()
                .map(metadata::display_text)
                .unwrap_or_else(|| {
                    t(
                        "Unsupported or ambiguous name",
                        "Tên không hỗ trợ hoặc không rõ ràng",
                    )
                    .into()
                }),
            true,
        ));
        if let Some(details) = self.navigation.metadata.get(index) {
            panel = panel
                .child(key_value_row(
                    t("Listed mode", "Quyền được liệt kê"),
                    format!(
                        "{} · {}",
                        details.mode_text,
                        details
                            .mode
                            .map(|mode| format!("{mode:04o}"))
                            .unwrap_or_else(|| t("unknown", "không rõ").into())
                    ),
                    true,
                ))
                .child(key_value_row(
                    t("Owner · Group", "Chủ sở hữu · Nhóm"),
                    format!("{} · {}", details.owner, details.group),
                    true,
                ))
                .child(key_value_row(
                    t("Listed modification", "Sửa đổi được liệt kê"),
                    details.modified.clone(),
                    false,
                ))
                .child(key_value_row(
                    t("Listed bytes", "Số byte được liệt kê"),
                    entry.size.to_string(),
                    false,
                ));
        }
        panel=panel.child(div().text_size(px(11.)).text_color(rgb(theme::muted())).child(t("From the loaded listing, not live verification of ACLs or symlink targets. No permissions were changed.","Từ danh sách đã tải, không xác minh trực tiếp ACL hoặc đích liên kết. Không thay đổi quyền.")));
        if let Some(path) = path.filter(|_| entry.kind == EntryKind::Directory) {
            let revision = self.navigation.revision;
            panel = panel.child(
                button(
                    "files-open-inspected-folder",
                    t("Open folder", "Mở thư mục"),
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.files.navigation.revision == revision
                        && this.files.navigation.selected == Some(index)
                    {
                        this.files.click_nav(&scope, path.clone(), Visit::New, cx);
                    }
                })),
            );
        }
        if entry.kind == EntryKind::File {
            panel = panel.child(self.text_proposal_action(cx));
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_navigation_and_upload_preflight_share_exact_dock_route() {
        use crate::home::{ConnectionOptions, Profile};
        let mut screen = Screen::default();
        let host = Host {
            id: "fixture-prod".into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: "fixture".into(),
                address: "fixture.invalid".into(),
                port: 22,
                protocol: super::super::Protocol::Ssh,
                environment: super::super::Environment::Production,
                tags: String::new(),
            },
            options: ConnectionOptions::default(),
        };
        screen.host_id = Some(host.id.clone());
        screen.active_host = Some(HostTarget::from_host(&host));
        screen.session_user = Some("operator".into());
        screen.sftp = Some(Arc::new(
            SftpClient::new(
                sftp::Endpoint::new("fixture.invalid", 22).unwrap(),
                "operator",
                "/nonexistent",
            )
            .unwrap(),
        ));
        screen.dock_pin = Some(FilesPin {
            host: host.clone(),
            user: "operator".into(),
        });
        let scope = screen.navigation_scope().unwrap();
        let client = screen.sftp.as_ref().unwrap();
        assert!(scope.plan_route(vec![host.clone()], client).is_ok());
        let upload = sftp::plan::Scope {
            generation: screen.host_generation,
            host_id: screen.host_id.clone(),
            endpoint: sftp::Endpoint::new("fixture.invalid", 22).unwrap(),
            username: "operator".into(),
            environment: "Production".into(),
            remote_directory: "/srv".into(),
        };
        assert!(scope.matches_upload_scope(&upload));
        let mut changed = host.clone();
        changed.revision += 1;
        assert!(scope.plan_route(vec![changed], client).is_err());
        let mut changed = host.clone();
        changed.options.proxy_jump = Some("changed.invalid".into());
        assert!(scope.plan_route(vec![changed], client).is_err());
        let mut changed_account = upload.clone();
        changed_account.username = "other".into();
        assert!(!scope.matches_upload_scope(&changed_account));
        let replacement = SftpClient::new(
            sftp::Endpoint::new("fixture.invalid", 22).unwrap(),
            "operator",
            "/nonexistent",
        )
        .unwrap();
        assert!(scope.plan_route(vec![host], &replacement).is_err());
        screen.dock_pin = None;
        assert!(screen.navigation_scope().as_ref() != Some(&scope));
    }

    #[test]
    fn replacing_client_host_account_or_environment_hides_bookmarks_and_cancels_browse() {
        let mut screen = Screen::default();
        screen.active_host = Some(HostTarget::from_endpoint("fixture.invalid", 22));
        screen.session_user = Some("operator".into());
        let client = || {
            Arc::new(
                SftpClient::new(
                    sftp::Endpoint::new("fixture.invalid", 22).unwrap(),
                    "operator",
                    "/does-not-exist",
                )
                .unwrap(),
            )
        };
        screen.sftp = Some(client());
        screen.finish_listing(Vec::new(), "/srv/Dữ liệu".into(), Visit::New, true);
        let original = screen.navigation_scope().unwrap();
        assert!(
            screen
                .navigation
                .remote
                .toggle(&original, "/srv/Dữ liệu".into())
        );
        assert_eq!(
            screen.navigation.remote.bookmarks(&original),
            &["/srv/Dữ liệu"]
        );
        screen.session_user = Some("other".into());
        assert!(
            screen
                .navigation
                .remote
                .bookmarks(&screen.navigation_scope().unwrap())
                .is_empty()
        );
        screen.session_user = Some("operator".into());
        screen.active_host.as_mut().unwrap().environment =
            Some(super::super::Environment::Production);
        assert!(
            screen
                .navigation
                .remote
                .bookmarks(&screen.navigation_scope().unwrap())
                .is_empty()
        );
        let cancellation = screen.navigation.begin_loading();
        screen.reset_remote_session_for_host(HostTarget::from_endpoint("elsewhere.invalid", 22));
        assert!(cancellation.load(Ordering::Acquire));
        assert!(screen.navigation.remote.bookmarks(&original).is_empty());
        screen.sftp = Some(client());
        screen.session_user = Some("operator".into());
        assert_ne!(screen.navigation_scope().unwrap(), original);
    }
}
