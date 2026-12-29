use std::{
    fs,
    path::{Component, PathBuf},
    time::SystemTime,
};

const MAX_ENTRIES: usize = 512;

#[derive(Clone)]
pub(super) enum Request {
    Choose(PathBuf),
    Browse { root: PathBuf, path: PathBuf },
}

pub(super) struct Entry {
    pub name: String,
    pub directory: Option<PathBuf>,
    pub size: String,
    pub modified: String,
}

pub(super) struct Listing {
    pub root: PathBuf,
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

impl Listing {
    pub fn breadcrumb(&self) -> String {
        let root = self.root.file_name().unwrap_or(self.root.as_os_str());
        let relative = self
            .path
            .strip_prefix(&self.root)
            .expect("listing is in scope");
        let mut label = PathBuf::from(root);
        if !relative.as_os_str().is_empty() {
            label.push(relative);
        }
        display(&label.to_string_lossy())
    }

    pub fn request(&self, path: PathBuf) -> Request {
        Request::Browse {
            root: self.root.clone(),
            path,
        }
    }

    pub fn parent(&self) -> Option<Request> {
        self.path
            .parent()
            .filter(|parent| parent.starts_with(&self.root))
            .map(|parent| self.request(parent.to_owned()))
    }
}

impl Request {
    pub fn load(&self) -> Result<Listing, &'static str> {
        let unavailable =
            "Couldn’t read this folder. Check that it still exists and is accessible.";
        let outside = "This folder has moved or points outside the selected folder.";
        let (root, path) = match self {
            Self::Choose(path) => {
                if !path.is_absolute() {
                    return Err(unavailable);
                }
                let root = path.canonicalize().map_err(|_| unavailable)?;
                (root.clone(), root)
            }
            Self::Browse { root, path } => {
                let relative = path.strip_prefix(root).map_err(|_| outside)?;
                if !relative
                    .components()
                    .all(|component| matches!(component, Component::Normal(_)))
                    || root.canonicalize().map_err(|_| unavailable)? != *root
                    || path.canonicalize().map_err(|_| unavailable)? != *path
                {
                    return Err(outside);
                }
                (root.clone(), path.clone())
            }
        };

        // shortcut: paths can change between validation and enumeration, pin directory handles before adding file reads or writes.
        let mut entries = Vec::new();
        let mut rows = fs::read_dir(&path).map_err(|_| unavailable)?;
        let now = SystemTime::now();
        for item in rows.by_ref().take(MAX_ENTRIES) {
            let item = item.map_err(|_| unavailable)?;
            let metadata = item.metadata().map_err(|_| unavailable)?;
            let kind = metadata.file_type();
            let mut name = display(&item.file_name().to_string_lossy());
            let directory = kind.is_dir().then(|| item.path());
            if kind.is_dir() {
                name.push('/');
            } else if kind.is_symlink() {
                name.push_str(" (link)");
            }
            let size = if kind.is_file() {
                super::format_size(metadata.len())
            } else {
                "—".into()
            };
            let modified = metadata.modified().ok().map_or_else(
                || "—".into(),
                |time| modified(now, time, crate::theme::is_vi()),
            );
            entries.push(Entry {
                name,
                directory,
                size,
                modified,
            });
        }
        let truncated = rows.next().transpose().map_err(|_| unavailable)?.is_some();
        entries.sort_by(|a, b| {
            b.directory
                .is_some()
                .cmp(&a.directory.is_some())
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(Listing {
            root,
            path,
            entries,
            truncated,
        })
    }
}

pub(super) fn display(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            escaped.extend(ch.escape_default());
        } else {
            escaped.push(ch);
        }
    }
    escaped
}

fn modified(now: SystemTime, time: SystemTime, vi: bool) -> String {
    let Ok(elapsed) = now.duration_since(time) else {
        return if vi { "Tương lai" } else { "Future" }.into();
    };
    let minutes = elapsed.as_secs() / 60;
    match minutes {
        0 => if vi { "Vừa xong" } else { "Just now" }.into(),
        1..=59 if vi => format!("{minutes} phút trước"),
        1..=59 => format!("{minutes}m ago"),
        60..=1439 if vi => format!("{} giờ trước", minutes / 60),
        60..=1439 => format!("{}h ago", minutes / 60),
        _ if vi => format!("{} ngày trước", minutes / 1440),
        _ => format!("{}d ago", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_user_selected_folder_and_keeps_navigation_in_scope() {
        let listing = Request::Choose(PathBuf::from(env!("CARGO_MANIFEST_DIR")))
            .load()
            .unwrap();
        assert!(listing.parent().is_none());
        let src = listing
            .entries
            .iter()
            .find(|entry| entry.name == "src/")
            .and_then(|entry| entry.directory.clone())
            .unwrap();
        let child = listing.request(src).load().unwrap();
        assert!(
            child
                .breadcrumb()
                .ends_with(&format!("{}src", std::path::MAIN_SEPARATOR))
        );
        assert_eq!(child.parent().unwrap().load().unwrap().path, listing.root);
        assert!(listing.request(listing.root.join("..")).load().is_err());
        assert!(listing.request(listing.root.join("absent")).load().is_err());
    }

    #[test]
    fn modified_is_the_real_age_in_both_languages() {
        let now = SystemTime::now();
        let old = now - std::time::Duration::from_secs(3 * 86_400);
        assert_eq!(modified(now, old, false), "3d ago");
        assert_eq!(modified(now, old, true), "3 ngày trước");
        assert_eq!(modified(now, now, true), "Vừa xong");
    }

    #[test]
    fn escapes_control_characters_without_losing_unicode() {
        assert_eq!(display("Việt\n\u{202e}"), "Việt\\n\\u{202e}");
    }

    #[test]
    fn distinguishes_empty_and_truncated_listings() {
        let temp = std::env::temp_dir().join(format!("mrw-files-limit-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let request = Request::Choose(temp.clone());
        let empty = request.load().unwrap();
        for index in 0..=MAX_ENTRIES {
            fs::File::create(temp.join(index.to_string())).unwrap();
        }
        let full = request.load().unwrap();
        fs::remove_dir_all(&temp).unwrap();
        assert!(empty.entries.is_empty());
        assert!(!empty.truncated);
        assert!(full.truncated);
        assert_eq!(full.entries.len(), MAX_ENTRIES);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_folder_replaced_with_a_symlink() {
        let temp = std::env::temp_dir().join(format!("mrw-files-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let link = temp.join("child");
        let result = {
            fs::create_dir(&link).unwrap();
            let listing = Request::Choose(temp.clone()).load().unwrap();
            let path = listing.entries[0].directory.clone().unwrap();
            fs::remove_dir(&link).unwrap();
            std::os::unix::fs::symlink(listing.root.parent().unwrap(), &link).unwrap();
            listing.request(path).load()
        };
        fs::remove_dir_all(&temp).unwrap();
        assert!(result.is_err());
    }
}
