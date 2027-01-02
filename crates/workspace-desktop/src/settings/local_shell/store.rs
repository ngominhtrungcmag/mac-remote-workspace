//! Private per-device local-shell metadata. Saving never launches a process.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use workspace_core::terminal::{LocalShell, LocalShellOptions};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 8192;
const INVALID: &str =
    "The saved local shell preferences are invalid. Choose and save supported settings.";
const STORAGE: &str = "Could not access local shell preferences.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema_version: u32,
    shell: String,
    directory: Option<PathBuf>,
}

fn path() -> Result<PathBuf, &'static str> {
    dirs::config_dir()
        .map(|dir| {
            dir.join("Remote Workspace Rust")
                .join("local-shell")
                .join("preferences.json")
        })
        .ok_or(STORAGE)
}

pub(super) fn load() -> Result<LocalShellOptions, &'static str> {
    load_from(&path()?)
}

pub(super) fn save(options: &LocalShellOptions) -> Result<LocalShellOptions, &'static str> {
    save_to(&path()?, options)
}

fn decode(bytes: &[u8]) -> Result<LocalShellOptions, &'static str> {
    let shape: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if !shape.is_object() {
        return Err(INVALID);
    }
    let document: Document = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if document.schema_version != VERSION {
        return Err(INVALID);
    }
    let shell = LocalShell::parse(&document.shell)
        .ok_or("The saved local shell is unsupported. Choose another shell in Settings.")?;
    LocalShellOptions::new(shell, document.directory)
}

fn load_from(path: &Path) -> Result<LocalShellOptions, &'static str> {
    let info = match fs::symlink_metadata(path) {
        Ok(info) if info.is_file() && info.len() <= MAX_BYTES => info,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LocalShellOptions::default());
        }
        _ => return Err(INVALID),
    };
    if !private_file(&info)
        || !path.parent().is_some_and(|parent| {
            fs::symlink_metadata(parent).is_ok_and(|info| info.is_dir() && private_directory(&info))
        })
    {
        return Err(STORAGE);
    }
    let file = fs::File::open(path).map_err(|_| STORAGE)?;
    if !file
        .metadata()
        .is_ok_and(|info| info.is_file() && private_file(&info))
    {
        return Err(STORAGE);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| STORAGE)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(INVALID);
    }
    // Keep a syntactically valid preference even if its disk folder/shell
    // subsequently disappeared. Explicit start revalidates and fails closed.
    decode(&bytes)
}

fn save_to(path: &Path, options: &LocalShellOptions) -> Result<LocalShellOptions, &'static str> {
    let options = options.validated()?;
    let data = serde_json::to_vec(&Document {
        schema_version: VERSION,
        shell: options.shell().id().into(),
        directory: options.directory().map(Path::to_path_buf),
    })
    .map_err(|_| INVALID)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(INVALID);
    }
    let parent = path.parent().ok_or(STORAGE)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(parent).map_err(|_| STORAGE)?;
    if !fs::symlink_metadata(parent).is_ok_and(|info| info.is_dir() && private_directory(&info)) {
        return Err(STORAGE);
    }
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_file() && private_file(&info) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(STORAGE),
    }
    // A user explicitly pressing Save can repair invalid preferences.
    // Atomic replacement cannot overwrite a symlink's target.
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| STORAGE)?;
    file.write_all(&data).map_err(|_| STORAGE)?;
    file.as_file().sync_all().map_err(|_| STORAGE)?;
    file.persist(path).map_err(|_| STORAGE)?;
    #[cfg(unix)]
    fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| STORAGE)?;
    Ok(options)
}

#[cfg(unix)]
fn private_directory(info: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    info.mode() & 0o077 == 0
}
#[cfg(unix)]
fn private_file(info: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    private_directory(info) && info.nlink() == 1
}
#[cfg(not(unix))]
fn private_directory(_: &fs::Metadata) -> bool {
    true
}
#[cfg(not(unix))]
fn private_file(_: &fs::Metadata) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_preferences_keep_the_old_default_and_save_round_trips_metadata_only() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("private/preferences.json");
        let work = temp.path().join("work folder");
        fs::create_dir(&work).unwrap();
        assert_eq!(load_from(&file).unwrap(), LocalShellOptions::default());
        assert!(!file.exists());
        let options = LocalShellOptions::new(LocalShell::System, Some(work)).unwrap();
        let saved = save_to(&file, &options).unwrap();
        assert_eq!(load_from(&file).unwrap(), saved);
        let document: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(document.as_object().unwrap().len(), 3);
        assert_eq!(document["shell"], "system");
        assert_eq!(
            save_to(&file, &LocalShellOptions::default()).unwrap(),
            LocalShellOptions::default()
        );
        assert_eq!(load_from(&file).unwrap(), LocalShellOptions::default());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn unknown_shell_path_schema_or_live_fields_are_rejected() {
        for json in [
            r#"{"schema_version":1,"shell":"arbitrary executable","directory":null}"#,
            r#"{"schema_version":1,"shell":"system","directory":"relative"}"#,
            r#"{"schema_version":2,"shell":"system","directory":null}"#,
            r#"{"schema_version":1,"shell":"system","directory":null,"command":"canary"}"#,
            r#"{"schema_version":1,"shell":"system","directory":null,"password":"canary"}"#,
            r#"[1,"system",null]"#,
        ] {
            assert!(decode(json.as_bytes()).is_err());
        }
    }

    #[test]
    fn failed_validation_preserves_settings_and_deleted_folder_never_falls_back() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("private/preferences.json");
        let work = temp.path().join("work");
        fs::create_dir(&work).unwrap();
        let saved = save_to(
            &file,
            &LocalShellOptions::new(LocalShell::System, Some(work.clone())).unwrap(),
        )
        .unwrap();
        fs::remove_dir(work).unwrap();
        // Selecting a missing folder cannot alter the saved document.
        assert!(save_to(&file, &saved).is_err());
        assert_eq!(load_from(&file).unwrap(), saved);
        assert!(saved.validated().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_preference_is_not_read_or_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("private/preferences.json");
        let target = temp.path().join("target.json");
        save_to(&file, &LocalShellOptions::default()).unwrap();
        fs::rename(&file, &target).unwrap();
        std::os::unix::fs::symlink(&target, &file).unwrap();
        let bytes = fs::read(&target).unwrap();
        assert!(load_from(&file).is_err());
        assert!(save_to(&file, &LocalShellOptions::default()).is_err());
        assert_eq!(fs::read(&target).unwrap(), bytes);
    }
}
