use gpui::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder, px, rgb,
};

use super::{
    Desktop,
    components::{button, heading},
    theme::{ACCENT, BG, BORDER, MUTED, SURFACE, TEXT},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Section {
    #[default]
    Appearance,
    Security,
    Activity,
}

const SECTIONS: [(&str, Section); 3] = [
    ("appearance", Section::Appearance),
    ("security", Section::Security),
    ("activity", Section::Activity),
];

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Security => "Security",
            Self::Activity => "Activity",
        }
    }
}

#[derive(Default)]
pub(super) struct Screen {
    section: Section,
}

impl Screen {
    pub(super) fn activate(&mut self, action: &'static str) {
        if let Some((_, section)) = SECTIONS.iter().find(|(id, _)| *id == action) {
            self.section = *section;
        }
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let (description, content) = match self.section {
            Section::Appearance => (
                "Theme, language, terminal font, and keyboard shortcuts.",
                appearance(),
            ),
            Section::Security => ("Credential references and SSH host trust.", security()),
            Section::Activity => ("Workspace events contain metadata only.", activity()),
        };
        let title = self.section.title();

        div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_sm()
            .child(
                div()
                    .id("settings-sections")
                    .overflow_y_scroll()
                    .w(px(144.))
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(SURFACE))
                    .p_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(SECTIONS.map(|(id, section)| {
                                button(id, section.title(), false)
                                    .justify_start()
                                    .py_1()
                                    .when(self.section == section, |item| {
                                        item.bg(rgb(0x373C60)).border_color(rgb(ACCENT))
                                    })
                                    .tab_index(0)
                                    .focus(|style| style.border_color(rgb(TEXT)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.activate(id);
                                        cx.notify();
                                    }))
                            }))
                            .child(
                                div()
                                    .pt_3()
                                    .px_3()
                                    .text_color(rgb(MUTED))
                                    .child("Unavailable")
                                    .children(
                                        ["Credentials", "Network", "Integrations", "Advanced"]
                                            .map(|label| div().py_1().child(label)),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .text_color(rgb(ACCENT))
                            .child("Offline preview · Sample data · Read only"),
                    )
                    .child(
                        div()
                            .id(title)
                            .overflow_y_scroll()
                            .flex_1()
                            .min_h_0()
                            .p_4()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_4()
                                    .child(div().child(heading(title)).child(note(description)))
                                    .child(content),
                            ),
                    ),
            )
    }
}

fn appearance() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(preference(
            "Theme",
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .child(theme_sample("Dark", SURFACE, BG, true))
                .child(theme_sample("Light", TEXT, TEXT, false))
                .child(theme_sample("System", SURFACE, TEXT, false)),
        ))
        .child(preference(
            "Language",
            div()
                .flex()
                .flex_wrap()
                .gap_4()
                .child(radio("English", true))
                .child(radio("Vietnamese", false)),
        ))
        .child(preference(
            "Terminal font",
            div()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .items_center()
                        .child(dropdown("JetBrains Mono"))
                        .child("Size")
                        .child(dropdown("13")),
                )
                .child(note("Font for terminal sessions and log viewers.")),
        ))
        .child(preference(
            "Keyboard shortcuts",
            note("Editing unavailable offline"),
        ))
}

fn radio(label: &'static str, selected: bool) -> Div {
    div()
        .flex()
        .gap_1()
        .items_center()
        .child(
            div()
                .text_color(rgb(if selected { ACCENT } else { MUTED }))
                .child(if selected { "◉" } else { "○" }),
        )
        .child(label)
}

fn dropdown(value: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(SURFACE))
        .child(value)
        .child(note("▾"))
}

