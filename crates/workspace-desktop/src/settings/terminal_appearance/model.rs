//! Versioned, non-secret, local presentation settings. No session identity,
//! terminal content, host route, credentials, or process handles are stored.

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use workspace_core::terminal::ScrollbackLimit;

pub const FONT_SIZES: [u8; 5] = [12, 14, 16, 18, 20];
const MAX_BYTES: u64 = 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FontFamily {
    #[default]
    System,
    JetBrainsMono,
    DejaVuSansMono,
    CascadiaMono,
}

impl FontFamily {
    pub const ALL: [Self; 4] = [
        Self::System,
        Self::JetBrainsMono,
        Self::DejaVuSansMono,
        Self::CascadiaMono,
    ];

    pub const fn name(self, system: &'static str) -> &'static str {
        match self {
            Self::System => system,
            Self::JetBrainsMono => "JetBrains Mono",
            Self::DejaVuSansMono => "DejaVu Sans Mono",
            Self::CascadiaMono => "Cascadia Mono",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Palette {
    #[default]
    FollowApp,
    Dark,
    Light,
}

impl Palette {
    pub const ALL: [Self; 3] = [Self::FollowApp, Self::Dark, Self::Light];

    pub const fn dark(self, app_dark: bool) -> bool {
        match self {
            Self::FollowApp => app_dark,
            Self::Dark => true,
            Self::Light => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CursorStyle {
    #[default]
    Beam,
    Underline,
    Block,
}

impl CursorStyle {
    pub const ALL: [Self; 3] = [Self::Beam, Self::Underline, Self::Block];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    pub font_family: FontFamily,
    pub font_size: u8,
    pub palette: Palette,
    pub cursor: CursorStyle,
    pub scrollback: ScrollbackLimit,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            font_family: FontFamily::System,
            font_size: 14,
            palette: Palette::FollowApp,
            cursor: CursorStyle::Beam,
            scrollback: ScrollbackLimit::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Draft {
    pub applied: Profile,
    pub preview: Profile,
}

impl Draft {
    pub fn loaded(profile: Profile) -> Self {
        Self {
            applied: profile,
            preview: profile,
        }
    }

    pub fn changed(self) -> bool {
        self.applied != self.preview
    }

    pub fn discard(&mut self) {
        self.preview = self.applied;
    }

    pub fn defaults(&mut self) {
        self.preview = Profile::default();
    }

    /// Invoke only after a successful atomic write. A failed save leaves all
    /// live presentation and new-session allocation choices unchanged.
    pub fn saved(&mut self, profile: Profile) {
        self.applied = profile;
        self.preview = profile;
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileFile {
    version: u8,
    font_family: FontFamily,
    font_size: u8,
    palette: Palette,
    cursor: CursorStyle,
    scrollback_rows: usize,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid terminal appearance profile",
    )
}

fn existing_file(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_BYTES => Ok(true),
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    Ok(bytes)
}

pub fn paths() -> io::Result<(PathBuf, PathBuf)> {
    let directory = dirs::config_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Settings directory unavailable"))?
        .join("Remote Workspace Rust");
    Ok((
        directory.join("terminal-appearance.json"),
        directory.join("terminal-font-size"),
    ))
}

/// Missing profile: migrate the previously saved size in memory. Never
/// overwrite an old or invalid file during load. Apply writes the new profile.
pub fn load(path: &Path, legacy: &Path) -> io::Result<Profile> {
    if !existing_file(path)? {
        let mut profile = Profile::default();
        if existing_file(legacy)? {
            let bytes = read_bounded(legacy)?;
            let value = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
            let size = FONT_SIZES
                .into_iter()
                .find(|size| value == format!("{size}\n"))
                .ok_or_else(invalid)?;
            profile.font_size = size;
        }
        return Ok(profile);
    }
    let raw: ProfileFile = serde_json::from_slice(&read_bounded(path)?).map_err(|_| invalid())?;
    if raw.version != 1 || !FONT_SIZES.contains(&raw.font_size) {
        return Err(invalid());
    }
    Ok(Profile {
        font_family: raw.font_family,
        font_size: raw.font_size,
        palette: raw.palette,
        cursor: raw.cursor,
        scrollback: ScrollbackLimit::from_rows(raw.scrollback_rows).ok_or_else(invalid)?,
    })
}

pub fn save(path: &Path, profile: Profile) -> io::Result<()> {
    if !FONT_SIZES.contains(&profile.font_size) {
        return Err(invalid());
    }
    let directory = path.parent().ok_or_else(invalid)?;
    fs::create_dir_all(directory)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => return Err(invalid()),
        Err(error) => return Err(error),
    }
    let raw = ProfileFile {
        version: 1,
        font_family: profile.font_family,
        font_size: profile.font_size,
        palette: profile.palette,
        cursor: profile.cursor,
        scrollback_rows: profile.scrollback.rows(),
    };
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut file, &raw).map_err(io::Error::other)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_legacy_size_round_trip_without_mutating_old_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("appearance.json");
        let legacy = folder.path().join("terminal-font-size");
        assert_eq!(load(&path, &legacy).unwrap(), Profile::default());
        fs::write(&legacy, "18\n").unwrap();
        let migrated = load(&path, &legacy).unwrap();
        assert_eq!(migrated.font_size, 18);
        assert!(!path.exists());
        let custom = Profile {
            font_family: FontFamily::JetBrainsMono,
            font_size: 20,
            palette: Palette::Light,
            cursor: CursorStyle::Block,
            scrollback: ScrollbackLimit::Compact,
        };
        save(&path, custom).unwrap();
        assert_eq!(load(&path, &legacy).unwrap(), custom);
        assert_eq!(fs::read_to_string(legacy).unwrap(), "18\n");
    }

    #[test]
    fn rejects_invalid_unknown_and_oversized_profiles_without_overwrite() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("appearance.json");
        let legacy = folder.path().join("terminal-font-size");
        for raw in [
            r#"{"version":2,"font_family":"system","font_size":14,"palette":"dark","cursor":"beam","scrollback_rows":1000}"#,
            r#"{"version":1,"font_family":"system","font_size":99,"palette":"dark","cursor":"beam","scrollback_rows":1000}"#,
            r#"{"version":1,"font_family":"arbitrary","font_size":14,"palette":"dark","cursor":"beam","scrollback_rows":1000}"#,
            r#"{"version":1,"font_family":"system","font_size":14,"palette":"dark","cursor":"beam","scrollback_rows":999999}"#,
            r#"{"version":1,"font_family":"system","font_size":14,"palette":"dark","cursor":"beam","scrollback_rows":1000,"secrets":"no"}"#,
        ] {
            fs::write(&path, raw).unwrap();
            assert!(load(&path, &legacy).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        fs::write(&path, vec![b'x'; 1025]).unwrap();
        assert!(load(&path, &legacy).is_err());
        save(&path, Profile::default()).unwrap();
        assert_eq!(load(&path, &legacy).unwrap(), Profile::default());
    }

    #[test]
    fn invalid_legacy_and_invalid_save_preserve_existing_metadata() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("appearance.json");
        let legacy = folder.path().join("terminal-font-size");
        for invalid in ["15\n", "12\nextra", "18", ""] {
            fs::write(&legacy, invalid).unwrap();
            assert!(load(&path, &legacy).is_err());
            assert!(!path.exists());
        }
        let profile = Profile::default();
        save(&path, profile).unwrap();
        let invalid = Profile {
            font_size: 99,
            ..profile
        };
        assert!(save(&path, invalid).is_err());
        assert_eq!(load(&path, &legacy).unwrap(), profile);
    }

    #[test]
    fn preview_discard_reset_and_apply_are_independent() {
        let mut draft = Draft::default();
        draft.preview.font_size = 20;
        draft.preview.scrollback = ScrollbackLimit::Off;
        assert!(draft.changed());
        assert_eq!(draft.applied, Profile::default());
        draft.discard();
        assert!(!draft.changed());
        draft.preview.palette = Palette::Light;
        let applied = draft.preview;
        draft.saved(applied);
        assert!(!draft.changed());
        draft.defaults();
        assert_eq!(draft.applied.palette, Palette::Light);
        assert!(draft.changed());
        draft.saved(Profile::default());
        assert!(!draft.changed());
    }

    #[test]
    fn independent_palette_and_closed_bounds() {
        assert!(Palette::Dark.dark(false));
        assert!(!Palette::Light.dark(true));
        assert!(Palette::FollowApp.dark(true));
        assert!(!Palette::FollowApp.dark(false));
        for cap in ScrollbackLimit::ALL {
            assert_eq!(ScrollbackLimit::from_rows(cap.rows()), Some(cap));
        }
        assert!(ScrollbackLimit::from_rows(10_001).is_none());
        assert_eq!(Profile::default().scrollback.rows(), 10_000);
    }

    #[cfg(unix)]
    #[test]
    fn profile_never_reads_or_overwrites_symlinks() {
        let folder = tempfile::tempdir().unwrap();
        let original = folder.path().join("original");
        let path = folder.path().join("appearance.json");
        fs::write(&original, "untouched").unwrap();
        std::os::unix::fs::symlink(&original, &path).unwrap();
        assert!(load(&path, &folder.path().join("legacy")).is_err());
        assert!(save(&path, Profile::default()).is_err());
        assert_eq!(fs::read_to_string(original).unwrap(), "untouched");
    }
}
