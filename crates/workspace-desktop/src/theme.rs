use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// Workbench tokens follow the restrained dark chrome used by modern native
// editors. Surfaces are flat and separated by a single-pixel hairline so the
// terminal and file content remain the visual focus.
pub(super) const BG: u32 = 0x10151D;
pub(super) const SURFACE: u32 = 0x15181D;
pub(super) const BORDER: u32 = 0x2A2F38;
pub(super) const TEXT: u32 = 0xE7EBF3;
pub(super) const MUTED: u32 = 0xB4BFCC;
pub(super) const ACCENT: u32 = 0x74B7FF;

// Light mode surface tokens (all >= 4.5:1 contrast with LIGHT_TEXT and LIGHT_MUTED).
pub(super) const LIGHT_BG: u32 = 0xF7F9FC;
pub(super) const BLUE: u32 = 0x246BCE;
pub(super) const LIGHT_SURFACE: u32 = 0xFFFFFF;
pub(super) const LIGHT_SURFACE_ELEVATED: u32 = 0xEEF2F7;
pub(super) const LIGHT_BORDER: u32 = 0xCBD5E1;
pub(super) const LIGHT_TEXT: u32 = 0x0F172A;
pub(super) const LIGHT_MUTED: u32 = 0x475569;
pub(super) const LIGHT_SELECTED: u32 = 0xF0F6FF;
pub(super) const LIGHT_TAB_SURFACE: u32 = 0xE2E8F0;
pub(super) const LIGHT_MUTED_PILL_BG: u32 = 0xE2E8F0;
pub(super) const LIGHT_PROD_ROW_BG: u32 = 0xFFFBEB;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

impl ThemeMode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }

    pub(super) fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

static DARK_MODE: AtomicBool = AtomicBool::new(true);
static ACTIVE_ACCENT: AtomicU32 = AtomicU32::new(ACCENT);
static VIETNAMESE: AtomicBool = AtomicBool::new(false);
static FOCUS_RING_ENABLED: AtomicBool = AtomicBool::new(true);

pub(super) fn set_runtime_theme(dark: bool, accent: u32) {
    DARK_MODE.store(dark, Ordering::Relaxed);
    ACTIVE_ACCENT.store(accent, Ordering::Relaxed);
}

pub(super) fn set_runtime_locale(vietnamese: bool) {
    VIETNAMESE.store(vietnamese, Ordering::Relaxed);
}

pub(super) fn is_vi() -> bool {
    VIETNAMESE.load(Ordering::Relaxed)
}

pub(super) fn t(english: &'static str, vietnamese: &'static str) -> &'static str {
    if is_vi() { vietnamese } else { english }
}

pub(super) fn set_runtime_focus_ring(enabled: bool) {
    FOCUS_RING_ENABLED.store(enabled, Ordering::Relaxed);
}

pub(super) fn focus_ring_enabled() -> bool {
    FOCUS_RING_ENABLED.load(Ordering::Relaxed)
}

pub(super) fn is_dark() -> bool {
    DARK_MODE.load(Ordering::Relaxed)
}

pub(super) fn bg() -> u32 {
    if is_dark() { BG } else { LIGHT_BG }
}

pub(super) fn surface() -> u32 {
    if is_dark() { SURFACE } else { LIGHT_SURFACE }
}

pub(super) fn surface_elevated() -> u32 {
    if is_dark() {
        SURFACE_ELEVATED
    } else {
        LIGHT_SURFACE_ELEVATED
    }
}

pub(super) fn border() -> u32 {
    if is_dark() { BORDER } else { LIGHT_BORDER }
}

pub(super) fn border_subtle() -> u32 {
    if is_dark() { 0x222731 } else { 0xE2E8F0 }
}

pub(super) fn text() -> u32 {
    if is_dark() { TEXT } else { LIGHT_TEXT }
}

pub(super) fn muted() -> u32 {
    if is_dark() { MUTED } else { LIGHT_MUTED }
}

pub(super) fn accent() -> u32 {
    accent_states(is_dark(), ACTIVE_ACCENT.load(Ordering::Relaxed)).0
}

pub(super) fn shell_accent() -> u32 {
    accent()
}

pub(super) fn selected() -> u32 {
    if is_dark() { SELECTED } else { LIGHT_SELECTED }
}

pub(super) fn tab_surface() -> u32 {
    if is_dark() {
        TAB_SURFACE
    } else {
        LIGHT_TAB_SURFACE
    }
}

pub(super) fn muted_pill_bg() -> u32 {
    StatusTone::Neutral.colors(is_dark()).1
}

pub(super) fn button_selected_fg() -> u32 {
    if is_dark() { BG } else { 0xFFFFFF }
}

