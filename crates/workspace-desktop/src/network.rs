use gpui::{Context, Div, div, prelude::*, px, rgb};

use super::{
    Desktop, MONO,
    components::{button, heading},
    theme::{ACCENT, BG, BORDER, MUTED, PROD, SURFACE, TEXT},
};

const LISTENERS: [&str; 3] = ["127.0.0.1:5433", "127.0.0.1:8081", "127.0.0.1:6380"];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Section {
    #[default]
    Tunnels,
    ProxyJump,
    Serial,
}

const TABS: [(Section, &str, &str); 3] = [
    (Section::Tunnels, "network-tunnels", "Local Tunnels"),
    (Section::ProxyJump, "network-proxy", "ProxyJump"),
    (Section::Serial, "network-serial", "Serial Console"),
];

#[derive(Default)]
pub(super) struct Screen {
    section: Section,
    show_failure: bool,
}

impl Screen {
    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let content = match self.section {
            Section::Tunnels => local_tunnels(self.show_failure, cx),
            Section::ProxyJump => proxy_jump(),
            Section::Serial => serial_console(),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(rgb(BG))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(rgb(TEXT))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .children(TABS.map(|(section, id, label)| {
                        let selected = self.section == section;
                        button(id, label, false)
                            .h(px(40.))
                            .when(selected, |tab| {
                                tab.bg(rgb(0x30344D)).border_color(rgb(ACCENT))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.network.section = section;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .id(match self.section {
                        Section::Tunnels => "tunnels-content",
                        Section::ProxyJump => "proxy-content",
                        Section::Serial => "serial-content",
                    })
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .child(content),
            )
    }
}

fn local_tunnels(show_failure: bool, cx: &mut Context<Desktop>) -> Div {
    screen(
        "Local Tunnels",
        "Forward local ports to remote services through SSH.",
    )
    .child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                button(
                    "network-failure",
                    if show_failure {
                        "Hide sample failure"
                    } else {
                        "Show sample failure"
                    },
                    false,
                )
                .py_1()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.network.show_failure = !this.network.show_failure;
                    cx.notify();
                })),
            )
            .child(
                div()
                    .rounded_md()
                    .px_3()
                    .py_1()
                    .bg(rgb(SURFACE))
                    .text_color(rgb(MUTED))
                    .child("+ New Tunnel · Unavailable offline"),
            ),
    )
    .when(show_failure, |page| {
        page.child(
            panel().border_color(rgb(PROD)).child(
                row([
                    "Sample failure · Local port already in use",
                    "Retry unavailable offline",
                ])
                .text_color(rgb(PROD)),
            ),
        )
    })
    .child(
        panel()
            .child(
                row([
                    "Name ↑",
                    "Local (Listen)",
                    "Forward (Remote)",
                    "Via (Bastion)",
                    "Status",
                    "Actions",
                ])
                .text_color(rgb(MUTED)),
            )
            .child(
                row([
                    "db-lab",
                    LISTENERS[0],
                    "db-lab:5432",
                    "bastion",
                    "Running",
                    "Stop",
                ])
                .bg(rgb(0x30344D)),
            )
            .child(row([
                "web-dev",
                LISTENERS[1],
                "web-01:80",
                "bastion",
                "Stopped",
                "Start",
            ]))
            .child(row([
                "redis-lab",
                LISTENERS[2],
                "redis-01:6379",
                "bastion",
                "Stopped",
                "Start",
            ])),
    )
    .child(
        panel()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child("db-lab")
                    .child(badge("Running"))
                    .child(div().flex_1())
                    .child("Start time  Jan 22, 14:05:17")
                    .child("Uptime  2 h 31 m"),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .py_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(268.))
                            .border_r_1()
                            .border_color(rgb(BORDER))
                            .child(detail("Local (listen)", LISTENERS[0]))
                            .child(detail("Forward (remote)", "db-lab:5432"))
                            .child(detail("Via (bastion)", "bastion")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(290.))
                            .child(detail("Protocol", "TCP"))
                            .child(detail("Mode", "Local forwarding (−L)"))
                            .child(detail("SSH user", "ops@bastion"))
                            .child(detail("Target", "db-lab (172.20.10.45)")),
                    ),
            ),
    )
    .child(
        div()
            .text_color(rgb(MUTED))
            .child("No live tunnels in this preview."),
    )
}

fn badge(value: &'static str) -> Div {
    let positive = value != "Stopped";
    div()
        .rounded_md()
        .px_2()
        .text_size(px(13.))
        .bg(rgb(if positive { 0x20392A } else { BORDER }))
        .text_color(rgb(if positive { 0x9CE69D } else { TEXT }))
        .child(value)
}

