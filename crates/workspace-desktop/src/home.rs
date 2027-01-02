mod actions;
mod input;
mod inventory;
mod metadata;
mod metadata_ui;
mod notes_ui;
mod store;

use std::{cell::Cell, collections::HashSet, path::Path, time::Duration};

use workspace_core::ssh_keepalive::Keepalive;

use gpui::{
    Context, Div, Entity, FocusHandle, FontWeight, MouseButton, Pixels, Point, ScrollStrategy,
    Stateful, Task, UniformListScrollHandle, Window, anchored, deferred, div, prelude::*, px, rgb,
    uniform_list,
};

use self::actions::{
    HostAction, RecentSshIndex, ToolbarMenuAction, contextual_host_actions, host_action_icon,
    host_action_label, quick_detail_rows, toolbar_menu_actions,
};

pub(super) use self::input::Input;
use self::store::Change;
use super::{
    Desktop,
    components::{
        ShellIcon, button, callout_box, ellipsis_text, empty_state, field_error, focus_ring,
        form_field, heading, key_value_row, modal_overlay, page_header, sidebar_group,
        sidebar_item, sidebar_section_label, status_pill, text_tooltip,
    },
    theme::{self, t},
};
pub(super) use store::{ConnectionOptions, Host, Profile};

#[cfg(any(target_os = "macos", target_os = "linux"))]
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

/// A fresh read for connection routing; call it off the UI thread.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn saved_hosts() -> Result<Vec<Host>, &'static str> {
    store::read_snapshot(&store::path().ok_or("The OS did not provide a local storage directory.")?)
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

    pub(super) fn display_label(self) -> &'static str {
        self.label()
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

    pub(super) fn label(self) -> &'static str {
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
    recent_ssh_only: bool,
}

impl Filter {
    fn shows(self, host: &Host, query: &str, recent_ssh: &RecentSshIndex) -> bool {
        (!self.favorites_only || host.favorite)
            && (!self.recent_ssh_only || recent_ssh.matches(host))
            && self.matches(&host.profile, query)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DismissOutcome {
    None,
    Dismissed,
    KeptOpen,
    ReturnToLibrary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EditorSnapshot {
    name: String,
    address: String,
    port: String,
    tags: String,
    proxy_jump: String,
    identity_path: String,
    keepalive: Keepalive,
    protocol: Protocol,
    environment: Environment,
}

pub(super) fn keepalive_label(keepalive: Keepalive) -> &'static str {
    match keepalive {
        Keepalive::Standard => t("15s (default)", "15 giây (mặc định)"),
        Keepalive::Relaxed => t("60s", "60 giây"),
        Keepalive::Off => t("Off", "Tắt"),
    }
}

fn editor_is_dirty(initial: &EditorSnapshot, current: &EditorSnapshot) -> bool {
    initial != current
}

fn editor_dismiss_outcome(dirty: bool, from_library: bool) -> DismissOutcome {
    if dirty {
        DismissOutcome::KeptOpen
    } else if from_library {
        DismissOutcome::ReturnToLibrary
    } else {
        DismissOutcome::Dismissed
    }
}

struct Editor {
    target: Option<(String, i64)>,
    fields: [Entity<Input>; 6],
    keepalive: Keepalive,
    option_error: Option<(usize, &'static str)>,
    protocol: Protocol,
    environment: Environment,
    section: EditorSection,
    from_library: bool,
    imported_rdp: bool,
    initial: EditorSnapshot,
    discard_confirm: bool,
}

fn prepare_pc(profile: &mut Profile, port: &str) -> Result<(), &'static str> {
    let target =
        super::rdp_launch::rdp_target(&profile.address, port).map_err(|error| error.message())?;
    profile.port = target.port;
    profile.address = target.host.to_ascii_lowercase();
    if profile.name.trim().is_empty() {
        if profile.address.len() > 120 {
            return Err(t(
                "Enter a friendly name for this long PC address.",
                "Hãy đặt tên gợi nhớ cho địa chỉ máy tính dài này.",
            ));
        }
        profile.name = profile.address.clone();
    }
    Ok(())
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
        let options = host.map(|host| host.options.clone()).unwrap_or_default();
        let proxy_jump = options.proxy_jump.unwrap_or_default();
        let identity_path = options
            .identity_path
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let keepalive = options.keepalive;
        let initial = EditorSnapshot {
            name: name.clone(),
            address: address.clone(),
            port: port.clone(),
            tags: tags.clone(),
            proxy_jump: proxy_jump.clone(),
            identity_path: identity_path.clone(),
            keepalive,
            protocol,
            environment,
        };
        let fields = [
            if from_library {
                (
                    "Defaults to PC address",
                    "Mặc định dùng địa chỉ máy tính",
                    name,
                    120,
                )
            } else {
                ("Name", "Tên máy chủ", name, 120)
            },
            ("Hostname or IP", "Tên miền hoặc địa chỉ IP", address, 259),
            ("Port", "Cổng", port, 5),
            (
                "Comma-separated tags",
                "Thẻ phân tách bằng dấu phẩy",
                tags,
                240,
            ),
            ("user@bastion:22", "tài-khoản@bastion:22", proxy_jump, 2048),
            (
                "Absolute path to SSH key",
                "Đường dẫn tuyệt đối đến khóa SSH",
                identity_path,
                4096,
            ),
        ]
        .map(|(label, label_vi, value, limit)| {
            let input =
                cx.new(|cx| Input::new(label, value, limit, cx).with_placeholder_vi(label_vi));
            cx.observe(&input, |desktop, _, _| {
                if let Some(editor) = &mut desktop.home.editor {
                    editor.discard_confirm = false;
                    editor.option_error = None;
                }
            })
            .detach();
            input
        });
        Self {
            target: host.map(|host| (host.id.clone(), host.revision)),
            fields,
            keepalive,
            option_error: None,
            protocol,
            environment,
            section: EditorSection::Host,
            from_library,
            imported_rdp: false,
            initial,
            discard_confirm: false,
        }
    }

    fn snapshot(&self, cx: &Context<Desktop>) -> EditorSnapshot {
        let [name, address, port, tags, proxy_jump, identity_path] = self
            .fields
            .each_ref()
            .map(|field| field.read(cx).value.clone());
        EditorSnapshot {
            name,
            address,
            port,
            tags,
            proxy_jump,
            identity_path,
            keepalive: self.keepalive,
            protocol: self.protocol,
            environment: self.environment,
        }
    }

    fn is_dirty(&self, cx: &Context<Desktop>) -> bool {
        editor_is_dirty(&self.initial, &self.snapshot(cx))
    }

    fn has_marked_text(&self, cx: &Context<Desktop>) -> bool {
        self.fields
            .iter()
            .any(|field| field.read(cx).has_marked_text())
    }

    fn change(&self, cx: &Context<Desktop>) -> Result<Change, &'static str> {
        let [name, address, port, tags, ..] = self
            .fields
            .each_ref()
            .map(|field| field.read(cx).value.clone());
        let mut profile = Profile {
            name,
            address,
            tags,
            port: self.protocol.default_port(),
            protocol: self.protocol,
            environment: self.environment,
        };
        if self.protocol == Protocol::Rdp {
            prepare_pc(&mut profile, &port)?;
        } else {
            let port = port.trim();
            if !port.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(t(
                    "Enter a port from 1 to 65535.",
                    "Nhập cổng từ 1 đến 65535.",
                ));
            }
            profile.port = port
                .parse()
                .map_err(|_| t("Enter a port from 1 to 65535.", "Nhập cổng từ 1 đến 65535."))?;
        }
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

    fn options(&self, cx: &Context<Desktop>) -> Result<ConnectionOptions, (usize, &'static str)> {
        if self.protocol != Protocol::Ssh {
            return Ok(ConnectionOptions::default());
        }
        let proxy = self.fields[4].read(cx).value.trim();
        if !proxy.is_empty()
            && workspace_core::tunnel::ProxyJumpChain::parse(proxy, "destination").is_err()
        {
            return Err((
                4,
                t(
                    "Use [user@]host[:port], separated by commas; put IPv6 in brackets.",
                    "Dùng [tài-khoản@]máy[:cổng], ngăn bằng dấu phẩy; đặt IPv6 trong ngoặc vuông.",
                ),
            ));
        }
        let path = self.fields[5].read(cx).value.as_str();
        if !path.is_empty()
            && (!Path::new(path).is_absolute()
                || path.contains(['%', '$'])
                || path.chars().any(char::is_control))
        {
            return Err((
                5,
                t(
                    "Choose an absolute key path without SSH tokens.",
                    "Chọn đường dẫn tuyệt đối tới khóa, không dùng token SSH.",
                ),
            ));
        }
        Ok(ConnectionOptions {
            proxy_jump: (!proxy.is_empty()).then(|| proxy.to_owned()),
            identity_path: (!path.is_empty()).then(|| path.into()),
            keepalive: self.keepalive,
        })
    }

