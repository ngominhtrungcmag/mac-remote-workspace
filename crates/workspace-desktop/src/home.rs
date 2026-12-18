use std::time::Duration;

use gpui::{Context, Div, FontWeight, Stateful, div, prelude::*, px, rgb};

use super::{
    Desktop,
    components::{button, heading},
    theme::{ACCENT, BG, BORDER, MUTED, PROD, SURFACE, TEXT},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Production,
    Staging,
    Tools,
    Lab,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Self::Production => "Production",
            Self::Staging => "Staging",
            Self::Tools => "Tools",
            Self::Lab => "Lab",
        }
    }
}

const FILTERS: [(&str, Option<Group>); 5] = [
    ("all-groups", None),
    ("production", Some(Group::Production)),
    ("staging", Some(Group::Staging)),
    ("tools", Some(Group::Tools)),
    ("lab", Some(Group::Lab)),
];

struct Host {
    name: &'static str,
    address: &'static str,
    environment: &'static str,
    group: Group,
}

const HOSTS: &[Host] = &[
    Host {
        name: "web-01",
        address: "192.0.2.14",
        environment: "PROD",
        group: Group::Production,
    },
    Host {
        name: "db-01",
        address: "192.0.2.21",
        environment: "PROD",
        group: Group::Production,
    },
    Host {
        name: "stg-web-01",
        address: "198.51.100.14",
        environment: "STG",
        group: Group::Staging,
    },
    Host {
        name: "bastion-01",
        address: "203.0.113.4",
        environment: "SHARED",
        group: Group::Tools,
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Load {
    Ready,
    Loading,
    Failed,
}

pub(super) struct Screen {
    hosts: &'static [Host],
    group: Option<Group>,
    selected: Option<&'static str>,
    load: Load,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            hosts: HOSTS,
            group: None,
            selected: Some(HOSTS[0].name),
            load: Load::Ready,
        }
    }
}

impl Screen {
    pub(super) fn activate(&mut self, action: &'static str) {
        let action = if action == "clear-filter" {
            "all-groups"
        } else {
            action
        };
        match action {
            "empty-inventory" if self.load != Load::Loading => {
                self.hosts = &[];
                self.group = None;
                self.selected = None;
                self.load = Load::Ready;
            }
            "fail-load" if self.load != Load::Loading => self.load = Load::Failed,
            "retry" if self.load != Load::Loading => self.load = Load::Loading,
            "finish-load" if self.load == Load::Loading => {
                self.hosts = HOSTS;
                self.load = Load::Ready;
            }
            _ => {
                if let Some((_, group)) = FILTERS.iter().find(|(id, _)| *id == action) {
                    self.group = *group;
                    if self.selected_host().is_none() {
                        self.selected = None;
                    }
                } else if self.visible_hosts().any(|host| host.name == action) {
                    self.selected = Some(action);
                }
            }
        }
    }

    fn visible_hosts(&self) -> impl Iterator<Item = &'static Host> + '_ {
        self.hosts
            .iter()
            .filter(|host| self.group.is_none_or(|group| host.group == group))
    }

    fn selected_host(&self) -> Option<&'static Host> {
        self.visible_hosts()
            .find(|host| self.selected == Some(host.name))
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let status = match self.load {
            Load::Loading => Some("Loading sample inventory…"),
            Load::Failed if self.hosts.is_empty() => Some("Couldn’t load the sample inventory."),
            Load::Failed => {
                Some("Couldn’t reload the sample inventory. Showing the last loaded sample.")
            }
            Load::Ready if self.hosts.is_empty() => Some("No hosts in this sample."),
            Load::Ready if self.visible_hosts().next().is_none() => Some("No hosts in this group."),
            Load::Ready => None,
        };

        let inventory = panel()
            .flex_grow()
            .flex_basis(px(480.))
            .child(heading("Recent hosts"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_color(rgb(MUTED)).child("Group"))
                    .children(FILTERS.into_iter().map(|(id, group)| {
                        control(
                            id,
                            group.map_or("All groups", Group::label),
                            self.group == group,
                            cx,
                        )
                    })),
            )
            .children(status.map(|message| div().text_color(rgb(MUTED)).child(message)))
            .when(self.visible_hosts().next().is_some(), |inventory| {
                inventory.child(
                    div()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .text_color(rgb(MUTED))
                                .child(div().flex_1().child("Host"))
                                .child(div().w(px(108.)).child("Address"))
                                .child(div().w(px(64.)).child("Env.")),
                        )
                        .children(
                            self.visible_hosts()
                                .map(|host| host_row(host, self.selected == Some(host.name), cx)),
                        ),
                )
            })
            .when(
                self.load == Load::Ready
                    && self.group.is_some()
                    && self.visible_hosts().next().is_none(),
                |inventory| inventory.child(control("clear-filter", "Clear filter", false, cx)),
            );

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
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_color(rgb(MUTED))
                                    .child("Offline preview · Sample inventory"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_start()
                                    .gap_3()
                                    .child(inventory)
                                    .child(inspector(self.selected_host())),
                            )
                            .child(self.fixture_controls(cx)),
                    ),
            )
    }

    fn fixture_controls(&self, cx: &mut Context<Desktop>) -> Div {
        let controls = div().flex().flex_wrap().gap_2().items_center();
        if self.load == Load::Loading {
            return controls.child(disabled_action("Reload sample"));
        }

        let reload_label = match (self.load, self.hosts.is_empty()) {
            (Load::Failed, _) => "Retry sample load",
            (_, true) => "Load sample hosts",
            _ => "Reload sample",
        };

        controls
            .child(
                button("home-reload", reload_label, false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.home.activate("retry");
                        cx.notify();
                        let executor = cx.background_executor().clone();
                        cx.spawn(async move |view, cx| {
                            executor.timer(Duration::from_millis(250)).await;
                            let _ = view.update(cx, |this, cx| {
                                this.home.activate("finish-load");
                                cx.notify();
                            });
                        })
                        .detach();
                    },
                )),
            )
            .child(control("empty-inventory", "Show empty sample", false, cx))
            .child(control("fail-load", "Simulate load error", false, cx))
    }
}

