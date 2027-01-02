//! The SFTP review card and the confirmed action use the same immutable target.
//! This presentation-state contract is intentionally independent of GPUI and transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ItemKind {
    File,
    Directory,
    Symlink,
    Other,
}

impl ItemKind {
    pub(super) fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::File, false) => "File",
            (Self::File, true) => "Tệp",
            (Self::Directory, false) => "Folder",
            (Self::Directory, true) => "Thư mục",
            (Self::Symlink, false) => "Symbolic link",
            (Self::Symlink, true) => "Liên kết tượng trưng",
            (Self::Other, false) => "Other item",
            (Self::Other, true) => "Mục khác",
        }
    }

    pub(super) fn delete_title(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::File, false) => "Delete remote file?",
            (Self::File, true) => "Xóa tệp từ xa?",
            (Self::Directory, false) => "Delete empty remote folder?",
            (Self::Directory, true) => "Xóa thư mục rỗng từ xa?",
            (Self::Symlink, false) => "Delete remote symbolic link?",
            (Self::Symlink, true) => "Xóa liên kết tượng trưng từ xa?",
            (Self::Other, false) => "Delete remote item?",
            (Self::Other, true) => "Xóa mục từ xa?",
        }
    }

    pub(super) fn delete_effect(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Directory, false) => {
                "Only an empty folder can be deleted. Remote Workspace does not recursively delete its contents or provide Undo."
            }
            (Self::Directory, true) => {
                "Chỉ xóa được thư mục rỗng. Remote Workspace không xóa đệ quy nội dung và không có chức năng Hoàn tác."
            }
            (Self::Symlink, false) => {
                "The selected link itself will be removed, not the item it points to. Remote Workspace does not provide Undo."
            }
            (Self::Symlink, true) => {
                "Chỉ xóa chính liên kết đã chọn, không xóa mục mà nó trỏ tới. Remote Workspace không có chức năng Hoàn tác."
            }
            (_, false) => {
                "The selected item is removed from the remote host, not moved to the local Trash. Remote Workspace does not provide Undo."
            }
            (_, true) => {
                "Mục đã chọn sẽ bị xóa trên máy chủ, không được chuyển vào Thùng rác cục bộ. Remote Workspace không có chức năng Hoàn tác."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Environment {
    Development,
    Staging,
    Production,
    Unclassified,
}

impl Environment {
    pub(super) fn label(self, vi: bool) -> &'static str {
        match self {
            Self::Development => "Development",
            Self::Staging => "Staging",
            Self::Production => "Production",
            Self::Unclassified if vi => "Chưa phân loại",
            Self::Unclassified => "Unclassified",
        }
    }

    pub(super) fn is_production(self) -> bool {
        self == Self::Production
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub generation: u64,
    /// Saved host identity, when there is one. Two profiles may share an endpoint.
    pub host_id: Option<String>,
    pub host_label: String,
    pub endpoint: String,
    pub username: String,
    pub environment: Environment,
    pub directory: String,
    pub name: String,
    pub path: String,
    pub kind: ItemKind,
    pub size: u64,
}

impl Target {
    /// Never review the root, a parent entry, or a row from an earlier directory.
    pub(super) fn is_direct_child(&self) -> bool {
        if self.directory.is_empty()
            || self
                .directory
                .split('/')
                .any(|part| matches!(part, "." | ".."))
            || self.name.is_empty()
            || matches!(self.name.as_str(), "." | "..")
            || self.name.contains('/')
        {
            return false;
        }
        let expected = if self.directory == "/" {
            format!("/{}", self.name)
        } else {
            format!("{}/{}", self.directory, self.name)
        };
        self.path == expected
    }

    /// The non-replacing transport can safely rename regular files only.
    pub(super) fn rename_available(&self) -> bool {
        self.kind == ItemKind::File
    }

    /// Build the name under the reviewed parent without silently trimming it.
    /// The caller also validates the assembled path with the SFTP core.
    pub(super) fn rename_destination(&self, name: &str) -> Option<String> {
        if !self.rename_available()
            || name.trim().is_empty()
            || matches!(name, "." | "..")
            || name.contains(['/', '*', '?', '[', ']', '\\'])
            || name.chars().any(char::is_control)
        {
            return None;
        }
        Some(if self.directory == "/" {
            format!("/{name}")
        } else {
            format!("{}/{name}", self.directory)
        })
    }

    /// Confirmation can proceed only when the live selection still describes
    /// exactly the target that was reviewed.
    pub(super) fn matches(&self, current: Option<&Self>) -> bool {
        self.is_direct_child() && current == Some(self)
    }
}

/// Each opened confirmation is a new review revision, even for the same row.
/// A delayed activation from a cancelled/reopened modal must not be accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Confirmation {
    pub revision: u64,
    pub target: Target,
}

impl Confirmation {
    pub(super) fn permits(&self, pending: Option<&Self>, current: Option<&Target>) -> bool {
        pending == Some(self) && self.target.matches(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            generation: 4,
            host_id: Some("fixture-prod".into()),
            host_label: "Fixture (fixture.test:22)".into(),
            endpoint: "fixture.test:22".into(),
            username: "operator".into(),
            environment: Environment::Production,
            directory: "/srv/fixtures".into(),
            name: "readme.txt".into(),
            path: "/srv/fixtures/readme.txt".into(),
            kind: ItemKind::File,
            size: 128,
        }
    }