    fn choose_key(field: Entity<Input>, cx: &mut Context<Desktop>) {
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            directories: false,
            files: true,
            multiple: false,
            prompt: Some(t("Choose SSH key file", "Chọn tệp khóa SSH").into()),
        });
        cx.spawn(async move |view, cx| {
            let selection = picker.await;
            let _ = view.update(cx, |this, cx| {
                let Some(editor) = this
                    .home
                    .editor
                    .as_mut()
                    .filter(|editor| editor.fields[5] == field)
                else {
                    return;
                };
                match selection {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first().and_then(|path| path.to_str()) {
                            field.update(cx, |input, cx| {
                                input.value = path.to_owned();
                                cx.notify();
                            });
                        } else {
                            editor.option_error = Some((
                                5,
                                t("Unsupported key path.", "Đường dẫn khóa không được hỗ trợ."),
                            ));
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => {
                        editor.option_error = Some((
                            5,
                            t(
                                "Could not open the file picker.",
                                "Không thể mở trình chọn tệp.",
                            ),
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_protocol(&mut self, protocol: Protocol, cx: &mut Context<Desktop>) {
        let previous = self.protocol.default_port().to_string();
        let port = &mut self.fields[2];
        if port.read(cx).value == previous {
            let input = cx.new(|cx| {
                Input::new("Port", protocol.default_port().to_string(), 5, cx)
                    .with_placeholder_vi("Cổng")
            });
            cx.observe(&input, |desktop, _, _| {
                if let Some(editor) = &mut desktop.home.editor {
                    editor.discard_confirm = false;
                }
            })
            .detach();
            *port = input;
        }
        self.protocol = protocol;
        self.discard_confirm = false;
    }
}

struct HostMenu {
    host_id: String,
    anchor: Point<Pixels>,
}

pub(super) struct Screen {
    hosts: Vec<Host>,
    selected: Option<String>,
    load: Load,
    filter: Filter,
    selected_tag: Option<String>,
    view_mode: ViewMode,
    sort: Option<inventory::Sort>,
    query: String,
    search: Entity<Input>,
    search_focus: FocusHandle,
    list_focus: FocusHandle,
    toolbar_more_focus: FocusHandle,
    list_scroll: UniformListScrollHandle,
    grid_scroll: UniformListScrollHandle,
    grid_cols: Cell<usize>,
    pending_query: Task<()>,
    editor: Option<Editor>,
    note_editor: Option<notes_ui::Editor>,
    deleting: Option<Host>,
    cancel_delete: FocusHandle,
    saving: bool,
    metadata: metadata_ui::State,
    error: Option<&'static str>,
    rdp_notice: Option<(String, i64, &'static str)>,
    copy_feedback: Option<Task<()>>,
    ssh_import: Option<Vec<workspace_core::ssh_config::SshConfigEntry>>,
    ssh_import_selected: Vec<bool>,
    ssh_import_error: Option<String>,
    ssh_import_modal_error: Option<String>,
    ssh_import_notice: Option<String>,
    recent_ssh: RecentSshIndex,
    toolbar_more_open: bool,
    host_menu: Option<HostMenu>,
    host_menu_details_focus: FocusHandle,
    quick_details_host: Option<String>,
    quick_details_close_focus: FocusHandle,
}

impl Screen {
    pub(super) fn new(cx: &mut Context<Desktop>, _smoke_replay: bool) -> Self {
        let search = cx.new(|cx| {
            Input::new("Filter this list", String::new(), 240, cx)
                .with_placeholder_vi("Lọc danh sách…")
        });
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
            sort: None,
            query: String::new(),
            search_focus: search.read(cx).focus.clone(),
            list_focus: cx.focus_handle().tab_stop(true),
            toolbar_more_focus: cx.focus_handle().tab_stop(true),
            list_scroll: UniformListScrollHandle::new(),
            grid_scroll: UniformListScrollHandle::new(),
            grid_cols: Cell::new(3),
            search,
            pending_query: Task::ready(()),
            editor: None,
            note_editor: None,
            deleting: None,
            cancel_delete: cx.focus_handle().tab_stop(true),
            saving: false,
            metadata: metadata_ui::State::default(),
            error: None,
            rdp_notice: None,
            copy_feedback: None,
            ssh_import: None,
            ssh_import_selected: Vec::new(),
            ssh_import_error: None,
            ssh_import_modal_error: None,
            ssh_import_notice: None,
            recent_ssh: RecentSshIndex::default(),
            toolbar_more_open: false,
            host_menu: None,
            host_menu_details_focus: cx.focus_handle().tab_stop(true),
            quick_details_host: None,
            quick_details_close_focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub(super) fn sync_recent_ssh(&mut self, sessions: &[super::RestoredSession]) {
        let next = RecentSshIndex::from_sessions(sessions.iter().map(|item| &item.metadata));
        if self.recent_ssh == next {
            return;
        }
        self.recent_ssh = next;
        self.keep_visible_selection();
    }

    pub(super) fn close_menus(&mut self) {
        self.toolbar_more_open = false;
        self.host_menu = None;
        self.quick_details_host = None;
    }

    fn open_quick_details(&mut self, id: &str, window: &mut Window, cx: &mut Context<Desktop>) {
        if self.load != Load::Ready
            || self.has_overlay()
            || !self.hosts.iter().any(|host| host.id == id)
        {
            return;
        }
        self.quick_details_host = Some(id.to_owned());
        window.focus(&self.quick_details_close_focus);
        cx.notify();
    }

    fn close_quick_details(&mut self, window: &mut Window, cx: &mut Context<Desktop>) -> bool {
        if self.quick_details_host.take().is_none() {
            return false;
        }
        if self.selected_host().is_some() {
            window.focus(&self.list_focus);
        } else {
            self.focus_search(window);
        }
        cx.notify();
        true
    }

    fn request_delete_host(&mut self, id: &str, window: &mut Window) {
        let Some(host) = self.hosts.iter().find(|host| host.id == id).cloned() else {
            return;
        };
        self.close_menus();
        self.selected = Some(host.id.clone());
        self.deleting = Some(host);
        self.error = None;
        window.focus(&self.cancel_delete);
    }

    pub(super) fn start_load(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if self.load == Load::Loading {
            Self::load_hosts(window, cx);
        }
    }

    fn import_ssh_config_preview(&mut self, cx: &mut Context<Desktop>) {
        self.ssh_import_notice = None;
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
                        desktop.home.ssh_import_modal_error = None;
                    }
                    Err(error) => desktop.home.ssh_import_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_selected_ssh_config(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if self.inventory_busy() {
            return;
        }
        let Some(entries) = self.ssh_import.clone() else {
            return;
        };
        let selected = self.ssh_import_selected.clone();
        if !selected.iter().any(|value| *value) {
            return;
        }
        let existing_hosts = self.hosts.clone();
        self.saving = true;
        self.error = None;
        self.ssh_import_error = None;
        self.ssh_import_modal_error = None;
        self.ssh_import_notice = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let path =
                store::path().ok_or("The OS did not provide a local inventory directory.")?;
            execute_ssh_config_import(&path, &entries, &selected, &existing_hosts)
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |desktop, _window, cx| {
                let home = &mut desktop.home;
                home.saving = false;
                let mut modal_state = SshImportModalState {
                    entries: home.ssh_import.take(),
                    selected: std::mem::take(&mut home.ssh_import_selected),
                    modal_error: None,
                    notice: None,
                };
                if apply_ssh_import_outcome(
                    &mut home.hosts,
                    &mut modal_state,
                    result,
                    theme::is_vi(),
                ) {
                    home.keep_visible_selection();
                }
                home.ssh_import = modal_state.entries;
                home.ssh_import_selected = modal_state.selected;
                home.ssh_import_modal_error = modal_state.modal_error;
                home.ssh_import_notice = modal_state.notice;
                cx.notify();
            });
        })
        .detach();
    }

    fn ssh_import_modal(&self, cx: &mut Context<Desktop>) -> Stateful<Div> {
        let Some(entries) = &self.ssh_import else {
            return div().id("ssh-import-empty");
        };
        let selected_count = self
            .ssh_import_selected
            .iter()
            .filter(|selected| **selected)
            .count();
        let saving = self.saving;
        let body = div()
            .max_h(px(540.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .pt_4()
                    .pb_2()
                    .child(heading(t(
                        "Import ~/.ssh/config",
                        "Nhập từ ~/.ssh/config",
                    )))
                    .child(
                        button("ssh-import-esc", "Esc", false)
                            .min_h(px(24.))
                            .py_0()
                            .when(saving, |btn| btn.opacity(0.45).cursor_default())
                            .when(!saving, |btn| {
                                btn.on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.home.ssh_import = None;
                                    desktop.home.ssh_import_selected.clear();
                                    desktop.home.ssh_import_modal_error = None;
                                    cx.notify();
                                }))
                            }),
                    ),
            )
            .child(
                div()
                    .id("ssh-import-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(note(t(
                        "Supported ProxyJump routes and key paths are saved. Unsupported rows cannot be imported. Existing hosts are skipped.",
                        "Lưu tuyến ProxyJump và đường dẫn khóa được hỗ trợ. Không thể nhập hàng không được hỗ trợ. Bỏ qua máy chủ đã có sẵn.",
                    )))
                    .children(self.ssh_import_modal_error.as_ref().map(|error| {
                        callout_box(
                            ShellIcon::AlertTriangle,
                            theme::prod(),
                            theme::warning_bg(),
                            theme::prod(),
                            t("Import failed — no hosts imported", "Nhập thất bại — chưa nhập máy chủ nào"),
                            error.clone(),
                        )
                    }))
                    .child(if entries.is_empty() {
                        empty_state(
                            ShellIcon::Server,
                            t("No importable hosts found", "Không tìm thấy máy chủ để nhập"),
                            t(
                                "Your ~/.ssh/config has no concrete Host entries with HostName.",
                                "Tệp ~/.ssh/config không có mục Host hợp lệ kèm HostName.",
                            ),
                            None,
                        )
                    } else {
                        div().flex().flex_col().gap_2().children(
                            entries.iter().enumerate().map(|(index, entry)| {
                                let selected = self
                                    .ssh_import_selected
                                    .get(index)
                                    .copied()
                                    .unwrap_or(false);
                                let already_exists =
                                    find_existing_ssh_host(&self.hosts, entry).is_some();
                                let blocked = entry.warning.is_some_and(blocks_import);
                                let warning = entry.warning.map(import_warning);
                                let summary = ssh_import_entry_summary(entry);
                                let full_tooltip = ssh_import_entry_tooltip(entry);
                                div()
                                    .id(("ssh-import-entry", index))
                                    .tooltip(move |_, cx| text_tooltip(full_tooltip.clone(), cx))
                                    .flex()
                                    .items_start()
                                    .gap_2()
                                    .p_2()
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
                                        button(
                                            "ssh-import-toggle",
                                            if blocked {
                                                "✕"
                                            } else if selected {
                                                "✓"
                                            } else {
                                                "○"
                                            },
                                            selected,
                                        )
                                        .id(("ssh-import-toggle", index))
                                        .min_h(px(26.))
                                        .w(px(28.))
                                        .px_0()
                                        .py_0()
                                        .when(blocked, |btn| {
                                            btn.text_color(rgb(theme::status_danger()))
                                                .border_color(rgb(theme::status_danger()))
                                                .bg(rgb(theme::danger_bg()))
                                                .opacity(0.8)
                                                .cursor_default()
                                        })
                                        .when(saving && !blocked, |btn| {
                                            btn.opacity(0.45).cursor_default()
                                        })
                                        .when(!saving && !blocked, |btn| {
                                            btn.on_click(cx.listener(
                                                move |desktop, _, _, cx| {
                                                    if let Some(value) = desktop
                                                        .home
                                                        .ssh_import_selected
                                                        .get_mut(index)
                                                    {
                                                        *value = !*value;
                                                    }
                                                    desktop.home.ssh_import_modal_error = None;
                                                    cx.notify();
                                                },
                                            ))
                                        }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(ellipsis_text(
                                                summary,
                                                theme::text(),
                                                12.,
                                                FontWeight::NORMAL,
                                                true,
                                            ))
                                            .children(warning.map(|warning| {
                                                note(warning).text_size(px(12.)).text_color(rgb(
                                                    if blocked {
                                                        theme::status_danger()
                                                    } else {
                                                        theme::prod()
                                                    },
                                                ))
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .when(blocked, |badges| {
                                                badges.child(status_pill(
                                                    None,
                                                    t("Blocked", "Bị chặn"),
                                                    theme::status_danger(),
                                                    theme::danger_bg(),
                                                    theme::status_danger(),
                                                ))
                                            })
                                            .when(!blocked && warning.is_some(), |badges| {
                                                badges.child(status_pill(
                                                    None,
                                                    t("Warning", "Cảnh báo"),
                                                    theme::prod(),
                                                    theme::warning_bg(),
                                                    theme::prod(),
                                                ))
                                            })
                                            .when(already_exists, |badges| {
                                                badges.child(status_pill(
                                                    None,
                                                    t("Already added", "Đã có sẵn"),
                                                    theme::muted(),
                                                    theme::muted_pill_bg(),
                                                    theme::border(),
                                                ))
                                            }),
                                    )
                            }),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        button("ssh-import-cancel", t("Cancel", "Hủy"), false)
                            .when(saving, |btn| btn.opacity(0.45).cursor_default())
                            .when(!saving, |btn| {
                                btn.on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.home.ssh_import = None;
                                    desktop.home.ssh_import_selected.clear();
                                    desktop.home.ssh_import_modal_error = None;
                                    cx.notify();
                                }))
                            }),
                    )
                    .when(!entries.is_empty(), |row| {
                        let can_submit = selected_count > 0 && !saving;
                        row.child(
                            button(
                                "ssh-import-confirm",
                                if saving {
                                    t("Importing…", "Đang nhập…").to_owned()
                                } else if theme::is_vi() {
                                    format!("Nhập đã chọn ({selected_count})")
                                } else {
                                    format!("Import selected ({selected_count})")
                                },
                                can_submit,
                            )
                            .when(!can_submit, |btn| btn.opacity(0.45).cursor_default())
                            .when(can_submit, |btn| {
                                btn.on_click(cx.listener(|desktop, _, window, cx| {
                                    desktop.home.import_selected_ssh_config(window, cx)
                                }))
                            }),
                        )
                    }),
            );
        modal_overlay("ssh-config-import-modal", 720., body).on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|desktop, _, _, cx| {
                if !desktop.home.saving {
                    desktop.home.ssh_import = None;
                    desktop.home.ssh_import_selected.clear();
                    desktop.home.ssh_import_modal_error = None;
                    cx.notify();
                }
            }),
        )
    }

    pub(super) fn has_overlay(&self) -> bool {
        self.note_editor.is_some()
            || self.host_menu.is_some()
            || self.toolbar_more_open
            || self.quick_details_host.is_some()
            || self.ssh_import.is_some()
            || self.deleting.is_some()
            || self.editor.is_some()
            || self.metadata.review.is_some()
    }

    pub(super) fn dismiss_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> DismissOutcome {
        if self.note_editor.is_some() {
            return self.dismiss_note(window, cx);
        }
        if self.close_quick_details(window, cx) {
            return DismissOutcome::Dismissed;
        }
        if self.host_menu.take().is_some() {
            window.focus(&self.list_focus);
            cx.notify();
            return DismissOutcome::Dismissed;
        }
        if self.toolbar_more_open {
            self.toolbar_more_open = false;
            window.focus(&self.toolbar_more_focus);
            cx.notify();
            return DismissOutcome::Dismissed;
        }
        if self.ssh_import.is_some() {
            if self.saving {
                return DismissOutcome::KeptOpen;
            }
            self.ssh_import = None;
            self.ssh_import_selected.clear();
            self.ssh_import_modal_error = None;
            cx.notify();
            return DismissOutcome::Dismissed;
        }
        if self.deleting.is_some() {
            self.deleting = None;
            self.error = None;
            self.focus_search(window);
            cx.notify();
            return DismissOutcome::Dismissed;
        }
        if let Some(editor) = self.editor.as_mut() {
            let outcome = editor_dismiss_outcome(editor.is_dirty(cx), editor.from_library);
            if outcome == DismissOutcome::KeptOpen {
                editor.discard_confirm = true;
                cx.notify();
                return outcome;
            }
            return self.discard_editor_changes(window, cx);
        }
        if self.metadata.review.is_some() {
            self.metadata.review = None;
            cx.notify();
            return DismissOutcome::Dismissed;
        }
        DismissOutcome::None
    }

    pub(super) fn discard_editor_changes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> DismissOutcome {
        let Some(editor) = self.editor.take() else {
            return DismissOutcome::None;
        };
        self.error = None;
        cx.notify();
        if editor.from_library {
            DismissOutcome::ReturnToLibrary
        } else {
            self.focus_search(window);
            DismissOutcome::Dismissed
        }
    }

    pub(super) fn list_or_search_focused(&self, window: &Window) -> bool {
        self.search_focus.is_focused(window) || self.list_focus.is_focused(window)
    }

    pub(super) fn search_has_marked_text(&self, cx: &Context<Desktop>) -> bool {
        self.search.read(cx).has_marked_text()
    }

    pub(super) fn has_marked_text(&self, cx: &Context<Desktop>) -> bool {
        self.search_has_marked_text(cx)
            || self
                .note_editor
                .as_ref()
                .is_some_and(|editor| editor.has_marked_text(cx))
            || self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.has_marked_text(cx))
    }

    pub(super) fn clear_filters(&mut self, cx: &mut Context<Desktop>) {
        self.filter = Filter::default();
        self.selected_tag = None;
        self.query.clear();
        self.search.update(cx, |input, cx| {
            input.prefill(String::new());
            cx.notify();
        });
        self.keep_visible_selection();
        cx.notify();
    }

    pub(super) fn move_selection(&mut self, delta: isize) -> Option<String> {
        let ids: Vec<String> = self.visible_hosts().map(|host| host.id.clone()).collect();
        let (next_idx, next_id) = select_adjacent_index(&ids, self.selected.as_deref(), delta)?;
        self.selected = Some(next_id.clone());
        let strategy = if delta >= 0 {
            ScrollStrategy::Bottom
        } else {
            ScrollStrategy::Top
        };
        self.list_scroll.scroll_to_item(next_idx, strategy);
        let cols = self.grid_cols.get().max(1);
        self.grid_scroll.scroll_to_item(next_idx / cols, strategy);
        Some(next_id)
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

    pub(super) fn all_hosts_slice(&self) -> &[Host] {
        &self.hosts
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
        self.saving
            || self.note_editor.is_some()
            || self.metadata.review.is_some()
            || self.load != Load::Ready
    }

    pub(super) fn reload(&mut self, window: &mut Window, cx: &mut Context<Desktop>) {
        if !self.saving
            && self.note_editor.is_none()
            && self.metadata.review.is_none()
            && self.load != Load::Loading
        {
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
                        if home.editor.is_none() {
                            home.error = None;
                        }
                        home.load = Load::Ready;
                        home.sync_recent_ssh(&desktop.restored_sessions);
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
        self.persist_with_options(change, None, window, cx);
    }

    fn persist_with_options(
        &mut self,
        change: Change,
        options: Option<ConnectionOptions>,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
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
        let task = cx.background_executor().spawn(async move {
            let path =
                store::path().ok_or("The OS did not provide a local inventory directory.")?;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if let Some(key) = options
                .as_ref()
                .and_then(|options| options.identity_path.as_deref())
            {
                workspace_core::ssh::validate_identity_file(key)
                    .map_err(|_| "invalid-ssh-key-file")?;
            }
            if let Some(options) = options.as_ref() {
                store::write_with_options(&path, change, Some(options))
            } else {
                store::write(&path, change)
            }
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
                                desktop.library.reveal_saved(id, home, window, cx);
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
                    Err("invalid-ssh-key-file") => {
                        if let Some(editor) = home.editor.as_mut() {
                            editor.section = EditorSection::Advanced;
                            editor.option_error = Some((5, t("Use an accessible regular key file, not a link. If permissions are too broad, run chmod 600 on the file.", "Dùng tệp khóa thường có thể truy cập, không dùng liên kết. Nếu quyền quá rộng, chạy chmod 600 cho tệp.")));
                        }
                    }
                    Err(error) => home.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn effective_sort(&self) -> inventory::Sort {
        self.sort.unwrap_or(if self.filter.recent_ssh_only {
            inventory::Sort::RecentSsh
        } else {
            inventory::Sort::Name
        })
    }

    fn visible_host_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = self
            .hosts
            .iter()
            .enumerate()
            .filter(|(_, host)| self.matches_inventory(host))
            .map(|(idx, _)| idx)
            .collect();
        self.effective_sort()
            .order(&mut indices, &self.hosts, &self.recent_ssh);
        indices
    }

    fn matches_inventory(&self, host: &Host) -> bool {
        self.filter.shows(host, &self.query, &self.recent_ssh)
            && self.selected_tag.as_deref().is_none_or(|tag| {
                host.profile
                    .tags
                    .split(',')
                    .any(|value| value.trim().eq_ignore_ascii_case(tag))
            })
    }

    fn visible_hosts(&self) -> impl Iterator<Item = &Host> + '_ {
        self.visible_host_indices()
            .into_iter()
            .map(|idx| &self.hosts[idx])
    }

    pub(super) fn selected_host(&self) -> Option<&Host> {
        self.hosts
            .iter()
            .find(|host| Some(&host.id) == self.selected.as_ref() && self.matches_inventory(host))
    }

    fn keep_visible_selection(&mut self) {
        if self.selected_host().is_none() {
            self.selected = None;
        }
    }

    pub(super) fn open_editor(
        &mut self,
        edit: bool,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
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

    pub(super) fn preview_rdp_file(
        &mut self,
        endpoint: workspace_core::rdp::Endpoint,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> bool {
        if self.inventory_busy() || self.editor.is_some() || self.deleting.is_some() {
            return false;
        }
        let mut editor = Editor::new(None, true, cx);
        editor.imported_rdp = true;
        editor.fields[1].update(cx, |field, _| field.prefill(endpoint.address));
        editor.fields[2].update(cx, |field, _| field.prefill(endpoint.port.to_string()));
        self.show_editor(editor, window, cx);
        true
    }

    fn show_editor(&mut self, editor: Editor, window: &mut Window, cx: &mut Context<Desktop>) {
        self.close_menus();
        let first = usize::from(editor.from_library);
        window.focus(&editor.fields[first].read(cx).focus);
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
        let recent_ssh = self.recent_ssh.matching_count(&self.hosts);
        let env_count = |env: Environment| {
            self.hosts
                .iter()
                .filter(|host| host.profile.environment == env)
                .count()
        };

        let all_active = self.filter.environment.is_none()
            && !self.filter.favorites_only
            && !self.filter.recent_ssh_only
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
            .child(sidebar_section_label(t("Filters", "Bộ lọc")))
            .child(
                sidebar_item(
                    "home-starred",
                    sidebar_group(
                        div().child(ShellIcon::Star.sized(
                            14.,
                            if self.filter.favorites_only {
                                theme::accent()
                            } else {
                                theme::muted()
                            },
                        )),
                        t("Starred", "Yêu thích"),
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
            .child(
                sidebar_item(
                    "home-recent-ssh",
                    sidebar_group(
                        div().child(ShellIcon::History.sized(14., theme::accent())),
                        t("Recent SSH", "SSH gần đây"),
                        recent_ssh.to_string(),
                        self.filter.recent_ssh_only,
                    ),
                    self.filter.recent_ssh_only,
                )
                .on_click(cx.listener(|desktop, _, _, cx| {
                    desktop.home.sync_recent_ssh(&desktop.restored_sessions);
                    desktop.home.filter.recent_ssh_only = !desktop.home.filter.recent_ssh_only;
                    desktop.home.keep_visible_selection();
                    cx.notify();
                })),
            )
            .child(sidebar_section_label(t("Environments", "Môi trường")))
            .child(
                sidebar_item(
                    "all-environments",
                    sidebar_group(
                        div().child(ShellIcon::Folder.sized(
                            14.,
                            if all_active {
                                theme::accent()
                            } else {
                                theme::muted()
                            },
                        )),
                        t("All environments", "Tất cả môi trường"),
                        total.to_string(),
                        all_active,
                    ),
                    all_active,
                )
                .on_click(cx.listener(|desktop, _, _, cx| {
                    desktop.home.filter.environment = None;
                    desktop.home.filter.favorites_only = false;
                    desktop.home.filter.recent_ssh_only = false;
                    desktop.home.selected_tag = None;
                    desktop.home.keep_visible_selection();
                    cx.notify();
                })),
            )
            .children(Environment::ALL.into_iter().map(|environment| {
                let (id, dot_color) = match environment {
                    Environment::Production => ("filter-production", theme::prod()),
                    Environment::Staging => ("filter-staging", theme::cyan_accent()),
                    Environment::Development => ("filter-development", theme::status_success()),
                };
                let active = self.filter.environment == Some(environment);
                sidebar_item(
                    id,
                    sidebar_group(
                        div().size(px(8.)).rounded(px(999.)).bg(rgb(dot_color)),
                        environment.display_label(),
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
            .child(sidebar_section_label(t("Tags", "Thẻ")))
            .children({
                let mut tags = std::collections::BTreeMap::<String, usize>::new();
                for host in &self.hosts {
                    for tag in host
                        .profile
                        .tags
                        .split(',')
                        .map(str::trim)
                        .filter(|tag| !tag.is_empty())
                    {
                        *tags.entry(tag.to_owned()).or_insert(0) += 1;
                    }
                }
                tags.into_iter()
                    .enumerate()
                    .map(|(index, (tag, tag_count))| {
                        let active = self
                            .selected_tag
                            .as_deref()
                            .is_some_and(|selected| selected.eq_ignore_ascii_case(&tag));
                        sidebar_item(
                            "filter-tag",
                            sidebar_group(
                                div().text_color(rgb(theme::muted())).child("#"),
                                tag.clone(),
                                tag_count.to_string(),
                                active,
                            ),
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

    pub(super) fn view(
        &self,
        compact: bool,
        viewport_width: f32,
        cx: &mut Context<Desktop>,
    ) -> Div {
        let visible_indices = self.visible_host_indices();
        let count = visible_indices.len();
        let prod_count = visible_indices
            .iter()
            .filter(|&&index| self.hosts[index].profile.environment == Environment::Production)
            .count();
        let editing =
            self.editor.is_some() || self.deleting.is_some() || self.note_editor.is_some();
        let layout = inventory::Layout::for_viewport(
            viewport_width,
            compact,
            self.selected_host().is_some(),
        );
        let show_inspector = layout.inspector;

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
                .child(editor_surface(self.inspector(cx)));
        }

        let mut actions = div().flex().flex_wrap().items_center().gap_2();
        actions = actions
            .child(div().w(px(210.)).child(self.search.clone()))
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
        if !self.inventory_busy() && !editing {
            actions = actions.child(action(
                "add-host",
                t("+ Add host", "+ Thêm máy chủ"),
                true,
                cx,
                |home, window, cx| {
                    home.open_editor(false, window, cx);
                },
            ));
        }

        let subtitle = if theme::is_vi() {
            if prod_count > 0 {
                format!("{count} máy chủ · {prod_count} Production")
            } else {
                format!("{count} máy chủ")
            }
        } else if prod_count > 0 {
            format!(
                "{count} {} · {prod_count} Production",
                if count == 1 { "host" } else { "hosts" }
            )
        } else {
            format!("{count} {}", if count == 1 { "host" } else { "hosts" })
        };
        let header = page_header(t("All hosts", "Tất cả máy chủ"), subtitle, actions);

        let utility_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .id("home-protocol-filter")
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .children(std::iter::once(None).chain(Protocol::ALL.map(Some)).map(
                        |protocol| {
                            let (id, label) = match protocol {
                                None => ("All protocols", t("All", "Tất cả")),
                                Some(Protocol::Ssh) => ("SSH", "SSH"),
                                Some(Protocol::Rdp) => ("RDP", "RDP"),
                            };
                            let active = self.filter.protocol == protocol;
                            action(id, label, active, cx, move |home, _, _| {
                                home.filter.protocol = protocol;
                                home.keep_visible_selection();
                            })
                            .min_h(px(28.))
                            .py_1()
                            .px(px(10.))
                        },
                    ))
                    .when(compact && !self.hosts.is_empty(), |row| {
                        row.child(div().h(px(16.)).w(px(1.)).bg(rgb(theme::border())))
                            .children(std::iter::once(None).chain(Environment::ALL.map(Some)).map(
                                |environment| {
                                    let id =
                                        environment.map_or("All environments", Environment::label);
                                    let label = environment.map_or(
                                        t("All envs", "Tất cả"),
                                        Environment::display_label,
                                    );
                                    action(
                                        id,
                                        label,
                                        self.filter.environment == environment,
                                        cx,
                                        move |home, _, _| {
                                            home.filter.environment = environment;
                                            home.keep_visible_selection();
                                        },
                                    )
                                    .min_h(px(28.))
                                    .py_1()
                                    .px(px(10.))
                                },
                            ))
                            .child(
                                action(
                                    "home-compact-favorites",
                                    t("Starred", "Yêu thích"),
                                    self.filter.favorites_only,
                                    cx,
                                    |home, _, _| {
                                        home.filter.favorites_only = !home.filter.favorites_only;
                                        home.keep_visible_selection();
                                    },
                                )
                                .min_h(px(28.))
                                .py_1()
                                .px(px(10.)),
                            )
                            .child(
                                button(
                                    "home-compact-recent-ssh",
                                    t("Recent SSH", "SSH gần đây"),
                                    self.filter.recent_ssh_only,
                                )
                                .min_h(px(28.))
                                .py_1()
                                .px(px(10.))
                                .on_click(cx.listener(
                                    |desktop, _, _, cx| {
                                        desktop.home.sync_recent_ssh(&desktop.restored_sessions);
                                        desktop.home.filter.recent_ssh_only =
                                            !desktop.home.filter.recent_ssh_only;
                                        desktop.home.keep_visible_selection();
                                        cx.notify();
                                    },
                                )),
                            )
                    }),
            )
            .child({
                let toolbar_actions = toolbar_menu_actions(
                    self.load,
                    self.saving,
                    self.metadata.review.is_some(),
                    editing,
                );
                let more_open = self.toolbar_more_open;
                let more_fg = if more_open {
                    theme::button_selected_fg()
                } else {
                    theme::muted()
                };
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .when(!toolbar_actions.is_empty(), |bar| {
                        bar.child(
                            button("home-toolbar-more", "", more_open)
                                .track_focus(&self.toolbar_more_focus)
                                .min_h(px(28.))
                                .py_1()
                                .px(px(10.))
                                .gap(px(6.))
                                .child(ShellIcon::More.sized(14., more_fg))
                                .child(t("More", "Tùy chọn"))
                                .child(ShellIcon::Down.sized(12., more_fg))
                                .on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.home.host_menu = None;
                                    desktop.home.toolbar_more_open =
                                        !desktop.home.toolbar_more_open;
                                    cx.notify();
                                }))
                                .on_key_down(cx.listener(
                                    |desktop, event: &gpui::KeyDownEvent, _, cx| {
                                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                            && !event.keystroke.modifiers.modified()
                                        {
                                            cx.stop_propagation();
                                            desktop.home.host_menu = None;
                                            desktop.home.toolbar_more_open =
                                                !desktop.home.toolbar_more_open;
                                            cx.notify();
                                        }
                                    },
                                )),
                        )
                        .when(more_open, |bar| {
                            bar.child(
                                div()
                                    .absolute()
                                    .top_full()
                                    .right_0()
                                    .child(self.toolbar_more_menu(&toolbar_actions, cx)),
                            )
                        })
                    })
            });

        let sort_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(t("Sort by", "Sắp xếp theo")),
            )
            .children(
                [
                    ("home-sort-name", t("Name", "Tên"), inventory::Sort::Name),
                    (
                        "home-sort-env",
                        t("Environment", "Môi trường"),
                        inventory::Sort::Environment,
                    ),
                    (
                        "home-sort-recent",
                        t("Recent SSH", "SSH gần đây"),
                        inventory::Sort::RecentSsh,
                    ),
                ]
                .map(|(id, label, sort)| {
                    button(id, label, self.effective_sort() == sort)
                        .min_h(px(28.))
                        .py_1()
                        .px_2()
                        .text_size(px(12.))
                        .tooltip(move |_, cx| {
                            text_tooltip(
                                if sort == inventory::Sort::RecentSsh {
                                    t(
                                        "Previously used SSH endpoints, not live status",
                                        "Địa chỉ SSH từng sử dụng, không phải trạng thái kết nối",
                                    )
                                } else {
                                    label
                                },
                                cx,
                            )
                        })
                        .on_click(cx.listener(move |desktop, _, _, cx| {
                            let home = &mut desktop.home;
                            home.sort = Some(sort);
                            if let Some(index) = home
                                .visible_host_indices()
                                .iter()
                                .position(|&i| home.selected.as_ref() == Some(&home.hosts[i].id))
                            {
                                home.list_scroll.scroll_to_item(index, ScrollStrategy::Top);
                                home.grid_scroll.scroll_to_item(
                                    index / home.grid_cols.get().max(1),
                                    ScrollStrategy::Top,
                                );
                            }
                            cx.notify();
                        }))
                }),
            );

        let inventory = div()
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(header)
            .when(!editing, |inventory| {
                inventory.child(utility_bar.when(count > 0, |bar| bar.child(sort_bar)))
            })
            .when(!editing, |inventory| {
                inventory.children(self.metadata_banner(cx))
            })
            .when(self.load == Load::Loading, |inventory| {
                inventory.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .p_4()
                        .rounded(px(theme::RADIUS_LG))
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::surface()))
                        .child(ShellIcon::Refresh.sized(16., theme::accent()))
                        .child(
                            div()
                                .text_color(rgb(theme::muted()))
                                .child(t("Loading host inventory…", "Đang tải danh sách máy chủ…")),
                        ),
                )
            })
            .when(self.load == Load::Failed && self.hosts.is_empty(), |inventory| {
                inventory.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(callout_box(
                            ShellIcon::AlertTriangle,
                            theme::prod(),
                            theme::warning_bg(),
                            theme::prod(),
                            t("Could not load host inventory", "Không thể tải danh sách máy chủ"),
                            self.error.unwrap_or(t(
                                "Check local storage permissions and retry.",
                                "Kiểm tra quyền lưu trữ cục bộ rồi thử lại.",
                            )),
                        ))
                        .child(
                            div().child(action(
                                "retry-load-hosts",
                                t("Reload inventory", "Tải lại danh sách"),
                                true,
                                cx,
                                |home, window, cx| home.reload(window, cx),
                            )),
                        ),
                )
            })
            .when(self.load == Load::Failed && !self.hosts.is_empty(), |inventory| {
                inventory.child(callout_box(
                    ShellIcon::AlertTriangle,
                    theme::prod(),
                    theme::warning_bg(),
                    theme::border(),
                    t("Showing last successful load", "Đang hiển thị lần tải thành công gần nhất"),
                    self.error.unwrap_or(t(
                        "Inventory refresh failed.",
                        "Làm mới danh sách thất bại.",
                    )),
                ))
            })
            .when(
                self.load == Load::Ready && self.hosts.is_empty() && !editing,
                |inventory| {
                    let add_cta = (!self.inventory_busy()).then(|| {
                        action(
                            "empty-add-host",
                            t("Add SSH or RDP host", "Thêm máy chủ SSH hoặc RDP"),
                            true,
                            cx,
                            |home, window, cx| {
                                if !home.inventory_busy() {
                                    home.open_editor(false, window, cx);
                                }
                            },
                        )
                    });
                    let ready = !self.inventory_busy();
                    inventory.child(
                        empty_state(
                            ShellIcon::Server,
                            t("No hosts yet", "Chưa có máy chủ nào"),
                            if cfg!(any(target_os = "macos", target_os = "linux")) {
                                t(
                                    "Save a host, import a configuration, or connect without saving. Nothing connects automatically.",
                                    "Lưu máy chủ, nhập cấu hình hoặc kết nối không cần lưu. Không tự động kết nối.",
                                )
                            } else {
                                t(
                                    "Save a host or import a configuration for offline inventory. SSH connections are not available in this preview.",
                                    "Lưu máy chủ hoặc nhập cấu hình để quản lý ngoại tuyến. Bản xem trước này chưa hỗ trợ kết nối SSH.",
                                )
                            },
                            add_cta,
                        )
                        .when(ready, |card| {
                            card.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .justify_center()
                                    .gap_2()
                                    .child(action(
                                        "empty-import-ssh-config",
                                        t("Import SSH config", "Nhập cấu hình SSH"),
                                        false,
                                        cx,
                                        |home, _, cx| {
                                            if !home.inventory_busy() {
                                                home.import_ssh_config_preview(cx);
                                            }
                                        },
                                    ))
                                    .when(cfg!(any(target_os = "macos", target_os = "linux")), |row| {
                                        row.child(
                                            button("empty-quick-connect", t("Quick Connect", "Kết nối nhanh"), false)
                                                .on_click(cx.listener(|desktop, _, window, cx| {
                                                    if !desktop.home.inventory_busy() {
                                                        desktop.search_hosts(window, cx);
                                                    }
                                                })),
                                        )
                                    }),
                            )
                        })
                        .flex_none(),
                    )
                },
            )
            .when(
                self.load == Load::Ready && !self.hosts.is_empty() && count == 0 && !editing,
                |inventory| {
                    let recent_empty = self.filter.recent_ssh_only
                        && self.recent_ssh.matching_count(&self.hosts) == 0;
                    let (icon, title, description) = if recent_empty {
                        (
                            ShellIcon::History,
                            t("No recent saved SSH hosts", "Chưa có máy chủ SSH đã lưu gần đây"),
                            t(
                                "Saved SSH hosts you connect to appear here when their endpoint matches a recent session.",
                                "Các máy chủ SSH đã lưu bạn từng kết nối sẽ xuất hiện tại đây khi khớp với phiên gần đây.",
                            ),
                        )
                    } else {
                        (
                            ShellIcon::Search,
                            t("No matching hosts", "Không có máy chủ phù hợp"),
                            t(
                                "No hosts match the current search query or active filters.",
                                "Không có máy chủ nào khớp với từ khóa hoặc bộ lọc hiện tại.",
                            ),
                        )
                    };
                    inventory.child(
                        empty_state(
                            icon,
                            title,
                            description,
                            Some(
                                button("home-clear-filters", t("Clear filters", "Xóa bộ lọc"), false)
                                    .on_click(cx.listener(|desktop, _, _, cx| {
                                        desktop.home.clear_filters(cx);
                                    })),
                            ),
                        )
                        .flex_none(),
                    )
                },
            )
            .when(!editing && self.load == Load::Ready, |inventory| {
                inventory.children(self.error.map(|error| {
                    callout_box(
                        ShellIcon::AlertTriangle,
                        theme::prod(),
                        theme::warning_bg(),
                        theme::prod(),
                        t("Inventory notice", "Thông báo danh sách"),
                        error,
                    )
                }))
            })
            .when(!editing, |inventory| {
                inventory.children(self.ssh_import_error.as_ref().map(|error| {
                    callout_box(
                        ShellIcon::AlertTriangle,
                        theme::prod(),
                        theme::warning_bg(),
                        theme::prod(),
                        t("SSH config import failed", "Nhập ~/.ssh/config thất bại"),
                        error.clone(),
                    )
                }))
            })
            .when(!editing, |inventory| {
                inventory.children(self.ssh_import_notice.as_ref().map(|notice| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div().flex_1().min_w_0().child(callout_box(
                                ShellIcon::CheckCircle,
                                theme::status_success(),
                                theme::success_bg(),
                                theme::border(),
                                t("SSH config imported", "Đã nhập ~/.ssh/config"),
                                notice.clone(),
                            )),
                        )
                        .child(
                            button("dismiss-ssh-import-notice", "", false)
                                .min_h(px(26.))
                                .h(px(26.))
                                .w(px(26.))
                                .px_0()
                                .py_0()
                                .child(ShellIcon::Close.sized(13., theme::muted()))
                                .on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.home.ssh_import_notice = None;
                                    cx.notify();
                                })),
                        )
                }))
            })
            .when(!show_inspector, |inventory| {
                // Compact view still surfaces explicit RDP launch/copy feedback.
                // This is a revision-bound local action result, never a remote status.
                inventory.children(self.rdp_notice.as_ref().and_then(|(id, revision, message)| {
                    self.hosts.iter()
                        .find(|host| host.id == *id && host.revision == *revision)
                        .map(|host| callout_box(
                            ShellIcon::Info,
                            theme::cyan_accent(),
                            theme::info_bg(),
                            theme::border(),
                            format!("{} · {}", host.profile.name, inventory::endpoint_label(&host.profile.address, host.profile.port)),
                            *message,
                        ))
                }))
            })
            .when(count > 0 && self.view_mode == ViewMode::List, |inventory| {
                let ring = focus_ring();
                let visible_indices = visible_indices.clone();
                let list_len = visible_indices.len();
                inventory.child(
                    div()
                        .id("home-host-list")
                        .track_focus(&self.list_focus)
                        .focus(move |style| style.shadow(ring.clone()))
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(px(220.))
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .overflow_hidden()
                        .child(
                            list_header(layout.condensed)
                        )
                        .child(
                            uniform_list(
                                "home-host-uniform-list",
                                list_len,
                                cx.processor(
                                    move |desktop, range: std::ops::Range<usize>, _window, cx| {
                                        let is_editing = desktop.home.editor.is_some()
                                            || desktop.home.deleting.is_some();
                                        range
                                            .filter_map(|row_idx| {
                                                let host_idx = *visible_indices.get(row_idx)?;
                                                let host = desktop.home.hosts.get(host_idx)?.clone();
                                                let selected = desktop.home.selected.as_deref()
                                                    == Some(host.id.as_str());
                                                Some(host_row(&host, selected, is_editing, layout, cx))
                                            })
                                            .collect()
                                    },
                                ),
                            )
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .track_scroll(self.list_scroll.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_3()
                                .py(px(6.))
                                .border_t_1()
                                .border_color(rgb(theme::border()))
                                .bg(rgb(theme::surface_elevated()))
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_wrap()
                                .gap_1()
                                .text_size(px(11.))
                                .text_color(rgb(theme::muted()))
                                .child(t(
                                    "↑↓ Select · Enter to connect · More for host actions",
                                    "↑↓ Chọn · Enter để kết nối · Khác cho thao tác máy chủ",
                                ))
                                .child(if theme::is_vi() {
                                    format!("{count} máy chủ hiển thị")
                                } else {
                                    format!("{count} visible")
                                }),
                        ),
                )
            })
            .when(count > 0 && self.view_mode == ViewMode::Grid, |inventory| {
                let ring = focus_ring();
                let max_cols = if compact || show_inspector { 2 } else { 3 };
                let cols = self.grid_cols.get().clamp(1, max_cols);
                self.grid_cols.set(cols);
                let row_count = visible_indices.len().div_ceil(cols);
                inventory.child(
                    div()
                        .id("home-host-grid")
                        .track_focus(&self.list_focus)
                        .focus(move |style| style.shadow(ring.clone()))
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(px(220.))
                        .rounded_md()
                        .child(
                            uniform_list(
                                "home-host-uniform-grid",
                                row_count,
                                cx.processor(
                                    move |desktop, range: std::ops::Range<usize>, window, cx| {
                                        let desired_cols = grid_columns_for_viewport(
                                            f32::from(window.viewport_size().width),
                                            compact,
                                            show_inspector,
                                        );
                                        if desired_cols != desktop.home.grid_cols.get() {
                                            desktop.home.grid_cols.set(desired_cols);
                                            cx.notify();
                                        }
                                        let is_editing = desktop.home.editor.is_some()
                                            || desktop.home.deleting.is_some();
                                        range
                                            .map(|row_idx| {
                                                let start = row_idx * cols;
                                                let mut row = div()
                                                    .h(px(192.))
                                                    .pb_3()
                                                    .flex()
                                                    .gap_3()
                                                    .w_full();
                                                for offset in 0..cols {
                                                    if let Some(&host_idx) =
                                                        visible_indices.get(start + offset)
                                                        && let Some(host) =
                                                            desktop.home.hosts.get(host_idx).cloned()
                                                    {
                                                        let selected =
                                                            desktop.home.selected.as_deref()
                                                                == Some(host.id.as_str());
                                                        row = row.child(
                                                            host_card(
                                                                &host, selected, is_editing, cx,
                                                            )
                                                            .flex_1()
                                                            .min_w_0(),
                                                        );
                                                    } else {
                                                        row = row.child(div().flex_1().min_w_0());
                                                    }
                                                }
                                                row
                                            })
                                            .collect()
                                    },
                                ),
                            )
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .track_scroll(self.grid_scroll.clone()),
                        ),
                )
            });

        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .text_sm()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p_5()
                    .gap_4()
                    .child(inventory)
                    .when(!editing && show_inspector, |body| {
                        body.child(
                            div()
                                .id("home-inspector-scroll")
                                .w(px(layout.inspector_width))
                                .flex_shrink_0()
                                .max_h_full()
                                .overflow_y_scroll()
                                .child(self.inspector(cx)),
                        )
                    }),
            );
        if self.toolbar_more_open {
            root = root.child(
                div()
                    .id("home-toolbar-more-backdrop")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|desktop, _, window, cx| {
                            desktop.home.toolbar_more_open = false;
                            window.focus(&desktop.home.toolbar_more_focus);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|desktop, _, window, cx| {
                            desktop.home.toolbar_more_open = false;
                            window.focus(&desktop.home.toolbar_more_focus);
                            cx.notify();
                        }),
                    ),
            );
        }
        if let Some(menu) = &self.host_menu
            && let Some(host) = self.hosts.iter().find(|host| host.id == menu.host_id)
        {
            root = root.child(self.host_context_menu(host, menu.anchor, cx));
        }
        if self.ssh_import.is_some() {
            root = root.child(self.ssh_import_modal(cx));
        }
        if let Some(id) = &self.quick_details_host {
            root = root.child(self.quick_details_modal(id, cx));
        }
        root
    }

    fn quick_details_modal(&self, id: &str, cx: &mut Context<Desktop>) -> Stateful<Div> {
        let profile = self
            .hosts
            .iter()
            .find(|host| host.id == id)
            .map(|host| &host.profile);
        let body = match (self.load, profile) {
            (Load::Loading, _) => note(t("Loading saved hosts…", "Đang tải máy chủ đã lưu…")),
            (Load::Failed, _) => note(t(
                "Could not load saved hosts.",
                "Không thể tải máy chủ đã lưu.",
            )),
            (Load::Ready, Some(profile)) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(profile.name.clone()),
                )
                .child(
                    div()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::bg()))
                        .p_3()
                        .children(
                            quick_detail_rows(profile, theme::is_vi())
                                .map(|(label, value, mono)| key_value_row(label, value, mono)),
                        ),
                ),
            (Load::Ready, None) => note(t(
                "This host is no longer saved.",
                "Máy chủ này không còn trong danh sách.",
            )),
        };

        let card = div()
            .id("host-quick-details-card")
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            // Close is the only control in this modal; Tab stays on it.
            .on_action(|_: &super::NextControl, _, cx| cx.stop_propagation())
            .on_action(|_: &super::PreviousControl, _, cx| cx.stop_propagation())
            .child(heading(t("Saved host details", "Chi tiết máy chủ đã lưu")))
            .child(body)
            .child(
                div().flex().justify_end().child(
                    button("close-host-quick-details", t("Close", "Đóng"), true)
                        .track_focus(&self.quick_details_close_focus)
                        .on_click(cx.listener(|desktop, _, window, cx| {
                            desktop.home.close_quick_details(window, cx);
                        })),
                ),
            );

        modal_overlay("host-quick-details-modal", 520., card)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|desktop, _, window, cx| {
                    desktop.home.close_quick_details(window, cx);
                }),
            )
    }

    fn toolbar_more_menu(
        &self,
        actions: &[ToolbarMenuAction],
        cx: &mut Context<Desktop>,
    ) -> gpui::Deferred {
        let vi = theme::is_vi();
        let ring = focus_ring();
        let mut list = div()
            .id("home-toolbar-more-menu")
            .w(px(220.))
            .p_1()
            .rounded(px(theme::RADIUS_MD))
            .border_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface_elevated()))
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(2.));

        for (index, &menu_action) in actions.iter().enumerate() {
            if index > 0 && menu_action == ToolbarMenuAction::ImportSshConfig {
                list = list.child(div().h(px(1.)).my_1().bg(rgb(theme::border())));
            }
            let item_ring = ring.clone();
            let hover_bg = theme::selected();
            list = list.child(
                div()
                    .id(menu_action.id())
                    .tab_index(0)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(6.))
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .text_color(rgb(theme::text()))
                    .hover(move |style| style.bg(rgb(hover_bg)))
                    .focus(move |style| style.shadow(item_ring.clone()))
                    .on_click(cx.listener(move |desktop, _, window, cx| {
                        cx.stop_propagation();
                        desktop
                            .home
                            .execute_toolbar_menu_action(menu_action, window, cx);
                    }))
                    .on_key_down(cx.listener(
                        move |desktop, event: &gpui::KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                && !event.keystroke.modifiers.modified()
                            {
                                cx.stop_propagation();
                                window.prevent_default();
                                desktop
                                    .home
                                    .execute_toolbar_menu_action(menu_action, window, cx);
                            }
                        },
                    ))
                    .child(menu_action.icon().sized(14., theme::muted()))
                    .child(menu_action.label(vi)),
            );
        }

        deferred(
            anchored()
                .anchor(gpui::Corner::TopRight)
                .offset(gpui::point(px(0.), px(4.)))
                .snap_to_window_with_margin(px(8.))
                .child(list),
        )
        .with_priority(1)
    }

    fn execute_toolbar_menu_action(
        &mut self,
        menu_action: ToolbarMenuAction,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        self.toolbar_more_open = false;
        match menu_action {
            ToolbarMenuAction::Reload => self.reload(window, cx),
            ToolbarMenuAction::ImportSshConfig => self.import_ssh_config_preview(cx),
            ToolbarMenuAction::ImportJson => self.choose_metadata(true, cx),
            ToolbarMenuAction::ExportJson => self.choose_metadata(false, cx),
        }
        cx.notify();
    }

    fn host_context_menu(
        &self,
        host: &Host,
        anchor: Point<Pixels>,
        cx: &mut Context<Desktop>,
    ) -> Stateful<Div> {
        let vi = theme::is_vi();
        let is_prod = host.profile.environment == Environment::Production;
        let actions =
            contextual_host_actions(host, self.inventory_busy(), self.load == Load::Ready);
        let ring = focus_ring();
        let key = host_action_key(&host.id);

        let mut panel = div()
            .id(("home-host-context-menu", key))
            .w(px(236.))
            .p_1()
            .rounded(px(theme::RADIUS_MD))
            .border_1()
            .border_color(rgb(if is_prod {
                theme::prod()
            } else {
                theme::border()
            }))
            .bg(rgb(theme::surface_elevated()))
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(2.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_2()
                    .py(px(6.))
                    .mb(px(2.))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(ellipsis_text(
                        host.profile.name.clone(),
                        theme::text(),
                        12.,
                        FontWeight::SEMIBOLD,
                        false,
                    ))
                    .when(is_prod, |header| {
                        header.child(status_pill(
                            Some(ShellIcon::AlertTriangle),
                            "Prod",
                            theme::prod(),
                            theme::warning_bg(),
                            theme::prod(),
                        ))
                    }),
            );

        let mut saw_management = false;
        for &action_item in &actions {
            if action_item.is_management() && !saw_management {
                saw_management = true;
                panel = panel.child(div().h(px(1.)).my_1().bg(rgb(theme::border())));
            }
            let item_ring = ring.clone();
            let destructive = action_item.is_destructive();
            let text_color = if destructive {
                theme::status_danger()
            } else {
                theme::text()
            };
            let icon_color = if destructive {
                theme::status_danger()
            } else if action_item == HostAction::ToggleFavorite && host.favorite {
                theme::prod()
            } else {
                theme::muted()
            };
            let hover_bg = if destructive {
                theme::danger_bg()
            } else {
                theme::selected()
            };
            let host_clone = host.clone();
            panel = panel.child(
                div()
                    .id((action_item.id(), key))
                    .tab_index(0)
                    .when(action_item == HostAction::QuickDetails, |item| {
                        item.track_focus(&self.host_menu_details_focus)
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(6.))
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .text_color(rgb(text_color))
                    .hover(move |style| style.bg(rgb(hover_bg)))
                    .focus(move |style| style.shadow(item_ring.clone()))
                    .on_click(cx.listener(move |desktop, _, window, cx| {
                        cx.stop_propagation();
                        execute_host_action(desktop, &host_clone, action_item, window, cx);
                    }))
                    .child(host_action_icon(action_item, host).sized(14., icon_color))
                    .child(host_action_label(action_item, host, vi)),
            );
        }

        let positioned = anchored()
            .anchor(gpui::Corner::TopLeft)
            .position(anchor)
            .snap_to_window_with_margin(px(12.))
            .child(panel);

        div()
            .id("home-host-menu-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|desktop, _, window, cx| {
                    desktop.home.host_menu = None;
                    window.focus(&desktop.home.list_focus);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|desktop, _, window, cx| {
                    desktop.home.host_menu = None;
                    window.focus(&desktop.home.list_focus);
                    cx.notify();
                }),
            )
            .child(deferred(positioned).with_priority(2))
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
        let result = super::rdp_launch::endpoint(&host.profile.address, host.profile.port);
        let copied = result.is_ok();
        let message = match result {
            Ok(endpoint) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(endpoint));
                t("RDP endpoint copied.", "Đã sao chép địa chỉ RDP.")
            }
            Err(error) => error.message(),
        };
        self.rdp_notice = Some((host.id.clone(), host.revision, message));
        self.copy_feedback = copied.then(|| {
            cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1800))
                    .await;
                let _ = view.update(cx, |desktop, cx| {
                    if desktop
                        .home
                        .rdp_notice
                        .as_ref()
                        .is_some_and(|(_, _, text)| *text == message)
                    {
                        desktop.home.rdp_notice = None;
                        cx.notify();
                    }
                });
            })
        });
        cx.notify();
    }

    pub(super) fn launch_rdp(&mut self, id: &str, cx: &mut Context<Desktop>) {
        if self.load != Load::Ready {
            return;
        }
        let Some(host) = self.rdp_hosts().find(|host| host.id == id).cloned() else {
            return;
        };
        self.rdp_notice = super::rdp_launch::open(&host.profile.address, host.profile.port, cx)
            .err()
            .map(|e| (host.id, host.revision, e.message()));
        cx.notify();
    }

    fn inspector(&self, cx: &mut Context<Desktop>) -> Div {
        let panel = panel().flex_grow().flex_basis(px(240.)).min_w_0();
        if let Some(editor) = &self.note_editor {
            return notes_ui::view(panel, editor, cx);
        }
        if let Some(editor) = &self.editor {
            return self.editor_view(panel, editor, cx);
        }
        if let Some(host) = &self.deleting {
            return panel
                .child(heading(t("Delete host?", "Xóa máy chủ?")))
                .child(if theme::is_vi() {
                    format!(
                        "Xóa {} ({}:{}) khỏi danh sách máy chủ?",
                        host.profile.name, host.profile.address, host.profile.port
                    )
                } else {
                    format!(
                        "Delete {} ({}:{}) from this inventory?",
                        host.profile.name, host.profile.address, host.profile.port
                    )
                })
                .child(note(t(
                    "The local host note, if any, will also be removed.",
                    "Ghi chú cục bộ của máy chủ (nếu có) cũng sẽ bị xóa.",
                )))
                .children(self.error.map(field_error))
                .child(self.commit_buttons(
                    t("Delete host", "Xóa máy chủ"),
                    false,
                    cx,
                    |home, window, cx| {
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
                    },
                ));
        }
        let Some(host) = self.selected_host() else {
            return panel
                .child(heading(t("Host details", "Chi tiết máy chủ")))
                .child(note(t("Select a host", "Chọn một máy chủ")));
        };
        let profile = &host.profile;
        panel
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(t("Host details", "Chi tiết máy chủ")))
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
                    .items_center()
                    .gap_2()
                    .child(environment_badge(profile.environment))
                    .child(status_pill(
                        Some(match profile.protocol {
                            Protocol::Ssh => ShellIcon::Lock,
                            Protocol::Rdp => ShellIcon::Pc,
                        }),
                        profile.protocol.label(),
                        theme::muted(),
                        theme::muted_pill_bg(),
                        theme::border(),
                    )),
            )
            .child(
                div()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::bg()))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(key_value_row(
                        t("Address", "Địa chỉ"),
                        profile.address.clone(),
                        true,
                    ))
                    .child(key_value_row(
                        t("Port", "Cổng"),
                        profile.port.to_string(),
                        true,
                    ))
                    .when(!profile.tags.is_empty(), |box_el| {
                        box_el.child(key_value_row(t("Tags", "Thẻ"), profile.tags.clone(), false))
                    }),
            )
            .when(profile.environment == Environment::Production, |panel| {
                panel.child(callout_box(
                    ShellIcon::AlertTriangle,
                    theme::prod(),
                    theme::warning_bg(),
                    theme::prod(),
                    t("Production host", "Máy chủ Production"),
                    t(
                        "Double-check commands and transfers before acting on this host.",
                        "Kiểm tra kỹ lệnh và thao tác tệp trước khi thực hiện trên máy chủ này.",
                    ),
                ))
            })
            .when(profile.protocol == Protocol::Ssh, |panel| {
                panel.child(
                    note(t(
                        "SSH host-key verification is enforced before authentication.",
                        "Xác minh khóa máy chủ SSH luôn bắt buộc trước khi xác thực.",
                    ))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::bg())),
                )
            })
            .when(profile.protocol == Protocol::Ssh, |panel| {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                {
                    let host = host.clone();
                    panel.child(
                        button("open-ssh", t("Connect SSH", "Kết nối SSH"), true).on_click(
                            cx.listener(move |desktop, _, window, cx| {
                                desktop.connect_host(&host, window, cx);
                            }),
                        ),
                    )
                }
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                panel.child(note(t(
                    "SSH terminal is unavailable on this platform.",
                    "Terminal SSH không khả dụng trên nền tảng này.",
                )))
            })
            .when(
                profile.protocol == Protocol::Rdp && self.load == Load::Ready,
                |panel| {
                    panel
                        .when(cfg!(target_os = "macos"), |panel| {
                            panel.child(action(
                                "launch-rdp",
                                t("Connect", "Kết nối"),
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
                            t("Copy endpoint", "Sao chép địa chỉ"),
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
            .when(profile.protocol == Protocol::Ssh, |panel| {
                panel
                    .child({
                        let host = host.clone();
                        button(
                            "open-files-sftp",
                            t("Open in Files (SFTP)", "Mở trong Tệp (SFTP)"),
                            false,
                        )
                        .on_click(cx.listener(
                            move |desktop, _, window, cx| {
                                execute_host_action(
                                    desktop,
                                    &host,
                                    HostAction::OpenFilesSftp,
                                    window,
                                    cx,
                                );
                            },
                        ))
                    })
                    .child({
                        let host = host.clone();
                        button("add-host-tunnel", t("Add Tunnel", "Tạo đường hầm"), false).on_click(
                            cx.listener(move |desktop, _, window, cx| {
                                execute_host_action(
                                    desktop,
                                    &host,
                                    HostAction::AddTunnel,
                                    window,
                                    cx,
                                );
                            }),
                        )
                    })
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
                                t("Remove star", "Bỏ sao")
                            } else {
                                t("Star host", "Gắn sao")
                            },
                            host.favorite,
                            cx,
                            {
                                let id = host.id.clone();
                                let favorite = !host.favorite;
                                move |home, window, cx| home.set_favorite(&id, favorite, window, cx)
                            },
                        ))
                        .child({
                            let id = host.id.clone();
                            action(
                                "open-host-note",
                                t("Host note", "Ghi chú máy chủ"),
                                false,
                                cx,
                                move |home, window, cx| home.open_note(&id, window, cx),
                            )
                        })
                        .child(action(
                            "edit-host",
                            t("Edit host", "Sửa máy chủ"),
                            false,
                            cx,
                            |home, window, cx| {
                                home.open_editor(true, window, cx);
                            },
                        ))
                        .child(action(
                            "confirm-delete-host",
                            t("Delete host", "Xóa máy chủ"),
                            false,
                            cx,
                            {
                                let id = host.id.clone();
                                move |home, window, _| {
                                    home.request_delete_host(&id, window);
                                }
                            },
                        )),
                )
            })
    }

    fn editor_view(&self, panel: Div, editor: &Editor, cx: &mut Context<Desktop>) -> Div {
        if self.saving {
            return panel.child(heading(t("Saving host…", "Đang lưu máy chủ…")));
        }
        let title = if editor.target.is_some() {
            if editor.from_library {
                t("Edit PC", "Sửa máy tính từ xa")
            } else {
                t("Edit host", "Sửa máy chủ")
            }
        } else if editor.from_library {
            t("Add PC", "Thêm máy tính từ xa")
        } else {
            t("Add host", "Thêm máy chủ")
        };

        let section_button = |section: EditorSection,
                              id: &'static str,
                              icon: ShellIcon,
                              label: &'static str,
                              cx: &mut Context<Desktop>| {
            let active = editor.section == section;
            let ring = focus_ring();
            div()
                .id(id)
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
                .focus(move |style| style.shadow(ring.clone()))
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

        let [
            name_input,
            addr_input,
            port_input,
            tags_input,
            proxy,
            identity,
        ] = &editor.fields;

        let pc = editor.protocol == Protocol::Rdp;
        let name_field = || {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(if pc {
                    t("Friendly name (optional)", "Tên gợi nhớ (tùy chọn)")
                } else {
                    t("Name", "Tên")
                })
                .child(name_input.clone())
        };
        let section_body = match editor.section {
            EditorSection::Host => div()
                .flex()
                .flex_col()
                .gap_3()
                .when(!editor.from_library, |form| form.child(name_field()))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(if pc { t("PC name or IP address", "Tên máy tính hoặc địa chỉ IP") } else { t("Address", "Địa chỉ") })
                        .child(addr_input.clone())
                        .child(
                            note(if pc { t("A port in PC:port or [IPv6]:port overrides the Port field.", "Cổng trong tên-máy:cổng hoặc [IPv6]:cổng được ưu tiên hơn ô Cổng.") } else { t(
                                "Hostname or IP only · no URL, username, or port",
                                "Chỉ tên miền hoặc IP · không gồm URL, tài khoản hoặc cổng",
                            ) })
                            .text_size(px(11.)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(t("Port", "Cổng"))
                        .child(div().w(px(110.)).child(port_input.clone())),
                )
                .when(editor.from_library, |form| form.child(name_field()))
                .when(!editor.from_library, |form| {
                    form.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .items_center()
                            .child(note(t("Protocol", "Giao thức")).text_size(px(12.)))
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
                        .child(note(t("Environment", "Môi trường")).text_size(px(12.)))
                        .children(Environment::ALL.into_iter().map(|environment| {
                            let dot = match environment {
                                Environment::Production => theme::prod(),
                                Environment::Staging => theme::accent(),
                                Environment::Development => theme::muted(),
                            };
                            let active = editor.environment == environment;
                            action(
                                environment.label(),
                                environment.display_label(),
                                active,
                                cx,
                                move |home, _, _| {
                                    if let Some(editor) = &mut home.editor {
                                        editor.environment = environment;
                                        editor.discard_confirm = false;
                                    }
                                },
                            )
                            .gap(px(6.))
                            .child(
                                div()
                                    .size(px(7.))
                                    .rounded(px(999.))
                                    .bg(rgb(if active {
                                        theme::button_selected_fg()
                                    } else {
                                        dot
                                    })),
                            )
                        })),
                ),
            EditorSection::Authentication if pc => div().child(callout_box(
                ShellIcon::Lock, theme::accent(), theme::info_bg(), theme::border(),
                t("Windows account", "Tài khoản Windows"),
                t("Verify the PC certificate before signing in. Your password is used only for that session.", "Xác minh chứng chỉ máy tính trước khi đăng nhập. Mật khẩu chỉ dùng cho phiên này."),
            )),
            EditorSection::Authentication => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(callout_box(
                    ShellIcon::Lock,
                    theme::accent(),
                    theme::info_bg(),
                    theme::border(),
                    t(
                        "Authentication happens when you connect",
                        "Xác thực diễn ra khi bạn kết nối",
                    ),
                    t(
                        "Save this host first, then open its SSH terminal to enter a username and choose SSH agent or a one-shot password.",
                        "Lưu máy chủ này trước, sau đó mở terminal SSH để nhập tên đăng nhập và chọn SSH agent hoặc mật khẩu dùng một lần.",
                    ),
                ))
                .child(
                    div()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border_subtle()))
                        .bg(rgb(theme::bg()))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(key_value_row(
                            t("Username", "Tên đăng nhập"),
                            t("Entered before connecting", "Nhập trước khi kết nối"),
                            false,
                        ))
                        .child(key_value_row(
                            t("Auth method", "Phương thức xác thực"),
                            t(
                                "SSH agent or one-shot password",
                                "SSH agent hoặc mật khẩu dùng một lần",
                            ),
                            false,
                        ))
                        .child(key_value_row(
                            t("Saved secrets", "Bí mật lưu trữ"),
                            t(
                                "Never stored in the host profile",
                                "Không bao giờ lưu trong hồ sơ máy chủ",
                            ),
                            false,
                        )),
                ),
            EditorSection::Advanced => {
                let picker_field = identity.clone();
                let field_error_msg = |index| {
                    editor
                        .option_error
                        .filter(|(field, _)| *field == index)
                        .map(|(_, message)| message)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(editor.protocol == Protocol::Ssh, |form| {
                        form.child(form_field(
                            t("ProxyJump (optional)", "ProxyJump (tùy chọn)"),
                            proxy.clone(),
                            Some(t(
                                "Hop without a username uses the destination login. All hops require SSH agent.",
                                "Hop không có tên đăng nhập sẽ dùng tên đăng nhập máy đích. Mọi hop cần SSH agent.",
                            )),
                            field_error_msg(4),
                        ))
                        .child(form_field(
                            t("SSH key file (optional)", "Tệp khóa SSH (tùy chọn)"),
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(div().flex_1().min_w(px(180.)).child(identity.clone()))
                                .child(
                                    button("choose-ssh-key", t("Choose file…", "Chọn tệp…"), false)
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            Editor::choose_key(picker_field.clone(), cx)
                                        })),
                                ),
                            None::<&'static str>,
                            field_error_msg(5),
                        ))
                        .child(form_field(
                            t("SSH keepalive", "SSH keepalive"),
                            div().flex().flex_wrap().gap_2().children(
                                Keepalive::ALL.map(|keepalive| {
                                    let id = match keepalive {
                                        Keepalive::Standard => "ssh-keepalive-standard",
                                        Keepalive::Relaxed => "ssh-keepalive-relaxed",
                                        Keepalive::Off => "ssh-keepalive-off",
                                    };
                                    button(id, keepalive_label(keepalive), editor.keepalive == keepalive)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(editor) = this.home.editor.as_mut().filter(|editor| editor.protocol == Protocol::Ssh) {
                                                editor.keepalive = keepalive;
                                                editor.discard_confirm = false;
                                                cx.notify();
                                            }
                                        }))
                                }),
                            ),
                            Some(t(
                                "Encrypted probes help detect an unresponsive destination. Off disables SSH probes, not system TCP keepalive. Retry manually after a disconnect; input is never replayed.",
                                "Gói tin kiểm tra mã hóa giúp phát hiện máy đích mất phản hồi. Tắt chỉ tắt kiểm tra SSH, không tắt TCP keepalive của hệ thống. Hãy kết nối lại thủ công khi bị ngắt; không phát lại lệnh.",
                            )),
                            None::<&str>,
                        ))
                    })
                    .child(form_field(t("Tags", "Thẻ"), tags_input.clone(), None::<&str>, None::<&str>))
                .child(if pc { callout_box(
                    ShellIcon::Pc, theme::accent(), theme::info_bg(), theme::border(),
                    t("Display and devices", "Màn hình và thiết bị"),
                    t("Choose a resolution at sign-in. Audio, text clipboard and read-only folder sharing are opt-in for each session.", "Chọn độ phân giải khi đăng nhập. Bạn có thể bật âm thanh, bảng nhớ văn bản và chia sẻ thư mục chỉ đọc cho từng phiên."),
                ) } else { callout_box(
                    ShellIcon::ShieldAlert,
                    theme::status_success(),
                    theme::success_bg(),
                    theme::border(),
                    t("Strict host-key verification", "Xác minh khóa máy chủ nghiêm ngặt"),
                    t(
                        "Unknown or changed SSH host keys are always verified before authentication.",
                        "Khóa máy chủ SSH lạ hoặc thay đổi luôn được kiểm tra trước khi xác thực.",
                    ),
                ) })
            }
        };

        let commit_label = if editor.from_library && editor.target.is_some() {
            t("Save PC", "Lưu máy tính")
        } else if editor.from_library {
            t("Add PC", "Thêm máy tính")
        } else if editor.target.is_some() {
            t("Save host", "Lưu máy chủ")
        } else {
            t("Add host", "Thêm máy chủ")
        };

        let subtitle = if editor.imported_rdp {
            t(
                "Review the .rdp address and port. Add PC saves a new profile without connecting.",
                "Kiểm tra địa chỉ và cổng từ tệp .rdp. Thêm máy tính chỉ lưu hồ sơ mới, không kết nối.",
            )
        } else if editor.from_library {
            t(
                "Save this PC to your remote desktops.",
                "Lưu máy tính này vào danh sách máy tính từ xa.",
            )
        } else {
            t(
                "Save the endpoint once. Username and authentication are requested when you connect.",
                "Lưu địa chỉ máy chủ một lần. Tài khoản và xác thực sẽ được hỏi khi kết nối.",
            )
        };

        panel
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(heading(title))
                            .child(
                                button("editor-esc", "Esc", false)
                                    .min_h(px(24.))
                                    .py_0()
                                    .on_click(cx.listener(|desktop, _, window, cx| {
                                        if desktop.home.dismiss_overlay(window, cx)
                                            == DismissOutcome::ReturnToLibrary
                                        {
                                            desktop.select(super::Tab::Library, window, cx);
                                        }
                                    })),
                            ),
                    )
                    .child(note(subtitle)),
            )
            .child(
                div()
                    .id("home-editor-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pr_1()
                    .child(EditorBodyLayout {
                        tabs: vec![
                            section_button(
                                EditorSection::Host,
                                "editor-section-host",
                                if pc { ShellIcon::Pc } else { ShellIcon::Server },
                                if pc { t("General", "Chung") } else { t("Host", "Máy chủ") },
                                cx,
                            ),
                            section_button(
                                EditorSection::Authentication,
                                "editor-section-auth",
                                ShellIcon::Key,
                                if pc { t("Account", "Tài khoản") } else { t("Authentication", "Xác thực") },
                                cx,
                            ),
                            section_button(
                                EditorSection::Advanced,
                                "editor-section-advanced",
                                ShellIcon::Settings,
                                t("Advanced", "Nâng cao"),
                                cx,
                            ),
                        ],
                        body: section_body,
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(editor.discard_confirm, |footer| {
                        footer.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .p_3()
                                .rounded_md()
                                .border_1()
                                .border_color(rgb(theme::prod()))
                                .bg(rgb(theme::warning_bg()))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::prod()))
                                        .child(ShellIcon::AlertTriangle.sized(15., theme::prod()))
                                        .child(t(
                                            "Discard unsaved changes?",
                                            "Bỏ các thay đổi chưa lưu?",
                                        )),
                                )
                                .child(
                                    note(t(
                                        "You edited this host form. Stay to keep editing, or discard your unsaved changes.",
                                        "Bạn đã chỉnh sửa biểu mẫu này. Ở lại để tiếp tục sửa hoặc bỏ các thay đổi chưa lưu.",
                                    ))
                                    .text_color(rgb(theme::text())),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(
                                            button(
                                                "editor-keep-editing",
                                                t("Keep editing", "Tiếp tục sửa"),
                                                false,
                                            )
                                            .on_click(cx.listener(|desktop, _, window, cx| {
                                                if let Some(editor) = &mut desktop.home.editor {
                                                    editor.discard_confirm = false;
                                                    let focus =
                                                        editor.fields[0].read(cx).focus.clone();
                                                    window.focus(&focus);
                                                    cx.notify();
                                                }
                                            })),
                                        )
                                        .child(
                                            button(
                                                "editor-discard-confirm",
                                                t("Discard changes", "Bỏ thay đổi"),
                                                false,
                                            )
                                            .border_color(rgb(theme::prod()))
                                            .text_color(rgb(theme::prod()))
                                            .on_click(cx.listener(|desktop, _, window, cx| {
                                                if desktop.home.discard_editor_changes(window, cx)
                                                    == DismissOutcome::ReturnToLibrary
                                                {
                                                    desktop.select(super::Tab::Library, window, cx);
                                                }
                                            })),
                                        ),
                                ),
                        )
                    })
                    .children(self.error.map(field_error))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(theme::border_subtle()))
                            .child(self.commit_buttons(commit_label, true, cx, |home, window, cx| {
                                if let Some(editor) = &home.editor {
                                    match editor.change(cx) {
                                        Ok(change) => match editor.options(cx) {
                                            Ok(options) => home.persist_with_options(
                                                change,
                                                Some(options),
                                                window,
                                                cx,
                                            ),
                                            Err(error) => {
                                                if let Some(editor) = home.editor.as_mut() {
                                                    editor.section = EditorSection::Advanced;
                                                    editor.option_error = Some(error);
                                                }
                                            }
                                        },
                                        Err(error) => home.error = Some(error),
                                    }
                                }
                            })),
                    ),
            )
    }

    fn commit_buttons(
        &self,
        label: &'static str,
        primary: bool,
        cx: &mut Context<Desktop>,
        commit: impl Fn(&mut Screen, &mut Window, &mut Context<Desktop>) + 'static,
    ) -> Div {
        if self.saving {
            return note(t("Saving…", "Đang lưu…"));
        }
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                button("cancel-host-change", t("Cancel", "Hủy"), false)
                    .on_click(cx.listener(|desktop, _, window, cx| {
                        if desktop.home.dismiss_overlay(window, cx)
                            == DismissOutcome::ReturnToLibrary
                        {
                            desktop.select(super::Tab::Library, window, cx);
                        }
                    }))
                    .when(self.deleting.is_some(), |cancel| {
                        cancel.track_focus(&self.cancel_delete)
                    }),
            )
            .child(action("save-host-change", label, primary, cx, commit))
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

