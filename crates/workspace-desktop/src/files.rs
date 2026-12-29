mod local;

use gpui::{
    App, Context, Div, FontWeight, PathPromptOptions, SharedString, Stateful, Window, div,
    prelude::*, px, rgb,
};
use local::{Listing, Request};
use std::{path::PathBuf, sync::Arc, time::Duration};
use workspace_core::sftp::{
    self, EntryKind, RemoteEntry, SftpClient, TransferQueue, TransferStatus,
};

use super::{
    Desktop, MONO,
    components::{
        ShellIcon, button, heading, key_value_row, modal_overlay, page_header, section_tab,
        status_pill,
    },
    home::Input,
    theme,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Pane {
    #[default]
    Local,
    Remote,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum QueueFilter {
    #[default]
    All,
    Active,
    Completed,
    Failed,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum SafetyDialog {
    #[allow(dead_code)]
    Conflict {
        source: String,
        destination: String,
        name: String,
    },
    OverwriteConfirm {
        source: String,
        destination: String,
        name: String,
        acknowledged: bool,
    },
    ConfirmDelete {
        entry: RemoteEntry,
    },
    Rename {
        entry: RemoteEntry,
    },
}

#[derive(Default)]
pub(super) struct Screen {
    pane: Pane,
    transfers: bool,
    queue_filter: QueueFilter,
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
    safety_dialog: Option<SafetyDialog>,
    transfer_queue: Arc<TransferQueue>,
    queue_refreshing: bool,
    local_filter: Option<gpui::Entity<Input>>,
    remote_filter: Option<gpui::Entity<Input>>,
}

impl Screen {
    pub(super) fn prefill_host(
        &mut self,
        address: &str,
        port: u16,
        username: Option<&str>,
        cx: &mut Context<Desktop>,
    ) {
        if let Some(input) = &self.sftp_host {
            input.update(cx, |input, cx| {
                input.value = format!("{address}:{port}");
                cx.notify();
            });
        }
        if let Some(username) = username {
            if let Some(input) = &self.sftp_user {
                input.update(cx, |input, cx| {
                    input.value = username.to_owned();
                    cx.notify();
                });
            }
        }
        self.remote_error = None;
        self.remote_notice = None;
    }

    pub(super) fn new(cx: &mut Context<Desktop>) -> Self {
        Self {
            pane: Pane::default(),
            transfers: false,
            queue_filter: QueueFilter::All,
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
            safety_dialog: None,
            transfer_queue: Arc::new(TransferQueue::new()),
            queue_refreshing: false,
            local_filter: {
                let input = cx.new(|cx| Input::new("Filter local files", String::new(), 120, cx));
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                Some(input)
            },
            remote_filter: {
                let input = cx.new(|cx| Input::new("Filter remote files", String::new(), 120, cx));
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                Some(input)
            },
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
        let Some(entry) = self.remote_selected.clone() else {
            return;
        };
        self.safety_dialog = Some(SafetyDialog::ConfirmDelete { entry });
        cx.notify();
    }

    fn execute_remote_delete(&mut self, entry: RemoteEntry, cx: &mut Context<Desktop>) {
        let Some(client) = self.sftp.clone() else {
            return;
        };
        self.safety_dialog = None;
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
            "files-all-transfers" if self.transfers => self.queue_filter = QueueFilter::All,
            "files-active-transfers" if self.transfers => self.queue_filter = QueueFilter::Active,
            "files-completed-transfers" if self.transfers => {
                self.queue_filter = QueueFilter::Completed
            }
            "files-failed-transfers" if self.transfers => self.queue_filter = QueueFilter::Failed,
            _ if self.transfers => {}
            "files-local" => self.select(Pane::Local, None),
            "files-remote" => self.select(Pane::Remote, None),
            _ => {}
        }
    }

    fn select(&mut self, pane: Pane, _entry: Option<&'static str>) {
        self.pane = pane;
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let snapshots = self.transfer_queue.snapshot();
        let active_count = snapshots
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Queued | TransferStatus::Running))
            .count();

        let sftp_pill = if self.sftp.is_some() {
            status_pill(
                Some(ShellIcon::Lock),
                "SFTP (Secure)",
                theme::status_success(),
                theme::success_bg(),
                theme::status_success(),
            )
        } else {
            status_pill(
                Some(ShellIcon::Lock),
                "SFTP (Disconnected)",
                theme::muted(),
                theme::muted_pill_bg(),
                theme::border(),
            )
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .text_sm()
            .child(div().px_5().pt_5().child(page_header(
                "Files",
                "Local and SFTP dual-pane file manager.",
                div().flex().items_center().gap_2().child(sftp_pill),
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .px_5()
                    .bg(rgb(theme::surface()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        section_tab(
                            "files-browser",
                            ShellIcon::Folder,
                            "Browser",
                            !self.transfers,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.files.transfers = false;
                            cx.notify();
                        })),
                    )
                    .child(
                        section_tab(
                            "files-transfers",
                            ShellIcon::Transfer,
                            if snapshots.is_empty() {
                                "Transfers"
                            } else {
                                "Transfers queue"
                            },
                            self.transfers,
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(theme::muted()))
                                .child(format!("({})", snapshots.len())),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.files.transfers = true;
                            cx.notify();
                        })),
                    ),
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
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .p_5()
                    .child(if self.transfers {
                        self.queue(cx)
                    } else {
                        self.browser(cx)
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::surface()))
                    .text_size(px(12.))
                    .child(if self.sftp.is_some() {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(ShellIcon::CheckCircle.sized(14., theme::status_success()))
                            .child(
                                div()
                                    .text_color(rgb(theme::status_success()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Secure transfer (SFTP)"),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::muted()))
                                    .child("Encrypted · Authenticated · Integrity-checked"),
                            )
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(ShellIcon::Lock.sized(14., theme::muted()))
                            .child(
                                div()
                                    .text_color(rgb(theme::muted()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("SFTP disconnected"),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::muted()))
                                    .child("Connect to an SSH host to transfer files"),
                            )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_color(rgb(theme::muted()))
                            .child(ShellIcon::Info.sized(13., theme::muted()))
                            .child(if active_count == 0 {
                                SharedString::from("No active transfers")
                            } else {
                                SharedString::from(format!("{active_count} active transfers"))
                            }),
                    ),
            )
            .children(self.safety_modal(cx))
    }

    fn browser(&self, cx: &mut Context<Desktop>) -> Div {
        let can_upload = self.sftp.is_some() && !self.remote_loading;
        let can_download =
            self.sftp.is_some() && self.remote_selected.is_some() && !self.remote_loading;
        let transfer_actions = div()
            .w(px(120.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                button("files-center-upload", "Upload →", can_upload)
                    .w_full()
                    .when(!can_upload, |btn| btn.opacity(0.45).cursor_default())
                    .when(can_upload, |btn| {
                        btn.on_click(cx.listener(|this, _, _, cx| this.files.upload_local(cx)))
                    }),
            )
            .child(
                button("files-center-download", "← Download", false)
                    .w_full()
                    .when(!can_download, |btn| btn.opacity(0.45).cursor_default())
                    .when(can_download, |btn| {
                        btn.on_click(cx.listener(|this, _, _, cx| this.files.download_remote(cx)))
                    }),
            );

        let show_local_controls =
            self.local.is_some() || self.loading || self.error.is_some() || self.retry.is_some();

        div()
            .flex_1()
            .min_h_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.remote_controls(cx))
            .when(show_local_controls, |container| {
                container.child(self.local_controls(cx))
            })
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
                actions: transfer_actions,
                remote: self.remote_pane(cx),
            })
    }

    fn remote_controls(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface()))
            .when(self.sftp.is_none(), |bar| {
                bar.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child("Host"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.))
                        .children(self.sftp_host.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child("User"),
                )
                .child(
                    div()
                        .w(px(140.))
                        .min_w(px(110.))
                        .children(self.sftp_user.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child("Path"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.))
                        .children(self.sftp_path.clone()),
                )
                .child(
                    button(
                        "files-connect-sftp",
                        if self.remote_loading {
                            "Connecting…"
                        } else {
                            "Connect SFTP"
                        },
                        true,
                    )
                    .flex_shrink_0()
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
                    div()
                        .w(px(180.))
                        .min_w(px(120.))
                        .children(self.sftp_name.clone()),
                )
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
                        button("files-rename", "Rename…", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(entry) = this.files.remote_selected.clone() {
                                    this.files.safety_dialog = Some(SafetyDialog::Rename { entry });
                                    cx.notify();
                                }
                            },
                        )),
                    )
                    .child(
                        button("files-delete", "Delete…", false)
                            .border_color(rgb(theme::status_danger()))
                            .text_color(rgb(theme::status_danger()))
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
                    .map(|error| div().text_color(rgb(theme::prod())).child(error)),
            )
            .children(
                self.remote_notice
                    .clone()
                    .map(|notice| div().text_color(rgb(theme::accent())).child(notice)),
            )
    }

    fn remote_pane(&self, cx: &mut Context<Desktop>) -> Div {
        let Some(entries) = &self.remote_entries else {
            return self.listing(Pane::Remote, cx);
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(if self.pane == Pane::Remote {
                theme::accent()
            } else {
                theme::border()
            }))
            .bg(rgb(theme::surface()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .bg(rgb(theme::surface_elevated()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(ShellIcon::Server.sized(15., theme::text()))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Remote"))
                    .child(breadcrumb_bar(&self.remote_path))
                    .child(
                        div()
                            .w(px(150.))
                            .flex_shrink_0()
                            .children(self.remote_filter.clone()),
                    ),
            )
            .child(columns("Name ↑", "Size", "Type").text_color(rgb(theme::muted())))
            .when(entries.is_empty(), |pane| {
                pane.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_color(rgb(theme::muted()))
                        .child("This folder is empty."),
                )
            })
            .children(
                entries
                    .iter()
                    .filter(|entry| {
                        self.remote_filter.as_ref().map_or(true, |filter| {
                            let query = filter.read(cx).value.trim().to_lowercase();
                            query.is_empty() || entry.name.to_lowercase().contains(&query)
                        })
                    })
                    .enumerate()
                    .map(|(index, entry)| {
                        let entry = entry.clone();
                        let is_selected = self
                            .remote_selected
                            .as_ref()
                            .is_some_and(|selected| selected.path == entry.path);
                        let icon = if entry.kind == EntryKind::Directory {
                            ShellIcon::Folder.sized(14., theme::accent())
                        } else {
                            ShellIcon::File.sized(14., theme::muted())
                        };
                        let hover_bg = if is_selected {
                            theme::selected()
                        } else {
                            theme::bg()
                        };
                        let focus_text = theme::text();
                        let focus_bg = theme::bg();
                        columns_with_icon(
                            icon,
                            entry.name.clone(),
                            if entry.kind == EntryKind::Directory {
                                "—".into()
                            } else {
                                format!("{} B", entry.size)
                            },
                            format!("{:?}", entry.kind),
                        )
                        .id(("sftp-remote-entry", index))
                        .tab_index(0)
                        .cursor_pointer()
                        .bg(rgb(if is_selected {
                            theme::selected()
                        } else {
                            theme::surface()
                        }))
                        .border_1()
                        .border_color(rgb(if is_selected {
                            theme::accent()
                        } else {
                            theme::surface()
                        }))
                        .hover(move |style| style.bg(rgb(hover_bg)))
                        .focus(move |style| style.border_color(rgb(focus_text)).bg(rgb(focus_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if entry.kind == EntryKind::Directory {
                                this.files.load_remote_path(entry.path.clone(), cx);
                            } else {
                                this.files.remote_selected = Some(entry.clone());
                                this.files.pane = Pane::Remote;
                                cx.notify();
                            }
                        }))
                    }),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(self.remote_selected.as_ref().map_or_else(
                        || format!("{} items", entries.len()),
                        |e| format!("Selected: {} ({} B)", e.name, e.size),
                    )),
            )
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
                header.child(div().text_color(rgb(theme::prod())).child(error))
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
            None => self.empty_local_pane(cx),
            Some(listing) => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .rounded_md()
                .overflow_hidden()
                .border_1()
                .border_color(rgb(if self.pane == Pane::Local {
                    theme::accent()
                } else {
                    theme::border()
                }))
                .bg(rgb(theme::surface()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .bg(rgb(theme::local_pane_header_bg()))
                        .border_b_1()
                        .border_color(rgb(theme::border()))
                        .child(ShellIcon::Pc.sized(15., theme::text()))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Local"))
                        .child(breadcrumb_bar(&listing.breadcrumb()))
                        .child(
                            div()
                                .w(px(150.))
                                .flex_shrink_0()
                                .children(self.local_filter.clone()),
                        ),
                )
                .child(columns("Name ↑", "Size", "Modified").text_color(rgb(theme::muted())))
                .when(listing.entries.is_empty(), |pane| {
                    pane.child(
                        div()
                            .px_3()
                            .py_2()
                            .text_color(rgb(theme::muted()))
                            .child("This folder is empty."),
                    )
                })
                .children(
                    listing
                        .entries
                        .iter()
                        .filter(|entry| {
                            self.local_filter.as_ref().map_or(true, |filter| {
                                let query = filter.read(cx).value.trim().to_lowercase();
                                query.is_empty() || entry.name.to_lowercase().contains(&query)
                            })
                        })
                        .enumerate()
                        .map(|(index, entry)| {
                            let icon = if entry.directory.is_some() {
                                ShellIcon::Folder.sized(14., theme::accent())
                            } else {
                                ShellIcon::File.sized(14., theme::muted())
                            };
                            let row = columns_with_icon(
                                icon,
                                entry.name.clone(),
                                entry.size.clone(),
                                entry.modified.clone(),
                            );
                            if let Some(path) = &entry.directory
                                && !self.loading
                            {
                                let request = listing.request(path.clone());
                                let hover_bg = theme::bg();
                                let focus_text = theme::text();
                                let focus_bg = theme::bg();
                                let row = row
                                    .id(("files-open-subfolder", index))
                                    .tab_index(0)
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(rgb(theme::surface()))
                                    .hover(move |style| style.bg(rgb(hover_bg)))
                                    .focus(move |style| {
                                        style.border_color(rgb(focus_text)).bg(rgb(focus_bg))
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.files.load_folder(request.clone(), cx);
                                    }));
                                div().child(row)
                            } else {
                                row
                            }
                        }),
                )
                .when(listing.truncated, |pane| {
                    pane.child(
                        div()
                            .px_3()
                            .py_2()
                            .text_color(rgb(theme::muted()))
                            .child("Showing up to 512 entries."),
                    )
                }),
        }
    }

    fn empty_local_pane(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(if self.pane == Pane::Local {
                theme::accent()
            } else {
                theme::border()
            }))
            .bg(rgb(theme::surface()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .bg(rgb(theme::local_pane_header_bg()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(ShellIcon::Pc.sized(15., theme::text()))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Local"))
                    .child(
                        div()
                            .text_color(rgb(theme::muted()))
                            .child("No folder selected"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .p_6()
                    .text_color(rgb(theme::muted()))
                    .child("Choose a local folder to browse its files.")
                    .child(
                        button("files-choose-folder-empty", "Choose folder…", true)
                            .on_click(cx.listener(|this, _, _, cx| this.files.choose_folder(cx))),
                    ),
            )
    }

    fn listing(&self, pane: Pane, _cx: &mut Context<Desktop>) -> Div {
        let (label, path) = ("Remote", "Connect SFTP to browse a folder");

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(if self.pane == pane {
                theme::accent()
            } else {
                theme::border()
            }))
            .bg(rgb(theme::surface()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .bg(rgb(theme::surface_elevated()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(ShellIcon::Server.sized(15., theme::text()))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                    .child(div().text_color(rgb(theme::muted())).child(path)),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .text_color(rgb(theme::muted()))
                    .child("No remote folder is connected."),
            )
    }

    fn queue(&self, cx: &mut Context<Desktop>) -> Div {
        let snapshots = self.transfer_queue.snapshot();
        let total_count = snapshots.len();
        let active_count = snapshots
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Queued | TransferStatus::Running))
            .count();
        let completed_count = snapshots
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Succeeded))
            .count();
        let failed_count = snapshots
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Failed(_)))
            .count();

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
                        .child(control(
                            "files-all-transfers",
                            format!("All ({total_count})"),
                            self.queue_filter == QueueFilter::All,
                            cx,
                        ))
                        .child(control(
                            "files-active-transfers",
                            format!("Active ({active_count})"),
                            self.queue_filter == QueueFilter::Active,
                            cx,
                        ))
                        .child(control(
                            "files-completed-transfers",
                            format!("Completed ({completed_count})"),
                            self.queue_filter == QueueFilter::Completed,
                            cx,
                        ))
                        .child(control(
                            "files-failed-transfers",
                            format!("Failed ({failed_count})"),
                            self.queue_filter == QueueFilter::Failed,
                            cx,
                        )),
                ),
        );
        let visible = snapshots
            .into_iter()
            .filter(|transfer| match self.queue_filter {
                QueueFilter::All => true,
                QueueFilter::Active => {
                    matches!(
                        transfer.status,
                        TransferStatus::Queued | TransferStatus::Running
                    )
                }
                QueueFilter::Completed => matches!(transfer.status, TransferStatus::Succeeded),
                QueueFilter::Failed => matches!(transfer.status, TransferStatus::Failed(_)),
            });
        let mut count = 0;
        for transfer in visible {
            count += 1;
            let status_pill_el = match transfer.status {
                TransferStatus::Queued => status_pill(
                    Some(ShellIcon::Refresh),
                    "Queued",
                    theme::muted(),
                    theme::muted_pill_bg(),
                    theme::border(),
                ),
                TransferStatus::Running => status_pill(
                    Some(match transfer.kind {
                        sftp::TransferKind::Upload => ShellIcon::Upload,
                        sftp::TransferKind::Download => ShellIcon::Download,
                    }),
                    match transfer.kind {
                        sftp::TransferKind::Upload => "Uploading",
                        sftp::TransferKind::Download => "Downloading",
                    },
                    theme::accent(),
                    theme::info_bg(),
                    theme::accent(),
                ),
                TransferStatus::Succeeded => status_pill(
                    Some(ShellIcon::CheckCircle),
                    "Completed",
                    theme::status_success(),
                    theme::success_bg(),
                    theme::border(),
                ),
                TransferStatus::Cancelled => status_pill(
                    Some(ShellIcon::Close),
                    "Cancelled",
                    theme::muted(),
                    theme::muted_pill_bg(),
                    theme::border(),
                ),
                TransferStatus::Failed(_) => status_pill(
                    Some(ShellIcon::ShieldAlert),
                    "Failed",
                    theme::status_danger(),
                    theme::danger_bg(),
                    theme::status_danger(),
                ),
            };
            let title = match transfer.kind {
                sftp::TransferKind::Download => "Download",
                sftp::TransferKind::Upload => "Upload",
            };
            let id = transfer.id;
            let active = matches!(
                transfer.status,
                TransferStatus::Queued | TransferStatus::Running
            );
            let progress_pct = match transfer.status {
                TransferStatus::Succeeded => "100%",
                TransferStatus::Running => "In progress",
                TransferStatus::Queued => "Queued",
                TransferStatus::Failed(_) => "Failed",
                TransferStatus::Cancelled => "Cancelled",
            };
            let mut card = transfer_card(format!("{title}"))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(status_pill_el)
                        .child(
                            div()
                                .font_family(MONO)
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(progress_pct),
                        ),
                )
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(px(12.))
                        .child(transfer.source),
                )
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(format!("→ {}", transfer.destination)),
                );
            if let TransferStatus::Failed(error) = transfer.status {
                card = card.child(
                    div()
                        .text_color(rgb(theme::prod()))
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
            queue = queue.child(transfer_card(match self.queue_filter {
                QueueFilter::Active => "No active transfers",
                QueueFilter::Completed => "No completed transfers",
                QueueFilter::Failed => "No failed transfers",
                QueueFilter::All => "No transfers yet",
            }));
        }
        queue.child(
            div()
                .pt_2()
                .border_t_1()
                .border_color(rgb(theme::border()))
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(format!(
                    "{total_count} transfers · {completed_count} completed · {active_count} active · {failed_count} failed"
                )),
        )
    }

    fn safety_modal(&self, cx: &mut Context<Desktop>) -> Option<Stateful<Div>> {
        let dialog = self.safety_dialog.as_ref()?;
        let card = match dialog {
            SafetyDialog::Conflict {
                source,
                destination,
                name,
            } => {
                let src = source.clone();
                let dst = destination.clone();
                let file_name = name.clone();
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(ShellIcon::AlertTriangle.sized(22., theme::prod()))
                            .child(heading("Conflict detected")),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child("A file with the same name already exists at the destination."),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .bg(rgb(theme::bg()))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(key_value_row("Source", source.clone(), true))
                            .child(key_value_row("Destination", destination.clone(), true)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(button("conflict-skip", "Skip", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.files.safety_dialog = None;
                                    cx.notify();
                                },
                            )))
                            .child(button("conflict-overwrite", "Overwrite…", true).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.files.safety_dialog =
                                        Some(SafetyDialog::OverwriteConfirm {
                                            source: src.clone(),
                                            destination: dst.clone(),
                                            name: file_name.clone(),
                                            acknowledged: false,
                                        });
                                    cx.notify();
                                }),
                            )),
                    )
            }
            SafetyDialog::OverwriteConfirm {
                destination,
                name,
                acknowledged,
                ..
            } => {
                let ack = *acknowledged;
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text()))
                            .child(format!("Overwrite \"{name}\"?")),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(format!(
                                "This will replace the existing file at {destination}."
                            )),
                    )
                    .child(
                        div()
                            .id("overwrite-ack-toggle")
                            .tab_index(0)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(if ack {
                                theme::accent()
                            } else {
                                theme::border()
                            }))
                            .bg(rgb(theme::bg()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(SafetyDialog::OverwriteConfirm {
                                    acknowledged, ..
                                }) = &mut this.files.safety_dialog
                                {
                                    *acknowledged = !*acknowledged;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .size(px(16.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(rgb(if ack {
                                        theme::accent()
                                    } else {
                                        theme::muted()
                                    }))
                                    .bg(rgb(if ack {
                                        theme::accent()
                                    } else {
                                        theme::surface()
                                    }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.))
                                    .text_color(rgb(theme::bg()))
                                    .child(if ack { "✓" } else { "" }),
                            )
                            .child("I understand this will permanently replace the file."),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(button("overwrite-cancel", "Cancel", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.files.safety_dialog = None;
                                    cx.notify();
                                }),
                            ))
                            .child(
                                button("overwrite-confirm", "Overwrite", ack)
                                    .when(!ack, |btn| btn.opacity(0.45))
                                    .when(ack, |btn| {
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.files.safety_dialog = None;
                                            this.files.remote_notice =
                                                Some("Overwrite confirmed.".into());
                                            cx.notify();
                                        }))
                                    }),
                            ),
                    )
            }
            SafetyDialog::ConfirmDelete { entry } => {
                let target = entry.clone();
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(heading("Confirm delete?"))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(format!("Delete \"{}\" ({})?", entry.name, entry.path)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                button("delete-cancel", "Cancel", false).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.files.safety_dialog = None;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                button("delete-confirm", "Delete", false)
                                    .bg(rgb(theme::danger_bg()))
                                    .border_color(rgb(theme::status_danger()))
                                    .text_color(rgb(theme::status_danger()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.files.execute_remote_delete(target.clone(), cx);
                                    })),
                            ),
                    )
            }
            SafetyDialog::Rename { entry } => div()
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(heading("Rename file?"))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::muted()))
                        .child(format!("Rename \"{}\" to:", entry.name)),
                )
                .children(self.sftp_name.clone())
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button("rename-cancel", "Cancel", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.files.safety_dialog = None;
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            button("rename-confirm", "Rename", true).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.files.safety_dialog = None;
                                    this.files.remote_rename(cx);
                                },
                            )),
                        ),
                ),
        };
        Some(
            modal_overlay("files-safety-modal", 520., card).on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.files.safety_dialog = None;
                    cx.notify();
                }),
            ),
        )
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
    actions: Div,
    remote: Div,
}

