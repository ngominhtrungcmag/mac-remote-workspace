//! A projection of the Settings catalog onto Home. It does not own a store or
//! a connection, and filtering can never rewrite a host or its credentials.
use std::collections::BTreeSet;
use workspace_core::workspaces::{Catalog, ViewFilter, WorkspaceId};

use gpui::{
    Context, Div, FontWeight, InteractiveElement, KeyDownEvent, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use crate::{
    Desktop, Tab,
    components::{ShellIcon, button, disabled_button, ellipsis_text, text_tooltip},
    theme::{self, t},
};

use super::{Host, Load};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Choice {
    id: WorkspaceId,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Selection {
    id: WorkspaceId,
    name: String,
    members: BTreeSet<String>,
    filter: ViewFilter,
    folded_query: String,
}

#[derive(Default)]
pub(super) struct Scope {
    choices: Vec<Choice>,
    selected: Option<Selection>,
    pub(super) busy: bool,
    pub(super) failed: bool,
    pub(super) expanded: bool,
    ignore_saved: bool,
}

impl Scope {
    pub(super) fn loading() -> Self {
        Self {
            busy: true,
            ..Self::default()
        }
    }

    /// Accept only a successfully read/committed snapshot. A read error retains
    /// the last visible context, never silently widens an existing scope.
    /// Returns whether a scope/filter change needs to invalidate row selection.
    pub(super) fn sync(&mut self, catalog: Option<&Catalog>, busy: bool, failed: bool) -> bool {
        self.busy = busy;
        self.failed = failed;
        if busy || failed {
            self.expanded = false;
        }
        let Some(catalog) = catalog else {
            return false;
        };
        // Reloads may legitimately encounter a different catalog with the same
        // revision (e.g. after offline metadata recovery); never skip solely
        // based on the revision.
        let next = catalog
            .selected()
            .and_then(|id| catalog.workspace(id))
            .filter(|workspace| !workspace.archived)
            .map(|workspace| Selection {
                id: workspace.id,
                name: workspace.name.clone(),
                members: catalog
                    .snapshot()
                    .memberships
                    .into_iter()
                    .filter(|row| row.workspace == workspace.id)
                    .map(|row| row.profile.as_str().to_owned())
                    .collect(),
                folded_query: workspace.filter.query.to_lowercase(),
                filter: workspace.filter.clone(),
            });

        let changed = self.selected != next;
        if changed {
            self.ignore_saved = false;
            self.expanded = false;
        }
        self.selected = next;
        self.choices = catalog
            .workspaces()
            .iter()
            .filter(|workspace| !workspace.archived)
            .map(|workspace| Choice {
                id: workspace.id,
                name: workspace.name.clone(),
            })
            .collect();
        changed
    }

    pub(super) fn id(&self) -> Option<WorkspaceId> {
        self.selected.as_ref().map(|s| s.id)
    }

    pub(super) fn scoped(&self) -> bool {
        self.selected.is_some()
    }

    pub(super) fn matches(&self, host: &Host) -> bool {
        let Some(selected) = &self.selected else {
            return true;
        };
        // members_only is the Settings assignment-picker preference (which
        // candidates to display). Home's named context is always members.
        selected.members.contains(&host.id)
            && (self.ignore_saved
                || ((!selected.filter.favorites_only || host.favorite)
                    && (selected.folded_query.is_empty()
                        || [
                            &host.profile.name,
                            &host.profile.address,
                            &host.profile.tags,
                        ]
                        .iter()
                        .any(|value| value.to_lowercase().contains(&selected.folded_query)))))
    }

    pub(super) fn has_saved_filter(&self) -> bool {
        self.selected.as_ref().is_some_and(|selected| {
            selected.filter.favorites_only || !selected.folded_query.is_empty()
        })
    }

    pub(super) fn has_members_in(&self, hosts: &[Host]) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|s| hosts.iter().any(|host| s.members.contains(&host.id)))
    }

    fn missing_members(&self, hosts: &[Host]) -> usize {
        let Some(selected) = &self.selected else {
            return 0;
        };
        selected.members.len().saturating_sub(
            hosts
                .iter()
                .filter(|host| selected.members.contains(&host.id))
                .count(),
        )
    }

    fn label(&self, vi: bool) -> String {
        self.selected.as_ref().map_or_else(
            || {
                if vi {
                    "Tất cả máy chủ".to_owned()
                } else {
                    "All hosts".to_owned()
                }
            },
            |s| s.name.clone(),
        )
    }
}