fn editor_surface(card: Div) -> Stateful<Div> {
    div()
        .id("home-editor-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .child(
            card.flex_initial()
                .flex_basis(gpui::Length::Auto)
                .w_full()
                .max_w(px(720.))
                .max_h_full()
                .overflow_hidden(),
        )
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
        .border_color(rgb(theme::border_subtle()))
        .bg(rgb(theme::surface()))
}

#[derive(gpui::IntoElement)]
struct EditorBodyLayout {
    tabs: Vec<Stateful<Div>>,
    body: Div,
}

impl RenderOnce for EditorBodyLayout {
    fn render(self, window: &mut Window, _: &mut gpui::App) -> impl IntoElement {
        if window.viewport_size().width >= px(640.) {
            div()
                .w_full()
                .flex()
                .gap_3()
                .child(
                    div()
                        .w(px(148.))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .pr_2()
                        .border_r_1()
                        .border_color(rgb(theme::border_subtle()))
                        .children(self.tabs),
                )
                .child(div().flex_1().min_w_0().child(self.body))
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .pb_2()
                        .border_b_1()
                        .border_color(rgb(theme::border_subtle()))
                        .children(self.tabs),
                )
                .child(div().w_full().min_w_0().child(self.body))
        }
    }
}

fn note(text: impl Into<gpui::SharedString>) -> Div {
    div().text_color(rgb(theme::muted())).child(text.into())
}