fn control(
    action: &'static str,
    label: &'static str,
    selected: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    button(action, label, selected).on_click(cx.listener(move |this, _, _, cx| {
        this.home.activate(action);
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

fn environment(host: &Host) -> Div {
    div()
        .text_color(rgb(if host.group == Group::Production {
            PROD
        } else {
            TEXT
        }))
        .font_weight(FontWeight::SEMIBOLD)
        .child(host.environment)
}

fn host_row(host: &'static Host, selected: bool, cx: &mut Context<Desktop>) -> Stateful<Div> {
    div()
        .id(host.name)
        .tab_index(0)
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(32.))
        .px_2()
        .border_1()
        .border_color(rgb(if selected { ACCENT } else { BORDER }))
        .bg(rgb(if selected { BG } else { SURFACE }))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(BG)))
        .focus(|style| style.border_color(rgb(TEXT)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(host.name),
        )
        .child(div().w(px(108.)).flex_shrink_0().child(host.address))
        .child(div().w(px(64.)).flex_shrink_0().child(environment(host)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.home.activate(host.name);
            cx.notify();
        }))
}

fn inspector(host: Option<&Host>) -> Div {
    let inspector = panel().flex_grow().flex_basis(px(228.));
    let Some(host) = host else {
        return inspector
            .child(heading("Host details"))
            .child(div().text_color(rgb(MUTED)).child("Select a host."));
    };

    inspector
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(heading(host.name))
                .child(environment(host)),
        )
        .child(div().text_color(rgb(MUTED)).child("SSH · Disconnected"))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(disabled_action("Connect"))
                .child(disabled_action("Open SFTP"))
                .child(disabled_action("Edit host"))
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("Host actions are unavailable in this preview."),
                ),
        )
        .child(
            div()
                .border_t_1()
                .border_color(rgb(BORDER))
                .pt_2()
                .flex()
                .flex_col()
                .gap_1()
                .children(
                    [
                        ("Address", host.address),
                        ("Port", "22"),
                        ("Group", host.group.label()),
                    ]
                    .into_iter()
                    .map(|(label, value)| {
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(div().w(px(64.)).text_color(rgb(MUTED)).child(label))
                            .child(value)
                    }),
                ),
        )
}

fn disabled_action(label: &'static str) -> Div {
    div()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .px_3()
        .py_2()
        .text_color(rgb(MUTED))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_follows_visible_inventory() {
        let mut screen = Screen::default();
        screen.activate("db-01");
        assert_eq!(screen.selected_host().map(|host| host.name), Some("db-01"));
        screen.activate("staging");
        assert!(screen.selected_host().is_none());
        screen.activate("db-01");
        assert_eq!(screen.selected, None);
        screen.activate("stg-web-01");
        screen.activate("clear-filter");
        assert_eq!(screen.visible_hosts().count(), HOSTS.len());
        assert_eq!(screen.selected, Some("stg-web-01"));
        screen.activate("lab");
        assert_eq!(screen.visible_hosts().count(), 0);
        assert_eq!(screen.selected, None);
    }

    #[test]
    fn failed_reload_keeps_the_last_sample_and_retry_recovers() {
        let mut screen = Screen::default();
        screen.activate("fail-load");
        assert!(screen.load == Load::Failed);
        assert_eq!(screen.visible_hosts().count(), HOSTS.len());
        screen.activate("retry");
        assert!(screen.load == Load::Loading);
        screen.activate("finish-load");
        assert!(screen.load == Load::Ready);
        assert_eq!(screen.selected, Some("web-01"));

        screen.activate("empty-inventory");
        screen.activate("finish-load");
        assert_eq!(screen.visible_hosts().count(), 0);
        assert!(screen.selected_host().is_none());
        screen.activate("retry");
        screen.activate("finish-load");
        assert_eq!(screen.visible_hosts().count(), HOSTS.len());
    }
}