// Personalization applies to controls, never to trust or lifecycle meaning.
fn accent_states(dark: bool, swatch: u32) -> (u32, u32, u32) {
    match (dark, swatch) {
        (true, CYAN_ACCENT) => (CYAN_ACCENT, 0x85D7FF, 0x6BD0FF),
        (true, 0x9B8AFB) => (0x9B8AFB, 0xB2A5FF, 0xA698FC),
        (true, 0x7F8FA6) => (0x7F8FA6, 0x9AA8BC, 0x8D9BB1),
        (true, 0x2DD4BF) => (0x2DD4BF, 0x55E2D0, 0x42DAC7),
        (true, _) => (ACCENT, 0x93C9FF, 0x83C0FF),
        (false, CYAN_ACCENT) => (0x0369A1, 0x075985, 0x0C4A6E),
        (false, 0x9B8AFB) => (0x6D28D9, 0x5B21B6, 0x4C1D95),
        (false, 0x7F8FA6) => (0x334155, 0x1E293B, 0x0F172A),
        (false, 0x2DD4BF) => (0x0F766E, 0x115E59, 0x134E4A),
        (false, _) => (BLUE, 0x205FBA, 0x1E40AF),
    }
}

pub(super) fn primary_button_fills() -> (u32, u32, u32) {
    accent_states(is_dark(), ACTIVE_ACCENT.load(Ordering::Relaxed))
}