fn columns() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(ROW_GAP))
        .min_h(px(36.))
        .px(px(ROW_PADDING))
}

use inventory::{
    ENV_COLUMN_WIDTH, PROTOCOL_COLUMN_WIDTH, ROW_ACTION_WIDTH, ROW_GAP, ROW_PADDING, STAR_WIDTH,
};

fn list_header(condensed: bool) -> Div {
    let header = columns()
        .flex_shrink_0()
        .bg(rgb(theme::surface_elevated()))
        .border_b_1()
        .border_color(rgb(theme::border()))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(theme::muted()));
    if condensed {
        header.child(t(
            "Hosts · Environment · Protocol · Actions",
            "Máy chủ · Môi trường · Giao thức · Hành động",
        ))
    } else {
        header
            .child(div().w(px(STAR_WIDTH)).text_center().child("★"))
            .child(div().flex_1().min_w_0().child(t("Name", "Tên")))
            .child(div().flex_1().min_w_0().child(t("Address", "Địa chỉ")))
            .child(
                div()
                    .w(px(ENV_COLUMN_WIDTH))
                    .flex_shrink_0()
                    .child(t("Environment", "Môi trường")),
            )
            .child(
                div()
                    .w(px(PROTOCOL_COLUMN_WIDTH))
                    .flex_shrink_0()
                    .child(t("Protocol", "Giao thức")),
            )
            .child(
                div()
                    .w(px(ROW_ACTION_WIDTH))
                    .flex_shrink_0()
                    .text_right()
                    .child(t("Actions", "Hành động")),
            )
    }
}

