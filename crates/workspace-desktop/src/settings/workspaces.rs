//! Customer/project catalog management. All operations here are metadata-only.
mod store;

use gpui::{
    AppContext, Context, Div, Entity, InteractiveElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, rgb,
};
use std::collections::{BTreeMap, BTreeSet};
use workspace_core::workspaces::{Catalog, Change, Direction, ProfileId, ProfileMove, ViewFilter};

use crate::{
    Desktop,
    components::{ShellIcon, button, field_error, form_field, section_card},
    home::{self, Input},
    theme::{self, t},
};

fn endpoint(host: &home::Host) -> String {
    let address = &host.profile.address;
    let port = host.profile.port;
    if address.contains(':') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    }
}

#[derive(Default)]
pub(super) struct Screen {
    catalog: Option<Catalog>,
    name: Option<Entity<Input>>,
    search: Option<Entity<Input>>,
    selected_profiles: BTreeSet<ProfileId>,
    favorites_only: bool,
    members_only: bool,
    busy: bool,
    error: Option<&'static str>,
    notice: Option<&'static str>,
}

impl Screen {
    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        let name = cx.new(|cx| {
            Input::new("Workspace name", String::new(), 120, cx)
                .with_placeholder_vi("Tên không gian làm việc")
        });
        let search = cx.new(|cx| {
            Input::new("Search saved profiles", String::new(), 120, cx)
                .with_placeholder_vi("Tìm hồ sơ đã lưu")
        });
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self::load(cx);
        Self {
            name: Some(name),
            search: Some(search),
            busy: true,
            ..Default::default()
        }
    }

    fn load(cx: &mut Context<Desktop>) {
        let task = cx.background_executor().spawn(async { store::load() });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let state = &mut desktop.settings.workspace_catalog;
                state.busy = false;
                match result {
                    Ok(catalog) => {
                        state.catalog = Some(catalog);
                        state.error = None;
                        state.notice = None;
                        state.selected_profiles.clear();
                        state.load_filter(cx);
                    }
                    Err(error) => {
                        state.catalog = None;
                        state.error = Some(error);
                    }
                }
                desktop.home.sync_workspace_catalog(
                    state.catalog.as_ref(),
                    state.busy,
                    state.error.is_some(),
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn reload(desktop: &mut Desktop, cx: &mut Context<Desktop>) {
        let state = &mut desktop.settings.workspace_catalog;
        if !state.busy {
            state.busy = true;
            desktop.home.sync_workspace_catalog(None, true, false, cx);
            Self::load(cx);
            cx.notify();
        }
    }

    fn load_filter(&mut self, cx: &mut Context<Desktop>) {
        let filter = self
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.selected().and_then(|id| catalog.workspace(id)))
            .map(|workspace| workspace.filter.clone())
            .unwrap_or_default();
        self.favorites_only = filter.favorites_only;
        self.members_only = filter.members_only;
        if let Some(search) = &self.search {
            search.update(cx, |input, cx| {
                input.prefill(filter.query);
                cx.notify();
            });
        }
    }

    fn filter(&self, cx: &Context<Desktop>) -> ViewFilter {
        ViewFilter {
            query: self
                .search
                .as_ref()
                .map(|search| search.read(cx).value.clone())
                .unwrap_or_default(),
            favorites_only: self.favorites_only,
            members_only: self.members_only,
        }
    }

    pub(super) fn select_home(
        desktop: &mut Desktop,
        id: Option<workspace_core::workspaces::WorkspaceId>,
        cx: &mut Context<Desktop>,
    ) {
        let state = &desktop.settings.workspace_catalog;
        let Some(catalog) = state.catalog.as_ref().filter(|_| !state.busy) else {
            return;
        };
        if catalog.selected() != id {
            Self::submit(desktop, catalog.revision(), Change::Select(id), cx);
        }
    }

    fn submit(desktop: &mut Desktop, revision: u64, change: Change, cx: &mut Context<Desktop>) {
        let state = &mut desktop.settings.workspace_catalog;
        if state.busy || state.catalog.is_none() {
            return;
        }
        if state.catalog.as_ref().map(Catalog::revision) != Some(revision) {
            state.error = Some("The workspace selection changed. Review it again.");
            cx.notify();
            return;
        }
        let moving = matches!(
            change,
            Change::MoveProfiles { .. } | Change::RemoveMissing(_)
        );
        let inventory = if moving {
            if desktop.home.inventory_busy() {
                state.error = Some("Wait for the saved host inventory to be ready.");
                cx.notify();
                return;
            }
            match desktop
                .home
                .all_hosts_slice()
                .iter()
                .map(|host| ProfileId::parse(&host.id).map(|id| (id, host.revision)))
                .collect::<Result<BTreeMap<_, _>, _>>()
            {
                Ok(ids) => ids,
                Err(error) => {
                    state.error = Some(error);
                    cx.notify();
                    return;
                }
            }
        } else {
            BTreeMap::new()
        };
        let previous_selection = state.catalog.as_ref().and_then(Catalog::selected);
        state.busy = true;
        state.error = None;
        state.notice = None;
        desktop.home.sync_workspace_catalog(None, true, false, cx);
        let task = cx.background_executor().spawn(async move {
            // Use the existing inventory service, never direct writes to hosts.
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let current = if moving {
                home::saved_hosts()?
                    .iter()
                    .map(|host| ProfileId::parse(&host.id).map(|id| (id, host.revision)))
                    .collect::<Result<BTreeMap<_, _>, _>>()?
            } else {
                BTreeMap::new()
            };
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let current = inventory.clone();
            let ids = store::verify_inventory_review(&change, &inventory, &current)?;
            store::apply(revision, change, &ids)
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let state = &mut desktop.settings.workspace_catalog;
                state.busy = false;
                match result {
                    Ok(catalog) => {
                        let changed_selection = catalog.selected() != previous_selection;
                        state.catalog = Some(catalog);
                        if moving || changed_selection {
                            state.selected_profiles.clear();
                        }
                        if changed_selection {
                            state.load_filter(cx);
                        }
                        state.notice = Some(t(
                            "Workspace metadata saved.",
                            "Đã lưu thông tin không gian làm việc.",
                        ));
                    }
                    Err(error) => state.error = Some(error),
                }
                desktop.home.sync_workspace_catalog(
                    state.catalog.as_ref(),
                    state.busy,
                    state.error.is_some(),
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn export(desktop: &mut Desktop, cx: &mut Context<Desktop>) {
        let state = &mut desktop.settings.workspace_catalog;
        let Some(catalog) = state.catalog.clone().filter(|_| !state.busy) else {
            return;
        };
        let Some(directory) = dirs::document_dir().or_else(dirs::home_dir) else {
            state.error = Some("Choose an available export directory.");
            cx.notify();
            return;
        };
        let selected = cx.prompt_for_new_path(&directory, Some("remote-workspaces.json"));
        state.busy = true;
        state.error = None;
        state.notice = None;
        desktop.home.sync_workspace_catalog(None, true, false, cx);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let result = match selected.await {
                Ok(Ok(Some(path))) => {
                    executor
                        .spawn(async move { store::export(&path, &catalog).map(|()| true) })
                        .await
                }
                Ok(Ok(None)) => Ok(false),
                _ => Err("Could not open the workspace metadata file picker."),
            };
            let _ = view.update(cx, |desktop, cx| {
                let state = &mut desktop.settings.workspace_catalog;
                state.busy = false;
                match result {
                    Ok(true) => {
                        state.notice = Some(t(
                            "Workspace metadata exported.",
                            "Đã xuất thông tin không gian làm việc.",
                        ))
                    }
                    Ok(false) => {}
                    Err(error) => state.error = Some(error),
                }
                desktop.home.sync_workspace_catalog(None, false, false, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn view(&self, home: &home::Screen, cx: &mut Context<Desktop>) -> Div {
        let mut content = div().flex().flex_col().gap_3()
            .child(div().text_color(rgb(theme::muted())).child(t(
                "Organize saved SSH and RDP profiles by customer/project. The selected workspace filters Home by membership. The picker below can show all assignment candidates. Nothing connects automatically.",
                "Nhóm hồ sơ SSH và RDP theo khách hàng/dự án. Không gian đã chọn lọc máy chủ ở Home theo phân nhóm. Danh sách bên dưới có thể hiện mọi hồ sơ để phân nhóm. Không tự động kết nối.",
            )))
            .child(div().flex().flex_wrap().gap_2()
                .child(button("workspace-reload", t("Reload", "Tải lại"), false).on_click(cx.listener(|this, _, _, cx| Self::reload(this, cx))))
                .child(button("workspace-export", t("Export metadata…", "Xuất siêu dữ liệu…"), false).on_click(cx.listener(|this, _, _, cx| Self::export(this, cx)))))
            .when(self.busy, |view| view.child(div().text_color(rgb(theme::muted())).child(t("Working…", "Đang xử lý…"))))
            .children(self.error.map(field_error))
            .children(self.notice.map(|notice| div().text_color(rgb(theme::status_success())).child(notice)));
        let Some(catalog) = self.catalog.as_ref() else {
            return content.child(div().text_color(rgb(theme::muted())).child(if self.busy {
                t("Loading workspace catalog…", "Đang tải…")
            } else {
                t(
                    "Workspace catalog unavailable. Reload to retry.",
                    "Không thể tải; hãy thử lại.",
                )
            }));
        };
        let rev = catalog.revision();
        let selected = catalog.selected();
        let selected_workspace = selected.and_then(|id| catalog.workspace(id));
        let mut rows =
            div().flex().flex_col().gap_2().child(
                button(
                    "workspace-none",
                    t("No workspace selected", "Không chọn không gian"),
                    selected.is_none(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    Self::submit(this, rev, Change::Select(None), cx)
                })),
            );
        for (index, workspace) in catalog.workspaces().iter().enumerate() {
            let id = workspace.id;
            let archived = workspace.archived;
            let earlier = index > 0;
            let later = index + 1 < catalog.workspaces().len();
            rows = rows.child(
                div()
                    .id(("workspace-row", id.value() as usize))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(if archived {
                        format!("{} · {}", workspace.name, t("Archived", "Đã lưu trữ"))
                    } else {
                        workspace.name.clone()
                    }))
                    .child(
                        button(
                            "workspace-select",
                            if selected == Some(id) {
                                t("Selected", "Đã chọn")
                            } else {
                                t("Select", "Chọn")
                            },
                            selected == Some(id),
                        )
                        .when(!archived, |button| {
                            button.on_click(cx.listener(move |this, _, _, cx| {
                                Self::submit(this, rev, Change::Select(Some(id)), cx)
                            }))
                        })
                        .when(archived, |button| button.opacity(0.45)),
                    )
                    .child(
                        button("workspace-earlier", t("Move up", "Lên"), false)
                            .when(earlier, |button| {
                                button.on_click(cx.listener(move |this, _, _, cx| {
                                    Self::submit(
                                        this,
                                        rev,
                                        Change::Reorder(id, Direction::Earlier),
                                        cx,
                                    )
                                }))
                            })
                            .when(!earlier, |button| button.opacity(0.45)),
                    )
                    .child(
                        button("workspace-later", t("Move down", "Xuống"), false)
                            .when(later, |button| {
                                button.on_click(cx.listener(move |this, _, _, cx| {
                                    Self::submit(
                                        this,
                                        rev,
                                        Change::Reorder(id, Direction::Later),
                                        cx,
                                    )
                                }))
                            })
                            .when(!later, |button| button.opacity(0.45)),
                    )
                    .child(
                        button(
                            "workspace-archive",
                            if archived {
                                t("Restore", "Khôi phục")
                            } else {
                                t("Archive", "Lưu trữ")
                            },
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            Self::submit(this, rev, Change::Archive(id, !archived), cx)
                        })),
                    ),
            );
        }
        if let Some(name) = &self.name {
            let name = name.clone();
            rows = rows
                .child(form_field(
                    t("Workspace name", "Tên không gian"),
                    name.clone(),
                    None::<&str>,
                    None::<&str>,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            button("workspace-create", t("Create", "Tạo"), true).on_click(
                                cx.listener({
                                    let name = name.clone();
                                    move |this, _, _, cx| {
                                        Self::submit(
                                            this,
                                            rev,
                                            Change::Create(name.read(cx).value.clone()),
                                            cx,
                                        )
                                    }
                                }),
                            ),
                        )
                        .when_some(selected, |row, id| {
                            row.child(
                                button(
                                    "workspace-rename",
                                    t("Rename selected", "Đổi tên đã chọn"),
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        Self::submit(
                                            this,
                                            rev,
                                            Change::Rename(id, name.read(cx).value.clone()),
                                            cx,
                                        )
                                    },
                                )),
                            )
                        }),
                );
        }
        content = content.child(section_card(
            t("Workspaces", "Không gian làm việc"),
            Some(t(
                "Archiving retains assignments. Tags and folders are unchanged.",
                "Lưu trữ giữ nguyên phân nhóm. Thẻ và thư mục không thay đổi.",
            )),
            rows,
        ));

        let filter = self.filter(cx);
        let query = filter.query.to_lowercase();
        let mut hosts = div().flex().flex_col().gap_2();
        if let Some(search) = &self.search {
            hosts = hosts.child(search.clone());
        }
        hosts = hosts.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    button(
                        "workspace-favorites",
                        t("Favorites only", "Chỉ mục yêu thích"),
                        self.favorites_only,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.workspace_catalog.favorites_only =
                            !this.settings.workspace_catalog.favorites_only;
                        cx.notify();
                    })),
                )
                .child(
                    button(
                        "workspace-members",
                        if selected.is_some() {
                            t("Selected workspace only", "Chỉ không gian đã chọn")
                        } else {
                            t("Unassigned only", "Chỉ hồ sơ chưa phân nhóm")
                        },
                        self.members_only,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.workspace_catalog.members_only =
                            !this.settings.workspace_catalog.members_only;
                        cx.notify();
                    })),
                )
                .when_some(selected, |row, id| {
                    row.child(
                        button(
                            "workspace-save-filter",
                            t("Save filter", "Lưu bộ lọc"),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let filter = this.settings.workspace_catalog.filter(cx);
                            Self::submit(this, rev, Change::SetFilter(id, filter), cx);
                        })),
                    )
                }),
        );
        let ready = !home.inventory_busy();
        if !ready {
            hosts = hosts.child(div().text_color(rgb(theme::muted())).child(t(
                "Wait for the saved host inventory to be ready.",
                "Hãy đợi danh sách máy chủ tải xong.",
            )));
        } else {
            let mut matched = 0;
            for host in home.all_hosts_slice() {
                let Ok(id) = ProfileId::parse(&host.id) else {
                    continue;
                };
                let membership = catalog.membership(&id);
                if filter.favorites_only && !host.favorite
                    || filter.members_only && membership != selected
                    || ![
                        &host.profile.name,
                        &host.profile.address,
                        &host.profile.tags,
                    ]
                    .iter()
                    .any(|value| value.to_lowercase().contains(&query))
                {
                    continue;
                }
                matched += 1;
                if matched > 200 {
                    continue;
                }
                let assigned = membership
                    .and_then(|id| catalog.workspace(id))
                    .map(|workspace| {
                        if workspace.archived {
                            format!("{} · {}", workspace.name, t("Archived", "Đã lưu trữ"))
                        } else {
                            workspace.name.clone()
                        }
                    })
                    .unwrap_or_else(|| t("Unassigned", "Chưa phân nhóm").to_owned());
                let checked = self.selected_profiles.contains(&id);
                let prod = host.profile.environment == home::Environment::Production;
                hosts = hosts.child(
                    div()
                        .id(gpui::SharedString::from(format!(
                            "workspace-profile-{}",
                            host.id
                        )))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when(prod, |row| {
                                            row.child(
                                                ShellIcon::ShieldAlert.sized(14., theme::prod()),
                                            )
                                            .child(
                                                div().text_color(rgb(theme::prod())).child("PROD"),
                                            )
                                        })
                                        .child(div().truncate().child(host.profile.name.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(theme::muted()))
                                        .child(format!(
                                            "{} · {} · {} · {}",
                                            endpoint(host),
                                            host.profile.protocol.label(),
                                            host.profile.environment.label(),
                                            assigned
                                        )),
                                ),
                        )
                        .child(
                            button(
                                "workspace-profile-select",
                                if checked {
                                    t("Selected", "Đã chọn")
                                } else {
                                    t("Select", "Chọn")
                                },
                                checked,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let state = &mut this.settings.workspace_catalog;
                                    if state.busy
                                        || state.catalog.as_ref().map(Catalog::revision)
                                            != Some(rev)
                                    {
                                        return;
                                    }
                                    if !state.selected_profiles.remove(&id) {
                                        state.selected_profiles.insert(id.clone());
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                );
            }
            if matched > 200 {
                hosts = hosts.child(div().text_color(rgb(theme::muted())).child(t(
                    "Showing the first 200 matching profiles. Narrow the search.",
                    "Hiển thị 200 hồ sơ đầu; hãy thu hẹp tìm kiếm.",
                )));
            }
            if matched == 0 {
                hosts = hosts.child(
                    div()
                        .text_color(rgb(theme::muted()))
                        .child(t("No matching profiles.", "Không có hồ sơ phù hợp.")),
                );
            }
            let moves: Vec<_> = self
                .selected_profiles
                .iter()
                .map(|id| ProfileMove {
                    profile: id.clone(),
                    expected: catalog.membership(id),
                })
                .collect();
            let count = moves.len();
            if count > 0 {
                let reviewed: Vec<_> = home
                    .all_hosts_slice()
                    .iter()
                    .filter(|host| {
                        ProfileId::parse(&host.id)
                            .is_ok_and(|id| self.selected_profiles.contains(&id))
                    })
                    .take(8)
                    .map(|host| format!("{} ({})", host.profile.name, endpoint(host)))
                    .collect();
                let remaining = count.saturating_sub(reviewed.len());
                let summary = if remaining == 0 {
                    reviewed.join(", ")
                } else {
                    format!("{} · +{}", reviewed.join(", "), remaining)
                };
                hosts = hosts.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(format!("{} {count}: {summary}", t("Selected", "Đã chọn"))),
                );
            }
            let destination = selected;
            let action = selected_workspace
                .map(|workspace| format!("{} {count} → {}", t("Move", "Chuyển"), workspace.name))
                .unwrap_or_else(|| format!("{} {count}", t("Unassign selected", "Bỏ phân nhóm")));
            hosts = hosts.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button(
                            "workspace-clear-selection",
                            t("Clear selection", "Bỏ chọn"),
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings.workspace_catalog.selected_profiles.clear();
                            cx.notify();
                        })),
                    )
                    .child(
                        button("workspace-move", action, count > 0).when(count > 0, |button| {
                            button.on_click(cx.listener(move |this, _, _, cx| {
                                Self::submit(
                                    this,
                                    rev,
                                    Change::MoveProfiles {
                                        profiles: moves.clone(),
                                        destination,
                                    },
                                    cx,
                                );
                            }))
                        }),
                    ),
            );
            if let Ok(ids) = home
                .all_hosts_slice()
                .iter()
                .map(|host| ProfileId::parse(&host.id))
                .collect::<Result<BTreeSet<_>, _>>()
            {
                let missing = catalog.missing_profiles(&ids);
                if !missing.is_empty() {
                    hosts = hosts
                        .child(div().text_color(rgb(theme::muted())).child(format!(
                            "{}: {}",
                            t(
                                "Unavailable saved profile references",
                                "Tham chiếu hồ sơ không khả dụng"
                            ),
                            missing.len()
                        )))
                        .child(
                            button(
                                "workspace-forget-missing",
                                t(
                                    "Forget unavailable references",
                                    "Bỏ tham chiếu không khả dụng",
                                ),
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    Self::submit(
                                        this,
                                        rev,
                                        Change::RemoveMissing(missing.clone()),
                                        cx,
                                    )
                                },
                            )),
                        );
                }
            }
        }
        content.child(section_card(t("Assign saved profiles", "Phân nhóm hồ sơ đã lưu"), Some(t(
            "Selections are explicit and retained across search. The destination is the selected workspace; selecting no workspace means unassign. No host, credential or connection is deleted.",
            "Lựa chọn được giữ khi tìm kiếm. Đích là không gian đã chọn; không chọn không gian nghĩa là bỏ phân nhóm. Không xóa máy chủ, thông tin đăng nhập hay kết nối.",
        )), hosts))
    }
}
