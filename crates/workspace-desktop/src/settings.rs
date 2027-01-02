mod security_review;

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{
    AppContext, Context, Div, FocusHandle, FontWeight, InteractiveElement, KeyDownEvent,
    ParentElement, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, rgb,
};
use serde::{Deserialize, Serialize};
use workspace_core::platform_support::Workflow;

use super::{
    Desktop, MONO,
    components::{
        ShellIcon, button, button_sm, callout_box, ellipsis_text, empty_state, field_error,
        focus_ring, form_field, page_header, section_card, section_tab, table_header, table_shell,
        text_tooltip,
    },
    home::{self, Environment, Protocol},
    platform_ui,
    theme::{self, ACCENT, CYAN_ACCENT, ThemeMode, t},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Section {
    #[default]
    Appearance,
    Terminal,
    KeyboardShortcuts,
    Security,
    Activity,
    Platform,
    Accessibility,
    #[cfg(target_os = "macos")]
    Updates,
}

const SECTIONS: &[(&str, Section, ShellIcon)] = &[
    ("appearance", Section::Appearance, ShellIcon::Settings),
    ("terminal", Section::Terminal, ShellIcon::Terminal),
    ("shortcuts", Section::KeyboardShortcuts, ShellIcon::Command),
    ("security", Section::Security, ShellIcon::Lock),
    ("activity", Section::Activity, ShellIcon::Activity),
    ("platform", Section::Platform, ShellIcon::Info),
    (
        "accessibility",
        Section::Accessibility,
        ShellIcon::Accessibility,
    ),
    #[cfg(target_os = "macos")]
    ("updates", Section::Updates, ShellIcon::Settings),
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
            Self::Platform => "Platform",
            Self::Accessibility => "Accessibility",
            #[cfg(target_os = "macos")]
            Self::Updates => "Updates",
        }
    }

    fn display_title(self) -> &'static str {
        match self {
            Self::Appearance => t("Appearance", "Giao diện"),
            Self::Terminal => t("Terminal", "Terminal"),
            Self::KeyboardShortcuts => t("Shortcuts", "Phím tắt"),
            Self::Security => t("Security", "Bảo mật"),
            Self::Activity => t("Activity", "Hoạt động"),
            Self::Platform => t("Platform", "Nền tảng"),
            Self::Accessibility => t("Accessibility", "Trợ năng"),
            #[cfg(target_os = "macos")]
            Self::Updates => t("Updates", "Cập nhật"),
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
    endpoint_id: String,
    host: String,
    address: String,
    port: u16,
    algorithm: String,
    key_preview: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TrustFileIssue {
    relative_path: String,
    reason: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TrustStoreSnapshot {
    rows: Vec<KnownHostRow>,
    issues: Vec<TrustFileIssue>,
    truncated: bool,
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
    known_hosts_issues: Vec<TrustFileIssue>,
    known_hosts_truncated: bool,
    known_hosts_search: Option<gpui::Entity<home::Input>>,
    known_hosts_error: Option<&'static str>,
    security_review: security_review::State,
    security_section_focus: Option<FocusHandle>,
    review_cancel_focus: Option<FocusHandle>,
    review_confirm_focus: Option<FocusHandle>,
    agent_keys: Option<Vec<String>>,
    agent_loading: bool,
    activity_log: Vec<ActivityEntry>,
    credential_references: Vec<CredentialReference>,
    credential_label: Option<gpui::Entity<home::Input>>,
    credential_secret: Option<gpui::Entity<home::Input>>,
    credential_busy: bool,
    credential_error: Option<String>,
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
            accent_index: 1,
            a11y_enhancements: true,
            a11y_voiceover_labels: true,
            a11y_focus_ring: true,
            a11y_reduce_motion: false,
            known_hosts: Vec::new(),
            known_hosts_issues: Vec::new(),
            known_hosts_truncated: false,
            known_hosts_search: None,
            known_hosts_error: None,
            security_review: security_review::State::default(),
            security_section_focus: None,
            review_cancel_focus: None,
            review_confirm_focus: None,
            agent_keys: None,
            agent_loading: false,
            activity_log: Vec::new(),
            credential_references: Vec::new(),
            credential_label: None,
            credential_secret: None,
            credential_busy: false,
            credential_error: None,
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
                    Ok(snapshot) => {
                        settings.known_hosts = snapshot.rows;
                        settings.known_hosts_issues = snapshot.issues;
                        settings.known_hosts_truncated = snapshot.truncated;
                        settings.known_hosts_error = None;
                    }
                    Err(error) => {
                        settings.known_hosts.clear();
                        settings.known_hosts_issues.clear();
                        settings.known_hosts_truncated = false;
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
                cx.refresh_windows();
            });
        })
        .detach();
        let mut screen = Self {
            font_size_busy: true,
            ..Self::default()
        };
        screen.security_section_focus = Some(cx.focus_handle().tab_stop(true));
        screen.review_cancel_focus = Some(cx.focus_handle().tab_stop(true));
        screen.review_confirm_focus = Some(cx.focus_handle().tab_stop(true));
        screen.known_hosts_search = Some({
            let input = cx.new(|cx| {
                home::Input::new("Search host keys", String::new(), 180, cx)
                    .with_placeholder_vi("Tìm khóa máy chủ…")
            });
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        });
        if platform_ui::includes(Workflow::CredentialVault) {
            screen.credential_label = Some(cx.new(|cx| {
                home::Input::new("Credential label", String::new(), 120, cx)
                    .with_placeholder_vi("Nhãn thông tin đăng nhập")
            }));
            screen.credential_secret = Some(cx.new(|cx| {
                home::Input::new_secret("Secret (one-shot)", String::new(), 64 * 1024, cx)
                    .with_placeholder_vi("Bí mật (lưu vào Keychain)")
            }));
        }
        screen
    }

    pub(super) fn theme_mode(&self) -> ThemeMode {
        self.theme_mode
    }

    pub(super) fn is_vietnamese(&self) -> bool {
        self.language == Language::Vietnamese
    }

    pub(super) fn focus_ring_enabled(&self) -> bool {
        self.a11y_focus_ring
    }

    pub(super) fn toggle_theme_mode(&mut self, cx: &mut Context<Desktop>) {
        let next = match self.theme_mode {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light | ThemeMode::System => ThemeMode::Dark,
        };
        self.set_theme_mode(next, cx);
    }

    pub(super) fn toggle_language(&mut self, cx: &mut Context<Desktop>) {
        let next = match self.language {
            Language::English => Language::Vietnamese,
            Language::Vietnamese => Language::English,
        };
        self.set_language(next, cx);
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
        if !platform_ui::includes(Workflow::SshTrust) {
            return;
        }
        let task = cx
            .background_executor()
            .spawn(async { read_known_hosts_from_store() });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(snapshot) => {
                        this.settings.known_hosts = snapshot.rows;
                        this.settings.known_hosts_issues = snapshot.issues;
                        this.settings.known_hosts_truncated = snapshot.truncated;
                        this.settings.known_hosts_error = None;
                    }
                    Err(error) => {
                        this.settings.known_hosts.clear();
                        this.settings.known_hosts_issues.clear();
                        this.settings.known_hosts_truncated = false;
                        this.settings.known_hosts_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_known_host(&mut self, row: KnownHostRow, cx: &mut Context<Desktop>) {
        let host = row.host.clone();
        let task = cx
            .background_executor()
            .spawn(async move { remove_known_host_from_store(&row) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(snapshot) => {
                        this.settings.known_hosts = snapshot.rows;
                        this.settings.known_hosts_issues = snapshot.issues;
                        this.settings.known_hosts_truncated = snapshot.truncated;
                        this.settings.known_hosts_error = None;
                        this.settings
                            .record_activity(host, "Host key pin removed", "Removed");
                        this.show_toast(
                            t("SSH host key revoked", "Đã thu hồi khóa máy chủ SSH"),
                            cx,
                        );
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
        if self.agent_loading || !platform_ui::includes(Workflow::SshAgentInspector) {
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
        if self.credential_busy || !platform_ui::includes(Workflow::CredentialVault) {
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
            self.credential_error = Some(
                t(
                    "Enter a label with 1–120 characters and no control characters.",
                    "Nhập nhãn từ 1–120 ký tự và không chứa ký tự điều khiển.",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        }
        if secret.is_empty() {
            self.credential_error = Some(
                t(
                    "Enter a secret to save in Keychain.",
                    "Nhập bí mật để lưu vào Keychain.",
                )
                .to_owned(),
            );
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
            // Keep the one-shot value out of the task allocation after Keychain accepts it.
            zeroize::Zeroize::zeroize(&mut secret);
            drop(secret);
            result
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                desktop.settings.credential_busy = false;
                if let Some(input) = desktop.settings.credential_secret.as_ref() {
                    input.update(cx, |input, cx| {
                        input.clear();
                        cx.notify();
                    });
                }
                match result {
                    Ok(references) => {
                        if let Some(input) = desktop.settings.credential_label.as_ref() {
                            input.update(cx, |input, cx| {
                                input.clear();
                                cx.notify();
                            });
                        }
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

    fn delete_credential_reference(
        &mut self,
        item: CredentialReference,
        cx: &mut Context<Desktop>,
    ) {
        if self.credential_busy || !platform_ui::includes(Workflow::CredentialVault) {
            return;
        }
        self.credential_busy = true;
        self.credential_error = None;
        let task = cx.background_executor().spawn(async move {
            let mut references = read_credential_metadata()?;
            if !references.contains(&item) {
                return Err(t(
                    "Credential reference changed. Review it again.",
                    "Tham chiếu đã đổi. Hãy kiểm tra lại.",
                )
                .to_owned());
            }
            let reference = item.reference;
            let store = workspace_core::vault::CredentialStore::new(CREDENTIAL_SERVICE)
                .map_err(credential_error_message)?;
            store.delete(&reference).map_err(credential_error_message)?;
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
        let theme_status = match self.theme_mode {
            ThemeMode::Dark => t("Dark theme is active", "Đang dùng giao diện tối"),
            ThemeMode::Light => t("Light theme is active", "Đang dùng giao diện sáng"),
            ThemeMode::System => t(
                "Following system appearance",
                "Tự động theo giao diện hệ thống",
            ),
        };
        let accent_name = match self.accent_index {
            0 => t("Cyan", "Xanh lơ"),
            1 => t("Blue", "Xanh dương"),
            2 => t("Violet", "Tím"),
            3 => t("Slate", "Xám đá"),
            4 => t("Teal", "Xanh ngọc"),
            _ => t("Blue", "Xanh dương"),
        };

        let language_card = section_card(
            t("Language", "Ngôn ngữ"),
            Some(t(
                "Switch display language across workspace screens immediately.",
                "Chuyển đổi ngôn ngữ hiển thị ngay lập tức trên toàn bộ màn hình.",
            )),
            div().flex().flex_wrap().items_center().gap_2().children([
                button("language-en", "English", self.language == Language::English).on_click(
                    cx.listener(|this, _, _, cx| this.settings.set_language(Language::English, cx)),
                ),
                button(
                    "language-vi",
                    "Tiếng Việt",
                    self.language == Language::Vietnamese,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings.set_language(Language::Vietnamese, cx)
                })),
            ]),
        );

        let theme_card = section_card(
            t("Theme & Accent", "Chủ đề & Màu nhấn"),
            Some(t(
                "Flat high-contrast palettes tuned for all-day administration.",
                "Bảng màu phẳng độ tương phản cao, phù hợp làm việc cả ngày.",
            )),
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(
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
                                        t("Dark", "Tối"),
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
                                        t("Light", "Sáng"),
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
                                        t("System", "Hệ thống"),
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
                )
                .child(preference(
                    t("Accent color", "Màu nhấn"),
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(ACCENT_SWATCHES.into_iter().enumerate().map(
                            |(index, (_, color))| {
                                let selected = self.accent_index == index;
                                let ring = focus_ring();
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
                                    .focus(move |style| style.shadow(ring.clone()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.set_accent_index(index, cx);
                                    }))
                            },
                        ))
                        .child(
                            div()
                                .pl_2()
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(accent_name),
                        ),
                )),
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(language_card)
            .child(theme_card)
    }

    fn terminal_tab(&self, cx: &mut Context<Desktop>) -> Div {
        section_card(
            t("Terminal typography", "Kiểu chữ Terminal"),
            Some(t(
                "Font size is persisted locally and applied to SSH and local PTY sessions.",
                "Cỡ chữ được lưu cục bộ và áp dụng cho cả phiên SSH lẫn terminal cục bộ.",
            )),
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(preference(
                    t("Font family", "Phông chữ"),
                    div().font_family(MONO).child(MONO),
                ))
                .child(preference(
                    t("Font size", "Cỡ chữ"),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .children(FONT_SIZES.map(|(label, size)| {
                            button(label, label, self.terminal_font_size == size).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.settings.set_terminal_font_size(size, cx)
                                }),
                            )
                        })),
                ))
                .child(preference(
                    t("Preview", "Xem trước"),
                    div()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::bg()))
                        .font_family(MONO)
                        .text_size(px(self.terminal_font_size()))
                        .line_height(px(self.terminal_font_size() + 6.))
                        .child("ops@prod-api-01:~$ systemctl status nginx"),
                ))
                .when(self.font_size_busy, |panel| {
                    panel.child(note(t("Updating font size…", "Đang lưu cỡ chữ…")))
                })
                .when_some(self.font_size_error, |panel, message| {
                    panel.child(field_error(message))
                }),
        )
    }

    fn shortcuts_tab(&self) -> Div {
        section_card(
            t(
                "Workspace & navigation shortcuts",
                "Phím tắt không gian làm việc",
            ),
            Some(t(
                "Keyboard-first navigation across hosts, palette, terminals, and modals.",
                "Điều khiển trọn bằng bàn phím trên danh sách máy chủ, bảng lệnh, terminal và hộp thoại.",
            )),
            table(
                [
                    t("Action", "Hành động"),
                    t("Shortcut", "Phím tắt"),
                    t("Scope", "Phạm vi"),
                ],
                &[
                    [
                        t(
                            "Open Command Palette (hosts & actions)",
                            "Mở Bảng lệnh (tìm máy chủ & lệnh)",
                        ),
                        if cfg!(target_os = "macos") {
                            "⌘K"
                        } else {
                            "Ctrl+Shift+K"
                        },
                        t("Global", "Toàn cục"),
                    ],
                    [
                        t(
                            "Select next / previous host or item",
                            "Chọn máy chủ hoặc mục tiếp theo / trước",
                        ),
                        "↑ / ↓",
                        t(
                            "Hosts · Library · Palette",
                            "Máy chủ · Thư viện · Bảng lệnh",
                        ),
                    ],
                    [
                        t(
                            "Connect selected host or run highlighted item",
                            "Kết nối máy chủ đang chọn hoặc chạy mục nổi bật",
                        ),
                        "Enter",
                        t(
                            "Hosts · Library · Palette",
                            "Máy chủ · Thư viện · Bảng lệnh",
                        ),
                    ],
                    [
                        t(
                            "Close active modal or dialog",
                            "Đóng hộp thoại hoặc bảng đang mở",
                        ),
                        "Esc",
                        t("Global", "Toàn cục"),
                    ],
                    [
                        t("Switch to Terminal", "Chuyển sang Terminal"),
                        "⌘1",
                        t("Workspace", "Không gian làm việc"),
                    ],
                    [
                        t(
                            "Switch to Offline replay",
                            "Chuyển sang Phát lại ngoại tuyến",
                        ),
                        "⌘2",
                        t("Workspace", "Không gian làm việc"),
                    ],
                    [
                        t("Open Settings", "Mở Cài đặt"),
                        "⌘,",
                        t("Workspace", "Không gian làm việc"),
                    ],
                    [
                        t("New / close terminal tab", "Mở / đóng tab Terminal"),
                        if cfg!(target_os = "macos") {
                            "⌘T / ⌘W"
                        } else {
                            "Ctrl+Shift+T / Ctrl+Shift+W"
                        },
                        t("Terminal", "Terminal"),
                    ],
                    [
                        t("Duplicate terminal tab", "Nhân đôi tab Terminal"),
                        if cfg!(target_os = "macos") {
                            "⌘D"
                        } else {
                            "Ctrl+Shift+D"
                        },
                        t("Terminal", "Terminal"),
                    ],
                    [
                        t("Select terminal tab 1–9", "Chọn tab Terminal 1–9"),
                        if cfg!(target_os = "macos") {
                            "⌘1–9"
                        } else {
                            "Ctrl+Shift+1–9"
                        },
                        t("Terminal", "Terminal"),
                    ],
                    [
                        t(
                            "Next / previous terminal tab",
                            "Tab Terminal tiếp theo / trước",
                        ),
                        "Ctrl+Tab / Ctrl+Shift+Tab",
                        t("Terminal", "Terminal"),
                    ],
                    [
                        t("Switch terminal pane", "Chuyển khung Terminal"),
                        if cfg!(target_os = "macos") {
                            "⌘J"
                        } else {
                            "Ctrl+Shift+J"
                        },
                        t("Split Terminal", "Terminal chia khung"),
                    ],
                    [
                        t(
                            "Maximize / restore terminal pane",
                            "Phóng to / khôi phục khung Terminal",
                        ),
                        if cfg!(target_os = "macos") {
                            "⌘Enter"
                        } else {
                            "Ctrl+Shift+Enter"
                        },
                        t("Split Terminal", "Terminal chia khung"),
                    ],
                    [
                        t("Leave Terminal focus", "Thoát tiêu điểm Terminal"),
                        "Shift+Esc",
                        t("Terminal", "Terminal"),
                    ],
                    [
                        t("Quit application", "Thoát ứng dụng"),
                        "⌘Q",
                        t("Global", "Toàn cục"),
                    ],
                ],
            ),
        )
    }

    fn accessibility_tab(&self, cx: &mut Context<Desktop>) -> Div {
        let checkbox = |id: &'static str,
                        title: &'static str,
                        subtitle: &'static str,
                        checked: bool,
                        toggle: fn(&mut Screen)| {
            let ring = focus_ring();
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
                .focus(move |style| style.shadow(ring.clone()))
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
                        .flex_shrink_0()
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

        section_card(
            t(
                "Assistive & keyboard preferences",
                "Tùy chọn trợ năng & bàn phím",
            ),
            Some(t(
                "Focus visibility is applied now. Other preferences are saved for native verification.",
                "Vòng tiêu điểm có hiệu lực ngay. Các tùy chọn khác được lưu để xác minh hỗ trợ gốc.",
            )),
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(checkbox(
                    "a11y-enhancements",
                    t(
                        "Assistive enhancements preference",
                        "Tùy chọn hỗ trợ trợ năng nâng cao",
                    ),
                    t(
                        "Saved preference for future assistive enhancements; native support is not yet verified",
                        "Lưu tùy chọn hỗ trợ trợ năng; chưa xác minh hỗ trợ gốc",
                    ),
                    self.a11y_enhancements,
                    |s| s.a11y_enhancements = !s.a11y_enhancements,
                ))
                .child(checkbox(
                    "a11y-voiceover",
                    t("VoiceOver label preference", "Tùy chọn nhãn VoiceOver"),
                    t(
                        "Saved preference; full native VoiceOver labels still need verification",
                        "Lưu tùy chọn; nhãn VoiceOver gốc vẫn cần xác minh",
                    ),
                    self.a11y_voiceover_labels,
                    |s| s.a11y_voiceover_labels = !s.a11y_voiceover_labels,
                ))
                .child(checkbox(
                    "a11y-focus-ring",
                    t("Show focus ring", "Hiển thị vòng tiêu điểm"),
                    t(
                        "Uses a high-contrast ring for keyboard focus",
                        "Hiển thị viền tương phản cao khi di chuyển bằng bàn phím",
                    ),
                    self.a11y_focus_ring,
                    |s| s.a11y_focus_ring = !s.a11y_focus_ring,
                ))
                .child(checkbox(
                    "a11y-reduce-motion",
                    t("Reduce motion", "Giảm chuyển động"),
                    t(
                        "Saved motion preference; full runtime behavior is not yet verified",
                        "Lưu tùy chọn chuyển động; chưa xác minh đầy đủ khi chạy",
                    ),
                    self.a11y_reduce_motion,
                    |s| s.a11y_reduce_motion = !s.a11y_reduce_motion,
                )),
        )
    }

    pub(super) fn has_marked_text(&self, cx: &Context<Desktop>) -> bool {
        [
            &self.known_hosts_search,
            &self.credential_label,
            &self.credential_secret,
        ]
        .into_iter()
        .flatten()
        .any(|input| input.read(cx).has_marked_text())
    }

    fn open_security_review(
        &mut self,
        target: security_review::Target,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        if self.section != Section::Security
            || self.security_review.current().is_some()
            || self.has_marked_text(cx)
            || !target.is_current(&self.known_hosts, &self.credential_references)
            || (matches!(target, security_review::Target::Credential(_)) && self.credential_busy)
        {
            return;
        }
        self.security_review.open(target);
        if let Some(focus) = &self.review_cancel_focus {
            window.focus(focus);
        }
        cx.notify();
    }

    fn restore_security_focus(&self, window: &mut Window) {
        // The originating row may disappear on success or while refreshing.
        // Return to the always-visible Security navigation tab, not an
        // unmounted row or a potentially offscreen credential input.
        if let Some(focus) = &self.security_section_focus {
            window.focus(focus);
        }
    }

    pub(super) fn clear_security_review(&mut self) {
        let _ = self.security_review.cancel();
    }

    fn cancel_security_review(&mut self, window: &mut Window, cx: &mut Context<Desktop>) -> bool {
        if !self.security_review.cancel() {
            return false;
        }
        self.restore_security_focus(window);
        cx.notify();
        true
    }

    fn confirm_security_review(
        &mut self,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        let Some(target) = self.security_review.confirm(generation) else {
            return;
        };
        self.restore_security_focus(window);
        if !target.is_current(&self.known_hosts, &self.credential_references) {
            match target {
                security_review::Target::Trust(_) => {
                    self.known_hosts_error = Some(t(
                        "Trusted host key changed. Review it again.",
                        "Khóa máy chủ đã đổi. Hãy kiểm tra lại.",
                    ))
                }
                security_review::Target::Credential(_) => {
                    self.credential_error = Some(
                        t(
                            "Credential reference changed. Review it again.",
                            "Tham chiếu đã đổi. Hãy kiểm tra lại.",
                        )
                        .into(),
                    )
                }
            }
            cx.notify();
            return;
        }
        match target {
            security_review::Target::Trust(row) => self.remove_known_host(row, cx),
            security_review::Target::Credential(item) => self.delete_credential_reference(item, cx),
        }
        cx.notify();
    }

    pub(super) fn handle_security_review_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> bool {
        if self.security_review.current().is_none() {
            return false;
        }
        match security_review::key_intent(
            &event.keystroke.key,
            event.keystroke.modifiers,
            event.is_held,
            self.has_marked_text(cx),
        ) {
            security_review::KeyIntent::Cancel => self.cancel_security_review(window, cx),
            security_review::KeyIntent::Cycle => {
                let (Some(cancel), Some(confirm)) =
                    (&self.review_cancel_focus, &self.review_confirm_focus)
                else {
                    return false;
                };
                let current = if cancel.is_focused(window) {
                    Some(security_review::ReviewFocus::Cancel)
                } else if confirm.is_focused(window) {
                    Some(security_review::ReviewFocus::Confirm)
                } else {
                    None
                };
                window.focus(match security_review::next_focus(current) {
                    security_review::ReviewFocus::Cancel => cancel,
                    security_review::ReviewFocus::Confirm => confirm,
                });
                cx.notify();
                true
            }
            security_review::KeyIntent::SuppressRepeat => true,
            security_review::KeyIntent::Pass => false,
        }
    }

    fn security_review_view(
        &self,
        pending: &security_review::Pending,
        home: &home::Screen,
        cx: &mut Context<Desktop>,
    ) -> Div {
        let generation = pending.generation;
        let target = &pending.target;
        let vi = theme::is_vi();
        let details = match target {
            security_review::Target::Trust(row) => {
                let production = security_review::production_match(row, home.all_hosts());
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(review_detail(t("Host", "Máy chủ"), row.host.clone(), true))
                    .child(review_detail(
                        t("Fingerprint", "Dấu vân tay"),
                        row.key_preview.clone(),
                        true,
                    ))
                    .child(review_detail(
                        t("Algorithm", "Thuật toán"),
                        row.algorithm.clone(),
                        true,
                    ))
                    .when(production, |body| {
                        body.child(callout_box(
                            ShellIcon::AlertTriangle,
                            theme::prod(),
                            theme::warning_bg(),
                            theme::prod(),
                            security_review::production_label(vi),
                            t(
                                "Verify the exact host and fingerprint before changing trust.",
                                "Kiểm tra đúng máy chủ và dấu vân tay trước khi đổi tin cậy.",
                            ),
                        ))
                    })
            }
            security_review::Target::Credential(item) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(review_detail(t("Label", "Nhãn"), item.label.clone(), false))
                .child(review_detail(
                    t("Reference", "Tham chiếu"),
                    item.reference.clone(),
                    true,
                )),
        };
        let cancel = button("cancel-security-review", t("Cancel", "Hủy"), true)
            .id(("cancel-security-review", generation))
            .when_some(self.review_cancel_focus.as_ref(), |control, focus| {
                control.track_focus(focus)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if this
                    .settings
                    .security_review
                    .current()
                    .is_some_and(|review| review.generation == generation)
                {
                    this.settings.cancel_security_review(window, cx);
                }
            }));
        let confirm = button("confirm-security-review", target.action_label(vi), false)
            .id(("confirm-security-review", generation))
            .bg(rgb(theme::danger_bg()))
            .text_color(rgb(theme::status_danger()))
            .when_some(self.review_confirm_focus.as_ref(), |control, focus| {
                control.track_focus(focus)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.settings
                    .confirm_security_review(generation, window, cx);
            }));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .child(div().px_5().pt_5().child(page_header(
                t("Settings · Security review", "Cài đặt · Kiểm tra bảo mật"),
                t(
                    "Review the exact target before continuing.",
                    "Kiểm tra đúng đối tượng trước khi tiếp tục.",
                ),
                div(),
            )))
            .child(
                div()
                    .id(("settings-security-review", generation))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .child(
                        div().flex().justify_center().child(
                            div()
                                .w_full()
                                .max_w(px(security_review::MAX_REVIEW_WIDTH))
                                .min_w_0()
                                .child(section_card(
                                    target.action_label(vi),
                                    Some(target.consequence(vi)),
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_3()
                                        .child(details)
                                        .child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .justify_end()
                                                .gap_2()
                                                .child(cancel)
                                                .child(confirm),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(rgb(theme::muted()))
                                                .child(t(
                                                    "Tab / Shift-Tab: choose action · Esc: cancel",
                                                    "Tab / Shift-Tab: chọn thao tác · Esc: hủy",
                                                )),
                                        ),
                                )),
                        ),
                    ),
            )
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

        let summary_card = |label: &'static str, value: String, highlight: bool| {
            div()
                .flex_1()
                .min_w(px(130.))
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(if highlight {
                    theme::prod()
                } else {
                    theme::border()
                }))
                .bg(rgb(if highlight {
                    theme::prod_row_bg()
                } else {
                    theme::surface()
                }))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(if highlight {
                            theme::prod()
                        } else {
                            theme::muted()
                        }))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(if highlight {
                            theme::prod()
                        } else {
                            theme::text()
                        }))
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
                    .child(summary_card(
                        t("Total hosts", "Tổng máy chủ"),
                        total.to_string(),
                        false,
                    ))
                    .child(summary_card(
                        t("SSH hosts", "Máy chủ SSH"),
                        ssh_count.to_string(),
                        false,
                    ))
                    .child(summary_card(
                        t("RDP hosts", "Máy chủ RDP"),
                        rdp_count.to_string(),
                        false,
                    ))
                    .child(summary_card(
                        "Production",
                        prod_count.to_string(),
                        prod_count > 0,
                    )),
            )
            .child(section_card(
                t("Transport & credential policy", "Chính sách kết nối & xác thực"),
                None::<&'static str>,
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(note(if platform_ui::includes(Workflow::Ssh) {
                        t(
                            "StrictHostKeyChecking is enforced before authentication. Unknown keys require explicit approval; mismatches block connection.",
                            "StrictHostKeyChecking luôn bắt buộc trước khi xác thực. Khóa lạ cần xác nhận thủ công; khóa sai lệch sẽ bị chặn ngay.",
                        )
                    } else {
                        platform_ui::workflow_guidance(Workflow::Ssh)
                    }))
                    .child(note(t(
                        "Credentials and passphrases are never persisted in SQLite, logs, or exports.",
                        "Thông tin đăng nhập và mật khẩu không bao giờ được lưu trong SQLite, nhật ký hoặc tệp xuất.",
                    ))),
            ))
            .child(if platform_ui::includes(Workflow::SshTrust) {
                section_card(
                t("Trusted SSH host keys", "Khóa máy chủ SSH đã tin cậy"),
                Some(t(
                    "Per-host pinned SSH keys stored under ssh-host-trust/<port>/<address>.",
                    "Các khóa SSH đã ghim theo từng máy lưu trong ssh-host-trust/<port>/<address>.",
                )),
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().w(px(220.)).children(self.known_hosts_search.clone()))
                            .child(
                                button("refresh-known-hosts", t("Refresh", "Làm mới"), false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.refresh_known_hosts(cx);
                                    })),
                            ),
                    )
                    .when_some(self.known_hosts_error, |panel, error| {
                        panel.child(callout_box(
                            ShellIcon::AlertTriangle,
                            theme::prod(),
                            theme::warning_bg(),
                            theme::prod(),
                            t("Trust store unavailable", "Không thể đọc kho khóa tin cậy"),
                            error,
                        ))
                    })
                    .when(self.known_hosts_truncated, |panel| {
                        panel.child(callout_box(
                            ShellIcon::AlertTriangle,
                            theme::prod(),
                            theme::warning_bg(),
                            theme::prod(),
                            t(
                                "Trust store file limit reached",
                                "Đạt giới hạn số tệp trong kho khóa tin cậy",
                            ),
                            if theme::is_vi() {
                                format!(
                                    "Chỉ quét tối đa {MAX_TRUST_FILES} tệp trong ssh-host-trust để giữ giao diện phản hồi nhanh."
                                )
                            } else {
                                format!(
                                    "Scanning stopped after {MAX_TRUST_FILES} files under ssh-host-trust to keep the workspace responsive."
                                )
                            },
                        ))
                    })
                    .when(!self.known_hosts_issues.is_empty(), |panel| {
                        let details = self
                            .known_hosts_issues
                            .iter()
                            .take(5)
                            .map(|issue| format!("{}: {}", issue.relative_path, issue.reason))
                            .collect::<Vec<_>>()
                            .join(" · ");
                        let suffix = if self.known_hosts_issues.len() > 5 {
                            format!(" (+{} more)", self.known_hosts_issues.len() - 5)
                        } else {
                            String::new()
                        };
                        panel.child(callout_box(
                            ShellIcon::AlertTriangle,
                            theme::prod(),
                            theme::warning_bg(),
                            theme::prod(),
                            t(
                                "Skipped invalid or corrupted trust files",
                                "Đã bỏ qua tệp tin cậy lỗi hoặc hỏng",
                            ),
                            format!("{details}{suffix}"),
                        ))
                    })
                    .child(if self.known_hosts.is_empty() {
                        empty_state(
                            ShellIcon::Lock,
                            t("No trusted SSH host keys", "Chưa có khóa máy chủ SSH nào"),
                            t(
                                "Connect to an SSH host and approve its fingerprint to pin it here.",
                                "Kết nối tới máy chủ SSH và xác nhận dấu vân tay khóa để lưu tại đây.",
                            ),
                            None,
                        )
                    } else {
                        table_shell()
                            .child(
                                table_header()
                                    .child(div().flex_1().min_w_0().child(t("Host", "Máy chủ")))
                                    .child(div().w(px(108.)).flex_shrink_0().child(t("Algorithm", "Thuật toán")))
                                    .child(div().flex_1().min_w_0().child(t("Fingerprint", "Dấu vân tay")))
                                    .child(div().w(px(96.)).flex_shrink_0().text_right().child(t("Action", "Hành động"))),
                            )
                            .children(
                                self.known_hosts
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, row)| {
                                        let query = self.known_hosts_search.as_ref().map_or(
                                            String::new(),
                                            |input| input.read(cx).value.trim().to_lowercase(),
                                        );
                                        query.is_empty()
                                            || row.host.to_lowercase().contains(&query)
                                            || row.address.to_lowercase().contains(&query)
                                            || row.key_preview.to_lowercase().contains(&query)
                                    })
                                    .map(|(idx, row)| {
                                        let row_for_click = row.clone();
                                        let full_host = row.host.clone();
                                        let full_fp = row.key_preview.clone();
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
                                                    .id(("trust-host", idx))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .tooltip(move |_, cx| {
                                                        text_tooltip(full_host.clone(), cx)
                                                    })
                                                    .child(ellipsis_text(
                                                        row.host.clone(),
                                                        theme::text(),
                                                        13.,
                                                        FontWeight::MEDIUM,
                                                        false,
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .w(px(108.))
                                                    .flex_shrink_0()
                                                    .font_family(MONO)
                                                    .text_size(px(12.))
                                                    .child(row.algorithm.clone()),
                                            )
                                            .child(
                                                div()
                                                    .id(("trust-fp", idx))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .tooltip(move |_, cx| {
                                                        text_tooltip(full_fp.clone(), cx)
                                                    })
                                                    .child(ellipsis_text(
                                                        row.key_preview.clone(),
                                                        theme::muted(),
                                                        12.,
                                                        FontWeight::NORMAL,
                                                        true,
                                                    )),
                                            )
                                            .child(
                                                div().w(px(96.)).flex_shrink_0().flex().justify_end().child(
                                                    button_sm(
                                                        "remove-known-host",
                                                        t("Revoke…", "Thu hồi…"),
                                                        false,
                                                    )
                                                    .id(("remove-known-host", idx))
                                                    .text_color(rgb(theme::status_danger()))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.settings.open_security_review(
                                                            security_review::Target::Trust(row_for_click.clone()), window, cx);
                                                    })),
                                                ),
                                            )
                                    }),
                            )
                    }),
                )
            } else {
                platform_ui::unavailable_card(Workflow::SshTrust)
            })
            .child(if platform_ui::includes(Workflow::SshAgentInspector) {
                section_card(
                t("SSH Agent Inspector", "Kiểm tra SSH Agent"),
                Some(t(
                    "Read-only public keys and comments. Private key material is never loaded.",
                    "Chỉ đọc khóa công khai và chú thích. Không bao giờ nạp nội dung khóa riêng tư.",
                )),
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div().child(
                            button(
                                "refresh-agent",
                                if self.agent_loading {
                                    t("Inspecting…", "Đang kiểm tra…")
                                } else {
                                    t("Inspect ssh-add -L", "Kiểm tra ssh-add -L")
                                },
                                false,
                            )
                            .when(!self.agent_loading, |button| {
                                button.on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.refresh_agent_keys(cx)
                                }))
                            }),
                        ),
                    )
                    .child(match &self.agent_keys {
                        None => note(t(
                            "Agent not inspected yet.",
                            "Chưa kiểm tra SSH agent.",
                        )),
                        Some(keys) if keys.is_empty() => note(t(
                            "No agent keys available.",
                            "Không có khóa nào trong SSH agent.",
                        )),
                        Some(keys) => div().flex().flex_col().gap_1().children(keys.iter().map(
                            |key| {
                                div()
                                    .font_family(MONO)
                                    .text_size(px(11.))
                                    .truncate()
                                    .child(key.clone())
                            },
                        )),
                    }),
                )
            } else {
                platform_ui::unavailable_card(Workflow::SshAgentInspector)
            })
            .child(self.credentials_panel(cx))
    }

    fn credentials_panel(&self, cx: &mut Context<Desktop>) -> Div {
        if !platform_ui::includes(Workflow::CredentialVault) {
            return platform_ui::unavailable_card(Workflow::CredentialVault);
        }
        let label_input = self.credential_label.clone();
        let secret_input = self.credential_secret.clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_2()
                    .when_some(label_input, |row, input| {
                        row.child(div().flex_1().min_w(px(180.)).child(form_field(
                            t("Label", "Nhãn"),
                            input,
                            None::<&'static str>,
                            None::<&'static str>,
                        )))
                    })
                    .when_some(secret_input, |row, input| {
                        row.child(div().flex_1().min_w(px(180.)).child(form_field(
                            t("Secret", "Bí mật"),
                            input,
                            None::<&'static str>,
                            None::<&'static str>,
                        )))
                    })
                    .child(
                        button(
                            "save-credential-reference",
                            if self.credential_busy {
                                t("Saving…", "Đang lưu…")
                            } else {
                                t("Save reference", "Lưu tham chiếu")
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
                panel.child(field_error(error.to_owned()))
            });

        if self.credential_references.is_empty() {
            body = body.child(note(t(
                "No credential references saved.",
                "Chưa lưu tham chiếu thông tin đăng nhập nào.",
            )));
        } else {
            body = body.child(
                div().flex().flex_col().gap_1().children(
                    self.credential_references
                        .iter()
                        .enumerate()
                        .map(|(index, item)| {
                            let reference = item.reference.clone();
                            let reviewed_item = item.clone();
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
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().truncate().child(item.label.clone()))
                                        .child(
                                            div()
                                                .font_family(MONO)
                                                .text_size(px(11.))
                                                .text_color(rgb(theme::muted()))
                                                .truncate()
                                                .child(reference.clone()),
                                        ),
                                )
                                .child(
                                    button_sm(
                                        "delete-credential-reference",
                                        t("Delete…", "Xóa…"),
                                        false,
                                    )
                                    .id(("delete-credential-reference", index))
                                    .text_color(rgb(theme::status_danger()))
                                    .when(!self.credential_busy, |button| {
                                        button.on_click(cx.listener(move |this, _, window, cx| {
                                            this.settings.open_security_review(
                                                security_review::Target::Credential(
                                                    reviewed_item.clone(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        }))
                                    })
                                    .when(self.credential_busy, |btn| {
                                        btn.tab_stop(false).cursor_default()
                                    }),
                                )
                        }),
                ),
            );
        }
        section_card(
            t("Credential references", "Tham chiếu thông tin đăng nhập"),
            Some(t(
                "Keychain-backed secrets; only references and labels are stored here.",
                "Bí mật được lưu trong Keychain hệ thống; nơi này chỉ giữ tham chiếu và nhãn.",
            )),
            body,
        )
    }

    fn activity_tab(&self, cx: &mut Context<Desktop>) -> Div {
        section_card(
            t("Session & workspace activity", "Nhật ký phiên & không gian làm việc"),
            Some(t(
                "Live metadata events only. Secrets and terminal output are never recorded.",
                "Chỉ ghi nhận sự kiện siêu dữ liệu trực tiếp. Không bao giờ ghi bí mật hoặc nội dung terminal.",
            )),
            div()
                .flex()
                .flex_col()
                .gap_3()
                .when(!self.activity_log.is_empty(), |col| {
                    col.child(
                        div().flex().justify_end().child(
                            button("clear-activity", t("Clear log", "Xóa nhật ký"), false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.activity_log.clear();
                                    cx.notify();
                                })),
                        ),
                    )
                })
                .child(if self.activity_log.is_empty() {
                    empty_state(
                        ShellIcon::Activity,
                        t("No activity recorded yet", "Chưa có hoạt động nào"),
                        t(
                            "Actions like starting a terminal, launching RDP, or updating preferences will appear here.",
                            "Các thao tác như mở terminal, chạy RDP hoặc đổi cài đặt sẽ hiển thị tại đây.",
                        ),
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
                                .bg(rgb(theme::surface_elevated()))
                                .text_size(px(12.))
                                .text_color(rgb(theme::muted()))
                                .child(div().w(px(88.)).child(t("Time (UTC)", "Giờ (UTC)")))
                                .child(div().flex_1().min_w(px(120.)).child(t("Target", "Đối tượng")))
                                .child(div().flex_1().min_w(px(140.)).child(t("Event", "Sự kiện")))
                                .child(div().w(px(110.)).child(t("Result", "Kết quả"))),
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
                                        .truncate()
                                        .child(entry.result),
                                )
                        }))
                }),
        )
    }

    pub(super) fn activate(&mut self, action: &'static str) {
        if let Some((_, section, _)) = SECTIONS.iter().find(|(id, _, _)| *id == action) {
            self.section = *section;
        }
    }

    pub(super) fn view(
        &self,
        home: &home::Screen,
        #[cfg(target_os = "macos")] updater: &super::updater::Updater,
        cx: &mut Context<Desktop>,
    ) -> Div {
        if let Some(pending) = self.security_review.current() {
            return self.security_review_view(pending, home, cx);
        }
        let (description, content) = match self.section {
            Section::Appearance => (
                t(
                    "Language, theme, and accent color",
                    "Ngôn ngữ, chủ đề và màu nhấn",
                ),
                self.appearance(cx),
            ),
            Section::Terminal => (
                t(
                    "Terminal typography and PTY session behavior",
                    "Kiểu chữ terminal và hành vi phiên PTY",
                ),
                self.terminal_tab(cx),
            ),
            Section::KeyboardShortcuts => (
                t(
                    "Workspace and navigation keyboard shortcuts",
                    "Phím tắt không gian làm việc và điều hướng",
                ),
                self.shortcuts_tab(),
            ),
            Section::Security => (
                t(
                    "SSH host-key trust store, transport policy, and credentials",
                    "Kho tin cậy khóa SSH, chính sách kết nối và thông tin đăng nhập",
                ),
                self.security_tab(home, cx),
            ),
            Section::Activity => (
                t(
                    "Live workspace and session metadata events",
                    "Sự kiện siêu dữ liệu không gian làm việc và phiên",
                ),
                self.activity_tab(cx),
            ),
            Section::Platform => (
                t(
                    "Workflows in this build and platform limitations",
                    "Chức năng có trong bản dựng và giới hạn nền tảng",
                ),
                platform_ui::matrix(),
            ),
            Section::Accessibility => (
                t(
                    "VoiceOver, keyboard focus, and motion preferences",
                    "Tùy chọn VoiceOver, tiêu điểm bàn phím và chuyển động",
                ),
                self.accessibility_tab(cx),
            ),
            #[cfg(target_os = "macos")]
            Section::Updates => (
                t(
                    "Software updates from GitHub Releases",
                    "Bản cập nhật từ GitHub Releases",
                ),
                updater.view(cx),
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
                t("Settings", "Cài đặt"),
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
                    .children(SECTIONS.iter().map(|&(id, section, icon)| {
                        section_tab(id, icon, section.display_title(), self.section == section)
                            .when(section == Section::Security, |tab| {
                                tab.when_some(self.security_section_focus.as_ref(), |tab, focus| {
                                    tab.track_focus(focus)
                                })
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.activate(id);
                                cx.notify();
                            }))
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
        accent_index: 1,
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

const MAX_TRUST_FILES: usize = 2000;
#[cfg(any(target_os = "macos", target_os = "linux"))]
const TRUST_KEY_LIMIT: usize = 1024;

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_private_owned(meta: &fs::Metadata, expected_uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.uid() == expected_uid && meta.mode() & 0o077 == 0
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn expected_known_host(endpoint: &workspace_core::ssh::Endpoint) -> String {
    if endpoint.port() == 22 {
        endpoint.address().to_owned()
    } else {
        format!("[{}]:{}", endpoint.address(), endpoint.port())
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn parse_trust_file_entry(
    content: &str,
    endpoint: &workspace_core::ssh::Endpoint,
) -> Option<KnownHostRow> {
    let mut lines = content.lines().filter(|line| !line.trim().is_empty());
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let expected_host = expected_known_host(endpoint);
    let mut parts = line.split_ascii_whitespace();
    let host = parts.next()?;
    let algorithm = parts.next()?;
    let key = parts.next()?;
    if parts.next().is_some() || host != expected_host {
        return None;
    }
    if !algorithm.starts_with("ssh-") && !algorithm.starts_with("ecdsa-") {
        return None;
    }
    let key_preview = workspace_core::ssh::openssh_sha256_fingerprint(key)?;
    Some(KnownHostRow {
        endpoint_id: format!("{}/{}", endpoint.port(), endpoint.address()),
        host: expected_host,
        address: endpoint.address().to_owned(),
        port: endpoint.port(),
        algorithm: algorithm.to_owned(),
        key_preview,
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn read_trust_store_bounded(
    store: &Path,
    max_files: usize,
) -> Result<TrustStoreSnapshot, &'static str> {
    use std::os::unix::fs::MetadataExt;
    #[cfg(target_os = "macos")]
    use std::os::unix::fs::OpenOptionsExt;

    let store_meta = match fs::symlink_metadata(store) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(TrustStoreSnapshot::default());
        }
        Err(_) => return Err("Could not inspect the SSH host-key trust directory."),
    };
    if !store_meta.is_dir() {
        return Err("SSH host-key trust path is not a directory.");
    }
    if store_meta.mode() & 0o077 != 0 {
        return Err("SSH host-key trust directory permissions are too broad.");
    }
    let owner_uid = store_meta.uid();

    let mut snapshot = TrustStoreSnapshot::default();
    let mut scanned_files = 0usize;
    let port_entries =
        fs::read_dir(store).map_err(|_| "Could not read the SSH host-key trust directory.")?;
    for port_entry in port_entries {
        let Ok(port_entry) = port_entry else {
            snapshot.issues.push(TrustFileIssue {
                relative_path: "<port-dir>".into(),
                reason: "Could not inspect directory entry.",
            });
            continue;
        };
        let port_name = port_entry.file_name().to_string_lossy().into_owned();
        if port_name == ".DS_Store" {
            continue;
        }
        let port_path = port_entry.path();
        let port_meta = match fs::symlink_metadata(&port_path) {
            Ok(meta) => meta,
            Err(_) => {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: port_name,
                    reason: "Could not inspect trust entry.",
                });
                continue;
            }
        };
        if port_meta.file_type().is_symlink() {
            snapshot.issues.push(TrustFileIssue {
                relative_path: port_name,
                reason: "Symlink skipped (not followed).",
            });
            continue;
        }
        if !port_meta.is_dir() {
            snapshot.issues.push(TrustFileIssue {
                relative_path: port_name,
                reason: "Unexpected non-directory entry in trust store.",
            });
            continue;
        }
        if !is_private_owned(&port_meta, owner_uid) {
            snapshot.issues.push(TrustFileIssue {
                relative_path: port_name,
                reason: "Port directory permissions or owner are invalid.",
            });
            continue;
        }
        let Some(port) = port_name.parse::<u16>().ok().filter(|p| *p > 0) else {
            snapshot.issues.push(TrustFileIssue {
                relative_path: port_name,
                reason: "Invalid port directory name.",
            });
            continue;
        };
        let host_entries = match fs::read_dir(&port_path) {
            Ok(entries) => entries,
            Err(_) => {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: port_name,
                    reason: "Could not read port trust directory.",
                });
                continue;
            }
        };
        for host_entry in host_entries {
            if scanned_files >= max_files {
                snapshot.truncated = true;
                break;
            }
            let Ok(host_entry) = host_entry else {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: format!("{port}/<entry>"),
                    reason: "Could not inspect trust file entry.",
                });
                continue;
            };
            let addr_name = host_entry.file_name().to_string_lossy().into_owned();
            if addr_name == ".DS_Store" {
                continue;
            }
            scanned_files += 1;
            let rel = format!("{port}/{addr_name}");
            let file_path = host_entry.path();
            let lstat = match fs::symlink_metadata(&file_path) {
                Ok(meta) => meta,
                Err(_) => {
                    snapshot.issues.push(TrustFileIssue {
                        relative_path: rel,
                        reason: "Could not inspect trust file.",
                    });
                    continue;
                }
            };
            if lstat.file_type().is_symlink() {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: rel,
                    reason: "Symlink skipped (not followed).",
                });
                continue;
            }
            if !lstat.is_file() {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: rel,
                    reason: "Not a regular trust file.",
                });
                continue;
            }
            if !is_private_owned(&lstat, owner_uid) {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: rel,
                    reason: "Trust file permissions or owner are invalid.",
                });
                continue;
            }
            let Ok(endpoint) = workspace_core::ssh::Endpoint::new(&addr_name, port) else {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: rel,
                    reason: "Invalid host filename.",
                });
                continue;
            };
            if endpoint.address() != addr_name {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: rel,
                    reason: "Non-canonical host filename.",
                });
                continue;
            }
            let mut options = fs::OpenOptions::new();
            options.read(true);
            #[cfg(target_os = "macos")]
            options.custom_flags(0x0100 | 0x0004);
            let file = match options.open(&file_path) {
                Ok(file) => file,
                Err(_) => {
                    snapshot.issues.push(TrustFileIssue {
                        relative_path: rel,
                        reason: "Could not open trust file.",
                    });
                    continue;
                }
            };
            let opened_meta = match file.metadata() {
                Ok(meta) => meta,
                Err(_) => {
                    snapshot.issues.push(TrustFileIssue {
                        relative_path: rel,
                        reason: "Could not verify trust file metadata.",
                    });
                    continue;
                }
            };
            if !opened_meta.is_file()
                || opened_meta.dev() != lstat.dev()
                || opened_meta.ino() != lstat.ino()
                || !is_private_owned(&opened_meta, owner_uid)
            {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: rel,
                    reason: "Trust file changed or is not private.",
                });
                continue;
            }
            let mut content = String::new();
            if file
                .take((TRUST_KEY_LIMIT + 1) as u64)
                .read_to_string(&mut content)
                .is_err()
            {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: rel,
                    reason: "Corrupted or unreadable trust file.",
                });
                continue;
            }
            if content.len() > TRUST_KEY_LIMIT {
                snapshot.issues.push(TrustFileIssue {
                    relative_path: rel,
                    reason: "Trust file exceeds size limit.",
                });
                continue;
            }
            match parse_trust_file_entry(&content, &endpoint) {
                Some(row) => snapshot.rows.push(row),
                None => snapshot.issues.push(TrustFileIssue {
                    relative_path: rel,
                    reason: "Corrupted or mismatched host key entry.",
                }),
            }
        }
        if snapshot.truncated {
            break;
        }
    }
    snapshot
        .rows
        .sort_by(|a, b| a.address.cmp(&b.address).then_with(|| a.port.cmp(&b.port)));
    snapshot
        .issues
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(snapshot)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn remove_trusted_host_from_dir(
    store: &Path,
    reviewed: &KnownHostRow,
) -> Result<TrustStoreSnapshot, &'static str> {
    use std::os::unix::fs::MetadataExt;

    let endpoint = workspace_core::ssh::Endpoint::new(&reviewed.address, reviewed.port)?;
    let store_meta =
        fs::symlink_metadata(store).map_err(|_| "Could not access SSH host-key trust store.")?;
    if !store_meta.is_dir() || store_meta.mode() & 0o077 != 0 {
        return Err("SSH host-key trust directory is invalid.");
    }
    let owner_uid = store_meta.uid();
    let file_path = endpoint.known_hosts_file(store);
    let port_dir = file_path
        .parent()
        .ok_or("Invalid SSH host-key trust path.")?;
    let port_meta =
        fs::symlink_metadata(port_dir).map_err(|_| "Trusted host directory was not found.")?;
    if !port_meta.is_dir() || !is_private_owned(&port_meta, owner_uid) {
        return Err("Refusing to modify an untrusted port directory.");
    }
    let file_meta = match fs::symlink_metadata(&file_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err("Trusted host key file was already removed.");
        }
        Err(_) => return Err("Could not inspect trusted host key file."),
    };
    if file_meta.file_type().is_symlink()
        || !file_meta.is_file()
        || !is_private_owned(&file_meta, owner_uid)
    {
        return Err("Refusing to remove a symlinked or non-private trust file.");
    }
    // Recheck the exact reviewed fingerprint, not only the endpoint name.
    // A changed file (or a different pinned key for the same host) requires a
    // fresh human review. This does not claim atomic protection against an
    // independent process replacing files after the final metadata check.
    let changed = t(
        "Trusted host key changed. Refresh the list and review it again.",
        "Khóa máy chủ đã đổi. Hãy làm mới danh sách và kiểm tra lại.",
    );
    let file = File::open(&file_path).map_err(|_| changed)?;
    let opened = file.metadata().map_err(|_| changed)?;
    if opened.dev() != file_meta.dev()
        || opened.ino() != file_meta.ino()
        || !is_private_owned(&opened, owner_uid)
        || !opened.is_file()
    {
        return Err(changed);
    }
    let mut content = String::new();
    file.take((TRUST_KEY_LIMIT + 1) as u64)
        .read_to_string(&mut content)
        .map_err(|_| changed)?;
    if content.len() > TRUST_KEY_LIMIT
        || parse_trust_file_entry(&content, &endpoint).as_ref() != Some(reviewed)
    {
        return Err(changed);
    }
    let latest = fs::symlink_metadata(&file_path).map_err(|_| changed)?;
    if latest.file_type().is_symlink()
        || latest.dev() != opened.dev()
        || latest.ino() != opened.ino()
        || latest.len() != opened.len()
        || latest.modified().ok() != opened.modified().ok()
        || !is_private_owned(&latest, owner_uid)
    {
        return Err(changed);
    }
    fs::remove_file(&file_path).map_err(|_| "Could not remove trusted host key file.")?;
    let _ = fs::remove_dir(port_dir);
    read_trust_store_bounded(store, MAX_TRUST_FILES)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn read_known_hosts_from_store() -> Result<TrustStoreSnapshot, &'static str> {
    let store = home::ssh_trust_directory()?;
    read_trust_store_bounded(&store, MAX_TRUST_FILES)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn remove_known_host_from_store(
    reviewed: &KnownHostRow,
) -> Result<TrustStoreSnapshot, &'static str> {
    let store = home::ssh_trust_directory()?;
    remove_trusted_host_from_dir(&store, reviewed)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const TRUST_STORE_UNAVAILABLE: &str = "SSH host-key trust store is unavailable on this platform.";

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn read_known_hosts_from_store() -> Result<TrustStoreSnapshot, &'static str> {
    Err(TRUST_STORE_UNAVAILABLE)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn remove_known_host_from_store(
    _reviewed: &KnownHostRow,
) -> Result<TrustStoreSnapshot, &'static str> {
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