fn host_action_key(id: &str) -> u64 {
    id.bytes().fold(1469598103934665603u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(1099511628211)
    })
}

fn execute_host_action(
    desktop: &mut Desktop,
    host: &Host,
    action: HostAction,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) {
    let from_menu = desktop.home.host_menu.is_some();
    desktop.home.close_menus();
    if from_menu {
        window.focus(&desktop.home.list_focus);
    }
    match action {
        HostAction::Connect => desktop.connect_host(host, window, cx),
        HostAction::ConnectionOptions => {
            desktop.open_ssh(host, window, cx);
        }
        HostAction::OpenFilesSftp => desktop.open_files_for_host(host, window, cx),
        HostAction::AddTunnel => desktop.open_tunnel_for_host(host, window, cx),
        HostAction::CopyRdpEndpoint => desktop.home.copy_pc_endpoint(&host.id, cx),
        HostAction::QuickDetails => desktop.home.open_quick_details(&host.id, window, cx),
        HostAction::Note => desktop.home.open_note(&host.id, window, cx),
        HostAction::ToggleFavorite => desktop.home.toggle_favorite(&host.id, window, cx),
        HostAction::Edit => desktop.home.edit_host(&host.id, window, cx),
        HostAction::Delete => {
            desktop.home.request_delete_host(&host.id, window);
            cx.notify();
        }
    }
}