    #[test]
    fn exact_context_is_required_and_absent_context_is_not_reusable() {
        let reviewed = target();
        assert!(reviewed.matches(Some(&reviewed)));
        assert!(!reviewed.matches(None));
        let mut changed = reviewed.clone();
        changed.generation += 1;
        assert!(!reviewed.matches(Some(&changed)));
        changed = reviewed.clone();
        changed.host_id = Some("other-profile-same-endpoint".into());
        assert!(!reviewed.matches(Some(&changed)));
        changed = reviewed.clone();
        changed.endpoint = "other.test:22".into();
        assert!(!reviewed.matches(Some(&changed)));
        changed = reviewed.clone();
        changed.username = "other-user".into();
        assert!(!reviewed.matches(Some(&changed)));
        changed = reviewed.clone();
        changed.environment = Environment::Development;
        assert!(!reviewed.matches(Some(&changed)));
        changed = reviewed.clone();
        changed.directory = "/srv/other".into();
        assert!(!reviewed.matches(Some(&changed)));
        changed = reviewed.clone();
        changed.name = "another.txt".into();
        changed.path = "/srv/fixtures/another.txt".into();
        assert!(!reviewed.matches(Some(&changed)));
        changed = reviewed.clone();
        changed.kind = ItemKind::Symlink;
        assert!(!reviewed.matches(Some(&changed)));
        changed = reviewed.clone();
        changed.size += 1;
        assert!(!reviewed.matches(Some(&changed)));
    }

    #[test]
    fn cancelled_or_reopened_confirmation_rejects_stale_activation() {
        let first = Confirmation {
            revision: 1,
            target: target(),
        };
        let reopened = Confirmation {
            revision: 2,
            target: first.target.clone(),
        };
        assert!(first.permits(Some(&first), Some(&first.target)));
        assert!(!first.permits(None, Some(&first.target)));
        assert!(!first.permits(Some(&reopened), Some(&first.target)));
        assert!(!first.permits(Some(&first), None));
        assert!(reopened.permits(Some(&reopened), Some(&reopened.target)));
    }

    #[test]
    fn only_direct_children_of_the_reviewed_directory_can_be_selected() {
        let mut item = target();
        assert!(item.is_direct_child());
        item.directory = "/".into();
        item.path = "/readme.txt".into();
        assert!(item.is_direct_child());
        for unsafe_path in ["/", "/other/readme.txt", "../readme.txt", "/readme.txt/"] {
            item.path = unsafe_path.into();
            assert!(!item.is_direct_child(), "{unsafe_path}");
        }
        item.path = "/..".into();
        item.name = "..".into();
        assert!(!item.is_direct_child());
        item.directory = "relative".into();
        item.name = "readme.txt".into();
        item.path = "relative/readme.txt".into();
        assert!(item.is_direct_child());
        item.directory = "../escape".into();
        item.path = "../escape/readme.txt".into();
        assert!(!item.is_direct_child());
    }

    #[test]
    fn rename_input_is_literal_and_invalid_names_do_not_produce_a_destination() {
        let mut item = target();
        for name in [
            "",
            "  ",
            ".",
            "..",
            "nested/file",
            "file*",
            "a[b]",
            "a\\b",
            "line\nbreak",
        ] {
            assert_eq!(item.rename_destination(name), None, "{name:?}");
        }
        assert_eq!(
            item.rename_destination("new file ").as_deref(),
            Some("/srv/fixtures/new file ")
        );
        item.directory = "/".into();
        assert_eq!(
            item.rename_destination("new.txt").as_deref(),
            Some("/new.txt")
        );
        item.directory = "relative".into();
        assert_eq!(
            item.rename_destination("new.txt").as_deref(),
            Some("relative/new.txt")
        );
        item.kind = ItemKind::Directory;
        assert!(item.rename_destination("new.txt").is_none());
    }

    #[test]
    fn kind_specific_destructive_copy_preserves_semantics_in_both_languages() {
        assert!(
            ItemKind::File
                .delete_effect(false)
                .contains("not moved to the local Trash")
        );
        assert!(
            ItemKind::File
                .delete_effect(true)
                .contains("Thùng rác cục bộ")
        );
        assert!(ItemKind::Directory.delete_title(false).contains("empty"));
        assert!(
            ItemKind::Directory
                .delete_effect(false)
                .contains("does not recursively")
        );
        assert!(
            ItemKind::Directory
                .delete_effect(true)
                .contains("không xóa đệ quy")
        );
        assert!(
            ItemKind::Symlink
                .delete_effect(false)
                .contains("not the item it points to")
        );
        assert!(
            ItemKind::Symlink
                .delete_effect(true)
                .contains("không xóa mục")
        );
        assert_eq!(ItemKind::Other.label(false), "Other item");
        let mut item = target();
        assert!(item.rename_available());
        item.kind = ItemKind::Directory;
        assert!(!item.rename_available());
        item.kind = ItemKind::Symlink;
        assert!(!item.rename_available());
        assert!(Environment::Production.is_production());
        assert!(!Environment::Staging.is_production());
        assert!(!Environment::Unclassified.is_production());
        assert_eq!(Environment::Unclassified.label(true), "Chưa phân loại");
    }
}
