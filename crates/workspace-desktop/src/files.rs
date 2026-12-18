use gpui::{App, Context, Div, Stateful, Window, div, prelude::*, px, rgb};

use super::{
    Desktop,
    components::{button, heading},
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
}

impl Screen {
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
                    .child(
                        div()
                            .text_color(rgb(ACCENT))
                            .child("Offline preview · Sample data"),
                    ),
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
            .child(
                unavailable_actions(["Upload", "Download", "New folder", "Delete", "Refresh"])
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child("File operations unavailable offline"),
                    ),
            )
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
                local: self.listing(Pane::Local, cx),
                remote: self.listing(Pane::Remote, cx),
            })
            .child(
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
    }

    fn listing(&self, pane: Pane, cx: &mut Context<Desktop>) -> Div {
        let (label, path) = match pane {
            Pane::Local => ("Local", LOCAL_PATH),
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
        if self.active_only {
            queue = queue.child(transfer_card("No active transfers"));
        } else {
            queue = queue
                .child(
                    transfer_card("Download db-dump.sql")
                        .child(
                            div()
                                .text_color(rgb(PROD))
                                .child("Sample failure · Connection timed out"),
                        )
                        .child(format!(
                            "{HOST}:/var/backups/db-dump.sql → ~/Downloads/db-dump.sql"
                        ))
                        .child(
                            unavailable_actions(["Retry"])
                                .child(div().text_color(rgb(MUTED)).child("Unavailable offline")),
                        ),
                )
                .child(
                    transfer_card("Upload app.conf")
                        .child(
                            div()
                                .text_color(rgb(ACCENT))
                                .child("File conflict · Waiting for a decision"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .text_color(rgb(MUTED))
                                .child(div().child(format!(
                                    "Existing (remote) · {HOST}:{REMOTE_PATH}/app.conf · 8.2 KB"
                                )))
                                .child(div().child(format!(
                                    "Incoming (local) · {LOCAL_PATH}/app.conf · 8.4 KB"
                                ))),
                        )
                        .child(
                            unavailable_actions(["Cancel", "Keep both", "Replace"])
                                .child(div().text_color(rgb(MUTED)).child("Unavailable offline")),
                        ),
                );
        }
        queue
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
            row.child(self.local).child(self.remote)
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

fn columns(name: &'static str, size: &'static str, modified: &'static str) -> Div {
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
                .child(name),
        )
        .child(
            div()
                .w(px(48.))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .child(size),
        )
        .child(
            div()
                .w(px(58.))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_right()
                .child(modified),
        )
}

fn unavailable_actions(labels: impl IntoIterator<Item = &'static str>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(labels.into_iter().map(|label| {
            div()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(SURFACE))
                .text_color(rgb(MUTED))
                .px_2()
                .py_1()
                .child(label)
        }))
}

fn transfer_card(title: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(SURFACE))
        .child(title)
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
}