fn open_host_context_menu(
    desktop: &mut Desktop,
    id: &str,
    anchor: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) {
    if desktop
        .home
        .hosts
        .iter()
        .any(|host| host.id == id && desktop.home.matches_inventory(host))
    {
        desktop.home.toolbar_more_open = false;
        desktop.home.selected = Some(id.to_owned());
        desktop.home.host_menu = Some(HostMenu {
            host_id: id.to_owned(),
            anchor,
        });
        if desktop.home.load == Load::Ready {
            window.focus(&desktop.home.host_menu_details_focus);
        }
        cx.notify();
    }
}

fn host_actions_bar(
    host: &Host,
    selected: bool,
    menu_open: bool,
    row_layout: bool,
    cx: &mut Context<Desktop>,
) -> Div {
    let id = host.id.clone();
    let key = host_action_key(&id);
    let host_for_connect = host.clone();
    let primary_label = match host.profile.protocol {
        Protocol::Ssh => t("Connect", "Kết nối"),
        Protocol::Rdp => t("Open RDP", "Mở RDP"),
    };
    let primary = button(
        if row_layout {
            "row-connect"
        } else {
            "host-connect"
        },
        primary_label,
        selected,
    )
    .id((
        if row_layout {
            "row-connect"
        } else {
            "host-connect"
        },
        key,
    ))
    .min_h(px(26.))
    .h(px(26.))
    .px(px(10.))
    .py_0()
    .text_size(px(12.))
    .on_click(cx.listener(move |desktop, _, window, cx| {
        cx.stop_propagation();
        execute_host_action(desktop, &host_for_connect, HostAction::Connect, window, cx);
    }));
    let primary = primary.when(!selected, |button| {
        button.group_hover("host-list-item", |style| {
            style
                .bg(rgb(theme::selected()))
                .border_color(rgb(theme::accent()))
        })
    });

    let more_label = t("Host actions", "Thao tác máy chủ");
    let more_btn = button(
        if row_layout { "row-more" } else { "host-more" },
        t("More", "Khác"),
        menu_open,
    )
    .id((if row_layout { "row-more" } else { "host-more" }, key))
    .min_h(px(26.))
    .h(px(26.))
    .px_2()
    .py_0()
    .tooltip(move |_, cx| text_tooltip(more_label, cx))
    .on_click(
        cx.listener(move |desktop, event: &gpui::ClickEvent, window, cx| {
            cx.stop_propagation();
            open_host_context_menu(desktop, &id, event.position(), window, cx);
        }),
    );

    let bar = div()
        .flex()
        .items_center()
        .gap_1()
        .child(primary)
        .child(more_btn);
    if row_layout {
        bar.w(px(ROW_ACTION_WIDTH)).flex_shrink_0().justify_end()
    } else {
        bar.justify_between()
    }
}

fn host_row(
    host: &Host,
    selected: bool,
    editing: bool,
    layout: inventory::Layout,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let id = host.id.clone();
    let star_id = host.id.clone();
    let key = host_action_key(&id);
    let host_for_dblclick = host.clone();
    let profile = &host.profile;
    let is_prod = profile.environment == Environment::Production;
    let protocol_pill = status_pill(
        Some(match profile.protocol {
            Protocol::Ssh => ShellIcon::Lock,
            Protocol::Rdp => ShellIcon::Pc,
        }),
        profile.protocol.label(),
        theme::muted(),
        theme::muted_pill_bg(),
        theme::border(),
    );
    let base_bg = if selected {
        theme::selected()
    } else if is_prod {
        theme::prod_row_bg()
    } else {
        theme::surface()
    };
    let hover_bg = if selected {
        theme::selected()
    } else if is_prod {
        theme::warning_bg()
    } else {
        theme::surface_elevated()
    };
    let ring = focus_ring();

    let star = div()
        .id(("row-star", key))
        .tab_index(0)
        .cursor_pointer()
        .w(px(STAR_WIDTH))
        .h(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .flex_shrink_0()
        .text_color(rgb(if host.favorite {
            theme::prod()
        } else {
            theme::muted()
        }))
        .focus({
            let ring = ring.clone();
            move |style| style.shadow(ring.clone())
        })
        .on_click(cx.listener(move |desktop, _, window, cx| {
            cx.stop_propagation();
            desktop.home.toggle_favorite(&star_id, window, cx);
        }))
        .child(if host.favorite { "★" } else { "☆" });
    let name = {
        let full_name = profile.name.clone();
        div()
            .id(("row-name", key))
            .flex_1()
            .min_w_0()
            .tooltip(move |_, cx| text_tooltip(full_name.clone(), cx))
            .child(ellipsis_text(
                profile.name.clone(),
                theme::text(),
                13.,
                if is_prod {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                false,
            ))
    };
    let address = {
        let full_addr = inventory::endpoint_label(&profile.address, profile.port);
        let tooltip_addr = full_addr.clone();
        div()
            .id(("row-addr", key))
            .flex_1()
            .min_w_0()
            .tooltip(move |_, cx| text_tooltip(tooltip_addr.clone(), cx))
            .child(ellipsis_text(
                full_addr,
                theme::muted(),
                12.,
                FontWeight::NORMAL,
                true,
            ))
    };
    let environment = div()
        .w(px(ENV_COLUMN_WIDTH))
        .flex_shrink_0()
        .child(environment_badge(profile.environment));
    let protocol = div()
        .w(px(PROTOCOL_COLUMN_WIDTH))
        .flex_shrink_0()
        .child(protocol_pill);
    let actions = host_actions_bar(host, selected, false, true, cx);

    div()
        .flex()
        .px(px(ROW_PADDING))
        .gap(px(ROW_GAP))
        .group("host-list-item")
        .id(gpui::SharedString::from(id.clone()))
        .relative()
        .h(px(layout.row_height()))
        .w_full()
        .min_w_0()
        .border_t_1()
        .border_color(rgb(if selected {
            theme::accent()
        } else {
            theme::border()
        }))
        .bg(rgb(base_bg))
        .when(is_prod, |row| {
            row.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.))
                    .bg(rgb(theme::prod())),
            )
        })
        .map(|row| {
            if layout.condensed {
                row.flex_col()
                    .justify_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(ROW_GAP))
                            .min_w_0()
                            .child(star)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(name.flex_initial().w_full())
                                    .child(address.flex_initial().w_full()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(ROW_GAP))
                            .child(environment)
                            .child(protocol)
                            .child(div().flex_1())
                            .child(actions),
                    )
            } else {
                row.items_center()
                    .child(star)
                    .child(name)
                    .child(address)
                    .child(environment)
                    .child(protocol)
                    .child(actions)
            }
        })
        .when(!editing, |row| {
            let right_id = id.clone();
            row.cursor_pointer()
                .hover(move |style| style.bg(rgb(hover_bg)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |desktop, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        open_host_context_menu(desktop, &right_id, event.position, window, cx);
                    }),
                )
                .on_click(
                    cx.listener(move |desktop, event: &gpui::ClickEvent, window, cx| {
                        if desktop
                            .home
                            .hosts
                            .iter()
                            .any(|host| host.id == id && desktop.home.matches_inventory(host))
                        {
                            desktop.home.close_menus();
                            desktop.home.selected = Some(id.clone());
                            window.focus(&desktop.home.list_focus);
                            if event.click_count() >= 2 {
                                desktop.connect_host(&host_for_dblclick, window, cx);
                            } else {
                                cx.notify();
                            }
                        }
                    }),
                )
        })
}

