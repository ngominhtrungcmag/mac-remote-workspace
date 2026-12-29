mod input;
mod metadata;
mod metadata_ui;
mod store;

use std::time::Duration;

use gpui::{
    Context, Div, Entity, FocusHandle, FontWeight, Stateful, Task, Window, div, prelude::*, px, rgb,
};

pub(super) use self::input::Input;
use self::store::Change;
use super::{
    Desktop, MONO,
    components::{
        ShellIcon, button, callout_box, empty_state, heading, key_value_row, modal_overlay,
        page_header, sidebar_group, sidebar_item, sidebar_section_label, status_pill,
    },
    theme,
};
pub(super) use store::{Host, Profile};

impl Host {
    pub(super) fn context_with_username(
        &self,
        username: &str,
    ) -> Result<workspace_core::context::HostContext, &'static str> {
        let protocol = match self.profile.protocol {
            Protocol::Ssh => workspace_core::context::Protocol::Ssh,
            Protocol::Rdp => workspace_core::context::Protocol::Rdp,
        };
        let context = workspace_core::context::HostContext {
            host_id: self.id.clone(),
            display_name: self.profile.name.clone(),
            address: self.profile.address.clone(),
            port: self.profile.port,
            username: username.to_owned(),
            environment: self.profile.environment.label().to_owned(),
            protocol,
        };
        context.validate().map(|_| context)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn ssh_trust_directory() -> Result<std::path::PathBuf, &'static str> {
    let inventory = store::path().ok_or("The OS did not provide a local storage directory.")?;
    Ok(inventory.with_file_name("ssh-host-trust"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Environment {
    Development,
    Staging,
    Production,
}

impl Environment {
    pub(super) const ALL: [Self; 3] = [Self::Development, Self::Staging, Self::Production];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Development => "Development",
            Self::Staging => "Staging",
            Self::Production => "Production",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|environment| environment.label() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Protocol {
    Ssh,
    Rdp,
}

impl Protocol {
    const ALL: [Self; 2] = [Self::Ssh, Self::Rdp];

    fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Rdp => "RDP",
        }
    }

    fn default_port(self) -> u16 {
        match self {
            Self::Ssh => 22,
            Self::Rdp => 3389,
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|protocol| protocol.label() == value)
    }
}

#[derive(Clone, Copy, Default)]
struct Filter {
    environment: Option<Environment>,
    protocol: Option<Protocol>,
    favorites_only: bool,
}

impl Filter {
    fn shows(self, host: &Host, query: &str) -> bool {
        (!self.favorites_only || host.favorite) && self.matches(&host.profile, query)
    }

    fn matches(self, profile: &Profile, query: &str) -> bool {
        self.environment
            .is_none_or(|value| value == profile.environment)
            && self.protocol.is_none_or(|value| value == profile.protocol)
            && (query.is_empty()
                || [
                    profile.name.as_str(),
                    profile.address.as_str(),
                    profile.tags.as_str(),
                    profile.environment.label(),
                    profile.protocol.label(),
                ]
                .into_iter()
                .any(|value| value.to_lowercase().contains(query)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Load {
    Loading,
    Failed,
    Ready,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    List,
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorSection {
    Host,
    Authentication,
    Advanced,
}

struct Editor {
    target: Option<(String, i64)>,
    fields: [Entity<Input>; 4],
    protocol: Protocol,
    environment: Environment,
    section: EditorSection,
    from_library: bool,
}

impl Editor {
    fn new(host: Option<&Host>, from_library: bool, cx: &mut Context<Desktop>) -> Self {
        let default_protocol = if from_library {
            Protocol::Rdp
        } else {
            Protocol::Ssh
        };
        let (name, address, port, tags, protocol, environment) = host.map_or_else(
            || {
                (
                    "".into(),
                    "".into(),
                    default_protocol.default_port().to_string(),
                    "".into(),
                    default_protocol,
                    Environment::Development,
                )
            },
            |host| {
                let profile = &host.profile;
                (
                    profile.name.clone(),
                    profile.address.clone(),
                    profile.port.to_string(),
                    profile.tags.clone(),
                    profile.protocol,
                    profile.environment,
                )
            },
        );
        Self {
            target: host.map(|host| (host.id.clone(), host.revision)),
            fields: [
                ("Name", name, 120),
                ("Hostname or IP", address, 253),
                ("Port", port, 5),
                ("Comma-separated tags", tags, 240),
            ]
            .map(|(label, value, limit)| cx.new(|cx| Input::new(label, value, limit, cx))),
            protocol,
            environment,
            section: EditorSection::Host,
            from_library,
        }
    }

    fn change(&self, cx: &Context<Desktop>) -> Result<Change, &'static str> {
        let [name, address, port, tags] = self
            .fields
            .each_ref()
            .map(|field| field.read(cx).value.clone());
        let port = port.trim();
        if !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err("Enter a port from 1 to 65535.");
        }
        let mut profile = Profile {
            name,
            address,
            tags,
            port: port.parse().map_err(|_| "Enter a port from 1 to 65535.")?,
            protocol: self.protocol,
            environment: self.environment,
        };
        profile.validate()?;
        Ok(match self.target.as_ref() {
            Some((id, revision)) => Change::Update {
                id: id.clone(),
                revision: *revision,
                profile,
            },
            None => Change::Insert(profile),
        })
    }

    fn set_protocol(&mut self, protocol: Protocol, cx: &mut Context<Desktop>) {
        let previous = self.protocol.default_port().to_string();
        let port = &mut self.fields[2];
        if port.read(cx).value == previous {
            *port = cx.new(|cx| Input::new("Port", protocol.default_port().to_string(), 5, cx));
        }
        self.protocol = protocol;
    }
}

pub(super) struct Screen {
    hosts: Vec<Host>,
    selected: Option<String>,
    load: Load,
    filter: Filter,
    selected_tag: Option<String>,
    view_mode: ViewMode,
    query: String,
    search: Entity<Input>,
    search_focus: FocusHandle,
    pending_query: Task<()>,
    editor: Option<Editor>,
    deleting: Option<Host>,
    cancel_delete: FocusHandle,
    saving: bool,
    metadata: metadata_ui::State,
    error: Option<&'static str>,
    rdp_launch: Option<Task<()>>,
    rdp_notice: Option<(String, i64, &'static str)>,
    ssh_import: Option<Vec<workspace_core::ssh_config::SshConfigEntry>>,
    ssh_import_selected: Vec<bool>,
    ssh_import_error: Option<String>,
}

impl Screen {
    pub(super) fn new(cx: &mut Context<Desktop>, _smoke_replay: bool) -> Self {
        let search = cx.new(|cx| Input::new("Search hosts", String::new(), 240, cx));
        cx.observe(&search, |desktop, search, cx| {
            let query = search.read(cx).value.trim().to_lowercase();
            let executor = cx.background_executor().clone();
            desktop.home.pending_query = cx.spawn(async move |view, cx| {
                executor.timer(Duration::from_millis(120)).await;
                let _ = view.update(cx, |desktop, cx| {
                    desktop.home.query = query;
                    desktop.home.keep_visible_selection();
                    cx.notify();
                });
            });
        })
        .detach();

        Self {
            hosts: Vec::new(),
            selected: None,
            load: Load::Loading,
            filter: Filter::default(),
            selected_tag: None,
            view_mode: ViewMode::List,
            query: String::new(),
            search_focus: search.read(cx).focus.clone(),
            search,
            pending_query: Task::ready(()),
            editor: None,
            deleting: None,
            cancel_delete: cx.focus_handle().tab_stop(true),
            saving: false,
            metadata: metadata_ui::State::default(),
            error: None,
            rdp_launch: None,
            rdp_notice: None,
            ssh_import: None,
            ssh_import_selected: Vec::new(),
            ssh_import_error: None,
        }
    }

    pub(super) fn start_load(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if self.load == Load::Loading {
            Self::load_hosts(window, cx);
        }
    }

    fn import_ssh_config_preview(&mut self, cx: &mut Context<Desktop>) {
        let task = cx.background_executor().spawn(async {
            let path = dirs::home_dir()
                .ok_or_else(|| "Home directory unavailable".to_owned())?
                .join(".ssh/config");
            workspace_core::ssh_config::read_config(&path).map_err(|error| error.to_string())
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                match result {
                    Ok(entries) => {
                        desktop.home.ssh_import_selected = vec![false; entries.len()];
                        desktop.home.ssh_import = Some(entries);
                        desktop.home.ssh_import_error = None;
                    }
                    Err(error) => desktop.home.ssh_import_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_selected_ssh_config(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        let Some(entries) = self.ssh_import.take() else {
            return;
        };
        let mut profiles = Vec::new();
        for (index, entry) in entries.into_iter().enumerate() {
            if !self
                .ssh_import_selected
                .get(index)
                .copied()
                .unwrap_or(false)
            {
                continue;
            }
            let mut profile = Profile {
                name: entry.host.clone(),
                address: entry.hostname,
                port: entry.port,
                protocol: Protocol::Ssh,
                environment: Environment::Development,
                tags: entry
                    .proxy_jump
                    .map(|jump| format!("ProxyJump {jump}"))
                    .unwrap_or_default(),
            };
            if profile.validate().is_ok() {
                profiles.push(profile);
            }
        }
        self.ssh_import_selected.clear();
        self.ssh_import_error = None;
        if profiles.is_empty() || self.inventory_busy() {
            cx.notify();
            return;
        }
        self.saving = true;
        self.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let path =
                store::path().ok_or("The OS did not provide a local inventory directory.")?;
            let mut latest = None;
            for profile in profiles {
                latest = Some(store::write(&path, Change::Insert(profile))?);
            }
            latest.ok_or("No valid SSH config entries were selected.")
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |desktop, _window, cx| {
                let home = &mut desktop.home;
                home.saving = false;
                match result {
                    Ok((hosts, target)) => {
                        home.hosts = hosts;
                        home.selected = target;
                        home.keep_visible_selection();
                    }
                    Err(error) => home.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ssh_import_modal(&self, cx: &mut Context<Desktop>) -> Stateful<Div> {
        let Some(entries) = &self.ssh_import else {
            return div().id("ssh-import-empty");
        };
        let body = div().p_4().flex().flex_col().gap_2()
            .child(heading("Import ~/.ssh/config"))
            .child(note("Only Host, HostName, Port, User, and ProxyJump metadata is read. Private keys are never opened."))
            .children(entries.iter().enumerate().map(|(index, entry)| {
                let selected = self.ssh_import_selected.get(index).copied().unwrap_or(false);
                div().id(("ssh-import-entry", index)).flex().items_center().gap_2().p_2().rounded_md().border_1().border_color(rgb(if selected { theme::accent() } else { theme::border() })).child(button("ssh-import-toggle", if selected { "✓" } else { "○" }, selected).id(("ssh-import-toggle", index)).on_click(cx.listener(move |desktop, _, _, cx| { if let Some(value) = desktop.home.ssh_import_selected.get_mut(index) { *value = !*value; } cx.notify(); }))).child(div().flex_1().child(format!("{} → {}:{} · user={} · jump={}", entry.host, entry.hostname, entry.port, entry.user.as_deref().unwrap_or("—"), entry.proxy_jump.as_deref().unwrap_or("—"))))
            }))
            .child(div().flex().justify_end().gap_2().child(button("ssh-import-cancel", "Cancel", false).on_click(cx.listener(|desktop, _, _, cx| { desktop.home.ssh_import = None; desktop.home.ssh_import_selected.clear(); cx.notify(); }))).child(button("ssh-import-confirm", "Import selected", true).on_click(cx.listener(|desktop, _, window, cx| desktop.home.import_selected_ssh_config(window, cx)))));
        modal_overlay("ssh-config-import-modal", 720., body).on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|desktop, _, _, cx| {
                desktop.home.ssh_import = None;
                desktop.home.ssh_import_selected.clear();
                cx.notify();
            }),
        )
    }

    pub(super) fn focus_search(&self, window: &mut Window) {
        // The search control stays mounted while the inspector edits a host.
        window.focus(&self.search_focus);
    }

    pub(super) fn all_hosts_count(&self) -> usize {
        self.hosts.len()
    }

    pub(super) fn all_hosts(&self) -> impl Iterator<Item = &Host> {
        self.hosts.iter()
    }

    pub(super) fn rdp_hosts(&self) -> impl Iterator<Item = &Host> {
        self.hosts
            .iter()
            .filter(|host| host.profile.protocol == Protocol::Rdp)
    }

    pub(super) fn load_state(&self) -> Load {
        self.load
    }

    pub(super) fn load_error(&self) -> Option<&'static str> {
        self.error
    }

    pub(super) fn inventory_busy(&self) -> bool {
        self.saving || self.metadata.review.is_some() || self.load != Load::Ready
    }

    pub(super) fn reload(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if !self.saving && self.metadata.review.is_none() && self.load != Load::Loading {
            self.load = Load::Loading;
            self.error = None;
            Self::load_hosts(window, cx);
            cx.notify();
        }
    }

    fn load_hosts(window: &mut Window, cx: &mut Context<Desktop>) {
        let task = cx.background_executor().spawn(async {
            let path =
                store::path().ok_or("The OS did not provide a local inventory directory.")?;
            store::load(&path)
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |desktop, window, cx| {
                let home = &mut desktop.home;
                match result {
                    Ok(hosts) => {
                        home.hosts = hosts;
                        home.error = None;
                        home.load = Load::Ready;
                        home.keep_visible_selection();
                    }
                    Err(error) => {
                        home.error = Some(error);
                        home.load = Load::Failed;
                    }
                }
                cx.notify();
                window.refresh();
            });
        })
        .detach();
    }

    fn persist(&mut self, change: Change, window: &mut Window, cx: &mut Context<Desktop>) {
        if self.inventory_busy() {
            return;
        }
        self.saving = true;
        self.error = None;
        let favorite_change = matches!(change, Change::SetFavorite { .. });
        let return_to_library = !favorite_change
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.from_library);
        cx.notify();
        let task = cx.background_executor().spawn(async {
            let path =
                store::path().ok_or("The OS did not provide a local inventory directory.")?;
            store::write(&path, change)
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |desktop, window, cx| {
                let home = &mut desktop.home;
                home.saving = false;
                match result {
                    Ok((hosts, target)) => {
                        home.hosts = hosts;
                        if !favorite_change {
                            if return_to_library && let Some(id) = target.as_deref() {
                                desktop.library.select(id);
                            }
                            home.selected = target;
                            home.editor = None;
                            home.deleting = None;
                        }
                        home.keep_visible_selection();
                        if desktop.tab == super::Tab::Home && !favorite_change {
                            if return_to_library {
                                desktop.select(super::Tab::Library, window, cx);
                            } else {
                                home.focus_search(window);
                            }
                        }
                    }
                    Err(error) => home.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn visible_hosts(&self) -> impl Iterator<Item = &Host> {
        self.hosts.iter().filter(|host| {
            self.filter.shows(host, &self.query)
                && self.selected_tag.as_deref().is_none_or(|tag| {
                    host.profile
                        .tags
                        .split(',')
                        .any(|value| value.trim().eq_ignore_ascii_case(tag))
                })
        })
    }

    pub(super) fn selected_host(&self) -> Option<&Host> {
        self.visible_hosts()
            .find(|host| Some(&host.id) == self.selected.as_ref())
    }

    pub(super) fn selected_workspace(
        &self,
        username: &str,
    ) -> Result<workspace_core::context::WorkspaceSelection, &'static str> {
        let host = self
            .selected_host()
            .ok_or("Select a host before opening a workspace.")?;
        workspace_core::context::WorkspaceSelection::new(host.context_with_username(username)?)
    }

    fn keep_visible_selection(&mut self) {
        if self.selected_host().is_none() {
            self.selected = None;
        }
    }

    fn open_editor(&mut self, edit: bool, window: &mut Window, cx: &mut Context<Desktop>) {
        if self.inventory_busy() {
            return;
        }
        let selected = if edit {
            let Some(selected) = self.selected_host() else {
                return;
            };
            Some(selected)
        } else {
            None
        };
        let editor = Editor::new(selected, false, cx);
        self.show_editor(editor, window, cx);
    }

    pub(super) fn open_pc_editor(
        &mut self,
        id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if self.inventory_busy() || self.editor.is_some() || self.deleting.is_some() {
            return;
        }
        let selected = match id {
            Some(id) => {
                let Some(host) = self.rdp_hosts().find(|host| host.id == id) else {
                    return;
                };
                Some(host)
            }
            None => None,
        };
        let editor = Editor::new(selected, true, cx);
        self.show_editor(editor, window, cx);
    }

    fn show_editor(&mut self, editor: Editor, window: &mut Window, cx: &mut Context<Desktop>) {
        window.focus(&editor.fields[0].read(cx).focus);
        self.editor = Some(editor);
        self.error = None;
    }

    pub(super) fn set_pc_favorite(
        &mut self,
        id: &str,
        favorite: bool,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if self.rdp_hosts().any(|host| host.id == id) {
            self.set_favorite(id, favorite, window, cx);
        }
    }

    pub(super) fn toggle_favorite(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        let Some(host) = self.hosts.iter().find(|host| host.id == id) else {
            return;
        };
        self.set_favorite(id, !host.favorite, window, cx);
    }

    pub(super) fn edit_host(&mut self, id: &str, window: &mut Window, cx: &mut Context<Desktop>) {
        if self.hosts.iter().any(|host| host.id == id) {
            self.selected = Some(id.to_owned());
            self.open_editor(true, window, cx);
        }
    }

    fn set_favorite(
        &mut self,
        id: &str,
        favorite: bool,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if let Some(host) = self
            .hosts
            .iter()
            .find(|host| host.id == id && host.favorite != favorite)
        {
            let change = Change::SetFavorite {
                id: host.id.clone(),
                revision: host.revision,
                favorite,
            };
            self.persist(change, window, cx);
        }
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Desktop>) -> Stateful<Div> {
        let total = self.hosts.len();
        let starred = self.hosts.iter().filter(|host| host.favorite).count();
        let env_count = |env: Environment| {
            self.hosts
                .iter()
                .filter(|host| host.profile.environment == env)
                .count()
        };

        let all_active = self.filter.environment.is_none()
            && !self.filter.favorites_only
            && self.selected_tag.is_none();

        div()
            .id("home-groups")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .mt_2()
            .pt_1()
            .border_t_1()
            .border_color(rgb(theme::border()))
            .child(sidebar_section_label("Filters"))
            .child(
                sidebar_item(
                    "home-starred",
                    sidebar_group(
                        div().child(ShellIcon::Star.sized(14., theme::prod())),
                        "Starred",
                        starred.to_string(),
                        self.filter.favorites_only,
                    ),
                    self.filter.favorites_only,
                )
                .on_click(cx.listener(|desktop, _, _, cx| {
                    desktop.home.filter.favorites_only = !desktop.home.filter.favorites_only;
                    desktop.home.keep_visible_selection();
                    cx.notify();
                })),
            )
            .child(sidebar_section_label("Environments"))
            .child(
                sidebar_item(
                    "all-environments",
                    sidebar_group(
                        div().child(ShellIcon::Folder.sized(14., theme::text())),
                        "All environments",
                        total.to_string(),
                        all_active,
                    ),
                    all_active,
                )
                .on_click(cx.listener(|desktop, _, _, cx| {
                    desktop.home.filter.environment = None;
                    desktop.home.filter.favorites_only = false;
                    desktop.home.selected_tag = None;
                    desktop.home.keep_visible_selection();
                    cx.notify();
                })),
            )
            .children(Environment::ALL.into_iter().map(|environment| {
                let (id, dot_color) = match environment {
                    Environment::Production => ("filter-production", theme::prod()),
                    Environment::Staging => ("filter-staging", theme::accent()),
                    Environment::Development => ("filter-development", theme::muted()),
                };
                let active = self.filter.environment == Some(environment);
                sidebar_item(
                    id,
                    sidebar_group(
                        div().size(px(8.)).rounded(px(999.)).bg(rgb(dot_color)),
                        environment.label(),
                        env_count(environment).to_string(),
                        active,
                    ),
                    active,
                )
                .on_click(cx.listener(move |desktop, _, _, cx| {
                    desktop.home.filter.environment =
                        if desktop.home.filter.environment == Some(environment) {
                            None
                        } else {
                            Some(environment)
                        };
                    desktop.home.keep_visible_selection();
                    cx.notify();
                }))
            }))
            .child(sidebar_section_label("Tags"))
            .children({
                let mut tags = std::collections::BTreeSet::new();
                for host in &self.hosts {
                    for tag in host
                        .profile
                        .tags
                        .split(',')
                        .map(str::trim)
                        .filter(|tag| !tag.is_empty())
                    {
                        tags.insert(tag.to_owned());
                    }
                }
                tags.into_iter()
                    .enumerate()
                    .map(|(index, tag)| {
                        let active = self
                            .selected_tag
                            .as_deref()
                            .is_some_and(|selected| selected.eq_ignore_ascii_case(&tag));
                        sidebar_item(
                            "filter-tag",
                            sidebar_group(div().child("#"), tag.clone(), String::new(), active),
                            active,
                        )
                        .id(("filter-tag", index))
                        .on_click(cx.listener(move |desktop, _, _, cx| {
                            desktop.home.selected_tag = if desktop
                                .home
                                .selected_tag
                                .as_deref()
                                .is_some_and(|selected| selected.eq_ignore_ascii_case(&tag))
                            {
                                None
                            } else {
                                Some(tag.clone())
                            };
                            desktop.home.keep_visible_selection();
                            cx.notify();
                        }))
                    })
                    .collect::<Vec<_>>()
            })
    }

    pub(super) fn view(&self, compact: bool, cx: &mut Context<Desktop>) -> Div {
        let count = self.visible_hosts().count();
        let editing = self.editor.is_some() || self.deleting.is_some();
        let show_inspector = editing || self.selected_host().is_some();

        // Editing is a focused workflow. Keeping the inventory mounted beside
        // the form made the form narrow and left a large, mostly empty second
        // column on wide windows. Give the editor its own centered surface so
        // the user can complete the task without competing inventory controls.
        if editing {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .bg(rgb(theme::bg()))
                .text_color(rgb(theme::text()))
                .child(
                    div()
                        .id("home-editor-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .p_5()
                        .child(
                            div().flex().justify_center().w_full().child(
                                self.inspector(cx)
                                    .flex_none()
                                    .flex_basis(px(720.))
                                    .w(px(720.))
                                    .max_w_full(),
                            ),
                        ),
                );
        }

        let status = match self.load {
            Load::Loading => Some("Loading host inventory…"),
            Load::Failed if !self.hosts.is_empty() => Some("Showing the last successful load."),
            Load::Ready if !self.hosts.is_empty() && count == 0 => {
                Some("No hosts match the search and filters.")
            }
            _ => None,
        };

        let mut actions = div().flex().flex_wrap().items_center().gap_2();
        actions = actions
            .child(div().w(px(220.)).child(self.search.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::bg()))
                    .p(px(2.))
                    .gap(px(2.))
                    .child(
                        button("home-view-list", "", self.view_mode == ViewMode::List)
                            .min_h(px(26.))
                            .h(px(26.))
                            .px_2()
                            .py_0()
                            .border_0()
                            .child(ShellIcon::List.sized(
                                14.,
                                if self.view_mode == ViewMode::List {
                                    theme::button_selected_fg()
                                } else {
                                    theme::muted()
                                },
                            ))
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                desktop.home.view_mode = ViewMode::List;
                                cx.notify();
                            })),
                    )
                    .child(
                        button("home-view-grid", "", self.view_mode == ViewMode::Grid)
                            .min_h(px(26.))
                            .h(px(26.))
                            .px_2()
                            .py_0()
                            .border_0()
                            .child(ShellIcon::Grid.sized(
                                14.,
                                if self.view_mode == ViewMode::Grid {
                                    theme::button_selected_fg()
                                } else {
                                    theme::muted()
                                },
                            ))
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                desktop.home.view_mode = ViewMode::Grid;
                                cx.notify();
                            })),
                    ),
            );
        if self.load != Load::Loading && !self.saving && self.metadata.review.is_none() && !editing
        {
            actions = actions.child(action(
                "reload-hosts",
                "Reload",
                false,
                cx,
                |home, window, cx| home.reload(window, cx),
            ));
        }
        if !self.inventory_busy() && !editing {
            actions = actions.child(
                action("add-host", "+ Add host", true, cx, |home, window, cx| {
                    home.open_editor(false, window, cx);
                })
                .gap_1(),
            );
            actions = actions.child(
                button("import-ssh-config", "Import ~/.ssh/config…", false).on_click(
                    cx.listener(|desktop, _, _, cx| desktop.home.import_ssh_config_preview(cx)),
                ),
            );
        }

        let subtitle = format!("{count} {}", if count == 1 { "host" } else { "hosts" });
        let header = page_header("All hosts", subtitle, actions);

        let inventory = div()
            .flex()
            .flex_col()
            .gap_3()
            .flex_grow()
            .flex_basis(px(520.))
            .min_w_0()
            .child(header)
            .when(!editing, |inventory| {
                inventory.child(self.metadata_controls(cx))
            })
            .children(status.map(|message| {
                note(message)
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::surface()))
            }))
            .when(
                self.load == Load::Ready && self.hosts.is_empty() && !editing,
                |inventory| {
                    let add_cta = (!self.inventory_busy()).then(|| {
                        action(
                            "empty-add-host",
                            "+ Add host",
                            true,
                            cx,
                            |home, window, cx| {
                                home.open_editor(false, window, cx);
                            },
                        )
                    });
                    inventory.child(
                        empty_state(
                            ShellIcon::Server,
                            "No hosts yet",
                            "Add an SSH or RDP host to get started",
                            add_cta,
                        )
                        .flex_none(),
                    )
                },
            )
            .when(!editing, |inventory| {
                inventory.children(self.error.map(|error| {
                    note(error)
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::prod()))
                        .text_color(rgb(theme::prod()))
                }))
            })
            .when(compact && !self.hosts.is_empty(), |inventory| {
                inventory.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(note("Environment"))
                        .children(std::iter::once(None).chain(Environment::ALL.map(Some)).map(
                            |environment| {
                                let label =
                                    environment.map_or("All environments", Environment::label);
                                action(
                                    label,
                                    label,
                                    self.filter.environment == environment,
                                    cx,
                                    move |home, _, _| {
                                        home.filter.environment = environment;
                                        home.keep_visible_selection();
                                    },
                                )
                            },
                        ))
                        .child(action(
                            "home-compact-favorites",
                            "Favorites",
                            self.filter.favorites_only,
                            cx,
                            |home, _, _| {
                                home.filter.favorites_only = !home.filter.favorites_only;
                                home.keep_visible_selection();
                            },
                        )),
                )
            })
            .when(!self.hosts.is_empty(), |inventory| {
                inventory.child(
                    div()
                        .id("home-protocol-filter")
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(note("Protocol"))
                        .children(std::iter::once(None).chain(Protocol::ALL.map(Some)).map(
                            |protocol| {
                                let label = protocol.map_or("All protocols", Protocol::label);
                                action(
                                    label,
                                    label,
                                    self.filter.protocol == protocol,
                                    cx,
                                    move |home, _, _| {
                                        home.filter.protocol = protocol;
                                        home.keep_visible_selection();
                                    },
                                )
                            },
                        )),
                )
            })
            .when(count > 0 && self.view_mode == ViewMode::List, |inventory| {
                inventory.child(
                    div()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .overflow_hidden()
                        .child(
                            columns()
                                .bg(rgb(theme::surface_elevated()))
                                .border_b_1()
                                .border_color(rgb(theme::border()))
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(div().w(px(22.)).child("★"))
                                .child(div().flex_1().min_w(px(110.)).child("Name"))
                                .child(div().flex_1().min_w(px(120.)).child("Address"))
                                .child(div().w(px(106.)).child("Environment"))
                                .child(div().w(px(136.)).child("Trust"))
                                .child(div().w(px(72.)).child("Last seen"))
                                .child(div().w(px(96.)).child("Details"))
                                .child(div().w(px(164.)).text_right().child("Actions")),
                        )
                        .children(self.visible_hosts().take(100).map(|host| {
                            host_row(host, self.selected.as_ref() == Some(&host.id), editing, cx)
                        })),
                )
            })
            .when(count > 0 && self.view_mode == ViewMode::Grid, |inventory| {
                inventory.child(div().flex().flex_wrap().gap_3().children(
                    self.visible_hosts().take(100).map(|host| {
                        host_card(host, self.selected.as_ref() == Some(&host.id), editing, cx)
                    }),
                ))
            })
            .when(count > 100, |inventory| {
                inventory.child(note(format!(
                    "Showing the first 100 of {count} hosts. Refine the search for more results."
                )))
            });

        let mut root = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .text_sm()
            .child(
                div()
                    .id("home-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .p_5()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap_4()
                            .when(editing, |body| body.child(self.inspector(cx)))
                            .child(inventory)
                            .when(!editing && show_inspector, |body| {
                                body.child(self.inspector(cx))
                            }),
                    ),
            );
        if self.ssh_import.is_some() {
            root = root.child(self.ssh_import_modal(cx));
        }
        root
    }

    pub(super) fn rdp_pending(&self) -> bool {
        self.rdp_launch.is_some()
    }

    pub(super) fn cancel_rdp_launch(&mut self) {
        self.rdp_launch = None;
    }

    pub(super) fn rdp_status(&self, host: &Host) -> Option<&'static str> {
        self.rdp_notice
            .as_ref()
            .and_then(|(id, revision, message)| {
                (*id == host.id && *revision == host.revision).then_some(*message)
            })
    }