fn theme_sample(label: &'static str, left: u32, right: u32, selected: bool) -> Div {
    div()
        .w(px(112.))
        .child(
            div()
                .flex()
                .h(px(68.))
                .overflow_hidden()
                .rounded_md()
                .border_2()
                .border_color(rgb(if selected { ACCENT } else { BORDER }))
                .child(
                    div()
                        .w(px(36.))
                        .bg(rgb(left))
                        .border_r_1()
                        .border_color(rgb(BORDER)),
                )
                .child(
                    div()
                        .flex_1()
                        .bg(rgb(right))
                        .p_2()
                        .child(div().h_1().w(px(40.)).rounded_sm().bg(rgb(MUTED)))
                        .child(div().mt_1().h_1().w(px(24.)).rounded_sm().bg(rgb(MUTED))),
                ),
        )
        .child(
            div()
                .flex()
                .justify_center()
                .pt_1()
                .child(radio(label, selected)),
        )
}

fn preference(label: &'static str, value: Div) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_x_4()
        .gap_y_1()
        .border_t_1()
        .border_color(rgb(BORDER))
        .pt_2()
        .child(div().w(px(120.)).child(label))
        .child(value)
}

fn security() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .child(heading("Credential references"))
                .child(note(
                    "Example references. Adding credentials is unavailable.",
                ))
                .child(table(
                    ["Name", "Type", "Last used"],
                    &[
                        ["example-ssh-key", "SSH key", "Jan 22, 14:05"],
                        ["example-login", "Password reference", "Never"],
                    ],
                )),
        )
        .child(div().child(heading("Sample SSH host keys")).child(table(
            ["Host", "Algorithm", "Fingerprint", "Trust status"],
            &[
                ["web-01.test", "ED25519", "SHA256:…Q41", "Trusted"],
                ["api-01.test", "ED25519", "SHA256:…Z08", "Blocked"],
            ],
        )))
        .child(
            div()
                .rounded_md()
                .border_1()
                .border_color(rgb(0xBC6268))
                .bg(rgb(0x311F26))
                .p_3()
                .child(
                    div()
                        .text_color(rgb(0xFFABAA))
                        .child("Example: Host key changed"),
                )
                .child("A changed host key blocks the connection before authentication."),
        )
}

fn activity() -> Div {
    div()
        .child(note("Live activity is unavailable in this preview."))
        .child(div().mt_4().child(heading("Example activity")))
        .child(table(
            ["Time", "Host", "Event", "Result"],
            &[
                ["14:37:41", "web-01.test", "SSH session", "Closed"],
                ["14:38:10", "api-01.test", "Host key check", "Blocked"],
            ],
        ))
}

fn table<const N: usize>(columns: [&'static str; N], rows: &[[&'static str; N]]) -> Div {
    div()
        .mt_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .child(table_row(columns).bg(rgb(SURFACE)).text_color(rgb(MUTED)))
        .children(
            rows.iter()
                .map(|row| table_row(*row).border_t_1().border_color(rgb(BORDER))),
        )
}

fn table_row<const N: usize>(values: [&'static str; N]) -> Div {
    div()
        .flex()
        .gap_2()
        .px_3()
        .min_h(px(32.))
        .items_center()
        .py_1()
        .children(values.map(|value| div().flex_1().min_w_0().child(value)))
}

fn note(text: &'static str) -> Div {
    div().text_color(rgb(MUTED)).child(text)
}

#[cfg(test)]
mod tests {
    use super::{Screen, Section};

    #[test]
    fn switches_between_all_preview_sections() {
        let mut screen = Screen::default();
        assert_eq!(screen.section.title(), "Appearance");
        screen.activate("security");
        assert_eq!(screen.section.title(), "Security");
        screen.activate("activity");
        assert_eq!(screen.section.title(), "Activity");
        screen.activate("appearance");
        assert_eq!(screen.section, Section::Appearance);
    }

    #[test]
    fn unavailable_and_unknown_actions_keep_the_current_section() {
        let mut screen = Screen::default();
        screen.activate("activity");
        for action in ["credentials", "retry", "trust", "export", "unknown"] {
            screen.activate(action);
            assert_eq!(screen.section, Section::Activity);
        }
    }
}
