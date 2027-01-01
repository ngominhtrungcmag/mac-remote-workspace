//! Explicit local defaults for a canonical RDP target. Nothing from the session
//! credential or redirection state is passed to this store.
mod panel;
mod settings;
use crate::home::Input;
use gpui::{App, Entity, FocusHandle};
pub(crate) use settings::open_settings;

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use gpui::{Context, Div, Stateful, Window, div, prelude::*, px, rgb};
use serde::{Deserialize, Serialize};
use workspace_core::rdp::CertificateFingerprint;

use super::{
    Desktop, Stage,
    gateway::parse_route,
    options::{AUDIO, H264},
};
use crate::{
    components::{button, heading},
    rdp_launch,
    rdp_session::ADAPTIVE_QUALITY,
    theme::{self, t},
};

const VERSION: u8 = 1;
const MAX_BYTES: u64 = 512;
const SAVED_CHANNELS: u8 = AUDIO | H264 | ADAPTIVE_QUALITY;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DisplayMode {
    #[default]
    LastUsed,
    Fit,
    Retina,
    Fixed(u16, u16),
}

impl DisplayMode {
    fn last_used(&self) -> bool {
        *self == Self::LastUsed
    }

    fn validate(self) -> io::Result<Self> {
        if let Self::Fixed(w, h) = self
            && !super::RESOLUTIONS.iter().any(|(_, size)| *size == (w, h))
        {
            return Err(invalid());
        }
        Ok(self)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Preferences {
    display: DisplayMode,
    gateway: Option<(String, u16)>,
    audio: bool,
    h264: bool,
    adaptive: bool,
}

impl Preferences {
    fn apply_channels(&self, flags: u8) -> u8 {
        (flags & !SAVED_CHANNELS)
            | (u8::from(self.audio) * AUDIO)
            | (u8::from(self.h264) * H264)
            | (u8::from(self.adaptive) * ADAPTIVE_QUALITY)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    #[serde(default, skip_serializing_if = "DisplayMode::last_used")]
    display: DisplayMode,
    // Required even for direct connections: a missing gateway is a damaged record.
    gateway: String,
    audio: bool,
    h264: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    adaptive: bool,
}

struct Store {
    app_dir: PathBuf,
    key: String,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

impl Store {
    // Both the session and the offline editor can save. Serialize the comparison
    // and replacement on the blocking executor, never on the GPUI thread.
    fn commit(
        &self,
        change: &Change,
        expected: &Option<Preferences>,
        blocked: bool,
    ) -> io::Result<()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().map_err(|_| invalid())?;
        match self.load() {
            Ok(current) if !blocked && &current == expected => (),
            Err(_) if blocked && matches!(change, Change::Reset) => (),
            Err(error) => return Err(error),
            _ => return Err(io::ErrorKind::AlreadyExists.into()),
        }
        match change {
            Change::Save(prefs) => self.save(prefs),
            Change::Reset => self.reset(),
        }
    }

    fn new(app_dir: PathBuf, host: &str, port: u16) -> io::Result<Self> {
        let endpoint = rdp_launch::endpoint(host, port).map_err(|_| invalid())?;
        Ok(Self {
            app_dir,
            key: CertificateFingerprint::sha256(endpoint.as_bytes()).hex(),
        })
    }

    fn for_pc(host: &str, port: u16) -> io::Result<Self> {
        let dir = dirs::data_local_dir().ok_or_else(invalid)?;
        Self::new(dir.join("Mac Remote Workspace Rust"), host, port)
    }

    fn directory(&self, create: bool) -> io::Result<Option<PathBuf>> {
        if create {
            fs::create_dir_all(self.app_dir.parent().ok_or_else(invalid)?)?;
        }
        let directory = self.app_dir.join("rdp-preferences");
        let mut owner = None;
        for (path, forbidden_mode) in [(&self.app_dir, 0o022), (&directory, 0o077)] {
            if create {
                match fs::DirBuilder::new().mode(0o700).create(path) {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(e) => return Err(e),
                }
            }
            let metadata = match path.symlink_metadata() {
                Ok(metadata) => metadata,
                Err(e) if e.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
                Err(e) => return Err(e),
            };
            if !metadata.is_dir()
                || metadata.mode() & forbidden_mode != 0
                || owner.is_some_and(|uid| uid != metadata.uid())
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            owner = Some(metadata.uid());
        }
        Ok(Some(directory))
    }

    fn path(&self, directory: &Path) -> PathBuf {
        directory.join(&self.key).with_extension("json")
    }

    fn record_metadata(path: &Path, dir: &Path) -> io::Result<Option<fs::Metadata>> {
        let metadata = match path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if !metadata.is_file()
            || metadata.mode() & 0o077 != 0
            || metadata.nlink() != 1
            || metadata.uid() != dir.symlink_metadata()?.uid()
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Some(metadata))
    }

    fn load(&self) -> io::Result<Option<Preferences>> {
        let Some(directory) = self.directory(false)? else {
            return Ok(None);
        };
        let path = self.path(&directory);
        let Some(metadata) = Self::record_metadata(&path, &directory)? else {
            return Ok(None);
        };
        if metadata.len() > MAX_BYTES {
            return Err(invalid());
        }
        let file = File::open(path)?;
        let opened = file.metadata()?;
        if opened.dev() != metadata.dev() || opened.ino() != metadata.ino() {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid());
        }
        let record: Record = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if record.version != VERSION {
            return Err(invalid());
        }
        let gateway = parse_route(&record.gateway).map_err(|_| invalid())?;
        // A blank draft is a valid user choice, but disk must contain its exact
        // canonical representation (the empty string) to allow a direct route.
        if gateway_label(&gateway)? != record.gateway {
            return Err(invalid());
        }
        Ok(Some(Preferences {
            display: record.display.validate()?,
            gateway,
            audio: record.audio,
            h264: record.h264,
            adaptive: record.adaptive,
        }))
    }

    fn save(&self, preferences: &Preferences) -> io::Result<()> {
        let record = Record {
            display: preferences.display.validate()?,
            version: VERSION,
            gateway: gateway_label(&preferences.gateway)?,
            audio: preferences.audio,
            h264: preferences.h264,
            adaptive: preferences.adaptive,
        };
        let directory = self.directory(true)?.ok_or_else(invalid)?;
        let path = self.path(&directory);
        Self::record_metadata(&path, &directory)?;
        let mut tmp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o600))
            .tempfile_in(directory)?;
        serde_json::to_writer(&mut tmp, &record).map_err(|_| invalid())?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|error| error.error)?;
        Ok(())
    }

    fn reset(&self) -> io::Result<()> {
        if let Some(directory) = self.directory(false)? {
            let path = self.path(&directory);
            if Self::record_metadata(&path, &directory)?.is_some() {
                match fs::remove_file(path) {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }
}

fn gateway_label(gateway: &Option<(String, u16)>) -> io::Result<String> {
    match gateway {
        Some((host, port)) => rdp_launch::endpoint(host, *port).map_err(|_| invalid()),
        None => Ok(String::new()),
    }
}

#[derive(Default)]
pub(super) struct Editor {
    apply_display: bool,
    baseline: Option<Preferences>,
    display: DisplayMode,
    loaded: bool,
    writing: bool,
    saved: bool,
    draft_channels: u8,
    notice: Option<(&'static str, bool)>,
}

impl Editor {
    pub(super) fn take_display_defaults(&mut self) -> bool {
        std::mem::take(&mut self.apply_display)
    }
    pub(super) fn initial_display(
        &self,
        last: Option<super::Resolution>,
        mode: (bool, bool),
    ) -> (Option<super::Resolution>, (bool, bool)) {
        match self.display {
            DisplayMode::LastUsed => (last, mode),
            DisplayMode::Fit => (last, (true, false)),
            DisplayMode::Retina => (last, (true, true)),
            DisplayMode::Fixed(w, h) => (Some((w, h)), (false, false)),
        }
    }

    pub(super) fn can_connect(&self) -> bool {
        self.loaded && !self.writing
    }

    pub(super) fn writing(&self) -> bool {
        self.writing
    }

    pub(super) fn begin_edit(&mut self, flags: u8) {
        self.draft_channels = flags & SAVED_CHANNELS;
        self.notice = None;
    }
}

enum Change {
    Save(Preferences),
    Reset,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    General,
    Display,
    Devices,
}

struct Settings {
    host: String,
    port: u16,
    endpoint: String,
    gateway: Entity<Input>,
    focus: FocusHandle,
    section: Section,
    draft: Preferences,
    baseline: Option<Preferences>,
    loaded: bool,
    saved: bool,
    saving: bool,
    error: Option<&'static str>,
}

impl Desktop {
    pub(super) fn load_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reconnect = self.ready_to_reconnect();
        self.stage = Stage::PreferencesLoading;
        self.preferences.loaded = false;
        self.preferences.notice = None;
        let host = self.host.clone();
        let port = self.port;
        cx.spawn_in(window, async move |view, cx| {
            let result = smol::unblock(move || Store::for_pc(&host, port)?.load()).await;
            let _ = view.update_in(cx, |this, window, cx| match result {
                Ok(preferences) => {
                    this.preferences.loaded = true;
                    this.preferences.saved = preferences.is_some();
                    // A tab-only gateway must not silently become a direct route on retry.
                    if !reconnect || this.preferences.baseline != preferences {
                        this.preferences.baseline = preferences.clone();
                        this.use_preferences(preferences.unwrap_or_default());
                    }
                    this.preferences.apply_display = true;
                    this.start(window, cx);
                }
                Err(_) => {
                    this.stage = Stage::PreferencesBlocked;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn apply_preferences(
        &mut self,
        route: Option<(String, u16)>,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let flags = self.preferences.draft_channels;
        let preferences = Preferences {
            display: self.preferences.display,
            gateway: route,
            audio: flags & AUDIO != 0,
            h264: flags & H264 != 0,
            adaptive: flags & ADAPTIVE_QUALITY != 0,
        };
        if save {
            self.write_preferences(Change::Save(preferences), window, cx);
        } else {
            self.use_preferences(preferences);
            self.start(window, cx);
        }
    }

    fn use_preferences(&mut self, preferences: Preferences) {
        self.preferences.apply_display = true;
        self.preferences.display = preferences.display;
        self.options.flags = preferences.apply_channels(self.options.flags);
        self.gateway.set_route(preferences.gateway);
    }

    fn write_preferences(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if self.preferences.writing
            || !matches!(self.stage, Stage::GatewaySetup | Stage::PreferencesBlocked)
        {
            return;
        }
        self.preferences.writing = true;
        let expected = self.preferences.baseline.clone();
        let blocked = self.stage == Stage::PreferencesBlocked;
        self.preferences.notice = None;
        self.focus_tab(window, cx);
        let host = self.host.clone();
        let port = self.port;
        cx.spawn_in(window, async move |view, cx| {
            let result = smol::unblock(move || {
                let store = Store::for_pc(&host, port)?;
                store.commit(&change, &expected, blocked)?;
                Ok::<_, io::Error>(change)
            })
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.preferences.writing = false;
                match result {
                    Ok(Change::Save(preferences)) => {
                        this.preferences.baseline = Some(preferences.clone());
                        this.preferences.saved = true;
                        this.use_preferences(preferences);
                        this.start(window, cx);
                    }
                    Ok(Change::Reset) => {
                        this.preferences.baseline = None;
                        this.preferences.loaded = true;
                        this.preferences.saved = false;
                        this.use_preferences(Preferences::default());
                        this.gateway.clear_draft(cx);
                        this.preferences.begin_edit(this.options.flags);
                        this.preferences.notice = Some((t(
                            "Saved settings cleared. The default is a direct connection with audio and H.264 off. Choose a route before connecting.",
                            "Đã xóa cài đặt đã lưu. Mặc định là kết nối trực tiếp và tắt âm thanh, H.264. Chọn đường kết nối trước khi kết nối.",
                        ), false));
                        this.stage = Stage::GatewaySetup;
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        this.stage = Stage::PreferencesBlocked;
                        this.preferences.loaded = false;
                        this.preferences.notice = Some((t("Settings changed in another window. Reload before connecting.", "Cài đặt đã thay đổi ở cửa sổ khác. Hãy tải lại trước khi kết nối."), true));
                    }
                    Err(_) => this.preferences.notice = Some((t(
                        "Could not update saved PC settings. Try again.",
                        "Không thể cập nhật cài đặt đã lưu của PC. Hãy thử lại.",
                    ), true)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reset_preferences_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        button(
            "rdp-prefs-reset",
            t("Reset saved settings", "Đặt lại cài đặt đã lưu"),
            false,
        )
        .on_click(cx.listener(|this, _, window, cx| {
            this.write_preferences(Change::Reset, window, cx);
        }))
    }

    fn preference_notice(&self) -> Option<Div> {
        self.preferences.notice.map(|(text, error)| {
            div()
                .text_color(rgb(if error {
                    theme::status_danger()
                } else {
                    theme::muted()
                }))
                .child(text)
        })
    }

    pub(super) fn blocked_preferences_card(
        &self,
        card: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        card.child(heading(t(
            "Could not load PC settings",
            "Không thể tải cài đặt của PC",
        )))
        .child(t(
            "The saved route could not be verified. No connection was started.",
            "Không thể kiểm tra đường kết nối đã lưu. Chưa bắt đầu kết nối.",
        ))
        .when_some(self.preference_notice(), |card, notice| card.child(notice))
        .child(if self.preferences.writing {
            div().child(t("Resetting PC settings…", "Đang đặt lại cài đặt của PC…"))
        } else {
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    button(
                        "rdp-prefs-reload",
                        t("Try loading again", "Thử tải lại"),
                        true,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.stage == Stage::PreferencesBlocked && !this.preferences.writing {
                            this.load_preferences(window, cx);
                        }
                    })),
                )
                .child(self.reset_preferences_button(cx))
        })
    }

    pub(super) fn preference_controls(&self, cx: &mut Context<Self>) -> Div {
        if self.preferences.writing {
            return div().child(t("Updating PC settings…", "Đang cập nhật cài đặt của PC…"));
        }
        let mut channels = div().flex().flex_col().gap_2();
        for (bit, id, label, subtitle) in [
            (
                AUDIO,
                "rdp-prefs-audio",
                t("Play PC audio on Mac", "Phát âm thanh PC trên Mac"),
                t(
                    "Stream remote Windows audio to this Mac.",
                    "Phát âm thanh từ Windows từ xa trên máy Mac này.",
                ),
            ),
            (
                H264,
                "rdp-prefs-h264",
                t("Request H.264", "Yêu cầu H.264"),
                t(
                    "Use hardware-accelerated video encoding when supported.",
                    "Dùng mã hóa video tăng tốc phần cứng khi máy chủ hỗ trợ.",
                ),
            ),
            (
                ADAPTIVE_QUALITY,
                "rdp-prefs-adaptive",
                t("Adaptive quality", "Chất lượng tự động"),
                t(
                    "Let supported servers adjust quality using RDP network measurements.",
                    "Cho phép máy chủ hỗ trợ điều chỉnh chất lượng theo số đo mạng RDP.",
                ),
            ),
        ] {
            let active = self.preferences.draft_channels & bit != 0;
            channels = channels.child(
                div()
                    .id(id)
                    .tab_index(0)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_3()
                    .py_2p5()
                    .rounded_lg()
                    .bg(rgb(theme::bg()))
                    .border_1()
                    .border_color(rgb(if active {
                        theme::accent()
                    } else {
                        theme::border()
                    }))
                    .hover(|style| style.bg(rgb(theme::selected())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.stage == Stage::GatewaySetup && !this.preferences.writing {
                            this.preferences.draft_channels ^= bit;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(theme::muted()))
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        div()
                            .w(px(34.))
                            .h(px(20.))
                            .p_0p5()
                            .rounded_full()
                            .flex()
                            .items_center()
                            .when(active, |track| track.justify_end().bg(rgb(theme::accent())))
                            .when(!active, |track| {
                                track
                                    .justify_start()
                                    .bg(rgb(theme::surface()))
                                    .border_1()
                                    .border_color(rgb(theme::border()))
                            })
                            .child(div().size(px(14.)).rounded_full().bg(rgb(if active {
                                0xFFFFFF
                            } else {
                                theme::muted()
                            }))),
                    ),
            );
        }
        div().flex().flex_col().gap_3()
            .child(channels)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::muted()))
                    .child(if self.preferences.saved {
                        t(
                            "This PC has saved settings. Applying changes to this tab leaves them unchanged.",
                            "PC này có cài đặt đã lưu. Áp dụng thay đổi cho thẻ này sẽ giữ nguyên các cài đặt đó.",
                        )
                    } else {
                        t(
                            "Save the gateway, audio and display settings for this PC on this Mac.",
                            "Lưu cổng kết nối, âm thanh và cài đặt hiển thị của PC này trên máy Mac này.",
                        )
                    }),
            )
            .when_some(self.preference_notice(), |row, notice| row.child(notice))
            .child(
                div()
                    .pt_3()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(self.preferences.saved, |row| {
                                row.child(self.reset_preferences_button(cx))
                            })
                            .child(
                                button(
                                    "rdp-prefs-cancel",
                                    t("Keep current settings", "Giữ cài đặt hiện tại"),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.stage == Stage::GatewaySetup {
                                        this.start(window, cx);
                                    }
                                })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                button(
                                    "rdp-prefs-once",
                                    t("Use in this tab", "Dùng trong thẻ này"),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.apply_gateway(false, window, cx)
                                })),
                            )
                            .child(
                                button(
                                    "rdp-prefs-save",
                                    t("Save and reconnect", "Lưu và kết nối lại"),
                                    true,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.apply_gateway(true, window, cx)
                                })),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn fixture() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("App"), "PC.Example", 3389).unwrap();
        (dir, store)
    }

    #[test]
    fn save_and_reset_are_private_and_scoped_to_the_canonical_pc_and_port() {
        let (dir, store) = fixture();
        assert_eq!(store.load().unwrap(), None);
        store.reset().unwrap();
        assert!(!store.app_dir.exists());

        let settings = Preferences {
            display: DisplayMode::LastUsed,
            gateway: parse_route("[2001:0DB8::1]:443").unwrap(),
            audio: true,
            h264: false,
            adaptive: false,
        };
        store.save(&settings).unwrap();
        let same_pc = Store::new(dir.path().join("App"), "pc.example", 3389).unwrap();
        let other_port = Store::new(dir.path().join("App"), "pc.example", 3390).unwrap();
        assert_eq!(same_pc.load().unwrap(), Some(settings));
        assert_eq!(other_port.load().unwrap(), None);

        let folder = store.directory(false).unwrap().unwrap();
        let path = store.path(&folder);
        assert_ne!(path.file_stem().unwrap(), "pc.example");
        assert_eq!(folder.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        let record: serde_json::Value =
            serde_json::from_reader(File::open(&path).unwrap()).unwrap();
        assert_eq!(
            record,
            serde_json::json!({
                "version": 1, "gateway": "[2001:db8::1]:443", "audio": true, "h264": false
            })
        );

        let old_file = File::open(&path).unwrap();
        store.save(&Preferences::default()).unwrap();
        assert_ne!(
            old_file.metadata().unwrap().ino(),
            path.metadata().unwrap().ino()
        );
        assert_eq!(same_pc.load().unwrap(), Some(Preferences::default()));
        other_port.save(&Preferences::default()).unwrap();
        same_pc.reset().unwrap();
        assert_eq!(store.load().unwrap(), None);
        assert_eq!(other_port.load().unwrap(), Some(Preferences::default()));
    }

    #[test]
    fn adaptive_quality_round_trips_without_enabling_redirection() {
        let (_dir, store) = fixture();
        store
            .save(&Preferences {
                adaptive: true,
                ..Default::default()
            })
            .unwrap();
        let saved = store.load().unwrap().unwrap();
        assert_eq!(saved.apply_channels(0), ADAPTIVE_QUALITY);
        assert_eq!(saved.apply_channels(1), ADAPTIVE_QUALITY | 1);
    }

    #[test]
    fn display_defaults_round_trip_and_override_only_supported_sizes() {
        let (_dir, store) = fixture();
        let last = Some((1280, 800));
        for (display, expected) in [
            (DisplayMode::LastUsed, (last, (false, true))),
            (DisplayMode::Fit, (last, (true, false))),
            (DisplayMode::Retina, (last, (true, true))),
            (
                DisplayMode::Fixed(1920, 1080),
                (Some((1920, 1080)), (false, false)),
            ),
        ] {
            let settings = Preferences {
                display,
                ..Default::default()
            };
            store.save(&settings).unwrap();
            assert_eq!(store.load().unwrap(), Some(settings));
            let mut editor = Editor {
                display,
                apply_display: true,
                ..Default::default()
            };
            assert!(editor.take_display_defaults());
            assert!(!editor.take_display_defaults());
            assert_eq!(editor.initial_display(last, (false, true)), expected);
        }
        assert!(
            store
                .save(&Preferences {
                    display: DisplayMode::Fixed(1, 1),
                    ..Default::default()
                })
                .is_err()
        );
        assert_eq!(
            store.load().unwrap().unwrap().display,
            DisplayMode::Fixed(1920, 1080)
        );
    }

    #[test]
    fn stale_editors_cannot_overwrite_or_clear_a_changed_route() {
        let (_dir, store) = fixture();
        let routed = Preferences {
            gateway: parse_route("gateway.example:443").unwrap(),
            ..Default::default()
        };
        store
            .commit(&Change::Save(routed.clone()), &None, false)
            .unwrap();
        for change in [Change::Reset, Change::Save(Preferences::default())] {
            assert_eq!(
                store.commit(&change, &None, false).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
        }
        assert!(store.commit(&Change::Reset, &None, true).is_err());
        assert_eq!(store.load().unwrap(), Some(routed.clone()));
        store.commit(&Change::Reset, &Some(routed), false).unwrap();
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn corrupt_or_out_of_schema_metadata_is_an_error_not_a_direct_route() {
        let (_dir, store) = fixture();
        store.save(&Preferences::default()).unwrap();
        let path = store.path(&store.directory(false).unwrap().unwrap());
        for record in [
            r#"{"version":1,"audio":false,"h264":false}"#,
            r#"{"version":2,"gateway":"","audio":false,"h264":false}"#,
            r#"{"version":1,"gateway":null,"audio":false,"h264":false}"#,
            r#"{"version":1,"gateway":" ","audio":false,"h264":false}"#,
            r#"{"version":1,"gateway":"user:p@gw.example:443","audio":false,"h264":false}"#,
            r#"{"version":1,"gateway":"gw.example:0","audio":false,"h264":false}"#,
            r#"{"version":1,"gateway":"","audio":false,"h264":false,"mic":true}"#,
            r#"{"version":1,"gateway":"","audio":false,"h264":false,"display":{"fixed":[320,240]}}"#,
        ] {
            fs::write(&path, record).unwrap();
            assert!(store.load().is_err());
        }
        fs::write(&path, vec![b' '; (MAX_BYTES + 1) as usize]).unwrap();
        assert!(store.load().is_err());
        store.reset().unwrap();
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn rejects_open_permissions_and_links_without_touching_their_target() {
        let (dir, store) = fixture();
        store.save(&Preferences::default()).unwrap();
        let folder = store.directory(false).unwrap().unwrap();
        let path = store.path(&folder);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.load().is_err());
        fs::remove_file(&path).unwrap();

        let outside = dir.path().join("outside");
        fs::write(&outside, b"canary").unwrap();
        symlink(&outside, &path).unwrap();
        assert!(store.load().is_err());
        assert!(store.save(&Preferences::default()).is_err());
        assert!(store.reset().is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"canary");

        fs::remove_file(path).unwrap();
        fs::remove_dir(&folder).unwrap();
        symlink(dir.path(), &folder).unwrap();
        assert!(store.load().is_err());
    }

    #[test]
    fn only_loaded_preferences_can_start_a_connection_and_only_change_owned_channels() {
        let mut editor = Editor::default();
        assert!(!editor.can_connect());
        editor.loaded = true;
        assert!(editor.can_connect());
        editor.writing = true;
        assert!(!editor.can_connect());

        let one_time_flags = !SAVED_CHANNELS;
        let settings = Preferences {
            audio: true,
            ..Preferences::default()
        };
        assert_eq!(
            settings.apply_channels(one_time_flags | H264),
            one_time_flags | AUDIO
        );
    }
}