    pub(super) fn copy_pc_endpoint(&mut self, id: &str, cx: &mut Context<Desktop>) {
        let Some(host) = self.rdp_hosts().find(|host| host.id == id) else {
            return;
        };
        let message = match super::rdp_launch::endpoint(&host.profile.address, host.profile.port) {
            Ok(endpoint) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(endpoint));
                "RDP endpoint copied."
            }
            Err(error) => error.message(),
        };
        self.rdp_notice = Some((host.id.clone(), host.revision, message));
        cx.notify();
    }

    pub(super) fn launch_rdp(&mut self, id: &str, cx: &mut Context<Desktop>) {
        if self.rdp_pending() || self.load != Load::Ready {
            return;
        }
        let Some(host) = self.rdp_hosts().find(|host| host.id == id).cloned() else {
            return;
        };
        self.rdp_notice = None;
        self.rdp_launch = Some(cx.spawn(async move |view, cx| {
            let result = super::rdp_launch::launch(&host.profile.address, host.profile.port).await;
            let _ = view.update(cx, |desktop, cx| {
                desktop.home.rdp_launch = None;
                desktop.home.rdp_notice = Some((
                    host.id,
                    host.revision,
                    result.map_or_else(
                        super::rdp_launch::LaunchError::message,
                        |()| "Handoff sent. Continue in Windows App.",
                    ),
                ));
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn inspector(&self, cx: &mut Context<Desktop>) -> Div {
        let panel = panel().flex_grow().flex_basis(px(240.)).min_w_0();
        if let Some(editor) = &self.editor {
            return self.editor_view(panel, editor, cx);
        }
        if let Some(host) = &self.deleting {
            return panel
                .child(heading("Delete host?"))
                .child(format!(
                    "Delete {} ({}:{}) from this inventory?",
                    host.profile.name, host.profile.address, host.profile.port
                ))
                .children(
                    self.error
                        .map(|error| note(error).text_color(rgb(theme::prod()))),
                )
                .child(self.commit_buttons("Delete host", cx, |home, window, cx| {
                    if let Some(target) = home.deleting.as_ref() {
                        home.persist(
                            Change::Delete {
                                id: target.id.clone(),
                                revision: target.revision,
                            },
                            window,
                            cx,
                        );
                    }
                }));
        }
        let Some(host) = self.selected_host() else {
            return panel
                .child(heading("Host details"))
                .child(note("Select a host"));
        };
        let profile = &host.profile;
        panel
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading("Host details"))
                    .child(
                        button("home-inspector-close", "", false)
                            .min_h(px(24.))
                            .h(px(24.))
                            .w(px(24.))
                            .px_0()
                            .py_0()
                            .child(ShellIcon::Close.sized(13., theme::muted()))
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                desktop.home.selected = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(profile.name.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(format!("{} · Disconnected", profile.protocol.label()))
                    .child(
                        div()
                            .text_color(rgb(if profile.environment == Environment::Production {
                                theme::prod()
                            } else {
                                theme::text()
                            }))
                            .child(profile.environment.label()),
                    ),
            )
            .child(format!("Address: {}", profile.address))
            .child(format!("Port: {}", profile.port))
            .when(profile.protocol == Protocol::Ssh, |panel| {
                panel.child(
                    note("SSH host-key verification is enforced before authentication.")
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::bg())),
                )
            })
            .when(profile.environment == Environment::Production, |panel| {
                panel.child(
                    note("Production environment")
                        .text_color(rgb(theme::prod()))
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::prod())),
                )
            })
            .when(!profile.tags.is_empty(), |panel| {
                panel.child(format!("Tags: {}", profile.tags))
            })
            .when(profile.protocol == Protocol::Ssh, |panel| {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                {
                    let host = host.clone();
                    panel.child(button("open-ssh", "Open SSH terminal", true).on_click(
                        cx.listener(move |desktop, _, window, cx| {
                            desktop.open_ssh(&host, window, cx);
                        }),
                    ))
                }
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                panel.child(note("SSH terminal is unavailable on this platform."))
            })
            .when(
                profile.protocol == Protocol::Rdp && self.load == Load::Ready,
                |panel| {
                    panel
                        .child(if self.rdp_pending() {
                            note("Opening RDP client…")
                        } else {
                            div().child(action(
                                "launch-rdp",
                                if cfg!(target_os = "macos") {
                                    "Open in Windows App"
                                } else {
                                    "Open RDP client"
                                },
                                true,
                                cx,
                                |home, _, cx| {
                                    if let Some(id) = home.selected.clone() {
                                        home.launch_rdp(&id, cx);
                                    }
                                },
                            ))
                        })
                        .child(action(
                            "copy-rdp-endpoint",
                            "Copy endpoint",
                            false,
                            cx,
                            |home, _, cx| {
                                if let Some(id) = home.selected.clone() {
                                    home.copy_pc_endpoint(&id, cx);
                                }
                            },
                        ))
                        .children(self.rdp_status(host).map(note))
                },
            )
            .child({
                let host = host.clone();
                button("open-files-sftp", "Open in Files (SFTP)", false).on_click(cx.listener(
                    move |desktop, _, window, cx| {
                        desktop.open_files_for_host(&host, window, cx);
                    },
                ))
            })
            .child({
                let host = host.clone();
                button("add-host-tunnel", "Add Tunnel", false).on_click(cx.listener(
                    move |desktop, _, window, cx| {
                        desktop.open_tunnel_for_host(&host, window, cx);
                    },
                ))
            })
            .when(!self.inventory_busy(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(action(
                            "favorite-host",
                            if host.favorite {
                                "Remove star"
                            } else {
                                "Star host"
                            },
                            host.favorite,
                            cx,
                            {
                                let id = host.id.clone();
                                let favorite = !host.favorite;
                                move |home, window, cx| home.set_favorite(&id, favorite, window, cx)
                            },
                        ))
                        .child(action(
                            "edit-host",
                            "Edit host",
                            false,
                            cx,
                            |home, window, cx| {
                                home.open_editor(true, window, cx);
                            },
                        ))
                        .child(action(
                            "confirm-delete-host",
                            "Delete host",
                            false,
                            cx,
                            |home, window, _| {
                                home.deleting = home.selected_host().cloned();
                                home.error = None;
                                window.focus(&home.cancel_delete);
                            },
                        )),
                )
            })
    }

    fn editor_view(&self, panel: Div, editor: &Editor, cx: &mut Context<Desktop>) -> Div {
        if self.saving {
            return panel.child(heading("Saving host…"));
        }
        let title = if editor.target.is_some() {
            if editor.from_library {
                "Edit PC"
            } else {
                "Edit SSH host"
            }
        } else if editor.from_library {
            "Add PC"
        } else {
            "Add SSH host"
        };

        let section_button = |section: EditorSection,
                              icon: ShellIcon,
                              label: &'static str,
                              cx: &mut Context<Desktop>| {
            let active = editor.section == section;
            div()
                .id(label)
                .tab_index(0)
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_2()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(6.))
                .bg(rgb(if active {
                    theme::selected()
                } else {
                    theme::surface()
                }))
                .border_1()
                .border_color(rgb(if active {
                    theme::accent()
                } else {
                    theme::surface()
                }))
                .text_size(px(12.))
                .text_color(rgb(if active {
                    theme::text()
                } else {
                    theme::muted()
                }))
                .on_click(cx.listener(move |desktop, _, _, cx| {
                    if let Some(editor) = &mut desktop.home.editor {
                        editor.section = section;
                        cx.notify();
                    }
                }))
                .child(icon.sized(
                    14.,
                    if active {
                        theme::accent()
                    } else {
                        theme::muted()
                    },
                ))
                .child(label)
        };

        let [name_input, addr_input, port_input, tags_input] = &editor.fields;

        let section_body = match editor.section {
            EditorSection::Host => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("Name")
                        .child(name_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("Address")
                        .child(addr_input.clone())
                        .child(note("Hostname or IP only · no URL, username, or port").text_size(px(11.))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("Port")
                        .child(div().w(px(110.)).child(port_input.clone())),
                )
                .when(!editor.from_library, |form| {
                    form.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .items_center()
                            .child(note("Protocol"))
                            .children(Protocol::ALL.map(|protocol| {
                                action(
                                    protocol.label(),
                                    protocol.label(),
                                    editor.protocol == protocol,
                                    cx,
                                    move |home, _, cx| {
                                        if let Some(editor) = &mut home.editor {
                                            editor.set_protocol(protocol, cx);
                                        }
                                    },
                                )
                            })),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(note("Environment"))
            .children(Environment::ALL.into_iter().map(|environment| {
                            let dot = match environment {
                                Environment::Production => theme::prod(),
                                Environment::Staging => theme::accent(),
                                Environment::Development => theme::muted(),
                            };
                            let active = editor.environment == environment;
                            action(
                                environment.label(),
                                environment.label(),
                                false,
                                cx,
                                move |home, _, _| {
                                    if let Some(editor) = &mut home.editor {
                                        editor.environment = environment;
                                    }
                                },
                            )
                            .when(active, |btn| {
                                btn.bg(rgb(theme::selected()))
                                    .border_color(rgb(theme::accent()))
                                    .text_color(rgb(theme::text()))
                            })
                            .gap(px(6.))
                            .child(div().size(px(7.)).rounded(px(999.)).bg(rgb(dot)))
                        })),
                ),
            EditorSection::Authentication => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(callout_box(
                    ShellIcon::Lock,
                    theme::accent(),
                    theme::info_bg(),
                    theme::border(),
                    "Authentication happens when you connect",
                    "Save this host first, then open its SSH terminal to enter a username and choose SSH agent or a one-shot password.",
                ))
                .child(
                    div()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::bg()))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(key_value_row("Username", "Entered before connecting", false))
                        .child(key_value_row("Auth method", "SSH agent or one-shot password", false))
                        .child(key_value_row("Saved secrets", "Never stored in the host profile", false)),
                ),
            EditorSection::Advanced => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("Tags")
                        .child(tags_input.clone()),
                )
                .child(callout_box(
                    ShellIcon::ShieldAlert,
                    theme::status_success(),
                    theme::success_bg(),
                    theme::border(),
                    "Strict host-key verification",
                    "Unknown or changed SSH host keys are always verified before authentication.",
                )),
        };

        let commit_label = if editor.target.is_some() {
            "Save host"
        } else {
            "Add host"
        };

        let subtitle = if editor.from_library {
            "Save the Windows endpoint once, then launch it in the external client."
        } else {
            "Save the endpoint once. Username and authentication are requested when you connect."
        };

        panel
            .child(heading(title))
            .child(note(subtitle))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        div()
                            .w(px(148.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pr_2()
                            .border_r_1()
                            .border_color(rgb(theme::border()))
                            .child(section_button(
                                EditorSection::Host,
                                ShellIcon::Server,
                                "Host",
                                cx,
                            ))
                            .child(section_button(
                                EditorSection::Authentication,
                                ShellIcon::Key,
                                "Authentication",
                                cx,
                            ))
                            .child(section_button(
                                EditorSection::Advanced,
                                ShellIcon::Settings,
                                "Advanced",
                                cx,
                            )),
                    )
                    .child(div().flex_1().min_w(px(220.)).child(section_body)),
            )
            .children(self.error.map(|error| {
                note(error)
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::prod()))
                    .bg(rgb(theme::warning_bg()))
                    .text_color(rgb(theme::prod()))
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .child(self.commit_buttons(commit_label, cx, |home, window, cx| {
                        if let Some(editor) = &home.editor {
                            match editor.change(cx) {
                                Ok(change) => home.persist(change, window, cx),
                                Err(error) => home.error = Some(error),
                            }
                        }
                    })),
            )
    }

    fn commit_buttons(
        &self,
        label: &'static str,
        cx: &mut Context<Desktop>,
        commit: impl Fn(&mut Screen, &mut Window, &mut Context<Desktop>) + 'static,
    ) -> Div {
        if self.saving {
            return note("Saving…");
        }
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                button("cancel-host-change", "Cancel", false)
                    .on_click(cx.listener(|desktop, _, window, cx| {
                        let home = &mut desktop.home;
                        let return_to_library = home
                            .editor
                            .as_ref()
                            .is_some_and(|editor| editor.from_library);
                        home.editor = None;
                        home.deleting = None;
                        home.error = None;
                        if return_to_library {
                            desktop.select(super::Tab::Library, window, cx);
                        } else {
                            home.focus_search(window);
                            cx.notify();
                        }
                    }))
                    .when(self.deleting.is_some(), |cancel| {
                        cancel.track_focus(&self.cancel_delete)
                    }),
            )
            .child(action(
                "save-host-change",
                label,
                label == "Save host" || label == "Add host",
                cx,
                commit,
            ))
    }
}

