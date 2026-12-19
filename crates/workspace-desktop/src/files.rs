mod local;

use gpui::{
    App, Context, Div, PathPromptOptions, SharedString, Stateful, Window, div, prelude::*, px, rgb,
};
use local::{Listing, Request};
use std::{path::PathBuf, sync::Arc, time::Duration};
use workspace_core::sftp::{
    self, EntryKind, RemoteEntry, SftpClient, TransferQueue, TransferStatus,
};

use super::{
    Desktop,
    components::{button, heading},
    home::Input,
    theme::{ACCENT, BG, BORDER, MUTED, PROD, SURFACE, TEXT},
};

const HOST: &str = "web-01.example.test";
const LOCAL_PATH: &str = "~/Projects/site";
const REMOTE_PATH: &str = "/srv/www/site";

struct Entry {
    id: &'static str,
    name: &'static str,
    size: &'static str,
    modified: &'static str,
}

const LOCAL: &[Entry] = &[
    Entry {
        id: "files-local-assets",
        name: "assets/",
        size: "—",
        modified: "Jan 20",
    },
    Entry {
        id: "files-local-config",
        name: "config/",
        size: "—",
        modified: "Jan 20",
    },
    Entry {
        id: "files-local-src",
        name: "src/",
        size: "—",
        modified: "Jan 22",
    },
    Entry {
        id: "files-local-app",
        name: "app.conf",
        size: "8.4 KB",
        modified: "Jan 22",
    },
    Entry {
        id: "files-local-readme",
        name: "README.md",
        size: "5.6 KB",
        modified: "Jan 18",
    },
];

const REMOTE: &[Entry] = &[
    Entry {
        id: "files-remote-assets",
        name: "assets/",
        size: "—",
        modified: "Jan 19",
    },
    Entry {
        id: "files-remote-logs",
        name: "logs/",
        size: "—",
        modified: "Jan 22",
    },
    Entry {
        id: "files-remote-public",
        name: "public/",
        size: "—",
        modified: "Jan 21",
    },
    Entry {
        id: "files-remote-app",
        name: "app.conf",
        size: "8.2 KB",
        modified: "Jan 19",
    },
    Entry {
        id: "files-remote-readme",
        name: "README.md",
        size: "5.6 KB",
        modified: "Jan 18",
    },
];

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Pane {
    #[default]
    Local,
    Remote,
}

impl Pane {
    fn entries(self) -> &'static [Entry] {
        match self {
            Self::Local => LOCAL,
            Self::Remote => REMOTE,
        }
    }
}

#[derive(Default)]
pub(super) struct Screen {
    pane: Pane,
    selected: Option<&'static str>,
    transfers: bool,
    active_only: bool,
    local: Option<Listing>,
    loading: bool,
    error: Option<&'static str>,
    retry: Option<Request>,
    sftp_host: Option<gpui::Entity<Input>>,
    sftp_user: Option<gpui::Entity<Input>>,
    sftp_path: Option<gpui::Entity<Input>>,
    sftp_name: Option<gpui::Entity<Input>>,
    sftp: Option<Arc<SftpClient>>,
    remote_entries: Option<Vec<RemoteEntry>>,
    remote_path: String,
    remote_loading: bool,
    remote_error: Option<String>,
    remote_notice: Option<String>,
    remote_selected: Option<RemoteEntry>,
    delete_confirmation: Option<String>,
    transfer_queue: Arc<TransferQueue>,
    queue_refreshing: bool,
}