fn host_card(
    host: &Host,
    selected: bool,
    editing: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let id = host.id.clone();
    let star_id = host.id.clone();
    let key = host_action_key(&id);
    let host_for_dblclick = host.clone();
    let profile = &host.profile;
    let is_prod = profile.environment == Environment::Production;
    let base_bg = if selected {
        theme::selected()
    } else {
        theme::surface()
    };
    let card_hover = if selected {
        theme::selected()
    } else {
        theme::surface_elevated()
    };
    let star_ring = focus_ring();
    let full_name = profile.name.clone();
    let full_addr = inventory::endpoint_label(&profile.address, profile.port);
    let tooltip_addr = full_addr.clone();
    div()
        .id(gpui::SharedString::from(format!("card-{id}")))
        .group("host-list-item")
        .relative()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(if selected {
            theme::accent()
        } else {
            theme::border_subtle()
        }))
        .bg(rgb(base_bg))
        .when(is_prod, |card| {
            card.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.))
                    .bg(rgb(theme::prod())),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .id(("card-name", key))
                        .flex_1()
                        .min_w_0()
                        .tooltip(move |_, cx| text_tooltip(full_name.clone(), cx))
                        .child(ellipsis_text(
                            profile.name.clone(),
                            theme::text(),
                            13.,
                            FontWeight::SEMIBOLD,
                            false,
                        )),
                )
                .child(
                    div()
                        .id(("card-star", key))
                        .tab_index(0)
                        .cursor_pointer()
                        .flex_shrink_0()
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .text_color(rgb(if host.favorite {
                            theme::prod()
                        } else {
                            theme::muted()
                        }))
                        .focus(move |style| style.shadow(star_ring.clone()))
                        .on_click(cx.listener(move |desktop, _, window, cx| {
                            cx.stop_propagation();
                            desktop.home.toggle_favorite(&star_id, window, cx);
                        }))
                        .child(if host.favorite { "★" } else { "☆" }),
                ),
        )
        .child(
            div()
                .id(("card-addr", key))
                .w_full()
                .min_w_0()
                .tooltip(move |_, cx| text_tooltip(tooltip_addr.clone(), cx))
                .child(ellipsis_text(
                    full_addr,
                    theme::muted(),
                    12.,
                    FontWeight::NORMAL,
                    true,
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(environment_badge(profile.environment))
                .child(status_pill(
                    Some(match profile.protocol {
                        Protocol::Ssh => ShellIcon::Lock,
                        Protocol::Rdp => ShellIcon::Pc,
                    }),
                    profile.protocol.label(),
                    theme::muted(),
                    theme::muted_pill_bg(),
                    theme::border(),
                )),
        )
        .child(host_actions_bar(host, selected, false, false, cx))
        .when(!editing, |card| {
            let right_id = id.clone();
            card.cursor_pointer()
                .hover(move |style| style.bg(rgb(card_hover)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |desktop, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        open_host_context_menu(desktop, &right_id, event.position, window, cx);
                    }),
                )
                .on_click(
                    cx.listener(move |desktop, event: &gpui::ClickEvent, window, cx| {
                        if desktop
                            .home
                            .hosts
                            .iter()
                            .any(|host| host.id == id && desktop.home.matches_inventory(host))
                        {
                            desktop.home.close_menus();
                            desktop.home.selected = Some(id.clone());
                            window.focus(&desktop.home.list_focus);
                            if event.click_count() >= 2 {
                                desktop.connect_host(&host_for_dblclick, window, cx);
                            } else {
                                cx.notify();
                            }
                        }
                    }),
                )
        })
}

fn environment_badge(environment: Environment) -> Div {
    let (icon, background, foreground, border) = match environment {
        Environment::Development => (
            None,
            theme::muted_pill_bg(),
            theme::muted(),
            theme::border(),
        ),
        Environment::Staging => (
            None,
            theme::info_bg(),
            theme::cyan_accent(),
            theme::border(),
        ),
        Environment::Production => (
            Some(ShellIcon::AlertTriangle),
            theme::warning_bg(),
            theme::prod(),
            theme::prod(),
        ),
    };
    status_pill(
        icon,
        environment.display_label(),
        foreground,
        background,
        border,
    )
}

struct SshImportModalState {
    entries: Option<Vec<workspace_core::ssh_config::SshConfigEntry>>,
    selected: Vec<bool>,
    modal_error: Option<String>,
    notice: Option<String>,
}

fn fnv1a_64(seed: u64, parts: &[&str]) -> u64 {
    let mut hash = seed;
    for part in parts {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x1000_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash
}

fn deterministic_ssh_import_id(name: &str, address: &str, port: u16) -> String {
    let name_norm = name.trim().to_ascii_lowercase();
    let addr_norm = address.trim().to_ascii_lowercase();
    let port_str = port.to_string();
    let parts = [name_norm.as_str(), addr_norm.as_str(), port_str.as_str()];
    let hi = fnv1a_64(0xcbf2_9ce4_8422_2325, &parts);
    let lo = fnv1a_64(0xaf63_dc4c_8601_ec8c, &parts);
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&hi.to_be_bytes());
    bytes[8..].copy_from_slice(&lo.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

fn find_existing_ssh_host<'a>(
    hosts: &'a [Host],
    entry: &workspace_core::ssh_config::SshConfigEntry,
) -> Option<&'a Host> {
    let target_id = deterministic_ssh_import_id(&entry.host, &entry.hostname, entry.port);
    let target_name = entry.host.trim();
    let target_addr = entry.hostname.trim();
    hosts.iter().find(|host| {
        host.id == target_id
            || (host.profile.protocol == Protocol::Ssh
                && host.profile.port == entry.port
                && host.profile.address.eq_ignore_ascii_case(target_addr)
                && host.profile.name.eq_ignore_ascii_case(target_name))
    })
}

fn import_warning(warning: workspace_core::ssh_config::ImportWarning) -> &'static str {
    use workspace_core::ssh_config::ImportWarning::*;
    match warning {
        MultipleIdentityFiles => t(
            "Multiple IdentityFile entries are not supported.",
            "Không hỗ trợ nhiều mục IdentityFile.",
        ),
        IdentityPath => t(
            "Unsupported IdentityFile path or token (for example %h).",
            "Không hỗ trợ đường dẫn hoặc token IdentityFile (ví dụ %h).",
        ),
        ProxySyntax => t(
            "Unsupported ProxyJump syntax.",
            "Cú pháp ProxyJump không được hỗ trợ.",
        ),
        ProxyAlias => t(
            "This ProxyJump alias depends on rules that cannot be imported safely; add the host with the bastion's actual address.",
            "Bí danh ProxyJump này phụ thuộc vào quy tắc không thể nhập an toàn; hãy thêm máy chủ với địa chỉ thật của bastion.",
        ),
        ProxyCommand => t(
            "ProxyCommand is not supported.",
            "Không hỗ trợ ProxyCommand.",
        ),
        Context => t(
            "Shared rules (Include, Match, Host *), which may add a bastion or key, are NOT imported. Check this host after importing.",
            "Quy tắc dùng chung (Include, Match, Host *), có thể gồm bastion hoặc khóa, KHÔNG được nhập. Hãy kiểm tra lại máy chủ sau khi nhập.",
        ),
    }
}

fn blocks_import(warning: workspace_core::ssh_config::ImportWarning) -> bool {
    warning != workspace_core::ssh_config::ImportWarning::Context
}

fn ssh_import_profile(entry: &workspace_core::ssh_config::SshConfigEntry) -> Profile {
    Profile {
        name: entry.host.clone(),
        address: entry.hostname.clone(),
        port: entry.port,
        protocol: Protocol::Ssh,
        environment: Environment::Development,
        tags: String::new(),
    }
}

fn ssh_import_options(
    entry: &workspace_core::ssh_config::SshConfigEntry,
) -> Result<ConnectionOptions, &'static str> {
    if let Some(warning) = entry.warning.filter(|warning| blocks_import(*warning)) {
        return Err(import_warning(warning));
    }
    let identity_path = entry
        .identity_file
        .as_deref()
        .map(|path| -> Result<std::path::PathBuf, &'static str> {
            if let Some(relative) = path.strip_prefix("~/") {
                Ok(dirs::home_dir()
                    .ok_or("Could not locate the home directory for IdentityFile.")?
                    .join(relative))
            } else {
                Ok(path.into())
            }
        })
        .transpose()?;
    Ok(ConnectionOptions {
        identity_path,
        proxy_jump: entry.proxy_jump.clone(),
        keepalive: Keepalive::default(),
    })
}

fn execute_ssh_config_import(
    path: &Path,
    entries: &[workspace_core::ssh_config::SshConfigEntry],
    selected: &[bool],
    existing_hosts: &[Host],
) -> Result<(Vec<Host>, store::ImportResult), &'static str> {
    let mut rows = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut intra_batch_skipped = 0usize;
    for (index, entry) in entries.iter().enumerate() {
        if !selected.get(index).copied().unwrap_or(false) {
            continue;
        }
        let mut profile = ssh_import_profile(entry);
        profile.validate()?;
        let existing = find_existing_ssh_host(existing_hosts, entry).cloned();
        let id = existing.as_ref().map_or_else(
            || deterministic_ssh_import_id(&profile.name, &profile.address, profile.port),
            |host| host.id.clone(),
        );
        if !seen_ids.insert(id.clone()) {
            intra_batch_skipped += 1;
            continue;
        }
        let favorite = existing.as_ref().is_some_and(|host| host.favorite);
        rows.push(store::ImportRow {
            options: Some(ssh_import_options(entry)?),
            id,
            profile,
            favorite,
            expected: existing,
        });
    }
    if rows.is_empty() && intra_batch_skipped == 0 {
        return Err("Select at least one SSH config entry to import.");
    }
    let (hosts, mut summary) = store::import_batch(path, rows, store::ConflictPolicy::Skip)?;
    summary.skipped += intra_batch_skipped;
    Ok((hosts, summary))
}

fn format_ssh_import_summary(result: &store::ImportResult, vi: bool) -> String {
    match (result.added, result.skipped, vi) {
        (0, skipped, true) => {
            format!("Không có máy chủ mới nào được nhập (bỏ qua {skipped} máy chủ đã có sẵn).")
        }
        (0, skipped, false) => {
            format!(
                "No new hosts imported ({skipped} {} already in inventory).",
                if skipped == 1 { "host" } else { "hosts" }
            )
        }
        (added, 0, true) => format!("Đã nhập {added} máy chủ từ ~/.ssh/config."),
        (added, 0, false) => format!(
            "Imported {added} {} from ~/.ssh/config.",
            if added == 1 { "host" } else { "hosts" }
        ),
        (added, skipped, true) => {
            format!("Đã nhập {added} máy chủ, bỏ qua {skipped} máy chủ đã có sẵn.")
        }
        (added, skipped, false) => format!(
            "Imported {added} {}, skipped {skipped} already in inventory.",
            if added == 1 { "host" } else { "hosts" }
        ),
    }
}

fn ssh_import_entry_summary(entry: &workspace_core::ssh_config::SshConfigEntry) -> String {
    let mut line = format!(
        "{} → {}:{} · user={} · jump={}",
        entry.host,
        entry.hostname,
        entry.port,
        entry.user.as_deref().unwrap_or("—"),
        entry.proxy_jump.as_deref().unwrap_or("—"),
    );
    if let Some(path) = entry.identity_file.as_deref() {
        let short = Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(path);
        line.push_str(&format!(" · key={short}"));
    }
    line
}

fn ssh_import_entry_tooltip(entry: &workspace_core::ssh_config::SshConfigEntry) -> String {
    let mut line = format!(
        "{} → {}:{} · user={} · jump={}",
        entry.host,
        entry.hostname,
        entry.port,
        entry.user.as_deref().unwrap_or("—"),
        entry.proxy_jump.as_deref().unwrap_or("—"),
    );
    if let Some(path) = entry.identity_file.as_deref() {
        line.push_str(&format!(" · key={path}"));
    }
    line
}

fn format_ssh_import_failure(error: &str, vi: bool) -> String {
    if vi {
        format!("Chưa có máy chủ nào được nhập. {error}")
    } else {
        format!("No hosts were imported. {error}")
    }
}

fn apply_ssh_import_outcome(
    hosts: &mut Vec<Host>,
    modal: &mut SshImportModalState,
    outcome: Result<(Vec<Host>, store::ImportResult), &'static str>,
    vi: bool,
) -> bool {
    match outcome {
        Ok((updated_hosts, summary)) => {
            *hosts = updated_hosts;
            modal.entries = None;
            modal.selected.clear();
            modal.modal_error = None;
            modal.notice = Some(format_ssh_import_summary(&summary, vi));
            true
        }
        Err(error) => {
            modal.modal_error = Some(format_ssh_import_failure(error, vi));
            modal.notice = None;
            false
        }
    }
}

fn grid_columns_for_viewport(viewport_width: f32, compact: bool, show_inspector: bool) -> usize {
    let sidebar_w = if compact { 60. } else { 220. };
    let inspector_w = if show_inspector {
        if compact { 276. } else { 316. }
    } else {
        0.
    };
    let available = (viewport_width - sidebar_w - inspector_w - 40.).max(0.);
    ((available + 12.) / 312.).floor().clamp(1., 3.) as usize
}

fn select_adjacent_index(
    ids: &[String],
    current: Option<&str>,
    delta: isize,
) -> Option<(usize, String)> {
    if ids.is_empty() {
        return None;
    }
    let next_idx = match current.and_then(|id| ids.iter().position(|item| item == id)) {
        Some(index) => {
            let len = ids.len() as isize;
            (index as isize + delta).rem_euclid(len) as usize
        }
        None if delta >= 0 => 0,
        None => ids.len() - 1,
    };
    Some((next_idx, ids[next_idx].clone()))
}

#[cfg(test)]
fn select_adjacent_id(ids: &[String], current: Option<&str>, delta: isize) -> Option<String> {
    select_adjacent_index(ids, current, delta).map(|(_, id)| id)
}