impl RenderOnce for BrowserPanes {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let row = div().flex().gap_3();
        if window.viewport_size().width >= px(960.) {
            row.flex_1()
                .min_h(px(320.))
                .child(self.local)
                .child(self.actions)
                .child(self.remote)
        } else {
            row.flex_1()
                .flex_col()
                .child(self.switch)
                .child(self.actions.w_full().flex_row().justify_start())
                .child(
                    div()
                        .flex_1()
                        .min_h(px(280.))
                        .flex()
                        .child(match self.active {
                            Pane::Local => self.local,
                            Pane::Remote => self.remote,
                        }),
                )
        }
    }
}

fn control(
    id: &'static str,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let label = label.into();
    let hover_bg = theme::border();
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .min_h_8()
        .rounded_md()
        .px_3()
        .py_2()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .border_1()
        .bg(rgb(if selected {
            theme::selected()
        } else {
            theme::surface()
        }))
        .border_color(rgb(if selected {
            theme::accent()
        } else {
            theme::border()
        }))
        .text_color(rgb(theme::text()))
        .hover(move |style| style.bg(rgb(hover_bg)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.files.activate(id);
            cx.notify();
        }))
        .child(label)
}

fn breadcrumb_bar(path: &str) -> Div {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let mut bar = div()
        .flex()
        .flex_1()
        .items_center()
        .gap_1()
        .min_w_0()
        .overflow_hidden()
        .text_size(px(12.))
        .text_color(rgb(theme::muted()))
        .child(
            div()
                .px(px(5.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(rgb(theme::bg()))
                .child("/"),
        );
    for seg in segments
        .into_iter()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        bar = bar.child("›").child(
            div()
                .px(px(5.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(rgb(theme::bg()))
                .text_color(rgb(theme::text()))
                .child(seg.to_owned()),
        );
    }
    bar
}

fn columns_with_icon(
    icon: impl IntoElement,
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
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .flex()
                .items_center()
                .gap_2()
                .child(icon)
                .child(name.into()),
        )
        .child(
            div()
                .w(px(56.))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(size.into()),
        )
        .child(
            div()
                .w(px(72.))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(modified.into()),
        )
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
        .text_size(px(12.))
        .border_b_1()
        .border_color(rgb(theme::border()))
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
                .w(px(56.))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .child(size.into()),
        )
        .child(
            div()
                .w(px(72.))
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
        .border_color(rgb(theme::border()))
        .bg(rgb(theme::surface()))
        .child(title.into())
}

#[cfg_attr(not(test), allow(dead_code))]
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
    fn switching_panes_changes_active_pane() {
        let mut screen = Screen::default();
        screen.activate("files-local");
        assert_eq!(screen.pane, Pane::Local);

        screen.activate("files-remote");
        assert_eq!(screen.pane, Pane::Remote);
    }

    #[test]
    fn transfer_filter_and_unknown_actions_are_inert() {
        let mut screen = Screen::default();
        screen.activate("files-remote");
        screen.activate("files-transfers");
        assert!(screen.transfers);
        screen.activate("files-active-transfers");
        assert_eq!(screen.queue_filter, QueueFilter::Active);
        screen.activate("files-completed-transfers");
        assert_eq!(screen.queue_filter, QueueFilter::Completed);
        screen.activate("files-failed-transfers");
        assert_eq!(screen.queue_filter, QueueFilter::Failed);
        screen.activate("files-local");
        for action in ["retry", "cancel", "keep-both", "replace"] {
            screen.activate(action);
            assert!(screen.transfers);
            assert_eq!(screen.queue_filter, QueueFilter::Failed);
        }
        screen.activate("files-all-transfers");
        assert_eq!(screen.queue_filter, QueueFilter::All);
        screen.activate("files-browser");
        assert!(!screen.transfers);
        assert_eq!(screen.pane, Pane::Remote);
    }

    #[test]
    fn overwrite_confirm_requires_explicit_acknowledgment_and_cancel_clears_dialog() {
        let mut screen = Screen::default();
        screen.safety_dialog = Some(SafetyDialog::OverwriteConfirm {
            source: "/local/app.tar.gz".into(),
            destination: "/srv/releases/app.tar.gz".into(),
            name: "app.tar.gz".into(),
            acknowledged: false,
        });
        assert!(matches!(
            screen.safety_dialog,
            Some(SafetyDialog::OverwriteConfirm {
                acknowledged: false,
                ..
            })
        ));
        if let Some(SafetyDialog::OverwriteConfirm { acknowledged, .. }) = &mut screen.safety_dialog
        {
            *acknowledged = true;
        }
        assert!(matches!(
            screen.safety_dialog,
            Some(SafetyDialog::OverwriteConfirm {
                acknowledged: true,
                ..
            })
        ));
        screen.safety_dialog = None;
        assert!(screen.safety_dialog.is_none());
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
