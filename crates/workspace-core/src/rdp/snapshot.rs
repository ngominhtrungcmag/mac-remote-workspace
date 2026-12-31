//! Bounded, private read-only copy. The network helper never receives the source path.
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_DROP_FILES: usize = 16;

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

/// Pin the selected files while the approval sheet is open. Never enumerate a parent
/// directory or resolve the source paths again after the user approves.
pub struct Selection(Vec<(String, File, fs::Metadata)>);

fn unchanged(before: &fs::Metadata, after: &fs::Metadata) -> bool {
    after.is_file()
        && after.nlink() == 1
        && before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.len() == after.len()
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
        && before.modified().ok() == after.modified().ok()
}

impl Selection {
    pub fn inspect(paths: &[PathBuf]) -> io::Result<Self> {
        if !(1..=MAX_DROP_FILES).contains(&paths.len()) {
            return Err(denied());
        }
        let mut files = Vec::new();
        let mut names = std::collections::HashSet::new();
        let mut remaining = MAX_BYTES;
        for path in paths {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(denied)?;
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
                || name.starts_with('.')
                || name.ends_with([' ', '.'])
                || name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                || name.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
                || !names.insert(name.to_lowercase())
            {
                return Err(denied());
            }
            let meta = path.symlink_metadata()?;
            if !meta.is_file() || meta.nlink() != 1 {
                return Err(denied());
            }
            remaining = remaining.checked_sub(meta.len()).ok_or_else(denied)?;
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
                .open(path)?;
            if !unchanged(&meta, &file.metadata()?) {
                return Err(denied());
            }
            files.push((name.to_owned(), file, meta));
        }
        Ok(Self(files))
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(name, _, _)| name.as_str())
    }

    /// Call only after explicit approval, in an empty private helper home.
    pub fn prepare(self, private: &Path) -> io::Result<Snapshot> {
        let root = private.join("Share");
        fs::create_dir(&root)?;
        let snapshot = Snapshot(vec![root.clone()]);
        for (name, mut file, meta) in self.0 {
            if !unchanged(&meta, &file.metadata()?) {
                return Err(denied());
            }
            let mut out = File::options()
                .create_new(true)
                .write(true)
                .mode(0o400)
                .open(root.join(name))?;
            if io::copy(&mut (&mut file).take(meta.len()), &mut out)? != meta.len()
                || !unchanged(&meta, &file.metadata()?)
            {
                return Err(denied());
            }
        }
        fs::set_permissions(root, Permissions::from_mode(0o500))?;
        Ok(snapshot)
    }
}

#[derive(Default)]
pub struct Snapshot(Vec<PathBuf>);

impl Drop for Snapshot {
    fn drop(&mut self) {
        // Restore parent write access so the private TempDir can remove its contents.
        for dir in &self.0 {
            let _ = fs::set_permissions(dir, Permissions::from_mode(0o700));
        }
    }
}