fn action(
    id: &'static str,
    label: &'static str,
    selected: bool,
    cx: &mut Context<Desktop>,
    handler: impl Fn(&mut Screen, &mut Window, &mut Context<Desktop>) + 'static,
) -> Stateful<Div> {
    button(id, label, selected).on_click(cx.listener(move |desktop, _, window, cx| {
        handler(&mut desktop.home, window, cx);
        cx.notify();
    }))
}

fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .max_w_full()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::border()))
        .bg(rgb(theme::surface()))
}

fn note(text: impl Into<gpui::SharedString>) -> Div {
    div().text_color(rgb(theme::muted())).child(text.into())
}

fn columns() -> Div {
    div().flex().items_center().gap_2().min_h(px(32.)).px_2()
}

fn host_action_key(id: &str) -> u64 {
    id.bytes().fold(1469598103934665603u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(1099511628211)
    })
}

fn host_quick_actions(host: &Host, cx: &mut Context<Desktop>) -> Div {
    let id = host.id.clone();
    let key = host_action_key(&id);
    let host_for_ssh = host.clone();
    let host_for_files = host.clone();
    let host_for_tunnel = host.clone();
    let mut buttons = Vec::new();
    match host.profile.protocol {
        Protocol::Ssh => {
            buttons.push(
                button("host-ssh", "SSH", false)
                    .id(("host-ssh", key))
                    .on_click(cx.listener(move |desktop, _, window, cx| {
                        cx.stop_propagation();
                        #[cfg(any(target_os = "macos", target_os = "linux"))]
                        desktop.open_ssh(&host_for_ssh, window, cx);
                        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                        {
                            let _ = (&host_for_ssh, window);
                            desktop.select(Tab::Terminal, window, cx);
                        }
                    }))
                    .into_any_element(),
            );
            buttons.push(
                button("host-sftp", "SFTP", false)
                    .id(("host-sftp", key))
                    .on_click(cx.listener(move |desktop, _, window, cx| {
                        cx.stop_propagation();
                        desktop.open_files_for_host(&host_for_files, window, cx)
                    }))
                    .into_any_element(),
            );
            buttons.push(
                button("host-tunnel", "Tunnel", false)
                    .id(("host-tunnel", key))
                    .on_click(cx.listener(move |desktop, _, window, cx| {
                        cx.stop_propagation();
                        desktop.open_tunnel_for_host(&host_for_tunnel, window, cx)
                    }))
                    .into_any_element(),
            );
        }
        Protocol::Rdp => {
            let rdp_id = id.clone();
            buttons.push(
                button("host-rdp", "RDP", false)
                    .id(("host-rdp", key))
                    .on_click(cx.listener(move |desktop, _, _, cx| {
                        cx.stop_propagation();
                        desktop.launch_pc(&rdp_id, cx);
                    }))
                    .into_any_element(),
            );
        }
    }
    buttons.push(
        button("host-edit", "Edit", false)
            .id(("host-edit", key))
            .on_click(cx.listener({
                let id = id.clone();
                move |desktop, _, window, cx| {
                    cx.stop_propagation();
                    desktop.home.edit_host(&id, window, cx);
                }
            }))
            .into_any_element(),
    );
    buttons.push(
        button(
            "host-star",
            if host.favorite { "Unstar" } else { "Star" },
            false,
        )
        .id(("host-star", key))
        .on_click(cx.listener(move |desktop, _, window, cx| {
            cx.stop_propagation();
            desktop.home.toggle_favorite(&id, window, cx);
        }))
        .into_any_element(),
    );
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(buttons)
}