impl Screen {
    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        Self {
            pane: Pane::default(),
            selected: None,
            transfers: false,
            active_only: false,
            local: None,
            loading: false,
            error: None,
            retry: None,
            sftp_host: Some(cx.new(|cx| Input::new("host:port", String::new(), 253, cx))),
            sftp_user: Some(cx.new(|cx| Input::new("username", String::new(), 64, cx))),
            sftp_path: Some(cx.new(|cx| Input::new("/", "/".into(), 2048, cx))),
            sftp_name: Some(cx.new(|cx| Input::new("name", String::new(), 255, cx))),
            sftp: None,
            remote_entries: None,
            remote_path: "/".into(),
            remote_loading: false,
            remote_error: None,
            remote_notice: None,
            remote_selected: None,
            delete_confirmation: None,
            transfer_queue: Arc::new(TransferQueue::new()),
            queue_refreshing: false,
        }
    }

    fn connect_sftp(&mut self, cx: &mut Context<Desktop>) {
        if self.remote_loading {
            return;
        }
        let Some((sftp_host, sftp_user, sftp_path)) = self
            .sftp_host
            .as_ref()
            .zip(self.sftp_user.as_ref())
            .zip(self.sftp_path.as_ref())
            .map(|((host, user), path)| (host, user, path))
        else {
            return;
        };
        let host = sftp_host.read(cx).value.trim().to_owned();
        let user = sftp_user.read(cx).value.trim().to_owned();
        let path = sftp_path.read(cx).value.trim().to_owned();
        let (address, port) = match host.rsplit_once(':') {
            Some((address, port)) if !address.is_empty() => {
                (address.to_owned(), port.parse::<u16>().unwrap_or(0))
            }
            _ => (host, 22),
        };
        let endpoint = match sftp::Endpoint::new(&address, port) {
            Ok(endpoint) => endpoint,
            Err(_) => {
                self.remote_error = Some("Enter a valid host and port.".into());
                return;
            }
        };
        let store = match super::home::ssh_trust_directory() {
            Ok(store) => store,
            Err(error) => {
                self.remote_error = Some(error.into());
                return;
            }
        };
        let known_hosts = store
            .join(endpoint.port.to_string())
            .join(&endpoint.address);
        if !known_hosts.is_file() {
            self.remote_error = Some("Verify this host key in SSH before opening SFTP.".into());
            return;
        }
        let client = match SftpClient::new(endpoint, &user, known_hosts) {
            Ok(client) => Arc::new(client),
            Err(_) => {
                self.remote_error = Some("Enter a valid SSH username.".into());
                return;
            }
        };
        self.remote_loading = true;
        self.remote_error = None;
        self.remote_notice = None;
        let request_client = client.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { request_client.list(&path) })
                .await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                files.remote_loading = false;
                match result {
                    Ok(entries) => {
                        files.remote_path = files
                            .sftp_path
                            .as_ref()
                            .map_or_else(String::new, |path| path.read(cx).value.trim().to_owned());
                        files.remote_entries = Some(entries);
                        files.sftp = Some(client);
                        files.remote_error = None;
                        files.pane = Pane::Remote;
                    }
                    Err(error) => files.remote_error = Some(format!("SFTP failed: {error:?}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_sftp(&mut self, cx: &mut Context<Desktop>) {
        let Some(client) = self.sftp.clone() else {
            return;
        };
        let path = self.remote_path.clone();
        self.remote_loading = true;
        let task = cx
            .background_executor()
            .spawn(async move { client.list(&path) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                files.remote_loading = false;
                match result {
                    Ok(entries) => files.remote_entries = Some(entries),
                    Err(error) => files.remote_error = Some(format!("SFTP failed: {error:?}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_remote_path(&mut self, path: String, cx: &mut Context<Desktop>) {
        let Some(client) = self.sftp.clone() else {
            return;
        };
        let path = match sftp::sanitize_remote_path(&path) {
            Ok(path) => path,
            Err(_) => {
                self.remote_error = Some("Enter a valid remote path.".into());
                return;
            }
        };
        self.remote_path = path.clone();
        if let Some(input) = &self.sftp_path {
            input.update(cx, |input, cx| {
                input.value = path.clone();
                cx.notify();
            });
        }
        self.remote_loading = true;
        self.remote_error = None;
        let task = cx
            .background_executor()
            .spawn(async move { client.list(&path) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                files.remote_loading = false;
                match result {
                    Ok(entries) => {
                        files.remote_entries = Some(entries);
                        files.remote_selected = None;
                    }
                    Err(error) => files.remote_error = Some(format!("SFTP failed: {error:?}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remote_parent(&mut self, cx: &mut Context<Desktop>) {
        let Some(parent) = remote_parent_path(&self.remote_path) else {
            return;
        };
        self.load_remote_path(parent, cx);
    }

    fn schedule_queue_refresh(&mut self, cx: &mut Context<Desktop>) {
        if self.queue_refreshing {
            return;
        }
        self.queue_refreshing = true;
        cx.spawn(async move |view, cx| {
            for _ in 0..300 {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let active = view
                    .update(cx, |desktop, cx| {
                        let active =
                            desktop
                                .files
                                .transfer_queue
                                .snapshot()
                                .iter()
                                .any(|transfer| {
                                    matches!(
                                        transfer.status,
                                        TransferStatus::Queued | TransferStatus::Running
                                    )
                                });
                        cx.notify();
                        active
                    })
                    .unwrap_or(false);
                if !active {
                    break;
                }
            }
            let _ = view.update(cx, |desktop, cx| {
                desktop.files.queue_refreshing = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_transfer(&mut self, id: u64, cx: &mut Context<Desktop>) {
        if self.transfer_queue.cancel(id) {
            self.remote_notice = Some(format!("Cancellation requested for transfer {id}."));
            self.schedule_queue_refresh(cx);
            cx.notify();
        }
    }

    fn cancel_active_transfers(&self) {
        // A screen can be dropped while a transfer subprocess is still active.
        // Wait for workers to publish a terminal state so the subprocess has a
        // chance to observe cancellation before its owning queue is released.
        let _ = self
            .transfer_queue
            .cancel_all_and_wait(Duration::from_secs(2));
    }

    fn download_remote(&mut self, cx: &mut Context<Desktop>) {
        let (Some(client), Some(entry)) = (self.sftp.clone(), self.remote_selected.clone()) else {
            return;
        };
        if entry.kind == EntryKind::Directory {
            return;
        }
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let response = cx.prompt_for_new_path(&directory, Some(&entry.name));
        let queue = self.transfer_queue.clone();
        self.remote_loading = true;
        self.remote_error = None;
        self.remote_notice = None;
        cx.spawn(async move |view, cx| {
            let result = match response.await {
                Ok(Ok(Some(path))) => queue
                    .enqueue_download(client, &entry.path, &path, sftp::ConflictPolicy::Reject)
                    .map(|id| format!("Download queued ({id}).")),
                Ok(Ok(None)) => Ok(String::new()),
                _ => Err(sftp::Error::Local),
            };
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                files.remote_loading = false;
                match result {
                    Ok(message) if !message.is_empty() => {
                        files.remote_notice = Some(message);
                        files.schedule_queue_refresh(cx);
                    }
                    Ok(_) => {}
                    Err(error) => files.remote_error = Some(format!("Download failed: {error:?}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn upload_local(&mut self, cx: &mut Context<Desktop>) {
        let Some(client) = self.sftp.clone() else {
            return;
        };
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a file to upload".into()),
        });
        let remote_dir = self.remote_path.clone();
        let queue = self.transfer_queue.clone();
        self.remote_loading = true;
        self.remote_error = None;
        self.remote_notice = None;
        cx.spawn(async move |view, cx| {
            let result = match response.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    let local = paths.into_iter().next().unwrap();
                    let Some(name) = local.file_name().and_then(|name| name.to_str()) else {
                        return;
                    };
                    let remote = if remote_dir == "/" {
                        format!("/{name}")
                    } else {
                        format!("{remote_dir}/{name}")
                    };
                    queue
                        .enqueue_upload(client, &local, &remote, sftp::ConflictPolicy::Reject)
                        .map(|id| format!("Upload queued ({id})."))
                }
                Ok(Ok(None)) => Ok(String::new()),
                _ => Err(sftp::Error::Local),
            };
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                files.remote_loading = false;
                match result {
                    Ok(message) if !message.is_empty() => {
                        files.remote_notice = Some(message);
                        files.schedule_queue_refresh(cx);
                    }
                    Ok(_) => {}
                    Err(error) => files.remote_error = Some(format!("Upload failed: {error:?}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remote_name(&self, cx: &mut Context<Desktop>) -> Result<String, sftp::Error> {
        let name = self
            .sftp_name
            .as_ref()
            .map(|input| input.read(cx).value.trim().to_owned())
            .unwrap_or_default();
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
            || name.chars().any(|ch| ch.is_control())
        {
            return Err(sftp::Error::InvalidPath);
        }
        Ok(name)
    }

    fn remote_delete(&mut self, cx: &mut Context<Desktop>) {
        let (Some(client), Some(entry)) = (self.sftp.clone(), self.remote_selected.clone()) else {
            return;
        };
        if self.delete_confirmation.as_deref() != Some(entry.path.as_str()) {
            self.delete_confirmation = Some(entry.path.clone());
            self.remote_notice = Some(format!("Press Delete again to remove {}.", entry.name));
            cx.notify();
            return;
        }
        self.delete_confirmation = None;
        self.remote_loading = true;
        self.remote_error = None;
        let path = entry.path.clone();
        let kind = entry.kind;
        let current = self.remote_path.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.delete(&path, kind) })
                .await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                files.remote_loading = false;
                match result {
                    Ok(()) => {
                        files.remote_selected = None;
                        files.remote_notice = Some("Remote item deleted.".into());
                        files.load_remote_path(current, cx);
                    }
                    Err(error) => files.remote_error = Some(format!("Delete failed: {error:?}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remote_rename(&mut self, cx: &mut Context<Desktop>) {
        let (Some(client), Some(entry)) = (self.sftp.clone(), self.remote_selected.clone()) else {
            return;
        };
        let Ok(name) = self.remote_name(cx) else {
            self.remote_error = Some("Enter a valid remote name.".into());
            return;
        };
        let parent =
            entry.path.rsplit_once('/').map_or(
                "/",
                |(parent, _)| if parent.is_empty() { "/" } else { parent },
            );
        let target = if parent == "/" {
            format!("/{name}")
        } else {
            format!("{parent}/{name}")
        };
        let current = self.remote_path.clone();
        self.remote_loading = true;
        self.remote_error = None;
        cx.spawn(async move |view, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        client.rename(&entry.path, &target, sftp::ConflictPolicy::Reject)
                    })
                    .await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                files.remote_loading = false;
                match result {
                    Ok(()) => {
                        files.remote_notice = Some("Remote item renamed.".into());
                        files.load_remote_path(current, cx);
                    }
                    Err(error) => files.remote_error = Some(format!("Rename failed: {error:?}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remote_mkdir(&mut self, cx: &mut Context<Desktop>) {
        let Some(client) = self.sftp.clone() else {
            return;
        };
        let Ok(name) = self.remote_name(cx) else {
            self.remote_error = Some("Enter a valid folder name.".into());
            return;
        };
        let current = self.remote_path.clone();
        let path = if current == "/" {
            format!("/{name}")
        } else {
            format!("{current}/{name}")
        };
        self.remote_loading = true;
        self.remote_error = None;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.mkdir(&path) })
                .await;
            let _ = view.update(cx, |desktop, cx| {
                let files = &mut desktop.files;
                files.remote_loading = false;
                match result {
                    Ok(()) => {
                        files.remote_notice = Some("Remote folder created.".into());
                        files.load_remote_path(current, cx);
                    }
                    Err(error) => {
                        files.remote_error = Some(format!("Create folder failed: {error:?}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_folder(&mut self, cx: &mut Context<Desktop>) {
        if self.loading || self.transfers {
            return;
        }
        self.loading = true;
        self.error = None;
        self.retry = None;
        cx.notify();
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a local folder".into()),
        });
        cx.spawn(async move |view, cx| {
            let result = response.await;
            let _ = view.update(cx, |this, cx| {
                this.files.loading = false;
                match result {
                    Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                        this.files.load_folder(Request::Choose(paths.remove(0)), cx);
                    }
                    Ok(Ok(None)) => {}
                    _ => this.files.error = Some("Couldn’t open the folder picker."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_folder(&mut self, request: Request, cx: &mut Context<Desktop>) {
        if self.loading {
            return;
        }
        self.select(Pane::Local, None);
        self.loading = true;
        self.error = None;
        self.retry = None;
        cx.notify();
        let read_request = request.clone();
        let load = cx
            .background_executor()
            .spawn(async move { read_request.load() });
        cx.spawn(async move |view, cx| {
            let result = load.await;
            let _ = view.update(cx, |this, cx| {
                let files = &mut this.files;
                files.loading = false;
                match result {
                    Ok(listing) => {
                        files.local = Some(listing);
                        if files.pane == Pane::Local {
                            files.selected = None;
                        }
                    }
                    Err(error) => {
                        files.error = Some(error);
                        files.retry = Some(request);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn activate(&mut self, action: &'static str) {
        match action {
            "files-browser" => self.transfers = false,
            "files-transfers" => self.transfers = true,
            "files-all-transfers" if self.transfers => self.active_only = false,
            "files-active-transfers" if self.transfers => self.active_only = true,
            _ if self.transfers => {}
            "files-local" => self.select(Pane::Local, None),
            "files-remote" => self.select(Pane::Remote, None),
            _ => {
                if let Some(pane) = [Pane::Local, Pane::Remote]
                    .into_iter()
                    .find(|pane| pane.entries().iter().any(|entry| entry.id == action))
                {
                    self.select(pane, Some(action));
                }
            }
        }
    }

    fn select(&mut self, pane: Pane, entry: Option<&'static str>) {
        if self.pane != pane || entry.is_some() {
            self.selected = entry;
        }
        self.pane = pane;
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_3()
            .p_4()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(control("files-browser", "Files", !self.transfers, cx))
                    .child(control("files-transfers", "Transfers", self.transfers, cx))
                    .child(div().text_color(rgb(ACCENT)).child(
                        if self.transfers || self.local.is_none() {
                            "Offline preview · Sample data"
                        } else {
                            "Local folder · Remote sample disconnected"
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child("SFTP (SSH)")
                    .child(HOST)
                    .child(div().text_color(rgb(PROD)).child("PROD"))
                    .child(div().text_color(rgb(MUTED)).child(REMOTE_PATH)),
            )
            .child(
                div()
                    .id(if self.transfers {
                        "files-queue-content"
                    } else {
                        "files-browser-content"
                    })
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(if self.transfers {
                        self.queue(cx)
                    } else {
                        self.browser(cx)
                    }),
            )
    }

    fn browser(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.remote_controls(cx))
            .child(self.local_controls(cx))
            .child(BrowserPanes {
                active: self.pane,
                switch: div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(control(
                        "files-local",
                        "Local",
                        self.pane == Pane::Local,
                        cx,
                    ))
                    .child(control(
                        "files-remote",
                        "Remote",
                        self.pane == Pane::Remote,
                        cx,
                    )),
                local: self.local_pane(cx),
                remote: self.remote_pane(cx),
            })
            .when(
                self.pane != Pane::Local || self.local.is_none(),
                |browser| {
                    browser.child(
                        div().text_color(rgb(MUTED)).child(
                            self.pane
                                .entries()
                                .iter()
                                .find(|entry| Some(entry.id) == self.selected)
                                .map_or_else(
                                    || "No item selected".into(),
                                    |entry| format!("Selected: {} · {}", entry.name, entry.size),
                                ),
                        ),
                    )
                },
            )
    }

    fn remote_controls(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().child("SFTP host"))
            .children(self.sftp_host.clone())
            .child(div().child("User"))
            .children(self.sftp_user.clone())
            .child(div().child("Path"))
            .children(self.sftp_path.clone())
            .child(div().child("Name"))
            .children(self.sftp_name.clone())
            .when(self.sftp.is_none(), |bar| {
                bar.child(
                    button(
                        "files-connect-sftp",
                        if self.remote_loading {
                            "Connecting…"
                        } else {
                            "Connect SFTP"
                        },
                        true,
                    )
                    .when(!self.remote_loading, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.files.connect_sftp(cx)))
                    }),
                )
            })
            .when(self.sftp.is_some(), |bar| {
                bar.child(
                    button("files-refresh-sftp", "Refresh remote", false)
                        .on_click(cx.listener(|this, _, _, cx| this.files.refresh_sftp(cx))),
                )
                .when(remote_parent_path(&self.remote_path).is_some(), |bar| {
                    bar.child(
                        button("files-parent-sftp", "Up", false)
                            .on_click(cx.listener(|this, _, _, cx| this.files.remote_parent(cx))),
                    )
                })
                .child(
                    button("files-new-folder", "New folder", false)
                        .on_click(cx.listener(|this, _, _, cx| this.files.remote_mkdir(cx))),
                )
                .when(self.remote_selected.is_some(), |bar| {
                    bar.child(
                        button("files-download", "Download", false)
                            .on_click(cx.listener(|this, _, _, cx| this.files.download_remote(cx))),
                    )
                    .child(
                        button("files-rename", "Rename", false)
                            .on_click(cx.listener(|this, _, _, cx| this.files.remote_rename(cx))),
                    )
                    .child(
                        button(
                            "files-delete",
                            if self.delete_confirmation.is_some() {
                                "Confirm delete"
                            } else {
                                "Delete"
                            },
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.files.remote_delete(cx))),
                    )
                })
                .child(
                    button("files-upload", "Upload…", false)
                        .on_click(cx.listener(|this, _, _, cx| this.files.upload_local(cx))),
                )
            })
            .when(self.remote_loading, |bar| {
                bar.child("Loading remote folder…")
            })
            .children(
                self.remote_error
                    .clone()
                    .map(|error| div().text_color(rgb(PROD)).child(error)),
            )
            .children(
                self.remote_notice
                    .clone()
                    .map(|notice| div().text_color(rgb(ACCENT)).child(notice)),
            )
    }

    fn remote_pane(&self, cx: &mut Context<Desktop>) -> Div {
        let Some(entries) = &self.remote_entries else {
            return self.listing(Pane::Remote, cx);
        };
        div()
            .flex_1()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(rgb(if self.pane == Pane::Remote {
                ACCENT
            } else {
                BORDER
            }))
            .bg(rgb(SURFACE))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child("Remote · SFTP")
                    .child(div().text_color(rgb(MUTED)).child(self.remote_path.clone())),
            )
            .child(columns("Name ↑", "Size", "Type").text_color(rgb(MUTED)))
            .when(entries.is_empty(), |pane| {
                pane.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_color(rgb(MUTED))
                        .child("This folder is empty."),
                )
            })
            .children(entries.iter().enumerate().map(|(index, entry)| {
                let entry = entry.clone();
                let name = if entry.kind == EntryKind::Directory {
                    format!("{}/", entry.name)
                } else {
                    entry.name.clone()
                };
                columns(
                    name,
                    format!("{} B", entry.size),
                    format!("{:?}", entry.kind),
                )
                .id(("sftp-remote-entry", index))
                .tab_index(0)
                .cursor_pointer()
                .border_1()
                .border_color(rgb(
                    if self
                        .remote_selected
                        .as_ref()
                        .is_some_and(|selected| selected.path == entry.path)
                    {
                        ACCENT
                    } else {
                        SURFACE
                    },
                ))
                .hover(|style| style.bg(rgb(BG)))
                .focus(|style| style.border_color(rgb(TEXT)).bg(rgb(BG)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if entry.kind == EntryKind::Directory {
                        this.files.load_remote_path(entry.path.clone(), cx);
                    } else {
                        this.files.remote_selected = Some(entry.clone());
                        this.files.pane = Pane::Remote;
                        cx.notify();
                    }
                }))
            }))
    }

    fn local_controls(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .when(!self.loading, |header| {
                header.child(
                    button("files-choose-folder", "Choose folder…", false)
                        .on_click(cx.listener(|this, _, _, cx| this.files.choose_folder(cx))),
                )
            })
            .when(self.loading, |header| header.child("Loading local folder…"))
            .when_some(self.error, |header, error| {
                header.child(div().text_color(rgb(PROD)).child(error))
            })
            .when(!self.loading, |header| {
                header.children(
                    self.retry
                        .clone()
                        .map(|request| folder_button("files-retry-folder", "Retry", request, cx)),
                )
            })
            .when_some(
                self.local.as_ref().filter(|_| !self.loading),
                |header, listing| {
                    header
                        .children(
                            listing.parent().map(|parent| {
                                folder_button("files-parent-folder", "Up", parent, cx)
                            }),
                        )
                        .child(folder_button(
                            "files-refresh-folder",
                            "Refresh local",
                            listing.request(listing.path.clone()),
                            cx,
                        ))
                },
            )
    }

    fn local_pane(&self, cx: &mut Context<Desktop>) -> Div {
        match &self.local {
            None => self.listing(Pane::Local, cx),
            Some(listing) => div()
                .flex_1()
                .min_w_0()
                .rounded_md()
                .border_1()
                .border_color(rgb(if self.pane == Pane::Local {
                    ACCENT
                } else {
                    BORDER
                }))
                .bg(rgb(SURFACE))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .child("Local · Read only")
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(MUTED))
                                .child(listing.breadcrumb()),
                        ),
                )
                .child(columns("Name ↑", "Size", "Modified").text_color(rgb(MUTED)))
                .when(listing.entries.is_empty(), |pane| {
                    pane.child(
                        div()
                            .px_3()
                            .py_2()
                            .text_color(rgb(MUTED))
                            .child("This folder is empty."),
                    )
                })
                .children(listing.entries.iter().enumerate().map(|(index, entry)| {
                    let row = columns(
                        entry.name.clone(),
                        entry.size.clone(),
                        entry.modified.clone(),
                    );
                    if let Some(path) = &entry.directory
                        && !self.loading
                    {
                        let request = listing.request(path.clone());
                        let row = row
                            .id(("files-open-subfolder", index))
                            .tab_index(0)
                            .cursor_pointer()
                            .border_1()
                            .border_color(rgb(SURFACE))
                            .hover(|style| style.bg(rgb(BG)))
                            .focus(|style| style.border_color(rgb(TEXT)).bg(rgb(BG)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.files.load_folder(request.clone(), cx);
                            }));
                        div().child(row)
                    } else {
                        row
                    }
                }))
                .when(listing.truncated, |pane| {
                    pane.child(
                        div()
                            .px_3()
                            .py_2()
                            .text_color(rgb(MUTED))
                            .child("Showing up to 512 entries."),
                    )
                }),
        }
    }

    fn listing(&self, pane: Pane, cx: &mut Context<Desktop>) -> Div {
        let (label, path) = match pane {
            Pane::Local => ("Local sample", LOCAL_PATH),
            Pane::Remote => ("Remote", REMOTE_PATH),
        };

        div()
            .flex_1()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(rgb(if self.pane == pane { ACCENT } else { BORDER }))
            .bg(rgb(SURFACE))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(label)
                    .when(pane == Pane::Remote, |bar| {
                        bar.child("web-01")
                            .child(div().text_color(rgb(PROD)).child("PROD"))
                    })
                    .child(div().text_color(rgb(MUTED)).child(path)),
            )
            .child(columns("Name ↑", "Size", "Modified").text_color(rgb(MUTED)))
            .children(pane.entries().iter().map(|entry| {
                let id = entry.id;
                let selected = self.selected == Some(id);
                columns(entry.name, entry.size, entry.modified)
                    .id(id)
                    .tab_index(0)
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(if selected { ACCENT } else { SURFACE }))
                    .bg(rgb(if selected { 0x373C60 } else { SURFACE }))
                    .hover(|style| style.bg(rgb(BG)))
                    .focus(|style| style.border_color(rgb(TEXT)).bg(rgb(BG)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.files.activate(id);
                        cx.notify();
                    }))
            }))
    }

    fn queue(&self, cx: &mut Context<Desktop>) -> Div {
        let snapshots = self.transfer_queue.snapshot();
        let mut queue = div().flex().flex_col().gap_3().child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(heading("Transfer queue"))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(control("files-all-transfers", "All", !self.active_only, cx))
                        .child(control(
                            "files-active-transfers",
                            "Active",
                            self.active_only,
                            cx,
                        )),
                ),
        );
        let visible = snapshots.into_iter().filter(|transfer| {
            !self.active_only
                || matches!(
                    transfer.status,
                    TransferStatus::Queued | TransferStatus::Running
                )
        });
        let mut count = 0;
        for transfer in visible {
            count += 1;
            let status = transfer_status_label(transfer.status);
            let title = match transfer.kind {
                sftp::TransferKind::Download => "Download",
                sftp::TransferKind::Upload => "Upload",
            };
            let id = transfer.id;
            let active = matches!(
                transfer.status,
                TransferStatus::Queued | TransferStatus::Running
            );
            let mut card = transfer_card(format!("{title} · {status}"))
                .child(transfer.source)
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(format!("→ {}", transfer.destination)),
                );
            if let TransferStatus::Failed(error) = transfer.status {
                card = card.child(
                    div()
                        .text_color(rgb(PROD))
                        .child(format!("Error: {error:?}")),
                );
            }
            if active {
                let cancel = button("files-cancel-transfer", "Cancel", false)
                    .id(("files-cancel-transfer", id))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.files.cancel_transfer(id, cx);
                    }));
                card = card.child(cancel);
            }
            queue = queue.child(card);
        }
        if count == 0 {
            queue = queue.child(transfer_card(if self.active_only {
                "No active transfers"
            } else {
                "No transfers yet"
            }));
        }
        queue
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.cancel_active_transfers();
    }
}

#[derive(IntoElement)]
struct BrowserPanes {
    switch: Div,
    active: Pane,
    local: Div,
    remote: Div,
}

impl RenderOnce for BrowserPanes {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let row = div().flex().gap_3();
        if window.viewport_size().width >= px(960.) {
            row.items_start().child(self.local).child(self.remote)
        } else {
            row.flex_col()
                .child(self.switch)
                .child(div().flex().child(match self.active {
                    Pane::Local => self.local,
                    Pane::Remote => self.remote,
                }))
        }
    }
}

fn control(
    id: &'static str,
    label: &'static str,
    selected: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    button(id, label, false)
        .when(selected, |tab| {
            tab.bg(rgb(0x30344D)).border_color(rgb(ACCENT))
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.files.activate(id);
            cx.notify();
        }))
}

fn folder_button(
    id: &'static str,
    label: &'static str,
    request: Request,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    button(id, label, false).on_click(cx.listener(move |this, _, _, cx| {
        this.files.load_folder(request.clone(), cx);
    }))
}

fn columns(
    name: impl Into<SharedString>,
    size: impl Into<SharedString>,
    modified: impl Into<SharedString>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(32.))
        .px_3()
        // Clip the painted name at its cell boundary after GPUI measures the text.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(name.into()),
        )
        .child(
            div()
                .w(px(48.))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .child(size.into()),
        )
        .child(
            div()
                .w(px(58.))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .child(modified.into()),
        )
}

fn transfer_card(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(SURFACE))
        .child(title.into())
}

fn transfer_status_label(status: TransferStatus) -> &'static str {
    match status {
        TransferStatus::Queued => "Queued",
        TransferStatus::Running => "Running",
        TransferStatus::Succeeded => "Succeeded",
        TransferStatus::Cancelled => "Cancelled",
        TransferStatus::Failed(_) => "Failed",
    }
}

fn remote_parent_path(path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty() || path == "/" {
        return None;
    }
    let parent = path.rsplit_once('/').map_or(
        "/",
        |(parent, _)| {
            if parent.is_empty() { "/" } else { parent }
        },
    );
    Some(parent.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_panes_clears_selection_and_rows_select_their_own_pane() {
        let mut screen = Screen::default();
        screen.activate("files-local-app");
        assert_eq!(screen.pane, Pane::Local);
        assert_eq!(screen.selected, Some("files-local-app"));

        screen.activate("files-remote");
        assert_eq!(screen.pane, Pane::Remote);
        assert_eq!(screen.selected, None);

        screen.activate("files-local-assets");
        assert_eq!(screen.pane, Pane::Local);
        assert_eq!(screen.selected, Some("files-local-assets"));
    }

    #[test]
    fn transfer_filter_leaves_file_selection_intact_and_unknown_actions_are_inert() {
        let mut screen = Screen::default();
        screen.activate("files-remote-app");
        screen.activate("files-transfers");
        assert!(screen.transfers);
        screen.activate("files-active-transfers");
        assert!(screen.active_only);
        screen.activate("files-local");
        for action in ["retry", "cancel", "keep-both", "replace"] {
            screen.activate(action);
            assert!(screen.transfers);
            assert!(screen.active_only);
            assert_eq!(screen.selected, Some("files-remote-app"));
        }
        screen.activate("files-all-transfers");
        assert!(!screen.active_only);
        screen.activate("files-browser");
        assert!(!screen.transfers);
        assert_eq!(screen.pane, Pane::Remote);
        assert_eq!(screen.selected, Some("files-remote-app"));
    }

    #[test]
    fn transfer_status_labels_cover_terminal_and_active_states() {
        assert_eq!(transfer_status_label(TransferStatus::Queued), "Queued");
        assert_eq!(transfer_status_label(TransferStatus::Running), "Running");
        assert_eq!(
            transfer_status_label(TransferStatus::Succeeded),
            "Succeeded"
        );
        assert_eq!(
            transfer_status_label(TransferStatus::Cancelled),
            "Cancelled"
        );
        assert_eq!(
            transfer_status_label(TransferStatus::Failed(sftp::Error::Timeout)),
            "Failed"
        );
    }

    #[test]
    fn remote_parent_path_keeps_root_bounded() {
        assert_eq!(remote_parent_path("/"), None);
        assert_eq!(remote_parent_path("/srv"), Some("/".into()));
        assert_eq!(remote_parent_path("/srv/www/site"), Some("/srv/www".into()));
        assert_eq!(remote_parent_path(""), None);
    }
}
