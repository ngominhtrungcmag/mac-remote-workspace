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
    Desktop,
    components::{button, heading},
    theme::{ACCENT, BG, BORDER, MUTED, PROD, SURFACE, TEXT},
};
pub(super) use store::{Host, Profile};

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

struct Editor {
    target: Option<(String, i64)>,
    fields: [Entity<Input>; 4],
    protocol: Protocol,
    environment: Environment,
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
        }
    }

    pub(super) fn start_load(&mut self, cx: &mut Context<Desktop>) {
        if self.load == Load::Loading {
            Self::load_hosts(cx);
        }
    }

    pub(super) fn focus_search(&self, window: &mut Window) {
        // The search control stays mounted while the inspector edits a host.
        window.focus(&self.search_focus);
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

    pub(super) fn reload(&mut self, cx: &mut Context<Desktop>) {
        if !self.saving && self.metadata.review.is_none() && self.load != Load::Loading {
            self.load = Load::Loading;
            self.error = None;
            Self::load_hosts(cx);
            cx.notify();
        }
    }

    fn load_hosts(cx: &mut Context<Desktop>) {
        let task = cx.background_executor().spawn(async {
            let path =
                store::path().ok_or("The OS did not provide a local inventory directory.")?;
            store::load(&path)
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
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
        self.hosts
            .iter()
            .filter(|host| self.filter.shows(host, &self.query))
    }

    fn selected_host(&self) -> Option<&Host> {
        self.visible_hosts()
            .find(|host| Some(&host.id) == self.selected.as_ref())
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

    pub(super) fn sidebar(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                action(
                    "home-starred",
                    "Starred",
                    self.filter.favorites_only,
                    cx,
                    |home, _, _| {
                        home.filter.favorites_only = !home.filter.favorites_only;
                        home.keep_visible_selection();
                    },
                )
                .justify_start(),
            )
            .child(div().text_color(rgb(MUTED)).child("Environments"))
            .children(
                std::iter::once(None)
                    .chain(Environment::ALL.map(Some))
                    .map(|environment| {
                        let label = environment.map_or("All environments", Environment::label);
                        let id = match environment {
                            None => "all-environments",
                            Some(Environment::Development) => "filter-development",
                            Some(Environment::Staging) => "filter-staging",
                            Some(Environment::Production) => "filter-production",
                        };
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
                        .justify_start()
                    }),
            )
    }

    pub(super) fn view(&self, compact: bool, cx: &mut Context<Desktop>) -> Div {
        let count = self.visible_hosts().count();
        let editing = self.editor.is_some() || self.deleting.is_some();
        let status = match self.load {
            Load::Loading => Some("Loading host inventory…"),
            Load::Failed if !self.hosts.is_empty() => Some("Showing the last successful load."),
            Load::Ready if self.hosts.is_empty() => {
                Some("No hosts yet. Add a host to get started.")
            }
            Load::Ready if count == 0 => Some("No hosts match the search and filters."),
            _ => None,
        };

        let mut toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(heading("All hosts"));
        if !self.inventory_busy() && !editing {
            toolbar = toolbar.child(action(
                "add-host",
                "Add host",
                true,
                cx,
                |home, window, cx| {
                    home.open_editor(false, window, cx);
                },
            ));
        }
        if self.load != Load::Loading && !self.saving && self.metadata.review.is_none() && !editing
        {
            toolbar = toolbar.child(action(
                "reload-hosts",
                "Reload",
                false,
                cx,
                |home, _, cx| home.reload(cx),
            ));
        }

        let inventory = panel()
            .flex_grow()
            .flex_basis(px(400.))
            .min_w_0()
            .child(toolbar)
            .when(!editing, |inventory| {
                inventory.child(self.metadata_controls(cx))
            })
            .children(status.map(note))
            .when(!editing, |inventory| {
                inventory.children(self.error.map(|error| note(error).text_color(rgb(PROD))))
            })
            .child(div().child("Search hosts").child(self.search.clone()))
            .when(compact, |inventory| {
                inventory.child(self.sidebar(cx).flex_row().flex_wrap())
            })
            .child(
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
            .when(count > 0, |inventory| {
                inventory.child(
                    div()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .child(
                            columns()
                                .text_color(rgb(MUTED))
                                .child(div().flex_1().child("Host"))
                                .child(div().flex_1().child("Address"))
                                .child(div().w(px(42.)).child("Type"))
                                .child(div().w(px(50.)).child("Env.")),
                        )
                        .children(self.visible_hosts().take(100).map(|host| {
                            host_row(host, self.selected.as_ref() == Some(&host.id), editing, cx)
                        })),
                )
            })
            .when(count > 100, |inventory| {
                inventory.child(note(format!(
                    "Showing the first 100 of {count} hosts. Refine the search for more results."
                )))
            });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_sm()
            .child(
                div()
                    .id("home-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap_3()
                            .when(editing, |body| body.child(self.inspector(cx)))
                            .child(inventory)
                            .when(!editing, |body| body.child(self.inspector(cx))),
                    ),
            )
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
                .children(self.error.map(|error| note(error).text_color(rgb(PROD))))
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
                .child(note("Select a host."));
        };
        let profile = &host.profile;
        panel
            .child(heading("Host details"))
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
                                PROD
                            } else {
                                TEXT
                            }))
                            .child(profile.environment.label()),
                    ),
            )
            .child(format!("Address: {}", profile.address))
            .child(format!("Port: {}", profile.port))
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
        panel
            .child(heading(if editor.target.is_some() {
                if editor.from_library {
                    "Edit PC"
                } else {
                    "Edit host"
                }
            } else if editor.from_library {
                "Add PC"
            } else {
                "New host"
            }))
            .children(
                ["Name", "Hostname or IP", "Port", "Tags"]
                    .into_iter()
                    .zip(editor.fields.iter())
                    .map(|(label, field)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(label)
                            .child(field.clone())
                    }),
            )
            .when(!editor.from_library, |panel| {
                panel.child(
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
                    .children(Environment::ALL.map(|environment| {
                        action(
                            environment.label(),
                            environment.label(),
                            editor.environment == environment,
                            cx,
                            move |home, _, _| {
                                if let Some(editor) = &mut home.editor {
                                    editor.environment = environment;
                                }
                            },
                        )
                    })),
            )
            .children(self.error.map(|error| note(error).text_color(rgb(PROD))))
            .child(self.commit_buttons("Save host", cx, |home, window, cx| {
                if let Some(editor) = &home.editor {
                    match editor.change(cx) {
                        Ok(change) => home.persist(change, window, cx),
                        Err(error) => home.error = Some(error),
                    }
                }
            }))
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
                label == "Save host",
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
        .border_color(rgb(BORDER))
        .bg(rgb(SURFACE))
}

fn note(text: impl Into<gpui::SharedString>) -> Div {
    div().text_color(rgb(MUTED)).child(text.into())
}

fn columns() -> Div {
    div().flex().items_center().gap_2().min_h(px(32.)).px_2()
}

fn host_row(
    host: &Host,
    selected: bool,
    editing: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let id = host.id.clone();
    let profile = &host.profile;
    columns()
        .id(gpui::SharedString::from(id.clone()))
        .min_w_0()
        .border_1()
        .border_color(rgb(if selected { ACCENT } else { BORDER }))
        .bg(rgb(if selected { BG } else { SURFACE }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(profile.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(profile.address.clone()),
        )
        .child(div().w(px(42.)).child(profile.protocol.label()))
        .child(
            div()
                .w(px(50.))
                .text_color(rgb(if profile.environment == Environment::Production {
                    PROD
                } else {
                    TEXT
                }))
                .child(match profile.environment {
                    Environment::Development => "DEV",
                    Environment::Staging => "STG",
                    Environment::Production => "PROD",
                }),
        )
        .when(!editing, |row| {
            row.tab_index(0)
                .cursor_pointer()
                .hover(|style| style.bg(rgb(BG)))
                .focus(|style| style.border_color(rgb(TEXT)))
                .on_click(cx.listener(move |desktop, _, _, cx| {
                    if desktop.home.visible_hosts().any(|host| host.id == id) {
                        desktop.home.selected = Some(id.clone());
                        cx.notify();
                    }
                }))
        })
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