pub(super) fn rank_matching_hosts(hosts: &[Host], query: &str, limit: usize) -> Vec<Host> {
    let needle = query.trim().to_lowercase();
    let mut matches: Vec<(u8, Host)> = hosts
        .iter()
        .filter(|host| needle.is_empty() || Filter::default().matches(&host.profile, &needle))
        .map(|host| {
            let rank =
                if !needle.is_empty() && host.profile.name.to_lowercase().starts_with(&needle) {
                    0
                } else if host.favorite {
                    1
                } else {
                    2
                };
            (rank, host.clone())
        })
        .collect();
    matches.sort_by(|(a_rank, a), (b_rank, b)| {
        a_rank
            .cmp(b_rank)
            .then_with(|| b.favorite.cmp(&a.favorite))
            .then_with(|| {
                a.profile
                    .name
                    .to_lowercase()
                    .cmp(&b.profile.name.to_lowercase())
            })
    });
    matches
        .into_iter()
        .take(limit)
        .map(|(_, host)| host)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pc_friendly_name_is_optional_but_address_must_be_launchable() {
        let mut pc = Profile {
            name: "  ".into(),
            address: "PC.Example".into(),
            port: 3389,
            protocol: Protocol::Rdp,
            environment: Environment::Development,
            tags: String::new(),
        };
        prepare_pc(&mut pc, "3389").unwrap();
        pc.validate().unwrap();
        assert_eq!(pc.name, "pc.example");
        pc.address = "[2001:db8::1]:3395".into();
        pc.name = "Lab".into();
        prepare_pc(&mut pc, "3389").unwrap();
        assert_eq!(pc.port, 3395);
        pc.validate().unwrap();
        assert_eq!(pc.address, "2001:db8::1");
        assert_eq!(pc.name, "Lab");
        for address in ["", "user@host", "rdp://host", "999.0.0.1", "pc&password=x"] {
            pc.address = address.into();
            assert!(prepare_pc(&mut pc, "3389").is_err());
        }
        pc.address = format!("{}.{}", "a".repeat(61), "b".repeat(62));
        pc.name.clear();
        assert!(prepare_pc(&mut pc, "3389").is_err());
        pc.name = "Long domain".into();
        assert!(prepare_pc(&mut pc, "3389").is_ok());
    }

    #[test]
    fn adjacent_selection_wraps_and_handles_empty_list() {
        let empty: Vec<String> = Vec::new();
        assert_eq!(select_adjacent_id(&empty, None, 1), None);
        assert_eq!(select_adjacent_id(&empty, Some("a"), -1), None);

        let ids = vec!["a".into(), "b".into(), "c".into()];
        assert_eq!(select_adjacent_id(&ids, None, 1), Some("a".into()));
        assert_eq!(select_adjacent_id(&ids, None, -1), Some("c".into()));
        assert_eq!(select_adjacent_id(&ids, Some("a"), 1), Some("b".into()));
        assert_eq!(select_adjacent_id(&ids, Some("c"), 1), Some("a".into()));
        assert_eq!(select_adjacent_id(&ids, Some("a"), -1), Some("c".into()));
        assert_eq!(
            select_adjacent_id(&ids, Some("missing"), 1),
            Some("a".into())
        );
    }

    #[test]
    fn matching_hosts_ranks_prefix_and_favorites_and_respects_limit() {
        let mk = |id: &str, name: &str, addr: &str, favorite: bool| Host {
            options: Default::default(),
            id: id.into(),
            revision: 1,
            favorite,
            profile: Profile {
                name: name.into(),
                address: addr.into(),
                port: 22,
                protocol: Protocol::Ssh,
                environment: Environment::Production,
                tags: "core".into(),
            },
        };
        let hosts = vec![
            mk("1", "z-prod-api", "z.prod.test", false),
            mk("2", "prod-db", "db.prod.test", false),
            mk("3", "api-fav", "fav.prod.test", true),
        ];
        let matched = rank_matching_hosts(&hosts, "prod", 2);
        assert_eq!(matched.len(), 2);
        assert_eq!(matched[0].id, "2");
        assert_eq!(matched[1].id, "3");
        assert!(rank_matching_hosts(&hosts, "nonexistent", 5).is_empty());
    }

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
            recent_ssh_only: false,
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
            options: Default::default(),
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
        let empty_recent = RecentSshIndex::default();
        assert!(!filter.shows(&host, "desktop", &empty_recent));
        host.favorite = true;
        assert!(filter.shows(&host, "desktop", &empty_recent));
        assert!(!filter.shows(&host, "staging", &empty_recent));
    }

    #[test]
    fn dirty_editor_esc_preserves_unsaved_edits_and_clean_returns_to_origin() {
        let initial = EditorSnapshot {
            name: "prod-api-01".into(),
            address: "10.0.1.15".into(),
            port: "22".into(),
            tags: "core".into(),
            proxy_jump: String::new(),
            identity_path: String::new(),
            keepalive: Keepalive::default(),
            protocol: Protocol::Ssh,
            environment: Environment::Production,
        };
        let mut current = initial.clone();
        assert!(!editor_is_dirty(&initial, &current));
        assert_eq!(
            editor_dismiss_outcome(editor_is_dirty(&initial, &current), false),
            DismissOutcome::Dismissed
        );
        assert_eq!(
            editor_dismiss_outcome(editor_is_dirty(&initial, &current), true),
            DismissOutcome::ReturnToLibrary
        );

        // Editing any field marks the editor dirty so Esc keeps the form open instead of dropping edits.
        current.name = "prod-api-01-renamed".into();
        assert!(editor_is_dirty(&initial, &current));
        assert_eq!(
            editor_dismiss_outcome(editor_is_dirty(&initial, &current), false),
            DismissOutcome::KeptOpen
        );
        assert_eq!(
            editor_dismiss_outcome(editor_is_dirty(&initial, &current), true),
            DismissOutcome::KeptOpen
        );

        let mut keepalive_changed = initial.clone();
        keepalive_changed.keepalive = Keepalive::Off;
        assert!(editor_is_dirty(&initial, &keepalive_changed));

        // Changing environment or protocol alone also marks dirty.
        let mut env_changed = initial.clone();
        env_changed.environment = Environment::Staging;
        assert!(editor_is_dirty(&initial, &env_changed));
        assert_eq!(
            editor_dismiss_outcome(editor_is_dirty(&initial, &env_changed), false),
            DismissOutcome::KeptOpen
        );
    }

    #[test]
    fn ssh_config_import_failure_rolls_back_and_preserves_modal_and_selections() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private/inventory.sqlite3");
        let (initial_hosts, _) = store::write(
            &path,
            Change::Insert(Profile {
                name: "existing-host".into(),
                address: "existing.example.test".into(),
                port: 22,
                protocol: Protocol::Ssh,
                environment: Environment::Development,
                tags: String::new(),
            }),
        )
        .unwrap();
        assert_eq!(initial_hosts.len(), 1);

        // Fail the second inserted row inside SQLite to verify single-transaction rollback.
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TRIGGER test_fail_second BEFORE INSERT ON hosts
             WHEN NEW.name = 'second' BEGIN SELECT RAISE(ABORT, 'mid-batch failure'); END;",
        )
        .unwrap();
        drop(db);

        let entries = workspace_core::ssh_config::parse_config(
            "Host first\n HostName first.example.test\nHost second\n HostName second.example.test\n",
        )
        .unwrap();
        let selected = vec![true, true];
        let outcome = execute_ssh_config_import(&path, &entries, &selected, &initial_hosts);
        assert!(outcome.is_err());
        // SQLite inventory is completely unchanged: neither 'first' nor 'second' committed.
        let on_disk = store::load(&path).unwrap();
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk[0].profile.name, "existing-host");

        // UI state keeps existing hosts, modal entries, and checkbox selections intact, with clear notice.
        let mut hosts_state = initial_hosts;
        let mut modal = SshImportModalState {
            entries: Some(entries.clone()),
            selected: selected.clone(),
            modal_error: None,
            notice: None,
        };
        assert!(!apply_ssh_import_outcome(
            &mut hosts_state,
            &mut modal,
            outcome,
            false
        ));
        assert_eq!(hosts_state.len(), 1);
        assert_eq!(modal.entries.as_ref().map(Vec::len), Some(2));
        assert_eq!(modal.selected, vec![true, true]);
        assert!(modal.notice.is_none());
        let err_msg = modal.modal_error.as_deref().unwrap_or_default();
        assert!(err_msg.contains("No hosts were imported"));
        assert!(
            format_ssh_import_failure("Write error", true)
                .contains("Chưa có máy chủ nào được nhập")
        );
    }

    #[test]
    fn ssh_config_persists_route_and_key_path_without_opening_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private/inventory.sqlite3");
        let mut entries = workspace_core::ssh_config::parse_config(
            "Host target\n HostName target.example.test\n ProxyJump ops@jump.example.test:2200\n IdentityFile ~/unread-key\n",
        ).unwrap();
        // Supply a deterministic absolute path on every platform; no key is created.
        let key = dir.path().join("missing-key");
        entries[0].identity_file = Some(key.to_str().unwrap().to_owned());
        let (hosts, _) = execute_ssh_config_import(&path, &entries, &[true], &[]).unwrap();
        assert_eq!(hosts[0].options.identity_path.as_ref(), Some(&key));
        assert_eq!(
            hosts[0].options.proxy_jump.as_deref(),
            Some("ops@jump.example.test:2200")
        );
        assert!(hosts[0].profile.tags.is_empty());
        assert!(!key.exists());
    }

    #[test]
    fn ssh_config_with_include_is_still_importable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private/inventory.sqlite3");
        let entries = workspace_core::ssh_config::parse_config(
            "Include ~/.orbstack/ssh/config\nHost target\n HostName target.example.test\n ProxyJump jump.example.test\nHost cmd\n ProxyCommand nc %h %p\n",
        )
        .unwrap();
        let (hosts, _) = execute_ssh_config_import(&path, &entries, &[true, false], &[]).unwrap();
        assert_eq!(
            hosts[0].options.proxy_jump.as_deref(),
            Some("jump.example.test")
        );
        assert!(execute_ssh_config_import(&path, &entries, &[false, true], &[]).is_err());
    }

    #[test]
    fn ssh_config_reimport_skips_duplicates_and_reports_added_and_skipped_counts() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private/inventory.sqlite3");
        // Seed one manually added host matching one SSH config entry to verify cross-ID dedupe too.
        let (seeded_hosts, _) = store::write(
            &path,
            Change::Insert(Profile {
                name: "manual-web".into(),
                address: "web.example.test".into(),
                port: 2222,
                protocol: Protocol::Ssh,
                environment: Environment::Staging,
                tags: "web".into(),
            }),
        )
        .unwrap();

        let entries = workspace_core::ssh_config::parse_config(
            "Host manual-web\n HostName web.example.test\n Port 2222\n\
             Host alpha\n HostName alpha.example.test\n ProxyJump bastion.example.test\n\
             Host beta\n HostName beta.example.test\n",
        )
        .unwrap();
        assert!(entries.iter().any(|entry| entry.proxy_jump.is_some()));

        // First import: manual-web is skipped, alpha & beta are added in one transaction.
        let (hosts_after_first, first_summary) =
            execute_ssh_config_import(&path, &entries, &[true, true, true], &seeded_hosts).unwrap();
        assert_eq!(first_summary.added, 2);
        assert_eq!(first_summary.skipped, 1);
        assert_eq!(hosts_after_first.len(), 3);
        let summary_en = format_ssh_import_summary(&first_summary, false);
        let summary_vi = format_ssh_import_summary(&first_summary, true);
        assert!(summary_en.contains("Imported 2") && summary_en.contains("skipped 1"));
        assert!(summary_vi.contains("Đã nhập 2") && summary_vi.contains("bỏ qua 1"));

        // Second import of the exact same SSH config: zero duplicates created, all 3 skipped.
        let (hosts_after_second, second_summary) =
            execute_ssh_config_import(&path, &entries, &[true, true, true], &hosts_after_first)
                .unwrap();
        assert_eq!(second_summary.added, 0);
        assert_eq!(second_summary.skipped, 3);
        assert_eq!(hosts_after_second.len(), 3);
        assert_eq!(store::load(&path).unwrap().len(), 3);

        // Modal closes cleanly on success and records summary notice.
        let mut ui_hosts = hosts_after_first;
        let mut modal = SshImportModalState {
            entries: Some(entries),
            selected: vec![true, true, true],
            modal_error: Some("stale".into()),
            notice: None,
        };
        assert!(apply_ssh_import_outcome(
            &mut ui_hosts,
            &mut modal,
            Ok((hosts_after_second, second_summary)),
            true,
        ));
        assert!(modal.entries.is_none());
        assert!(modal.selected.is_empty());
        assert!(modal.modal_error.is_none());
        assert!(
            modal
                .notice
                .as_deref()
                .unwrap_or_default()
                .contains("bỏ qua 3")
        );
    }

    #[test]
    fn host_list_supports_1000_hosts_and_scrolls_to_selected_index() {
        let hosts: Vec<Host> = (0..1000)
            .map(|i| Host {
                options: Default::default(),
                id: format!("host-{i:04}"),
                revision: 1,
                favorite: i % 50 == 0,
                profile: Profile {
                    name: format!("server-{i:04}"),
                    address: format!("srv-{i:04}.example.test"),
                    port: 22,
                    protocol: Protocol::Ssh,
                    environment: match i % 3 {
                        0 => Environment::Development,
                        1 => Environment::Staging,
                        _ => Environment::Production,
                    },
                    tags: "scale".into(),
                },
            })
            .collect();
        let ids: Vec<String> = hosts.iter().map(|h| h.id.clone()).collect();
        assert_eq!(ids.len(), 1000);

        let list_scroll = UniformListScrollHandle::new();
        let grid_scroll = UniformListScrollHandle::new();
        // Start from None, step backward -> wraps to 1000th host (index 999, well beyond old 100 cap).
        let (last_idx, last_id) = select_adjacent_index(&ids, None, -1).unwrap();
        assert_eq!(last_idx, 999);
        assert_eq!(last_id, "host-0999");
        list_scroll.scroll_to_item(last_idx, ScrollStrategy::Top);
        grid_scroll.scroll_to_item(last_idx / 3, ScrollStrategy::Top);

        // Step forward from 100th host (index 99) -> reaches 101st host (index 100).
        let (idx_101, id_101) = select_adjacent_index(&ids, Some("host-0099"), 1).unwrap();
        assert_eq!(idx_101, 100);
        assert_eq!(id_101, "host-0100");
        list_scroll.scroll_to_item(idx_101, ScrollStrategy::Bottom);
        grid_scroll.scroll_to_item(idx_101 / 3, ScrollStrategy::Bottom);

        // Step forward from 999 -> wraps back to 0.
        let (wrap_idx, wrap_id) = select_adjacent_index(&ids, Some("host-0999"), 1).unwrap();
        assert_eq!(wrap_idx, 0);
        assert_eq!(wrap_id, "host-0000");

        // Filter still matches entries past index 100.
        let empty_recent = RecentSshIndex::default();
        let matching_999: Vec<&Host> = hosts
            .iter()
            .filter(|h| Filter::default().shows(h, "server-0999", &empty_recent))
            .collect();
        assert_eq!(matching_999.len(), 1);
        assert_eq!(matching_999[0].id, "host-0999");

        // Responsive grid columns keep action buttons on one line at 960x640 and 1440x900.
        assert_eq!(grid_columns_for_viewport(1440., false, false), 3);
        assert_eq!(grid_columns_for_viewport(1440., false, true), 2);
        assert_eq!(grid_columns_for_viewport(960., false, false), 2);
        assert_eq!(grid_columns_for_viewport(960., false, true), 1);
    }

    #[test]
    fn editor_surface_clamps_card_height_without_clipping_centered_scroll() {
        let mut surface = editor_surface(panel());
        let style = surface.style();
        assert_eq!(style.min_size.height, Some(px(0.).into()));
        assert_eq!(style.overflow.y, None);
        assert_eq!(style.align_items, Some(gpui::AlignItems::Center));
        assert_eq!(style.justify_content, Some(gpui::JustifyContent::Center));
    }

    #[test]
    fn ssh_import_entry_summary_shows_key_basename_and_tooltip_keeps_full_path() {
        let entry = workspace_core::ssh_config::SshConfigEntry {
            host: "app-prod".into(),
            hostname: "10.0.0.5".into(),
            port: 2222,
            user: Some("ops".into()),
            proxy_jump: Some("ops@bastion.internal:22".into()),
            identity_file: Some("/Users/dev/.ssh/id_ed25519_prod".into()),
            warning: None,
        };
        assert_eq!(
            ssh_import_entry_summary(&entry),
            "app-prod → 10.0.0.5:2222 · user=ops · jump=ops@bastion.internal:22 · key=id_ed25519_prod"
        );
        assert!(ssh_import_entry_tooltip(&entry).contains("key=/Users/dev/.ssh/id_ed25519_prod"));

        let bare = workspace_core::ssh_config::SshConfigEntry {
            host: "plain".into(),
            hostname: "127.0.0.1".into(),
            port: 22,
            user: None,
            proxy_jump: None,
            identity_file: None,
            warning: None,
        };
        assert_eq!(
            ssh_import_entry_summary(&bare),
            "plain → 127.0.0.1:22 · user=— · jump=—"
        );
    }

    #[test]
    fn recent_ssh_filter_combines_with_query_env_and_favorites() {
        let sessions = [
            crate::session_persistence::SessionMetadata {
                label: "Bastion".into(),
                address: "bastion.example.test".into(),
                port: 22,
                user: "ops".into(),
            },
            crate::session_persistence::SessionMetadata {
                label: "DB".into(),
                address: "db.example.test".into(),
                port: 2222,
                user: "dba".into(),
            },
        ];
        let recent = RecentSshIndex::from_sessions(sessions.iter());
        let mk =
            |id: &str, addr: &str, port: u16, proto: Protocol, env: Environment, fav: bool| Host {
                options: Default::default(),
                id: id.into(),
                revision: 1,
                favorite: fav,
                profile: Profile {
                    name: format!("host-{id}"),
                    address: addr.into(),
                    port,
                    protocol: proto,
                    environment: env,
                    tags: "infra".into(),
                },
            };

        let bastion = mk(
            "1",
            "BASTION.EXAMPLE.TEST",
            22,
            Protocol::Ssh,
            Environment::Production,
            true,
        );
        let db = mk(
            "2",
            "db.example.test",
            2222,
            Protocol::Ssh,
            Environment::Staging,
            false,
        );
        let rdp_bastion = mk(
            "3",
            "bastion.example.test",
            22,
            Protocol::Rdp,
            Environment::Production,
            true,
        );
        let other_ssh = mk(
            "4",
            "other.example.test",
            22,
            Protocol::Ssh,
            Environment::Production,
            true,
        );

        let recent_only = Filter {
            recent_ssh_only: true,
            ..Filter::default()
        };
        assert!(recent_only.shows(&bastion, "", &recent));
        assert!(recent_only.shows(&db, "", &recent));
        assert!(!recent_only.shows(&rdp_bastion, "", &recent));
        assert!(!recent_only.shows(&other_ssh, "", &recent));

        let combined = Filter {
            recent_ssh_only: true,
            favorites_only: true,
            environment: Some(Environment::Production),
            protocol: Some(Protocol::Ssh),
        };
        assert!(combined.shows(&bastion, "infra", &recent));
        assert!(!combined.shows(&db, "infra", &recent));
        assert!(!combined.shows(&bastion, "missing", &recent));
    }
}