fn review_detail(label: &'static str, value: String, mono: bool) -> Div {
    let full = value.clone();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(12.))
                .text_color(rgb(theme::muted()))
                .child(label),
        )
        .child(
            div()
                .id(label)
                .min_w_0()
                .text_size(px(13.))
                .when(mono, |text| text.font_family(MONO))
                .tooltip(move |_, cx| text_tooltip(full.clone(), cx))
                .text_color(rgb(theme::text()))
                .child(value),
        )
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
    let ring = focus_ring();
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .w(px(112.))
        .rounded_md()
        .focus(move |style| style.shadow(ring.clone()))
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
    use super::{
        CREDENTIAL_METADATA_VERSION, CREDENTIAL_SERVICE, CredentialMetadataFile,
        CredentialReference, DEFAULT_FONT_SIZE, Language, Preferences, Screen, Section, ThemeMode,
        read_font_size, read_preferences, valid_credential_label, valid_credential_reference,
        validate_credential_references, write_font_size, write_preferences,
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    use super::{
        KnownHostRow, TRUST_STORE_UNAVAILABLE, read_known_hosts_from_store,
        remove_known_host_from_store,
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    use super::{read_trust_store_bounded, remove_trusted_host_from_dir};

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
            remove_known_host_from_store(&KnownHostRow {
                endpoint_id: "22/example.test".into(),
                host: "example.test".into(),
                address: "example.test".into(),
                port: 22,
                algorithm: "ssh-ed25519".into(),
                key_preview: "fixture".into()
            })
            .err(),
            Some(TRUST_STORE_UNAVAILABLE)
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn trust_store_reads_per_host_files_revokes_exact_host_and_reports_corrupted_or_symlinked_files()
     {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("ssh-host-trust");
        let port22 = store.join("22");
        let port2222 = store.join("2222");
        for dir in [&store, &port22, &port2222] {
            std::fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
        }
        let write_private = |path: &std::path::Path, content: &str| {
            std::fs::write(path, content).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        };

        let host_a = port22.join("api-01.prod.mrw.test");
        let host_b = port2222.join("db-01.prod.mrw.test");
        write_private(&host_a, "api-01.prod.mrw.test ssh-ed25519 AAAA\n");
        write_private(&host_b, "[db-01.prod.mrw.test]:2222 ssh-ed25519 AAAA\n");

        // Corrupted file, oversized file, and symlink must be reported individually without hiding valid keys.
        let corrupt = port22.join("broken.mrw.test");
        write_private(&corrupt, "broken.mrw.test not-a-key !!!\n");
        let oversized = port22.join("huge.mrw.test");
        write_private(&oversized, &"A".repeat(2048));
        let external = root.path().join("outside-secret");
        write_private(&external, "symlink.mrw.test ssh-ed25519 AAAA\n");
        let link_path = port22.join("symlink.mrw.test");
        symlink(&external, &link_path).unwrap();

        let snapshot = read_trust_store_bounded(&store, 100).unwrap();
        assert_eq!(snapshot.rows.len(), 2);
        assert_eq!(snapshot.rows[0].host, "api-01.prod.mrw.test");
        assert_eq!(
            snapshot.rows[0].key_preview,
            "SHA256:cJ6AyISHokEeHuTfufIqhhSS0gxHZRUMDHlKvXD4FHw"
        );
        assert_eq!(snapshot.rows[1].host, "[db-01.prod.mrw.test]:2222");
        assert_eq!(snapshot.issues.len(), 3);
        assert!(
            snapshot
                .issues
                .iter()
                .any(|i| i.relative_path == "22/broken.mrw.test")
        );
        assert!(
            snapshot
                .issues
                .iter()
                .any(|i| i.relative_path == "22/huge.mrw.test")
        );
        assert!(
            snapshot
                .issues
                .iter()
                .any(|i| i.relative_path == "22/symlink.mrw.test")
        );

        // File count limit truncates cleanly instead of scanning unbounded files.
        let bounded = read_trust_store_bounded(&store, 1).unwrap();
        assert!(bounded.truncated);

        // Revoking host_a deletes ONLY 22/api-01.prod.mrw.test and keeps host_b untouched.
        let reviewed = snapshot
            .rows
            .iter()
            .find(|row| row.address == "api-01.prod.mrw.test")
            .unwrap();
        let mut old = reviewed.clone();
        old.key_preview = "stale-fingerprint".into();
        assert!(remove_trusted_host_from_dir(&store, &old).is_err());
        assert!(host_a.exists());
        write_private(&host_a, "api-01.prod.mrw.test ssh-ed25519 AAAB\n");
        assert!(remove_trusted_host_from_dir(&store, reviewed).is_err());
        assert!(host_a.exists());
        write_private(&host_a, "api-01.prod.mrw.test ssh-ed25519 AAAA\n");
        let after_revoke = remove_trusted_host_from_dir(&store, reviewed).unwrap();
        assert!(!host_a.exists());
        assert!(host_b.exists());
        assert_eq!(after_revoke.rows.len(), 1);
        assert_eq!(after_revoke.rows[0].host, "[db-01.prod.mrw.test]:2222");

        // Refuses to follow or delete a symlinked trust file.
        let mut symlink = reviewed.clone();
        symlink.address = "symlink.mrw.test".into();
        assert!(remove_trusted_host_from_dir(&store, &symlink).is_err());
        assert!(external.exists());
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
        screen.activate("platform");
        assert_eq!(screen.section.title(), "Platform");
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