const MAX_SELECTOR_WIDTH: f32 = 420.;
const MAX_CHOICES_WIDTH: f32 = 520.;

/// The picker remains in normal document flow and can shrink with Home's
/// panel. Never anchor a floating menu beyond a narrow window edge.
fn context_widths() -> (f32, f32) {
    (MAX_SELECTOR_WIDTH, MAX_CHOICES_WIDTH)
}

fn activation_key(key: &str, modified: bool) -> bool {
    !modified && matches!(key, "enter" | "space")
}

/// GPUI clicks and key events enter the same action. Do not route this through
/// list selection or the Enter-to-connect behavior.
fn control(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    selected: bool,
    cx: &mut Context<Desktop>,
    activate: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + Copy + 'static,
) -> Stateful<Div> {
    button(id, label, selected)
        .on_click(cx.listener(move |desktop, _, window, cx| {
            cx.stop_propagation();
            activate(desktop, window, cx);
        }))
        .on_key_down(
            cx.listener(move |desktop, event: &KeyDownEvent, window, cx| {
                if activation_key(&event.keystroke.key, event.keystroke.modifiers.modified()) {
                    cx.stop_propagation();
                    window.prevent_default();
                    activate(desktop, window, cx);
                }
            }),
        )
}

pub(super) fn view(home: &super::Screen, cx: &mut Context<Desktop>) -> Div {
    let scope = &home.workspace;
    let label = scope.label(theme::is_vi());
    let (selector_width, chooser_width) = context_widths();
    let tooltip = label.clone();
    let selected_id = scope.selected.as_ref().map(|s| s.id);
    let toggle = if scope.busy || scope.failed || scope.choices.is_empty() {
        disabled_button("home-workspace-select", "").track_focus(&home.workspace_focus)
    } else {
        control("home-workspace-select", "", false, cx, |desktop, _, cx| {
            let home = &mut desktop.home;
            if !home.workspace.busy && !home.workspace.failed {
                let open = !home.workspace.expanded;
                home.close_menus();
                home.workspace.expanded = open;
                cx.notify();
            }
        })
        .track_focus(&home.workspace_focus)
    }
    .flex_1()
    .min_w_0()
    .max_w(px(selector_width))
    .justify_start()
    .gap_2()
    .child(ShellIcon::Layers.sized(15., theme::muted()))
    .child(div().flex_1().min_w_0().child(ellipsis_text(
        label,
        if scope.busy || scope.failed {
            theme::muted()
        } else {
            theme::text()
        },
        theme::TYPE_CONTROL,
        FontWeight::MEDIUM,
        false,
    )))
    .child(ShellIcon::Down.sized(12., theme::muted()))
    .tooltip(move |_, cx| text_tooltip(tooltip.clone(), cx));

    let mut panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .text_size(px(theme::TYPE_CAPTION))
                .text_color(rgb(theme::muted()))
                .child(t(
                    "Workspace · this inventory",
                    "Không gian · danh sách này",
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(toggle)
                .child(
                    control(
                        "home-manage-workspaces",
                        t("Manage", "Quản lý"),
                        false,
                        cx,
                        |desktop, window, cx| {
                            desktop.settings.open_workspaces();
                            desktop.select(Tab::Settings, window, cx);
                        },
                    )
                    .tooltip(|_, cx| {
                        text_tooltip(
                            t(
                                "Assign hosts and save filters in Workspaces settings",
                                "Phân nhóm máy chủ và lưu bộ lọc trong Cài đặt",
                            ),
                            cx,
                        )
                    }),
                ),
        );

    if scope.expanded {
        let choice_row = |id: Option<WorkspaceId>, name: String, cx: &mut Context<Desktop>| {
            let full_name = name.clone();
            control(
                "home-workspace-choice",
                "",
                selected_id == id,
                cx,
                move |desktop, window, cx| {
                    desktop.home.workspace.expanded = false;
                    window.focus(&desktop.home.workspace_focus);
                    crate::settings::Screen::select_home_workspace(desktop, id, cx);
                    cx.notify();
                },
            )
            .id((
                "home-workspace-choice",
                id.map_or(0, WorkspaceId::value) as usize,
            ))
            .w_full()
            .min_w_0()
            .justify_start()
            .child(div().min_w_0().flex_1().child(ellipsis_text(
                name,
                if selected_id == id {
                    theme::button_selected_fg()
                } else {
                    theme::text()
                },
                theme::TYPE_CONTROL,
                FontWeight::MEDIUM,
                false,
            )))
            .tooltip(move |_, cx| text_tooltip(full_name.clone(), cx))
        };
        let mut choices = div()
            .id("home-workspace-choices")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(176.))
            .w_full()
            .max_w(px(chooser_width))
            .overflow_y_scroll()
            .bg(rgb(theme::surface()))
            .border_1()
            .border_color(rgb(theme::border()))
            .rounded(px(theme::RADIUS_MD))
            .p_1()
            .child(choice_row(
                None,
                t("All hosts", "Tất cả máy chủ").to_owned(),
                cx,
            ));
        for choice in &scope.choices {
            choices = choices.child(choice_row(Some(choice.id), choice.name.clone(), cx));
        }
        panel = panel.child(choices);
    }
    if scope.busy {
        panel = panel.child(
            div()
                .text_size(px(theme::TYPE_CAPTION))
                .text_color(rgb(theme::muted()))
                .child(t(
                    "Loading or saving workspace…",
                    "Đang tải hoặc lưu không gian…",
                )),
        );
    } else if scope.failed {
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(theme::TYPE_CAPTION))
                        .text_color(rgb(theme::prod()))
                        .child(t(
                            "Workspace catalog unavailable. Displayed context has not refreshed.",
                            "Không thể đọc không gian. Phạm vi đang hiển thị chưa được làm mới.",
                        )),
                )
                .child(control(
                    "home-workspace-retry",
                    t("Reload", "Tải lại"),
                    false,
                    cx,
                    |desktop, _, cx| crate::settings::Screen::reload_home_workspaces(desktop, cx),
                )),
        );
    }
    if !scope.busy && !scope.failed && scope.choices.is_empty() {
        panel = panel.child(
            div()
                .text_size(px(theme::TYPE_CAPTION))
                .text_color(rgb(theme::muted()))
                .child(t(
                    "No active workspaces yet. Manage to create or restore one.",
                    "Chưa có không gian đang dùng. Mở Quản lý để tạo hoặc khôi phục.",
                )),
        );
    }
    if let Some(selected) = &scope.selected {
        let members = if home.load == Load::Ready {
            let missing = scope.missing_members(&home.hosts);
            if missing > 0 {
                if theme::is_vi() {
                    format!(
                        "{} hồ sơ được phân nhóm · {missing} không còn trong danh sách",
                        selected.members.len()
                    )
                } else {
                    format!(
                        "{} assigned · {missing} missing from inventory",
                        selected.members.len()
                    )
                }
            } else if theme::is_vi() {
                format!("{} hồ sơ được phân nhóm", selected.members.len())
            } else {
                format!("{} assigned", selected.members.len())
            }
        } else {
            t("Assigned hosts only", "Chỉ máy chủ được phân nhóm").to_owned()
        };
        panel = panel.child(
            div()
                .text_size(px(theme::TYPE_CAPTION))
                .text_color(rgb(theme::muted()))
                .child(members),
        );
        if scope.has_saved_filter() {
            let mut parts = Vec::new();
            if selected.filter.favorites_only {
                parts.push(t("Favorites only", "Chỉ mục yêu thích").to_owned());
            }
            if !selected.folded_query.is_empty() {
                parts.push(format!("{}: {}", t("Search", "Tìm"), selected.filter.query));
            }
            let summary = format!(
                "{} · {}",
                if scope.ignore_saved {
                    t("Saved filters paused", "Tạm bỏ bộ lọc đã lưu")
                } else {
                    t("Saved filters", "Bộ lọc đã lưu")
                },
                parts.join(" · ")
            );
            let full_summary = summary.clone();
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(theme::TYPE_CAPTION))
                            .text_color(rgb(theme::muted()))
                            .truncate()
                            .child(summary)
                            .id("home-saved-filter-summary")
                            .tooltip(move |_, cx| text_tooltip(full_summary.clone(), cx)),
                    )
                    .child(control(
                        "home-workspace-toggle-saved",
                        if scope.ignore_saved {
                            t("Use saved filters", "Dùng bộ lọc đã lưu")
                        } else {
                            t("Pause saved filters", "Tạm bỏ bộ lọc đã lưu")
                        },
                        false,
                        cx,
                        |desktop, _, cx| {
                            desktop.home.workspace.ignore_saved =
                                !desktop.home.workspace.ignore_saved;
                            desktop.home.keep_visible_selection();
                            cx.notify();
                        },
                    )),
            );
        }
    }
    panel
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::{ConnectionOptions, Environment, Profile, Protocol};
    use workspace_core::workspaces::{Change, ProfileId, ProfileMove};

    fn host(number: u32, favorite: bool, name: &str, environment: Environment) -> Host {
        Host {
            id: format!("00000000-0000-4000-8000-{number:012}"),
            revision: 1,
            favorite,
            profile: Profile {
                name: name.into(),
                address: "private.example.test".into(),
                port: 22,
                protocol: Protocol::Ssh,
                environment,
                tags: "qa".into(),
            },
            options: ConnectionOptions::default(),
        }
    }

    fn fixture() -> (
        Catalog,
        [Host; 3],
        WorkspaceId,
        WorkspaceId,
        BTreeSet<ProfileId>,
    ) {
        let hosts = [
            host(1, true, "API development", Environment::Development),
            host(2, false, "API production", Environment::Production),
            host(3, true, "API development", Environment::Production),
        ];
        let ids: BTreeSet<_> = hosts
            .iter()
            .map(|h| ProfileId::parse(&h.id).unwrap())
            .collect();
        let mut catalog = Catalog::default();
        catalog
            .apply(Change::Create("Customer A".into()), &ids)
            .unwrap();
        catalog
            .apply(Change::Create("Customer B".into()), &ids)
            .unwrap();
        let a = catalog.workspaces()[0].id;
        let b = catalog.workspaces()[1].id;
        for (host, dest) in hosts.iter().zip([a, a, b]) {
            catalog
                .apply(
                    Change::MoveProfiles {
                        profiles: vec![ProfileMove {
                            profile: ProfileId::parse(&host.id).unwrap(),
                            expected: None,
                        }],
                        destination: Some(dest),
                    },
                    &ids,
                )
                .unwrap();
        }
        (catalog, hosts, a, b, ids)
    }

    #[test]
    fn all_then_named_workspace_contains_only_its_exact_ids_even_if_names_or_endpoints_match() {
        let (mut catalog, hosts, a, b, ids) = fixture();
        let mut scope = Scope::loading();
        scope.sync(Some(&catalog), false, false);
        assert!(hosts.iter().all(|h| scope.matches(h)));
        catalog.apply(Change::Select(Some(a)), &ids).unwrap();
        assert!(scope.sync(Some(&catalog), false, false));
        assert_eq!(
            hosts.iter().map(|h| scope.matches(h)).collect::<Vec<_>>(),
            [true, true, false]
        );
        assert_eq!(hosts[1].profile.environment, Environment::Production);
        catalog.apply(Change::Select(Some(b)), &ids).unwrap();
        assert!(scope.sync(Some(&catalog), false, false));
        assert_eq!(
            hosts.iter().map(|h| scope.matches(h)).collect::<Vec<_>>(),
            [false, false, true]
        );
    }

    #[test]
    fn saved_query_and_favorites_are_additive_and_pausing_cannot_leave_membership_scope() {
        let (mut catalog, hosts, a, _, ids) = fixture();
        catalog.apply(Change::Select(Some(a)), &ids).unwrap();
        catalog
            .apply(
                Change::SetFilter(
                    a,
                    ViewFilter {
                        query: "API".into(),
                        favorites_only: true,
                        members_only: false,
                    },
                ),
                &ids,
            )
            .unwrap();
        let mut scope = Scope::default();
        scope.sync(Some(&catalog), false, false);
        assert_eq!(
            hosts.iter().map(|h| scope.matches(h)).collect::<Vec<_>>(),
            [true, false, false]
        );
        scope.ignore_saved = true;
        assert_eq!(
            hosts.iter().map(|h| scope.matches(h)).collect::<Vec<_>>(),
            [true, true, false]
        );
        catalog.apply(Change::Select(None), &ids).unwrap();
        scope.sync(Some(&catalog), false, false);
        assert!(hosts.iter().all(|h| scope.matches(h)));
        catalog.apply(Change::Select(Some(a)), &ids).unwrap();
        scope.sync(Some(&catalog), false, false);
        assert!(!scope.ignore_saved);
        assert!(!scope.matches(&hosts[1]));
    }

    #[test]
    fn stale_or_missing_catalog_result_keeps_previous_scope_and_archive_releases_only_after_commit()
    {
        let (mut catalog, hosts, a, _, ids) = fixture();
        catalog.apply(Change::Select(Some(a)), &ids).unwrap();
        let mut scope = Scope::default();
        scope.sync(Some(&catalog), false, false);
        assert_eq!(scope.missing_members(&hosts[0..1]), 1);
        assert!(!scope.sync(None, false, true));
        assert!(scope.failed);
        assert!(!scope.matches(&hosts[2]));
        catalog.apply(Change::Archive(a, true), &ids).unwrap();
        assert!(scope.sync(Some(&catalog), false, false));
        assert!(!scope.choices.iter().any(|item| item.id == a));
        assert!(!scope.scoped());
        // Archive does not remove any assigned profile nor its environment.
        assert_eq!(
            catalog.membership(&ProfileId::parse(&hosts[1].id).unwrap()),
            Some(a)
        );
        assert!(hosts.iter().all(|h| scope.matches(h)));
    }

    #[test]
    fn context_uses_existing_inventory_panel_budget_and_localizes_all_scope() {
        let (mut catalog, _, a, _, ids) = fixture();
        let mut scope = Scope::default();
        assert_eq!(scope.label(false), "All hosts");
        assert_eq!(scope.label(true), "Tất cả máy chủ");
        catalog.apply(Change::Select(Some(a)), &ids).unwrap();
        scope.sync(Some(&catalog), false, false);
        assert_eq!(scope.label(false), "Customer A");
        assert_eq!(scope.label(true), "Customer A");
        // GPUI flex clamps these max widths against the actual inventory
        // panel left after the sidebar and optional inspector.
        let (selector, chooser) = context_widths();
        for width in [720., 960., 1280.] {
            for collapsed in [false, true] {
                let layout = super::super::inventory::Layout::for_viewport(width, collapsed, true);
                let sidebar = if collapsed {
                    theme::SIDEBAR_COLLAPSED_WIDTH
                } else {
                    theme::SIDEBAR_WIDTH
                };
                let available = width
                    - sidebar
                    - 40.
                    - if layout.inspector {
                        layout.inspector_width + 16.
                    } else {
                        0.
                    };
                // Reserve 132 px for the Manage control/gap even for the
                // longer Vietnamese label and use the remaining flex space.
                assert!(selector.min(available - 132.) >= 200.);
                assert!(chooser.min(available) >= 400.);
            }
        }
    }

    #[test]
    fn keyboard_activation_is_unmodified_enter_or_space_never_navigation_or_command() {
        for key in ["enter", "space"] {
            assert!(activation_key(key, false));
            assert!(!activation_key(key, true));
        }
        for key in ["escape", "tab", "up", "down", "left", "right", "k"] {
            assert!(!activation_key(key, false));
        }
    }
}
