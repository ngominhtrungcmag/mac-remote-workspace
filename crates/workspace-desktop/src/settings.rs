use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{
    AppContext, Context, Div, InteractiveElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, rgb,
};
use serde::{Deserialize, Serialize};

use super::{
    Desktop, MONO,
    components::{ShellIcon, button, empty_state, heading, page_header, section_tab},
    home::{self, Environment, Protocol},
    theme::{self, ACCENT, CYAN_ACCENT, ThemeMode},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Section {
    #[default]
    Appearance,
    Terminal,
    KeyboardShortcuts,
    Security,
    Activity,
    Accessibility,
}

const SECTIONS: [(&str, Section, ShellIcon); 6] = [
    ("appearance", Section::Appearance, ShellIcon::Settings),
    ("terminal", Section::Terminal, ShellIcon::Terminal),
    ("shortcuts", Section::KeyboardShortcuts, ShellIcon::Command),
    ("security", Section::Security, ShellIcon::Lock),
    ("activity", Section::Activity, ShellIcon::Activity),
    (
        "accessibility",
        Section::Accessibility,
        ShellIcon::Accessibility,
    ),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Language {
    #[default]
    English,
    Vietnamese,
}

impl Language {
    fn as_str(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Vietnamese => "vi",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Vietnamese => "Tiếng Việt",
        }
    }
    fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "en" => Some(Self::English),
            "vi" => Some(Self::Vietnamese),
            _ => None,
        }
    }
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::KeyboardShortcuts => "Keyboard Shortcuts",
            Self::Security => "Security",
            Self::Activity => "Activity",
            Self::Accessibility => "Accessibility",
        }
    }
}

const FONT_SIZES: [(&str, u8); 5] = [("12", 12), ("14", 14), ("16", 16), ("18", 18), ("20", 20)];
const DEFAULT_FONT_SIZE: u8 = 14;
const ACCENT_SWATCHES: [(&str, u32); 5] = [
    ("Cyan", CYAN_ACCENT),
    ("Blue", ACCENT),
    ("Violet", 0x9B8AFB),
    ("Slate", 0x7F8FA6),
    ("Teal", 0x2DD4BF),
];
const MAX_ACTIVITY_ENTRIES: usize = 100;
const CREDENTIAL_SERVICE: &str = "com.mac-remote-workspace.credentials";
const CREDENTIAL_METADATA_VERSION: u8 = 1;
const MAX_CREDENTIAL_REFERENCES: usize = 100;
static NEXT_CREDENTIAL_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
struct KnownHostRow {
    host: String,
    algorithm: String,
    key_preview: String,
    raw_line: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct CredentialReference {
    reference: String,
    label: String,
    service: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CredentialMetadataFile {
    version: u8,
    credentials: Vec<CredentialReference>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ActivityEntry {
    time: String,
    host: String,
    event: &'static str,
    result: &'static str,
}

pub(super) struct Screen {
    section: Section,
    theme_mode: ThemeMode,
    language: Language,
    terminal_font_size: u8,
    font_size_busy: bool,
    font_size_error: Option<&'static str>,
    accent_index: usize,
    a11y_enhancements: bool,
    a11y_voiceover_labels: bool,
    a11y_focus_ring: bool,
    a11y_reduce_motion: bool,
    known_hosts: Vec<KnownHostRow>,
    known_hosts_search: Option<gpui::Entity<home::Input>>,
    known_hosts_error: Option<&'static str>,
    revoke_pending: Option<String>,
    agent_keys: Option<Vec<String>>,
    agent_loading: bool,
    activity_log: Vec<ActivityEntry>,
    credential_references: Vec<CredentialReference>,
    credential_label: Option<gpui::Entity<home::Input>>,
    credential_secret: Option<gpui::Entity<home::Input>>,
    credential_busy: bool,
    credential_error: Option<String>,
    credential_delete_pending: Option<String>,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            section: Section::default(),
            theme_mode: ThemeMode::Dark,
            language: Language::default(),
            terminal_font_size: DEFAULT_FONT_SIZE,
            font_size_busy: false,
            font_size_error: None,
            accent_index: 0,
            a11y_enhancements: true,
            a11y_voiceover_labels: true,
            a11y_focus_ring: true,
            a11y_reduce_motion: false,
            known_hosts: Vec::new(),
            known_hosts_search: None,
            known_hosts_error: None,
            revoke_pending: None,
            agent_keys: None,
            agent_loading: false,
            activity_log: Vec::new(),
            credential_references: Vec::new(),
            credential_label: None,
            credential_secret: None,
            credential_busy: false,
            credential_error: None,
            credential_delete_pending: None,
        }
    }
}

impl Screen {
    pub(super) fn load(cx: &mut Context<Desktop>) -> Self {
        let task = cx.background_executor().spawn(async {
            let font_size = font_size_path().and_then(|path| read_font_size(&path));
            let prefs = preferences_path()
                .ok()
                .and_then(|path| read_preferences(&path).ok());
            let known_hosts = read_known_hosts_from_store();
            let credential_references = read_credential_metadata();
            (font_size, prefs, known_hosts, credential_references)
        });
        cx.spawn(async move |view, cx| {
            let (font_result, prefs, known_hosts_result, credential_result) = task.await;
            let _ = view.update(cx, |view, cx| {
                let settings = &mut view.settings;
                settings.font_size_busy = false;
                match font_result {
                    Ok(size) => settings.terminal_font_size = size,
                    Err(_) => {
                        settings.font_size_error =
                            Some("Couldn’t load the saved size. Choose a size to save it again.");
                    }
                }
                if let Some(prefs) = prefs {
                    settings.theme_mode = prefs.theme_mode;
                    settings.language = prefs.language;
                    settings.accent_index = prefs.accent_index.min(ACCENT_SWATCHES.len() - 1);
                    settings.a11y_enhancements = prefs.a11y_enhancements;
                    settings.a11y_voiceover_labels = prefs.a11y_voiceover_labels;
                    settings.a11y_focus_ring = prefs.a11y_focus_ring;
                    settings.a11y_reduce_motion = prefs.a11y_reduce_motion;
                }
                match known_hosts_result {
                    Ok(rows) => {
                        settings.known_hosts = rows;
                        settings.known_hosts_error = None;
                    }
                    Err(error) => {
                        settings.known_hosts_error = Some(error);
                    }
                }
                match credential_result {
                    Ok(references) => {
                        settings.credential_references = references;
                        settings.credential_error = None;
                    }
                    Err(error) => settings.credential_error = Some(error),
                }
                settings.record_activity("Workspace", "Session started", "Ready");
                cx.notify();
            });
        })
        .detach();
        let mut screen = Self {
            font_size_busy: true,
            ..Self::default()
        };
        screen.known_hosts_search = Some({
            let input = cx.new(|cx| home::Input::new("Search host keys", String::new(), 180, cx));
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        });
        screen.credential_label =
            Some(cx.new(|cx| home::Input::new("Credential label", String::new(), 120, cx)));
        screen.credential_secret =
            Some(cx.new(|cx| {
                home::Input::new_secret("Secret (one-shot)", String::new(), 64 * 1024, cx)
            }));
        screen
    }