fn detail(label: &'static str, value: &'static str) -> Div {
    div()
        .flex()
        .gap_2()
        .px_3()
        .py_1()
        .text_size(px(13.))
        .child(div().w(px(112.)).text_color(rgb(MUTED)).child(label))
        .child(div().flex_1().min_w_0().font_family(MONO).child(value))
}

fn field(label: &'static str, value: &'static str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(div().text_color(rgb(MUTED)).child(label))
        .child(
            div()
                .mt_1()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(SURFACE))
                .px_2()
                .py_1()
                .child(value),
        )
}

fn proxy_jump() -> Div {
    screen(
        "ProxyJump",
        "Configure a chained SSH connection using multiple jump hosts (ProxyJump).",
    )
    .child(
        div()
            .flex()
            .gap_3()
            .child(field("Name", "web-01 chain"))
            .child(field("Target (final host)", "web-01   @   ops")),
    )
    .child(
        panel()
            .child(row(["Hops (in order)", "Add Hop · Unavailable offline"]))
            .child(row(["#", "Jump host", "User", "Trust", "Address"]).text_color(rgb(MUTED)))
            .child(row(["1", "jump-01", "ops", "Trusted", "10.0.0.11"]))
            .child(row(["2", "jump-02", "ops", "Trusted", "10.0.0.12"]).bg(rgb(0x30344D))),
    )
    .child(
        panel()
            .child(row(["Connection chain", "Trust status"]).text_color(rgb(MUTED)))
            .child(row([
                "jump-01  →  jump-02  →  web-01",
                "All sample hops trusted",
            ])),
    )
}

fn serial_console() -> Div {
    screen(
        "Serial Console",
        "Connect to a local serial device (UART) and view live output.",
    )
    .child(
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                panel()
                    .w(px(290.))
                    .child(row(["Port", "usbserial  ▾"]))
                    .child(row(["Baud rate", "115200  ▾"]))
                    .child(row(["Data bits", "8  ▾"]))
                    .child(row(["Parity", "None  ▾"]))
                    .child(row(["Stop bits", "1  ▾"]))
                    .child(row(["Flow control", "None  ▾"]))
                    .child(row(["Connect unavailable offline"]).text_color(rgb(ACCENT))),
            )
            .child(
                panel()
                    .flex_1()
                    .min_w(px(320.))
                    .child(row(["Output", "Settings", "Sample output"]))
                    .child(
                        div().flex().flex_col().p_3().font_family(MONO).children(
                            [
                                "[14:37:12.410]  Booting device…",
                                "[14:37:12.643]  ROM v1.4.0",
                                "[14:37:12.980]  Board: RW-2000 (rev B)",
                                "[14:37:13.215]  Initializing peripherals…",
                                "[14:37:13.806]  UART: 115200 8N1",
                                "[14:37:14.337]  Storage: 256 MB OK",
                                "[14:37:14.812]  Network: not configured",
                                "[14:37:15.006]  System ready.",
                            ]
                            .map(|line| div().child(line)),
                        ),
                    ),
            ),
    )
    .child(
        div()
            .flex()
            .flex_wrap()
            .justify_between()
            .gap_x_4()
            .gap_y_1()
            .px_3()
            .py_1()
            .min_h(px(32.))
            .items_center()
            .border_b_1()
            .border_color(rgb(BORDER))
            .children(
                [
                    "Disconnected · Sending disabled",
                    "Port: usbserial",
                    "Baud: 115200",
                    "8N1",
                    "Flow: none",
                ]
                .map(|value| div().flex_none().whitespace_nowrap().child(value)),
            ),
    )
}

fn screen(title: &'static str, description: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .pb_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(heading(title))
                .child(
                    div()
                        .text_color(rgb(ACCENT))
                        .child("Offline preview · Sample data"),
                ),
        )
        .child(div().text_color(rgb(MUTED)).child(description))
}

fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(BG))
}

fn row<const N: usize>(values: [&'static str; N]) -> Div {
    div()
        .flex()
        .gap_2()
        .px_3()
        .min_h(px(32.))
        .items_center()
        .py_1()
        .border_b_1()
        .border_color(rgb(BORDER))
        .children(values.map(|value| {
            let cell = div().flex().flex_1().min_w_0();
            match value {
                "Running" | "Stopped" | "Trusted" => cell.child(badge(value)),
                "Stop" | "Start" => cell.child(
                    div()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .px_2()
                        .text_color(rgb(MUTED))
                        .child(value),
                ),
                _ => cell.child(value),
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_network_tabs_start_on_tunnels_without_failure() {
        let screen = Screen::default();
        assert_eq!(screen.section, Section::Tunnels);
        assert!(!screen.show_failure);
        assert_eq!(
            TABS.map(|tab| tab.0),
            [Section::Tunnels, Section::ProxyJump, Section::Serial]
        );
        for (i, (_, id, _)) in TABS.iter().enumerate() {
            assert!(TABS[..i].iter().all(|tab| tab.1 != *id));
        }
    }
}