#[derive(Clone, Copy)]
pub(super) enum StatusTone {
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

impl StatusTone {
    /// Ink and tinted surface are a pair. No user-selected accent is involved.
    pub(super) fn colors(self, dark: bool) -> (u32, u32) {
        match (self, dark) {
            (Self::Neutral, true) => (MUTED, MUTED_PILL_BG),
            (Self::Neutral, false) => (LIGHT_MUTED, LIGHT_MUTED_PILL_BG),
            (Self::Info, true) => (CYAN_ACCENT, INFO_BG),
            (Self::Info, false) => (0x0369A1, 0xE0F2FE),
            (Self::Success, true) => (STATUS_SUCCESS, SUCCESS_BG),
            (Self::Success, false) => (0x166534, 0xDCFCE7),
            (Self::Warning, true) => (PROD, WARNING_BG),
            (Self::Warning, false) => (0xB54708, 0xFEF3C7),
            (Self::Danger, true) => (STATUS_DANGER, DANGER_BG),
            (Self::Danger, false) => (0x991B1B, 0xFEE2E2),
        }
    }
}

pub(super) fn prod() -> u32 {
    StatusTone::Warning.colors(is_dark()).0
}

pub(super) fn status_success() -> u32 {
    StatusTone::Success.colors(is_dark()).0
}

pub(super) fn cyan_accent() -> u32 {
    StatusTone::Info.colors(is_dark()).0
}

pub(super) fn status_danger() -> u32 {
    StatusTone::Danger.colors(is_dark()).0
}

pub(super) fn success_bg() -> u32 {
    StatusTone::Success.colors(is_dark()).1
}

pub(super) fn warning_bg() -> u32 {
    StatusTone::Warning.colors(is_dark()).1
}

pub(super) fn danger_bg() -> u32 {
    StatusTone::Danger.colors(is_dark()).1
}

pub(super) fn info_bg() -> u32 {
    StatusTone::Info.colors(is_dark()).1
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn local_pane_header_bg() -> u32 {
    if is_dark() {
        LOCAL_PANE_HEADER_BG
    } else {
        0xDBEAFE
    }
}

pub(super) fn selection_bg() -> u32 {
    if is_dark() { 0x345077 } else { 0xBFDBFE }
}

pub(super) fn prod_row_bg() -> u32 {
    if is_dark() {
        PROD_ROW_BG
    } else {
        LIGHT_PROD_ROW_BG
    }
}

// Semantic status colors keep state legible with an icon or label as well as color.
// PROD is retained as the existing public-in-module name for production warnings.
pub(super) const STATUS_SUCCESS: u32 = 0x47C58A;
pub(super) const STATUS_WARNING: u32 = 0xF3B25B;
pub(super) const STATUS_DANGER: u32 = 0xFF8A80;
pub(super) const PROD: u32 = STATUS_WARNING;
pub(super) const CYAN_ACCENT: u32 = 0x5CC8FF;

// Semantic pill and callout surface tokens.
pub(super) const SURFACE_ELEVATED: u32 = 0x1A1F27;
pub(super) const SUCCESS_BG: u32 = 0x152B22;
pub(super) const WARNING_BG: u32 = 0x2E2215;
pub(super) const DANGER_BG: u32 = 0x2E1A1F;
pub(super) const INFO_BG: u32 = 0x152638;
#[cfg(any(test, target_os = "macos", target_os = "linux"))]
pub(super) const LOCAL_PANE_HEADER_BG: u32 = 0x172A45;
pub(super) const MUTED_PILL_BG: u32 = 0x222731;
pub(super) const PROD_ROW_BG: u32 = 0x1D1914;

// The shell accent is for fills and outlines. Text on selected rows needs the lighter ACCENT.
#[allow(dead_code)]
pub(super) const SHELL_ACCENT: u32 = 0x5EA7FF;
pub(super) const SELECTED: u32 = 0x24364B;
pub(super) const TAB_SURFACE: u32 = 0x1A2028;

pub(super) const RADIUS_SM: f32 = 4.;
pub(super) const RADIUS_MD: f32 = 6.;
#[allow(dead_code)]
pub(super) const RADIUS_LG: f32 = 8.;
pub(super) const SPACE_UNIT: f32 = 4.;
pub(super) const TYPE_CONTROL: f32 = 13.;
pub(super) const TYPE_CAPTION: f32 = 12.;
pub(super) const ICON_BADGE: f32 = 13.;

pub(super) const SIDEBAR_WIDTH: f32 = 224.;
pub(super) const SIDEBAR_COLLAPSED_WIDTH: f32 = 56.;
pub(super) const COLLAPSE_WIDTH: f32 = 960.;
pub(super) const ROW_HEIGHT: f32 = 36.;
#[allow(dead_code)]
pub(super) const TAB_HEIGHT: f32 = 38.;

#[cfg(test)]
mod tests {
    use super::{
        ACCENT, BG, CYAN_ACCENT, DANGER_BG, INFO_BG, LIGHT_PROD_ROW_BG, LOCAL_PANE_HEADER_BG,
        MUTED, MUTED_PILL_BG, PROD, PROD_ROW_BG, SELECTED, STATUS_DANGER, STATUS_SUCCESS,
        SUCCESS_BG, SURFACE, SURFACE_ELEVATED, TAB_SURFACE, TEXT, WARNING_BG, set_runtime_locale,
        t,
    };

    fn relative_luminance(color: u32) -> f64 {
        let linear_channel = |shift: u32| {
            let channel = f64::from((color >> shift) & 0xFF) / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear_channel(16) + 0.7152 * linear_channel(8) + 0.0722 * linear_channel(0)
    }

    #[test]
    fn text_colors_meet_minimum_contrast_on_dark_surfaces() {
        for background in [
            BG,
            SURFACE,
            SURFACE_ELEVATED,
            SELECTED,
            TAB_SURFACE,
            LOCAL_PANE_HEADER_BG,
            MUTED_PILL_BG,
            PROD_ROW_BG,
        ] {
            for foreground in [
                TEXT,
                MUTED,
                ACCENT,
                CYAN_ACCENT,
                PROD,
                STATUS_SUCCESS,
                STATUS_DANGER,
            ] {
                let foreground_luminance = relative_luminance(foreground);
                let background_luminance = relative_luminance(background);
                let contrast = (foreground_luminance.max(background_luminance) + 0.05)
                    / (foreground_luminance.min(background_luminance) + 0.05);
                assert!(
                    contrast >= 4.5,
                    "#{foreground:06X} on #{background:06X} has contrast {contrast:.2}:1"
                );
            }
        }
        for (foreground, background) in [
            (STATUS_SUCCESS, SUCCESS_BG),
            (PROD, WARNING_BG),
            (STATUS_DANGER, DANGER_BG),
            (CYAN_ACCENT, INFO_BG),
            (TEXT, SUCCESS_BG),
            (TEXT, WARNING_BG),
            (TEXT, DANGER_BG),
            (TEXT, INFO_BG),
        ] {
            let foreground_luminance = relative_luminance(foreground);
            let background_luminance = relative_luminance(background);
            let contrast = (foreground_luminance.max(background_luminance) + 0.05)
                / (foreground_luminance.min(background_luminance) + 0.05);
            assert!(
                contrast >= 4.5,
                "#{foreground:06X} on #{background:06X} has contrast {contrast:.2}:1"
            );
        }
    }

    #[test]
    fn light_text_colors_meet_minimum_contrast_on_light_surfaces() {
        use super::{
            LIGHT_BG, LIGHT_BORDER, LIGHT_MUTED, LIGHT_MUTED_PILL_BG, LIGHT_SELECTED,
            LIGHT_SURFACE, LIGHT_SURFACE_ELEVATED, LIGHT_TAB_SURFACE, LIGHT_TEXT,
        };
        let light_accents = [super::BLUE, 0x0369A1, 0x6D28D9, 0x334155, 0x0F766E];
        for background in [
            LIGHT_BG,
            LIGHT_SURFACE,
            LIGHT_SURFACE_ELEVATED,
            LIGHT_SELECTED,
            LIGHT_TAB_SURFACE,
            LIGHT_MUTED_PILL_BG,
            LIGHT_BORDER,
            LIGHT_PROD_ROW_BG,
        ] {
            for foreground in [LIGHT_TEXT, LIGHT_MUTED, 0x92400E, 0x166534, 0x991B1B] {
                let foreground_luminance = relative_luminance(foreground);
                let background_luminance = relative_luminance(background);
                let contrast = (foreground_luminance.max(background_luminance) + 0.05)
                    / (foreground_luminance.min(background_luminance) + 0.05);
                assert!(
                    contrast >= 4.5,
                    "#{foreground:06X} on #{background:06X} has contrast {contrast:.2}:1"
                );
            }
        }
        for accent in light_accents {
            for background in [LIGHT_BG, LIGHT_SURFACE, LIGHT_SURFACE_ELEVATED] {
                let foreground_luminance = relative_luminance(accent);
                let background_luminance = relative_luminance(background);
                let contrast = (foreground_luminance.max(background_luminance) + 0.05)
                    / (foreground_luminance.min(background_luminance) + 0.05);
                assert!(
                    contrast >= 4.5,
                    "#{accent:06X} on #{background:06X} has contrast {contrast:.2}:1"
                );
            }
            let white_lum = relative_luminance(0xFFFFFF);
            let accent_lum = relative_luminance(accent);
            let contrast = (white_lum + 0.05) / (accent_lum + 0.05);
            assert!(
                contrast >= 4.5,
                "#FFFFFF on #{accent:06X} has contrast {contrast:.2}:1"
            );
        }
        for (foreground, background) in [
            (0x166534, 0xDCFCE7),
            (0xB54708, 0xFEF3C7),
            (0x991B1B, 0xFEE2E2),
            (0x0369A1, 0xE0F2FE),
            (super::BLUE, LIGHT_SELECTED),
            (LIGHT_TEXT, 0xDCFCE7),
            (LIGHT_TEXT, 0xFEF3C7),
            (LIGHT_TEXT, 0xFEE2E2),
            (LIGHT_TEXT, 0xE0F2FE),
            (LIGHT_TEXT, LIGHT_PROD_ROW_BG),
            (0xB54708, LIGHT_PROD_ROW_BG),
        ] {
            let fg_lum = relative_luminance(foreground);
            let bg_lum = relative_luminance(background);
            let contrast = (fg_lum.max(bg_lum) + 0.05) / (fg_lum.min(bg_lum) + 0.05);
            assert!(
                contrast >= 4.5,
                "#{foreground:06X} on #{background:06X} has contrast {contrast:.2}:1"
            );
        }
    }

    #[test]
    fn dark_accent_swatches_meet_contrast_with_selected_button_foreground() {
        for accent in [ACCENT, CYAN_ACCENT, 0x9B8AFB, 0x7F8FA6, 0x2DD4BF] {
            let fg_lum = relative_luminance(BG);
            let bg_lum = relative_luminance(accent);
            let contrast = (fg_lum.max(bg_lum) + 0.05) / (fg_lum.min(bg_lum) + 0.05);
            assert!(
                contrast >= 4.5,
                "#{BG:06X} on #{accent:06X} has contrast {contrast:.2}:1"
            );
        }
    }

    #[test]
    fn actual_control_and_status_states_are_readable_in_both_modes() {
        use super::{StatusTone::*, accent_states};
        let check = |fg, bg| {
            let (a, b) = (relative_luminance(fg), relative_luminance(bg));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 4.5, "#{fg:06x} on #{bg:06x} = {ratio:.2}:1");
        };
        for dark in [false, true] {
            for swatch in [ACCENT, CYAN_ACCENT, 0x9B8AFB, 0x7F8FA6, 0x2DD4BF] {
                let (rest, hover, press) = accent_states(dark, swatch);
                assert!(rest != hover && hover != press && rest != press);
                for fill in [rest, hover, press] {
                    check(if dark { BG } else { 0xffffff }, fill);
                }
            }
            for tone in [Neutral, Info, Success, Warning, Danger] {
                let (ink, fill) = tone.colors(dark);
                check(ink, fill);
            }
        }
    }

    #[test]
    fn runtime_locale_switches_between_english_and_vietnamese() {
        set_runtime_locale(false);
        assert_eq!(t("Settings", "Cài đặt"), "Settings");
        set_runtime_locale(true);
        assert_eq!(t("Settings", "Cài đặt"), "Cài đặt");
        set_runtime_locale(false);
    }
}