    pub(super) fn theme_mode(&self) -> ThemeMode {
        self.theme_mode
    }

    pub(super) fn is_vietnamese(&self) -> bool {
        self.language == Language::Vietnamese
    }

    pub(super) fn accent_color(&self) -> u32 {
        ACCENT_SWATCHES
            .get(self.accent_index)
            .map_or(ACCENT, |(_, color)| *color)
    }

    pub(super) fn terminal_font_size(&self) -> f32 {
        f32::from(self.terminal_font_size)
    }

    pub(super) fn record_activity(
        &mut self,
        host: impl Into<String>,
        event: &'static str,
        result: &'static str,
    ) {
        if self.activity_log.len() >= MAX_ACTIVITY_ENTRIES {
            self.activity_log.remove(0);
        }
        self.activity_log.push(ActivityEntry {
            time: utc_hms_now(),
            host: host.into(),
            event,
            result,
        });
    }

    fn persist_preferences(&self, cx: &mut Context<Desktop>) {
        let prefs = Preferences {
            theme_mode: self.theme_mode,
            language: self.language,
            accent_index: self.accent_index,
            a11y_enhancements: self.a11y_enhancements,
            a11y_voiceover_labels: self.a11y_voiceover_labels,
            a11y_focus_ring: self.a11y_focus_ring,
            a11y_reduce_motion: self.a11y_reduce_motion,
        };
        cx.background_executor()
            .spawn(async move {
                if let Ok(path) = preferences_path() {
                    let _ = write_preferences(&path, &prefs);
                }
            })
            .detach();
    }

    fn set_language(&mut self, language: Language, cx: &mut Context<Desktop>) {
        if self.language == language {
            return;
        }
        self.language = language;
        self.record_activity("Appearance", "Language changed", language.label());
        self.persist_preferences(cx);
        cx.notify();
    }

    fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Desktop>) {
        if self.theme_mode == mode {
            return;
        }
        self.theme_mode = mode;
        self.record_activity("Appearance", "Theme changed", mode.as_str());
        self.persist_preferences(cx);
        cx.notify();
    }

    fn set_accent_index(&mut self, index: usize, cx: &mut Context<Desktop>) {
        if index >= ACCENT_SWATCHES.len() || self.accent_index == index {
            return;
        }
        self.accent_index = index;
        self.record_activity("Appearance", "Accent updated", ACCENT_SWATCHES[index].0);
        self.persist_preferences(cx);
        cx.notify();
    }

