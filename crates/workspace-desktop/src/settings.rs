use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use gpui::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder, px, rgb,
};

use super::{
    Desktop, MONO,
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

const FONT_SIZES: [(&str, u8); 5] = [("12", 12), ("14", 14), ("16", 16), ("18", 18), ("20", 20)];
const DEFAULT_FONT_SIZE: u8 = 14;

pub(super) struct Screen {
    section: Section,
    terminal_font_size: u8,
    font_size_busy: bool,
    font_size_error: Option<&'static str>,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            section: Section::default(),
            terminal_font_size: DEFAULT_FONT_SIZE,
            font_size_busy: false,
            font_size_error: None,
        }
    }
}

impl Screen {
    pub(super) fn load(cx: &mut Context<Desktop>) -> Self {
        let task = cx
            .background_executor()
            .spawn(async { read_font_size(&font_size_path()?) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |view, cx| {
                let settings = &mut view.settings;
                settings.font_size_busy = false;
                match result {
                    Ok(size) => settings.terminal_font_size = size,
                    Err(_) => {
                        settings.font_size_error =
                            Some("Couldn’t load the saved size. Choose a size to save it again.");
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            font_size_busy: true,
            ..Self::default()
        }
    }

    pub(super) fn terminal_font_size(&self) -> f32 {
        f32::from(self.terminal_font_size)
    }

    fn set_terminal_font_size(&mut self, size: u8, cx: &mut Context<Desktop>) {
        if self.font_size_busy
            || (self.terminal_font_size == size && self.font_size_error.is_none())
        {
            return;
        }
        self.font_size_busy = true;
        self.font_size_error = None;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { write_font_size(&font_size_path()?, size) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |view, cx| {
                let settings = &mut view.settings;
                settings.font_size_busy = false;
                match result {
                    Ok(()) => settings.terminal_font_size = size,
                    Err(_) => {
                        settings.font_size_error =
                            Some("Couldn’t save the terminal font size. Choose a size to retry.")
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn appearance(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(preference(
                "Theme",
                div()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .child(theme_sample("Dark", SURFACE, BG, true))
                            .child(theme_sample("Light", TEXT, TEXT, false))
                            .child(theme_sample("System", SURFACE, TEXT, false)),
                    )
                    .child(note("Dark theme is used in this preview.")),
            ))
            .child(preference(
                "Language",
                div()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_4()
                            .child(radio("English", true))
                            .child(radio("Vietnamese", false)),
                    )
                    .child(note("English is used in this preview.")),
            ))
            .child(preference(
                "Terminal font",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(note(MONO))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child("Size")
                            .children(FONT_SIZES.map(|(label, size)| {
                                button(label, label, self.terminal_font_size == size).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.settings.set_terminal_font_size(size, cx)
                                    }),
                                )
                            })),
                    )
                    .child(
                        div()
                            .font_family(MONO)
                            .text_size(px(self.terminal_font_size()))
                            .line_height(px(self.terminal_font_size() + 6.))
                            .child("Aa 0123 $ _"),
                    )
                    .when(self.font_size_busy, |panel| {
                        panel.child(note("Updating font size…"))
                    })
                    .when_some(self.font_size_error, |panel, message| {
                        panel.child(note(message))
                    }),
            ))
            .child(preference(
                "Keyboard shortcuts",
                note("Open the Workspace menu to see its shortcuts."),
            ))
    }

    pub(super) fn activate(&mut self, action: &'static str) {
        if let Some((_, section)) = SECTIONS.iter().find(|(id, _)| *id == action) {
            self.section = *section;
        }
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let (description, content) = match self.section {
            Section::Appearance => (
                "Theme, language, terminal font, and keyboard shortcuts.",
                self.appearance(cx),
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
                            .child(match self.section {
                                Section::Appearance => "Local preferences",
                                _ => "Offline preview · Sample data · Read only",
                            }),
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

fn font_size_path() -> io::Result<PathBuf> {
    dirs::config_dir()
        .map(|dir| dir.join("Remote Workspace Rust").join("terminal-font-size"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Settings directory unavailable"))
}

fn read_font_size(path: &Path) -> io::Result<u8> {
    if !font_size_file_exists(path)? {
        return Ok(DEFAULT_FONT_SIZE);
    }
    let mut value = String::new();
    File::open(path)?.take(4).read_to_string(&mut value)?;
    FONT_SIZES
        .into_iter()
        .find_map(|(label, size)| (value.strip_suffix('\n') == Some(label)).then_some(size))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid terminal font size"))
}

fn write_font_size(path: &Path, size: u8) -> io::Result<()> {
    let directory = path.parent().expect("settings path has a parent");
    fs::create_dir_all(directory)?;
    font_size_file_exists(path)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    writeln!(file, "{size}")?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn font_size_file_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unexpected file type for terminal font size",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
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
    use super::{DEFAULT_FONT_SIZE, Screen, Section, read_font_size, write_font_size};

    #[test]
    fn terminal_size_defaults_and_persists_across_reads() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config").join("terminal-font-size");
        assert_eq!(read_font_size(&path).unwrap(), DEFAULT_FONT_SIZE);
        write_font_size(&path, 18).unwrap();
        assert_eq!(read_font_size(&path).unwrap(), 18);
        write_font_size(&path, 12).unwrap();
        assert_eq!(read_font_size(&path).unwrap(), 12);
        std::fs::write(&path, "15\n").unwrap();
        assert_eq!(
            read_font_size(&path).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        std::fs::write(&path, "12\nextra").unwrap();
        assert!(read_font_size(&path).is_err());
    }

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
