// Workbench tokens follow the restrained dark chrome used by modern native
// editors. Surfaces are flat and separated by a single-pixel hairline so the
// terminal and file content remain the visual focus.
pub(super) const BG: u32 = 0x0F1115;
pub(super) const SURFACE: u32 = 0x15181D;
pub(super) const BORDER: u32 = 0x2A2F38;
pub(super) const TEXT: u32 = 0xE7EBF3;
pub(super) const MUTED: u32 = 0xB4BFCC;
pub(super) const ACCENT: u32 = 0x74B7FF;
pub(super) const PROD: u32 = 0xF2B66D;

// The shell accent is for fills and outlines. Text on selected rows needs the lighter ACCENT.
pub(super) const SHELL_ACCENT: u32 = 0x5EA7FF;
pub(super) const TAB_BOTTOM: u32 = 0x1E242C;
pub(super) const SELECTED: u32 = 0x24364B;
pub(super) const TAB_SURFACE: u32 = 0x1A2028;

pub(super) const SIDEBAR_WIDTH: f32 = 248.;
pub(super) const COLLAPSE_WIDTH: f32 = 960.;
pub(super) const ROW_HEIGHT: f32 = 36.;
pub(super) const TAB_HEIGHT: f32 = 38.;

#[cfg(test)]
mod tests {
    use super::{ACCENT, BG, MUTED, PROD, SELECTED, SURFACE, TAB_BOTTOM, TAB_SURFACE, TEXT};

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
        for background in [BG, SURFACE, SELECTED, TAB_SURFACE, TAB_BOTTOM] {
            for foreground in [TEXT, MUTED, ACCENT, PROD] {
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
    }
}