    fn refresh_known_hosts(&mut self, cx: &mut Context<Desktop>) {
        let task = cx
            .background_executor()
            .spawn(async { read_known_hosts_from_store() });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(rows) => {
                        this.settings.known_hosts = rows;
                        this.settings.known_hosts_error = None;
                    }
                    Err(error) => {
                        this.settings.known_hosts_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_known_host(&mut self, raw_line: String, host: String, cx: &mut Context<Desktop>) {
        let task = cx
            .background_executor()
            .spawn(async move { remove_known_host_from_store(&raw_line) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(rows) => {
                        this.settings.known_hosts = rows;
                        this.settings.known_hosts_error = None;
                        this.settings
                            .record_activity(host, "Host key pin removed", "Removed");
                    }
                    Err(error) => {
                        this.settings.known_hosts_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_agent_keys(&mut self, cx: &mut Context<Desktop>) {
        if self.agent_loading {
            return;
        }
        self.agent_loading = true;
        let task = cx.background_executor().spawn(async { read_agent_keys() });
        cx.spawn(async move |view, cx| {
            let keys = task.await;
            let _ = view.update(cx, |desktop, cx| {
                desktop.settings.agent_loading = false;
                desktop.settings.agent_keys = Some(keys);
                cx.notify();
            });
        })
        .detach();
    }

    fn save_credential_reference(&mut self, cx: &mut Context<Desktop>) {
        if self.credential_busy {
            return;
        }
        let Some(label_input) = self.credential_label.as_ref() else {
            return;
        };
        let Some(secret_input) = self.credential_secret.as_ref() else {
            return;
        };
        let label = label_input.read(cx).value.trim().to_owned();
        let mut secret = secret_input.read(cx).value.as_bytes().to_vec();
        if !valid_credential_label(&label) {
            self.credential_error =
                Some("Enter a label with 1–120 characters and no control characters.".to_owned());
            cx.notify();
            return;
        }
        if secret.is_empty() {
            self.credential_error = Some("Enter a secret to save in Keychain.".to_owned());
            cx.notify();
            return;
        }

        let reference = new_credential_reference();
        self.credential_busy = true;
        self.credential_error = None;
        let task = cx.background_executor().spawn(async move {
            let result = (|| {
                let store = workspace_core::vault::CredentialStore::new(CREDENTIAL_SERVICE)
                    .map_err(credential_error_message)?;
                store
                    .save(&reference, &secret)
                    .map_err(credential_error_message)?;
                let metadata = CredentialReference {
                    reference: reference.clone(),
                    label,
                    service: CREDENTIAL_SERVICE.to_owned(),
                };
                let mut references = read_credential_metadata()?;
                references.push(metadata);
                if let Err(error) = write_credential_metadata(&references) {
                    let _ = store.delete(&reference);
                    return Err(error.to_string());
                }
                Ok::<_, String>(references)
            })();
            for byte in &mut secret {
                // Keep the one-shot value out of the task allocation after Keychain accepts it.
                unsafe { std::ptr::write_volatile(byte, 0) };
            }
            drop(secret);
            result
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                desktop.settings.credential_busy = false;
                if let Some(input) = desktop.settings.credential_secret.as_ref() {
                    input.update(cx, |input, cx| {
                        input.value.clear();
                        cx.notify();
                    });
                }
                match result {
                    Ok(references) => {
                        desktop.settings.credential_references = references;
                        desktop.settings.record_activity(
                            "Security",
                            "Credential reference created",
                            "Saved to Keychain",
                        );
                        desktop.settings.credential_error = None;
                    }
                    Err(error) => desktop.settings.credential_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_credential_reference(&mut self, reference: String, cx: &mut Context<Desktop>) {
        if self.credential_busy {
            return;
        }
        if self.credential_delete_pending.as_deref() != Some(reference.as_str()) {
            self.credential_delete_pending = Some(reference);
            cx.notify();
            return;
        }
        self.credential_delete_pending = None;
        self.credential_busy = true;
        self.credential_error = None;
        let task = cx.background_executor().spawn(async move {
            let store = workspace_core::vault::CredentialStore::new(CREDENTIAL_SERVICE)
                .map_err(credential_error_message)?;
            store.delete(&reference).map_err(credential_error_message)?;
            let mut references = read_credential_metadata()?;
            references.retain(|item| item.reference != reference);
            write_credential_metadata(&references).map_err(|error| error.to_string())?;
            Ok::<_, String>(references)
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                desktop.settings.credential_busy = false;
                match result {
                    Ok(references) => {
                        desktop.settings.credential_references = references;
                        desktop.settings.record_activity(
                            "Security",
                            "Credential reference deleted",
                            "Removed from Keychain",
                        );
                        desktop.settings.credential_error = None;
                    }
                    Err(error) => desktop.settings.credential_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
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

    #[allow(dead_code)]
    fn step_terminal_font_size(&mut self, delta: isize, cx: &mut Context<Desktop>) {
        let current_idx = FONT_SIZES
            .iter()
            .position(|(_, size)| *size == self.terminal_font_size)
            .unwrap_or(1);
        let next_idx = (current_idx as isize + delta).clamp(0, (FONT_SIZES.len() - 1) as isize);
        let next_size = FONT_SIZES[next_idx as usize].1;
        self.set_terminal_font_size(next_size, cx);
    }

    fn appearance(&self, cx: &mut Context<Desktop>) -> Div {
        let quick_row = |id: &'static str,
                         icon: ShellIcon,
                         title: &'static str,
                         subtitle: &'static str,
                         action_label: &'static str,
                         target: &'static str| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(icon.sized(18., theme::muted()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(theme::text()))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(subtitle),
                                ),
                        ),
                )
                .child(button(id, action_label, false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.settings.activate(target);
                        cx.notify();
                    },
                )))
        };

        let theme_status = match self.theme_mode {
            ThemeMode::Dark => "Dark theme is active",
            ThemeMode::Light => "Light theme is active",
            ThemeMode::System => "Following macOS system appearance",
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(preference(
                "Language",
                div().flex().items_center().gap_2().children([
                    button("language-en", "English", self.language == Language::English).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.settings.set_language(Language::English, cx)
                        }),
                    ),
                    button(
                        "language-vi",
                        "Tiếng Việt (beta)",
                        self.language == Language::Vietnamese,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.set_language(Language::Vietnamese, cx)
                    })),
                ]),
            ))
            .child(preference(
                "Theme",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .child(
                                theme_sample(
                                    "theme-card-dark",
                                    "Dark",
                                    theme::SURFACE,
                                    theme::BG,
                                    self.theme_mode == ThemeMode::Dark,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.settings.set_theme_mode(ThemeMode::Dark, cx);
                                    },
                                )),
                            )
                            .child(
                                theme_sample(
                                    "theme-card-light",
                                    "Light",
                                    theme::LIGHT_SURFACE,
                                    theme::LIGHT_BG,
                                    self.theme_mode == ThemeMode::Light,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.settings.set_theme_mode(ThemeMode::Light, cx);
                                    },
                                )),
                            )
                            .child(
                                theme_sample(
                                    "theme-card-system",
                                    "System",
                                    theme::SURFACE,
                                    theme::LIGHT_BG,
                                    self.theme_mode == ThemeMode::System,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.settings.set_theme_mode(ThemeMode::System, cx);
                                    },
                                )),
                            ),
                    )
                    .child(note(theme_status)),
            ))
            .child(preference(
                "Accent color",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(
                        ACCENT_SWATCHES
                            .into_iter()
                            .enumerate()
                            .map(|(index, (_, color))| {
                                let selected = self.accent_index == index;
                                div()
                                    .id(("accent-swatch", index))
                                    .tab_index(0)
                                    .cursor_pointer()
                                    .size(px(24.))
                                    .rounded(px(999.))
                                    .bg(rgb(color))
                                    .border_2()
                                    .border_color(rgb(if selected {
                                        theme::text()
                                    } else {
                                        theme::border()
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.set_accent_index(index, cx);
                                    }))
                            }),
                    )
                    .child(
                        div()
                            .pl_2()
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(ACCENT_SWATCHES[self.accent_index].0),
                    ),
            ))
            .child(preference(
                "Terminal font size",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().flex().flex_wrap().items_center().gap_2().children(
                        FONT_SIZES.map(|(label, size)| {
                            button(label, label, self.terminal_font_size == size).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.settings.set_terminal_font_size(size, cx)
                                }),
                            )
                        }),
                    ))
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .bg(rgb(theme::bg()))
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
            .child(quick_row(
                "jump-shortcuts",
                ShellIcon::Command,
                "Keyboard shortcuts",
                "View and customize app shortcuts",
                "Manage…",
                "shortcuts",
            ))
            .child(quick_row(
                "jump-security",
                ShellIcon::Lock,
                "Security",
                "Access, confirmation, and session controls",
                "Configure…",
                "security",
            ))
            .child(quick_row(
                "jump-activity",
                ShellIcon::Activity,
                "Activity",
                "Session history and recent activity",
                "View…",
                "activity",
            ))
    }

    fn terminal_tab(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(preference(
                "Font family",
                div().font_family(MONO).child(MONO),
            ))
            .child(preference(
                "Font size",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(FONT_SIZES.map(|(label, size)| {
                        button(label, label, self.terminal_font_size == size).on_click(cx.listener(
                            move |this, _, _, cx| this.settings.set_terminal_font_size(size, cx),
                        ))
                    })),
            ))
            .child(preference(
                "Preview",
                div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::bg()))
                    .font_family(MONO)
                    .text_size(px(self.terminal_font_size()))
                    .child("atlas@web-01:~$ systemctl status nginx"),
            ))
    }

    fn shortcuts_tab(&self) -> Div {
        table(
            ["Action", "Shortcut", "Scope"],
            &[
                ["Command palette", "⌘K / Ctrl+Shift+K", "Global"],
                ["Switch to Terminal", "⌘1", "Workspace"],
                ["Switch to Offline replay", "⌘2", "Workspace"],
                ["Open Settings", "⌘,", "Workspace"],
                ["Leave Terminal focus", "Shift+Esc", "Terminal"],
                ["Quit application", "⌘Q", "Global"],
            ],
        )
    }

    fn accessibility_tab(&self, cx: &mut Context<Desktop>) -> Div {
        let checkbox = |id: &'static str,
                        title: &'static str,
                        subtitle: &'static str,
                        checked: bool,
                        toggle: fn(&mut Screen)| {
            div()
                .id(id)
                .tab_index(0)
                .cursor_pointer()
                .flex()
                .items_start()
                .gap_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(if checked {
                    theme::accent()
                } else {
                    theme::border()
                }))
                .bg(rgb(theme::surface_elevated()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    toggle(&mut this.settings);
                    this.settings
                        .record_activity("Accessibility", title, "Updated");
                    this.settings.persist_preferences(cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .mt(px(2.))
                        .size(px(16.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(if checked {
                            theme::accent()
                        } else {
                            theme::muted()
                        }))
                        .bg(rgb(if checked {
                            theme::accent()
                        } else {
                            theme::bg()
                        }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.))
                        .text_color(rgb(theme::button_selected_fg()))
                        .child(if checked { "✓" } else { "" }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(theme::text()))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(subtitle),
                        ),
                )
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(checkbox(
                "a11y-enhancements",
                "Enable accessibility enhancements",
                "Improves VoiceOver, focus, and keyboard use",
                self.a11y_enhancements,
                |s| s.a11y_enhancements = !s.a11y_enhancements,
            ))
            .child(checkbox(
                "a11y-voiceover",
                "VoiceOver-friendly labels",
                "Provides descriptive labels for controls and tabs",
                self.a11y_voiceover_labels,
                |s| s.a11y_voiceover_labels = !s.a11y_voiceover_labels,
            ))
            .child(checkbox(
                "a11y-focus-ring",
                "Show focus ring",
                "Uses a high-contrast ring for keyboard focus",
                self.a11y_focus_ring,
                |s| s.a11y_focus_ring = !s.a11y_focus_ring,
            ))
            .child(checkbox(
                "a11y-reduce-motion",
                "Reduce motion",
                "Minimizes non-essential animations",
                self.a11y_reduce_motion,
                |s| s.a11y_reduce_motion = !s.a11y_reduce_motion,
            ))
    }

    fn security_tab(&self, home: &home::Screen, cx: &mut Context<Desktop>) -> Div {
        let total = home.all_hosts_count();
        let ssh_count = home
            .all_hosts()
            .filter(|h| h.profile.protocol == Protocol::Ssh)
            .count();
        let rdp_count = home.rdp_hosts().count();
        let prod_count = home
            .all_hosts()
            .filter(|h| h.profile.environment == Environment::Production)
            .count();

        let summary_card = |label: &'static str, value: String| {
            div()
                .flex_1()
                .min_w(px(130.))
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme::muted()))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::text()))
                        .child(value),
                )
        };

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(summary_card("Total hosts", total.to_string()))
                    .child(summary_card("SSH hosts", ssh_count.to_string()))
                    .child(summary_card("RDP hosts", rdp_count.to_string()))
                    .child(summary_card("Production", prod_count.to_string())),
            )
            .child(
                div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .bg(rgb(theme::surface()))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading("Transport & credential policy"))
                    .child(note(
                        "StrictHostKeyChecking is enforced before authentication. Unknown keys require explicit approval; mismatches block connection.",
                    ))
                    .child(note(
                        "Credentials and passphrases are never persisted in SQLite, logs, or exports.",
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(heading("Trusted SSH host keys"))
                            .child(note(
                                "Pinned host keys stored in the local ssh-host-trust known_hosts file.",
                            )),
                    )
                    .child(div().w(px(190.)).children(self.known_hosts_search.clone()))
                    .child(
                        button("refresh-known-hosts", "Refresh", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.settings.refresh_known_hosts(cx);
                            },
                        )),
                    ),
            )
            .when_some(self.known_hosts_error, |panel, error| {
                panel.child(note(error).text_color(rgb(theme::prod())))
            })
            .child(if self.known_hosts.is_empty() {
                empty_state(
                    ShellIcon::Lock,
                    "No trusted SSH host keys",
                    "Connect to an SSH host and approve its fingerprint to pin it here.",
                    None,
                )
            } else {
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .px_3()
                            .min_h(px(32.))
                            .items_center()
                            .bg(rgb(theme::surface()))
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(div().flex_1().min_w(px(140.)).child("Host"))
                            .child(div().w(px(120.)).child("Algorithm"))
                            .child(div().flex_1().min_w(px(160.)).child("Key"))
                            .child(div().w(px(136.)).text_right().child("Action")),
                    )
                    .children(self.known_hosts.iter().enumerate().filter(|(_, row)| {
                        let query = self.known_hosts_search.as_ref().map_or(String::new(), |input| input.read(cx).value.trim().to_lowercase());
                        query.is_empty() || row.host.to_lowercase().contains(&query) || row.key_preview.to_lowercase().contains(&query)
                    }).map(|(idx, row)| {
                        let raw_line = row.raw_line.clone();
                        let host = row.host.clone();
                        div()
                            .flex()
                            .gap_2()
                            .px_3()
                            .min_h(px(36.))
                            .items_center()
                            .border_t_1()
                            .border_color(rgb(theme::border()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(140.))
                                    .truncate()
                                    .child(row.host.clone()),
                            )
                            .child(
                                div()
                                    .w(px(120.))
                                    .font_family(MONO)
                                    .text_size(px(12.))
                                    .child(row.algorithm.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(160.))
                                    .font_family(MONO)
                                    .text_size(px(12.))
                                    .truncate()
                                    .child(row.key_preview.clone()),
                            )
                            .child(
                                div().w(px(136.)).flex().justify_end().child(
                                    button("remove-known-host", if self.revoke_pending.as_deref() == Some(raw_line.as_str()) { "Confirm revoke" } else { "Revoke" }, false)
                                        .id(("remove-known-host", idx))
                                        .min_h(px(26.))
                                        .py_0()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.settings.revoke_pending.as_deref() == Some(raw_line.as_str()) {
                                                this.settings.revoke_pending = None;
                                                this.settings.remove_known_host(raw_line.clone(), host.clone(), cx);
                                                this.show_toast("SSH host key revoked", cx);
                                            } else {
                                                this.settings.revoke_pending = Some(raw_line.clone());
                                                cx.notify();
                                            }
                                        })),
                                ),
                            )
                    }))
            })
            .child(
                div().p_3().rounded_md().border_1().border_color(rgb(theme::border())).bg(rgb(theme::surface())).flex().flex_col().gap_2()
                    .child(div().flex().items_center().justify_between()
                        .child(heading("SSH Agent Inspector"))
                        .child(button("refresh-agent", if self.agent_loading { "Inspecting…" } else { "Inspect ssh-add -L" }, false).when(!self.agent_loading, |button| button.on_click(cx.listener(|this, _, _, cx| this.settings.refresh_agent_keys(cx)))))
                    )
                    .child(note("Read-only public keys and comments. Private key material is never loaded."))
                    .child(match &self.agent_keys {
                        None => note("Agent not inspected yet."),
                        Some(keys) if keys.is_empty() => note("No agent keys available."),
                        Some(keys) => div().flex().flex_col().children(keys.iter().map(|key| div().font_family(MONO).text_size(px(11.)).child(key.clone()))),
                    }),
            )
            .child(self.credentials_panel(cx))
    }

    fn credentials_panel(&self, cx: &mut Context<Desktop>) -> Div {
        let label_input = self.credential_label.clone();
        let secret_input = self.credential_secret.clone();
        let mut panel = div()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::surface()))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading("Credential references"))
                    .child(note(
                        "Keychain-backed secrets; references and labels only are stored here.",
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .when_some(label_input, |row, input| {
                        row.child(div().flex_1().min_w(px(180.)).child(input))
                    })
                    .when_some(secret_input, |row, input| {
                        row.child(div().flex_1().min_w(px(180.)).child(input))
                    })
                    .child(
                        button(
                            "save-credential-reference",
                            if self.credential_busy {
                                "Saving…"
                            } else {
                                "Save reference"
                            },
                            true,
                        )
                        .when(!self.credential_busy, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.save_credential_reference(cx);
                            }))
                        }),
                    ),
            )
            .when_some(self.credential_error.as_deref(), |panel, error| {
                panel.child(div().text_color(rgb(theme::prod())).child(error.to_owned()))
            });

        if self.credential_references.is_empty() {
            panel = panel.child(note("No credential references saved."));
        } else {
            panel = panel.child(
                div().flex().flex_col().gap_1().children(
                    self.credential_references
                        .iter()
                        .enumerate()
                        .map(|(index, item)| {
                            let reference = item.reference.clone();
                            let confirm = self.credential_delete_pending.as_deref()
                                == Some(reference.as_str());
                            div()
                                .id(("credential-reference", index))
                                .flex()
                                .items_center()
                                .gap_2()
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(rgb(theme::border()))
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .child(item.label.clone())
                                        .child(
                                            div()
                                                .font_family(MONO)
                                                .text_size(px(11.))
                                                .text_color(rgb(theme::muted()))
                                                .child(reference.clone()),
                                        ),
                                )
                                .child(
                                    button(
                                        "delete-credential-reference",
                                        if confirm { "Confirm delete" } else { "Delete" },
                                        false,
                                    )
                                    .id(("delete-credential-reference", index))
                                    .when(
                                        !self.credential_busy,
                                        |button| {
                                            button.on_click(cx.listener(move |this, _, _, cx| {
                                                this.settings.delete_credential_reference(
                                                    reference.clone(),
                                                    cx,
                                                );
                                            }))
                                        },
                                    ),
                                )
                        }),
                ),
            );
        }
        panel
    }

    fn activity_tab(&self, cx: &mut Context<Desktop>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(note(
                        "Live session and workspace metadata events (secrets and terminal output are never recorded).",
                    ))
                    .when(!self.activity_log.is_empty(), |row| {
                        row.child(button("clear-activity", "Clear log", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.settings.activity_log.clear();
                                cx.notify();
                            }),
                        ))
                    }),
            )
            .child(if self.activity_log.is_empty() {
                empty_state(
                    ShellIcon::Activity,
                    "No activity recorded yet",
                    "Actions like starting a terminal, launching RDP, or updating preferences will appear here.",
                    None,
                )
            } else {
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .px_3()
                            .min_h(px(32.))
                            .items_center()
                            .bg(rgb(theme::surface()))
                            .text_size(px(12.))
                            .text_color(rgb(theme::muted()))
                            .child(div().w(px(88.)).child("Time (UTC)"))
                            .child(div().flex_1().min_w(px(120.)).child("Target"))
                            .child(div().flex_1().min_w(px(140.)).child("Event"))
                            .child(div().w(px(110.)).child("Result")),
                    )
                    .children(self.activity_log.iter().rev().map(|entry| {
                        div()
                            .flex()
                            .gap_2()
                            .px_3()
                            .min_h(px(34.))
                            .items_center()
                            .border_t_1()
                            .border_color(rgb(theme::border()))
                            .child(
                                div()
                                    .w(px(88.))
                                    .font_family(MONO)
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(entry.time.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(120.))
                                    .truncate()
                                    .child(entry.host.clone()),
                            )
                            .child(div().flex_1().min_w(px(140.)).truncate().child(entry.event))
                            .child(
                                div()
                                    .w(px(110.))
                                    .text_color(rgb(theme::accent()))
                                    .child(entry.result),
                            )
                    }))
            })
    }

    pub(super) fn activate(&mut self, action: &'static str) {
        if let Some((_, section, _)) = SECTIONS.iter().find(|(id, _, _)| *id == action) {
            self.section = *section;
        }
    }

    pub(super) fn view(&self, home: &home::Screen, cx: &mut Context<Desktop>) -> Div {
        let (description, content) = match self.section {
            Section::Appearance => (
                "Theme, accent color, terminal font, and quick links",
                self.appearance(cx),
            ),
            Section::Terminal => (
                "Terminal typography and PTY session behavior",
                self.terminal_tab(cx),
            ),
            Section::KeyboardShortcuts => ("Workspace keyboard shortcuts", self.shortcuts_tab()),
            Section::Security => (
                "SSH host-key trust store, transport policy, and inventory summary",
                self.security_tab(home, cx),
            ),
            Section::Activity => (
                "Live workspace and session metadata events",
                self.activity_tab(cx),
            ),
            Section::Accessibility => (
                "VoiceOver, keyboard focus, and motion preferences",
                self.accessibility_tab(cx),
            ),
        };
        let title = self.section.title();

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .text_sm()
            .child(div().px_5().pt_5().bg(rgb(theme::bg())).child(page_header(
                "Settings",
                description,
                div(),
            )))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .px_5()
                    .bg(rgb(theme::surface()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .children(SECTIONS.map(|(id, section, icon)| {
                        section_tab(id, icon, section.title(), self.section == section).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.settings.activate(id);
                                cx.notify();
                            }),
                        )
                    })),
            )
            .child(
                div()
                    .id(title)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .p_5()
                    .child(div().flex().flex_col().gap_4().child(content)),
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct Preferences {
    theme_mode: ThemeMode,
    language: Language,
    accent_index: usize,
    a11y_enhancements: bool,
    a11y_voiceover_labels: bool,
    a11y_focus_ring: bool,
    a11y_reduce_motion: bool,
}

fn preferences_path() -> io::Result<PathBuf> {
    dirs::config_dir()
        .map(|dir| dir.join("Remote Workspace Rust").join("preferences.txt"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Settings directory unavailable"))
}

fn read_preferences(path: &Path) -> io::Result<Preferences> {
    let content = fs::read_to_string(path)?;
    let mut prefs = Preferences {
        theme_mode: ThemeMode::Dark,
        language: Language::default(),
        accent_index: 0,
        a11y_enhancements: true,
        a11y_voiceover_labels: true,
        a11y_focus_ring: true,
        a11y_reduce_motion: false,
    };
    for line in content.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "theme" => {
                if let Some(mode) = ThemeMode::parse(value) {
                    prefs.theme_mode = mode;
                }
            }
            "language" => {
                if let Some(language) = Language::parse(value) {
                    prefs.language = language;
                }
            }
            "accent" => {
                if let Ok(idx) = value.trim().parse::<usize>() {
                    prefs.accent_index = idx.min(ACCENT_SWATCHES.len() - 1);
                }
            }
            "a11y_enhancements" => prefs.a11y_enhancements = value.trim() == "true",
            "a11y_voiceover_labels" => prefs.a11y_voiceover_labels = value.trim() == "true",
            "a11y_focus_ring" => prefs.a11y_focus_ring = value.trim() == "true",
            "a11y_reduce_motion" => prefs.a11y_reduce_motion = value.trim() == "true",
            _ => {}
        }
    }
    Ok(prefs)
}

fn write_preferences(path: &Path, prefs: &Preferences) -> io::Result<()> {
    let directory = path.parent().expect("preferences path has a parent");
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    writeln!(file, "theme={}", prefs.theme_mode.as_str())?;
    writeln!(file, "language={}", prefs.language.as_str())?;
    writeln!(file, "accent={}", prefs.accent_index)?;
    writeln!(file, "a11y_enhancements={}", prefs.a11y_enhancements)?;
    writeln!(
        file,
        "a11y_voiceover_labels={}",
        prefs.a11y_voiceover_labels
    )?;
    writeln!(file, "a11y_focus_ring={}", prefs.a11y_focus_ring)?;
    writeln!(file, "a11y_reduce_motion={}", prefs.a11y_reduce_motion)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn credential_metadata_path() -> io::Result<PathBuf> {
    dirs::config_dir()
        .map(|dir| {
            dir.join("Remote Workspace Rust")
                .join("credential-references.json")
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Settings directory unavailable"))
}

fn valid_credential_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= 120 && !label.chars().any(char::is_control)
}

fn valid_credential_reference(reference: &str) -> bool {
    !reference.is_empty()
        && reference.len() <= 256
        && reference
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn validate_credential_references(references: &[CredentialReference]) -> Result<(), String> {
    if references.len() > MAX_CREDENTIAL_REFERENCES {
        return Err("Too many credential references.".to_owned());
    }
    let mut seen = std::collections::HashSet::with_capacity(references.len());
    for credential in references {
        if credential.service != CREDENTIAL_SERVICE
            || !valid_credential_reference(&credential.reference)
            || !valid_credential_label(&credential.label)
            || !seen.insert(&credential.reference)
        {
            return Err("Credential metadata contains an invalid reference.".to_owned());
        }
    }
    Ok(())
}

fn new_credential_reference() -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let counter = NEXT_CREDENTIAL_ID.fetch_add(1, Ordering::Relaxed);
    format!("credential-{timestamp:032x}-{counter:016x}")
}

fn read_credential_metadata() -> Result<Vec<CredentialReference>, String> {
    let path = credential_metadata_path().map_err(|error| error.to_string())?;
    let content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_error) => return Err("Could not read credential metadata.".to_owned()),
    };
    let file: CredentialMetadataFile = serde_json::from_str(&content)
        .map_err(|_| "Credential metadata is invalid or corrupted.".to_owned())?;
    if file.version != CREDENTIAL_METADATA_VERSION {
        return Err("Credential metadata uses an unsupported version.".to_owned());
    }
    validate_credential_references(&file.credentials)?;
    Ok(file.credentials)
}

fn write_credential_metadata(references: &[CredentialReference]) -> io::Result<()> {
    if validate_credential_references(references).is_err() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid credential metadata",
        ));
    }
    let path = credential_metadata_path()?;
    let directory = path
        .parent()
        .expect("credential metadata path has a parent");
    fs::create_dir_all(directory)?;
    let file_data = CredentialMetadataFile {
        version: CREDENTIAL_METADATA_VERSION,
        credentials: references.to_owned(),
    };
    let encoded = serde_json::to_vec_pretty(&file_data)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&encoded)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn credential_error_message(error: workspace_core::vault::Error) -> String {
    match error {
        workspace_core::vault::Error::Locked => {
            "Keychain is locked. Unlock it, then try again.".to_owned()
        }
        workspace_core::vault::Error::AccessDenied => {
            "Keychain access was denied. Allow access, then try again.".to_owned()
        }
        workspace_core::vault::Error::Cancelled => "Keychain access was cancelled.".to_owned(),
        workspace_core::vault::Error::AlreadyExists => {
            "That credential reference already exists.".to_owned()
        }
        workspace_core::vault::Error::NotFound => {
            "The credential was not found in Keychain.".to_owned()
        }
        workspace_core::vault::Error::Unsupported => {
            "The system credential store is unavailable on this platform.".to_owned()
        }
        other => other.to_string(),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn known_hosts_path() -> Result<PathBuf, &'static str> {
    Ok(home::ssh_trust_directory()?.join("known_hosts"))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn parse_known_hosts(content: &str) -> Vec<KnownHostRow> {
    content
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        })
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let host = parts.next()?.to_owned();
            let algorithm = parts.next()?.to_owned();
            let key = parts.next()?;
            let key_preview =
                workspace_core::ssh::openssh_sha256_fingerprint(key).unwrap_or_else(|| {
                    if key.len() > 20 {
                        format!("{}…{}", &key[..10], &key[key.len() - 8..])
                    } else {
                        key.to_owned()
                    }
                });
            Some(KnownHostRow {
                host,
                algorithm,
                key_preview,
                raw_line: line.to_owned(),
            })
        })
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn read_known_hosts_from_store() -> Result<Vec<KnownHostRow>, &'static str> {
    let path = known_hosts_path()?;
    match fs::read_to_string(&path) {
        Ok(content) => Ok(parse_known_hosts(&content)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err("Could not read the local SSH known_hosts file."),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn remove_known_host_from_store(target_line: &str) -> Result<Vec<KnownHostRow>, &'static str> {
    let path = known_hosts_path()?;
    let content = fs::read_to_string(&path).map_err(|_| "Could not read known_hosts.")?;
    let remaining: Vec<&str> = content
        .lines()
        .filter(|line| *line != target_line)
        .collect();
    let directory = path.parent().ok_or("Invalid known_hosts path.")?;
    fs::create_dir_all(directory).map_err(|_| "Could not access trust directory.")?;
    let mut file =
        tempfile::NamedTempFile::new_in(directory).map_err(|_| "Could not update known_hosts.")?;
    for line in &remaining {
        writeln!(file, "{line}").map_err(|_| "Could not write known_hosts.")?;
    }
    file.as_file()
        .sync_all()
        .map_err(|_| "Could not sync known_hosts.")?;
    file.persist(&path)
        .map_err(|_| "Could not save known_hosts.")?;
    Ok(parse_known_hosts(&remaining.join("\n")))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const TRUST_STORE_UNAVAILABLE: &str = "SSH host-key trust store is unavailable on this platform.";

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn read_known_hosts_from_store() -> Result<Vec<KnownHostRow>, &'static str> {
    Err(TRUST_STORE_UNAVAILABLE)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn remove_known_host_from_store(_target_line: &str) -> Result<Vec<KnownHostRow>, &'static str> {
    Err(TRUST_STORE_UNAVAILABLE)
}

fn read_agent_keys() -> Vec<String> {
    let Ok(output) = std::process::Command::new("/usr/bin/ssh-add")
        .arg("-L")
        .output()
    else {
        return Vec::new();
    };
    if output.stdout.len() > 64 * 1024 {
        return Vec::new();
    }
    parse_agent_keys(&String::from_utf8_lossy(&output.stdout))
}

fn parse_agent_keys(content: &str) -> Vec<String> {
    content
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let kind = fields.next()?;
            let _public_key = fields.next()?;
            if !kind.starts_with("ssh-") && !kind.starts_with("ecdsa-") {
                return None;
            }
            let comment = fields.collect::<Vec<_>>().join(" ");
            Some(if comment.is_empty() {
                kind.to_owned()
            } else {
                format!("{kind} · {comment}")
            })
        })
        .collect()
}