fn host_row_actions(host: &Host, cx: &mut Context<Desktop>) -> Div {
    let id = host.id.clone();
    let key = host_action_key(&id);
    let primary = match host.profile.protocol {
        Protocol::Ssh => {
            let host_for_ssh = host.clone();
            button("row-ssh", "SSH", false)
                .id(("row-ssh", key))
                .min_h(px(26.))
                .h(px(26.))
                .px_2()
                .py_0()
                .on_click(cx.listener(move |desktop, _, window, cx| {
                    cx.stop_propagation();
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    desktop.open_ssh(&host_for_ssh, window, cx);
                    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                    {
                        let _ = (&host_for_ssh, window);
                        desktop.select(Tab::Terminal, window, cx);
                    }
                }))
        }
        Protocol::Rdp => {
            let rdp_id = id.clone();
            button("row-rdp", "RDP", false)
                .id(("row-rdp", key))
                .min_h(px(26.))
                .h(px(26.))
                .px_2()
                .py_0()
                .on_click(cx.listener(move |desktop, _, _, cx| {
                    cx.stop_propagation();
                    desktop.launch_pc(&rdp_id, cx);
                }))
        }
    };
    let edit_id = id.clone();
    let more_id = id.clone();
    div()
        .w(px(164.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .gap_1()
        .child(primary)
        .child(
            button("row-edit", "Edit", false)
                .id(("row-edit", key))
                .min_h(px(26.))
                .h(px(26.))
                .px_2()
                .py_0()
                .on_click(cx.listener(move |desktop, _, window, cx| {
                    cx.stop_propagation();
                    desktop.home.edit_host(&edit_id, window, cx);
                })),
        )
        .child(
            button("row-more", "", false)
                .id(("row-more", key))
                .min_h(px(26.))
                .h(px(26.))
                .w(px(26.))
                .px_0()
                .py_0()
                .child(ShellIcon::More.sized(14., theme::muted()))
                .on_click(cx.listener(move |desktop, _, _, cx| {
                    cx.stop_propagation();
                    if desktop.home.visible_hosts().any(|host| host.id == more_id) {
                        desktop.home.selected = Some(more_id.clone());
                        cx.notify();
                    }
                })),
        )
}

fn host_row(
    host: &Host,
    selected: bool,
    editing: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let id = host.id.clone();
    let profile = &host.profile;
    let trust_pill = match profile.protocol {
        Protocol::Ssh => status_pill(
            Some(ShellIcon::AlertTriangle),
            "Verify on connect",
            theme::prod(),
            theme::warning_bg(),
            theme::border(),
        ),
        Protocol::Rdp => status_pill(
            Some(ShellIcon::Pc),
            "External RDP",
            theme::muted(),
            theme::muted_pill_bg(),
            theme::border(),
        ),
    };
    let details = format!(
        "{} :{}",
        profile.protocol.label().to_lowercase(),
        profile.port
    );
    let hover_bg = if selected {
        theme::selected()
    } else {
        theme::bg()
    };
    let focus_border = theme::text();

    columns()
        .id(gpui::SharedString::from(id.clone()))
        .min_w_0()
        .border_t_1()
        .border_color(rgb(if selected {
            theme::accent()
        } else {
            theme::border()
        }))
        .bg(rgb(if selected {
            theme::selected()
        } else {
            theme::surface()
        }))
        .child(
            div()
                .w(px(22.))
                .text_color(rgb(if host.favorite {
                    theme::prod()
                } else {
                    theme::muted()
                }))
                .child(if host.favorite { "★" } else { "☆" }),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(110.))
                .overflow_hidden()
                .font_weight(FontWeight::MEDIUM)
                .child(profile.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(120.))
                .overflow_hidden()
                .font_family(MONO)
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(format!("{}:{}", profile.address, profile.port)),
        )
        .child(
            div()
                .w(px(106.))
                .child(environment_badge(profile.environment)),
        )
        .child(div().w(px(136.)).child(trust_pill))
        .child(
            div()
                .w(px(72.))
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child("—"),
        )
        .child(
            div()
                .w(px(96.))
                .font_family(MONO)
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(details),
        )
        .child(host_row_actions(host, cx))
        .when(!editing, |row| {
            row.tab_index(0)
                .cursor_pointer()
                .hover(move |style| style.bg(rgb(hover_bg)))
                .focus(move |style| style.border_color(rgb(focus_border)))
                .on_click(cx.listener(move |desktop, _, _, cx| {
                    if desktop.home.visible_hosts().any(|host| host.id == id) {
                        desktop.home.selected = Some(id.clone());
                        cx.notify();
                    }
                }))
        })
}

fn host_card(
    host: &Host,
    selected: bool,
    editing: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let id = host.id.clone();
    let profile = &host.profile;
    let card_hover = theme::surface_elevated();
    div()
        .id(gpui::SharedString::from(format!("card-{id}")))
        .w(px(240.))
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(if selected {
            theme::accent()
        } else {
            theme::border()
        }))
        .bg(rgb(if selected {
            theme::selected()
        } else {
            theme::bg()
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::text()))
                        .child(profile.name.clone()),
                )
                .child(
                    div()
                        .text_color(rgb(if host.favorite {
                            theme::prod()
                        } else {
                            theme::muted()
                        }))
                        .child(if host.favorite { "★" } else { "☆" }),
                ),
        )
        .child(
            div()
                .font_family(MONO)
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(format!("{}:{}", profile.address, profile.port)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(environment_badge(profile.environment))
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(px(11.))
                        .text_color(rgb(theme::muted()))
                        .child(profile.protocol.label()),
                ),
        )
        .child(host_quick_actions(host, cx))
        .when(!editing, |card| {
            card.tab_index(0)
                .cursor_pointer()
                .hover(move |style| style.bg(rgb(card_hover)))
                .on_click(cx.listener(move |desktop, _, _, cx| {
                    if desktop.home.visible_hosts().any(|host| host.id == id) {
                        desktop.home.selected = Some(id.clone());
                        cx.notify();
                    }
                }))
        })
}