pub fn prepare(source: &Path, private: &Path) -> io::Result<Snapshot> {
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    if !source.is_absolute() || source.parent().is_none() || !source.symlink_metadata()?.is_dir() {
        return Err(denied());
    }
    let source = source.canonicalize()?;
    if private.canonicalize()?.starts_with(&source)
        || std::env::var_os("HOME").is_some_and(|home| Path::new(&home).starts_with(&source))
    {
        return Err(denied());
    }
    let volume = source.metadata()?.dev();
    let mut snapshot = Snapshot::default();
    let mut pending = vec![(source, private.join("Share"), 0)];
    let mut remaining = MAX_BYTES;
    let mut count = 0;
    while let Some((src, dest, depth)) = pending.pop() {
        if depth > 12 {
            return Err(denied());
        }
        fs::create_dir(&dest)?;
        snapshot.0.push(dest.clone());
        for entry in fs::read_dir(&src)? {
            let entry = entry?;
            count += 1;
            if count > 1024 {
                return Err(denied());
            }
            let name = entry.file_name();
            let label = name.to_str().ok_or_else(denied)?;
            if label.starts_with('.') {
                continue;
            }
            if label.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                || label.chars().any(char::is_control)
            {
                return Err(denied());
            }
            let meta = entry.path().symlink_metadata()?;
            if meta.dev() != volume {
                return Err(denied());
            }
            let target = dest.join(name);
            if meta.is_dir() {
                pending.push((entry.path(), target, depth + 1));
                continue;
            }
            if !meta.is_file() || meta.nlink() != 1 || meta.len() > remaining {
                return Err(denied());
            }
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
                .open(entry.path())?;
            let actual = file.metadata()?;
            if !actual.is_file()
                || actual.ino() != meta.ino()
                || actual.dev() != volume
                || actual.nlink() != 1
            {
                return Err(denied());
            }
            let mut out = File::options()
                .create_new(true)
                .write(true)
                .mode(0o400)
                .open(target)?;
            let copied = io::copy(&mut file.take(remaining + 1), &mut out)?;
            remaining = remaining.checked_sub(copied).ok_or_else(denied)?;
        }
    }
    for dir in snapshot.0.iter().rev() {
        fs::set_permissions(dir, Permissions::from_mode(0o500))?;
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drop_copies_only_selected_files_without_overwrites() {
        let src = tempfile::tempdir().unwrap();
        let dir = src.path().canonicalize().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let files = [dir.join("one"), dir.join("two")];
        fs::write(&files[0], "first").unwrap();
        fs::write(&files[1], "second").unwrap();
        fs::write(dir.join("private"), "sibling").unwrap();
        let selection = Selection::inspect(&files).unwrap();
        assert_eq!(selection.names().collect::<Vec<_>>(), ["one", "two"]);
        let _guard = selection.prepare(dst.path()).unwrap();
        let root = dst.path().join("Share");
        fs::write(&files[0], "changed").unwrap();
        assert!(
            Selection::inspect(&files)
                .unwrap()
                .prepare(dst.path())
                .is_err()
        );
        assert_eq!(fs::read_to_string(root.join("one")).unwrap(), "first");
        assert_eq!(fs::read_to_string(root.join("two")).unwrap(), "second");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        assert!(root.metadata().unwrap().permissions().readonly());
        assert!(
            root.join("one")
                .metadata()
                .unwrap()
                .permissions()
                .readonly()
        );
    }

    #[test]
    fn drop_rejects_changed_files_links_and_directories() {
        let src = tempfile::tempdir().unwrap();
        let dir = src.path().canonicalize().unwrap();
        let file = dir.join("file");
        fs::write(&file, "a").unwrap();
        let selection = Selection::inspect(std::slice::from_ref(&file)).unwrap();
        fs::write(&file, "modified").unwrap();
        assert!(
            selection
                .prepare(tempfile::tempdir().unwrap().path())
                .is_err()
        );
        std::os::unix::fs::symlink(&file, dir.join("link")).unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("alias")).unwrap();
        for path in [dir.clone(), dir.join("link"), dir.join("alias/file")] {
            assert!(Selection::inspect(&[path]).is_err());
        }
        fs::hard_link(&file, dir.join("hard")).unwrap();
        assert!(Selection::inspect(&[file]).is_err());
    }

    #[test]
    fn drop_enforces_aggregate_limits_and_unique_safe_names() {
        let src = tempfile::tempdir().unwrap();
        let dir = src.path().canonicalize().unwrap();
        assert!(Selection::inspect(&[]).is_err());
        let paths: Vec<_> = (0..=MAX_DROP_FILES)
            .map(|i| dir.join(i.to_string()))
            .collect();
        for path in &paths {
            fs::write(path, "x").unwrap();
        }
        assert!(Selection::inspect(&paths).is_err());
        assert!(Selection::inspect(&paths[..MAX_DROP_FILES]).is_ok());
        assert!(Selection::inspect(&[paths[0].clone(), paths[0].clone()]).is_err());
        for name in [
            ".secret",
            "data:stream",
            "bad\nname",
            "a\\b",
            "foo.",
            "a\u{202e}txt",
        ] {
            let file = dir.join(name);
            fs::write(&file, "x").unwrap();
            assert!(Selection::inspect(&[file]).is_err());
        }
        File::create(&paths[0]).unwrap().set_len(MAX_BYTES).unwrap();
        assert!(Selection::inspect(&paths[..1]).is_ok());
        assert!(Selection::inspect(&paths[..2]).is_err());
    }

    #[test]
    fn snapshot_excludes_hidden_files_and_rejects_links() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        fs::write(src.path().join(".hidden"), "private").unwrap();
        fs::create_dir(src.path().join("dir")).unwrap();
        fs::write(src.path().join("dir/test"), "ok").unwrap();
        let guard = prepare(src.path(), dst.path()).unwrap();
        assert!(!dst.path().join("Share/.hidden").exists());
        assert!(
            dst.path()
                .join("Share/dir/test")
                .metadata()
                .unwrap()
                .permissions()
                .readonly()
        );
        drop(guard);
        dst.close().unwrap();
        std::os::unix::fs::symlink("dir/test", src.path().join("link")).unwrap();
        assert!(prepare(src.path(), tempfile::tempdir().unwrap().path()).is_err());
    }
}