fn utc_hms_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        % 86_400;
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn radio(label: &'static str, selected: bool) -> Div {
    div()
        .flex()
        .gap_1()
        .items_center()
        .child(
            div()
                .text_color(rgb(if selected {
                    theme::accent()
                } else {
                    theme::muted()
                }))
                .child(if selected { "◉" } else { "○" }),
        )
        .child(label)
}

fn theme_sample(
    id: &'static str,
    label: &'static str,
    left: u32,
    right: u32,
    selected: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .w(px(112.))
        .child(
            div()
                .flex()
                .h(px(68.))
                .overflow_hidden()
                .rounded_md()
                .border_2()
                .border_color(rgb(if selected {
                    theme::accent()
                } else {
                    theme::border()
                }))
                .child(
                    div()
                        .w(px(36.))
                        .bg(rgb(left))
                        .border_r_1()
                        .border_color(rgb(theme::border())),
                )
                .child(
                    div()
                        .flex_1()
                        .bg(rgb(right))
                        .p_2()
                        .child(div().h_1().w(px(40.)).rounded_sm().bg(rgb(theme::muted())))
                        .child(
                            div()
                                .mt_1()
                                .h_1()
                                .w(px(24.))
                                .rounded_sm()
                                .bg(rgb(theme::muted())),
                        ),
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
        .border_color(rgb(theme::border()))
        .pt_2()
        .child(div().w(px(120.)).child(label))
        .child(value)
}

fn table<const N: usize>(columns: [&'static str; N], rows: &[[&'static str; N]]) -> Div {
    div()
        .mt_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::border()))
        .child(
            table_row(columns)
                .bg(rgb(theme::surface()))
                .text_color(rgb(theme::muted())),
        )
        .children(rows.iter().map(|row| {
            table_row(*row)
                .border_t_1()
                .border_color(rgb(theme::border()))
        }))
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
    div().text_color(rgb(theme::muted())).child(text)
}