fn environment_badge(environment: Environment) -> Div {
    let (background, foreground) = match environment {
        Environment::Development => (theme::muted_pill_bg(), theme::muted()),
        Environment::Staging => (theme::info_bg(), theme::accent()),
        Environment::Production => (theme::warning_bg(), theme::prod()),
    };
    status_pill(
        None,
        environment.label(),
        foreground,
        background,
        theme::border(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_query_combines_case_insensitive_term_and_filters() {
        let profile = Profile {
            name: "Ứng dụng".into(),
            address: "web.example.test".into(),
            tags: "Core, Yellow".into(),
            environment: Environment::Production,
            protocol: Protocol::Ssh,
            port: 22,
        };
        let mut filter = Filter {
            environment: Some(Environment::Production),
            protocol: Some(Protocol::Ssh),
            favorites_only: false,
        };
        for query in ["ỨNG", "WEB", "YELLOW", "SSH", "PRODUCTION"] {
            assert!(filter.matches(&profile, &query.to_lowercase()));
        }
        assert!(!filter.matches(&profile, "absent"));
        filter.protocol = Some(Protocol::Rdp);
        assert!(!filter.matches(&profile, "yellow"));
        filter.protocol = None;
        filter.environment = Some(Environment::Staging);
        assert!(!filter.matches(&profile, ""));
    }

    #[test]
    fn starred_hosts_still_follow_the_query() {
        let mut host = Host {
            id: "host".into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: "desktop".into(),
                address: "pc.example.test".into(),
                port: 3389,
                protocol: Protocol::Rdp,
                environment: Environment::Development,
                tags: String::new(),
            },
        };
        let filter = Filter {
            favorites_only: true,
            ..Filter::default()
        };
        assert!(!filter.shows(&host, "desktop"));
        host.favorite = true;
        assert!(filter.shows(&host, "desktop"));
        assert!(!filter.shows(&host, "staging"));
    }
}