#[cfg(test)]
mod tests {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    use super::parse_known_hosts;
    use super::{
        CREDENTIAL_METADATA_VERSION, CREDENTIAL_SERVICE, CredentialMetadataFile,
        CredentialReference, DEFAULT_FONT_SIZE, Language, Preferences, Screen, Section, ThemeMode,
        read_font_size, read_preferences, valid_credential_label, valid_credential_reference,
        validate_credential_references, write_font_size, write_preferences,
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    use super::{
        TRUST_STORE_UNAVAILABLE, read_known_hosts_from_store, remove_known_host_from_store,
    };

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
    fn preferences_round_trip_persists_theme_accent_and_a11y() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config").join("preferences.txt");
        let prefs = Preferences {
            theme_mode: ThemeMode::Light,
            language: Language::Vietnamese,
            accent_index: 4,
            a11y_enhancements: false,
            a11y_voiceover_labels: true,
            a11y_focus_ring: false,
            a11y_reduce_motion: true,
        };
        write_preferences(&path, &prefs).unwrap();
        assert_eq!(read_preferences(&path).unwrap(), prefs);
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    #[test]
    fn unsupported_trust_store_rejects_reads_and_removals() {
        assert_eq!(
            read_known_hosts_from_store().err(),
            Some(TRUST_STORE_UNAVAILABLE)
        );
        assert_eq!(
            remove_known_host_from_store("fixture").err(),
            Some(TRUST_STORE_UNAVAILABLE)
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn known_hosts_parser_ignores_comments_and_computes_sha256_fingerprint() {
        let content = "# comment\n\n[127.0.0.1]:2222 ssh-ed25519 AAAA\n";
        let rows = parse_known_hosts(content);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].host, "[127.0.0.1]:2222");
        assert_eq!(rows[0].algorithm, "ssh-ed25519");
        assert_eq!(
            rows[0].key_preview,
            "SHA256:cJ6AyISHokEeHuTfufIqhhSS0gxHZRUMDHlKvXD4FHw"
        );
    }

    #[test]
    fn ssh_agent_parser_only_keeps_public_key_type_and_comment() {
        let keys = super::parse_agent_keys("ssh-ed25519 AAAA comment@example\nnot-a-key\n");
        assert_eq!(keys, vec!["ssh-ed25519 · comment@example"]);
    }

    #[test]
    fn credential_metadata_validation_allows_references_but_rejects_secret_fields() {
        let references = vec![CredentialReference {
            reference: "credential-example-1".into(),
            label: "Build password".into(),
            service: CREDENTIAL_SERVICE.into(),
        }];
        assert!(validate_credential_references(&references).is_ok());
        let encoded = serde_json::to_string(&CredentialMetadataFile {
            version: CREDENTIAL_METADATA_VERSION,
            credentials: references,
        })
        .unwrap();
        assert!(!encoded.contains("secret"));
        assert!(serde_json::from_str::<CredentialMetadataFile>(
            r#"{"version":1,"credentials":[{"reference":"credential-example-1","label":"x","service":"com.mac-remote-workspace.credentials","secret":"leak"}]}"#
        )
        .is_err());
    }

    #[test]
    fn credential_reference_allowlist_rejects_control_and_path_characters() {
        assert!(valid_credential_reference("credential-abc_123"));
        assert!(!valid_credential_reference("credential/secret"));
        assert!(!valid_credential_reference("credential\nsecret"));
        assert!(!valid_credential_label("bad\nlabel"));
    }

    #[test]
    fn activity_log_caps_at_max_entries() {
        let mut screen = Screen::default();
        for i in 0..120 {
            screen.record_activity(format!("host-{i}"), "SSH connect", "OK");
        }
        assert_eq!(screen.activity_log.len(), 100);
        assert_eq!(screen.activity_log[0].host, "host-20");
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
