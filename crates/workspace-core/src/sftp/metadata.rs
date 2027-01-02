//! Display-only metadata from the bounded system SFTP listing.
use super::{EntryKind, RemoteEntry};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListedEntry {
    pub entry: RemoteEntry,
    pub metadata: Metadata,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Metadata {
    /// Unix mode bits, including setuid/setgid/sticky if supplied accurately.
    /// Unknown modes are not guessed and do not imply effective permissions.
    pub mode: Option<u16>,
    pub mode_text: String,
    pub owner: String,
    pub group: String,
    /// A textual server listing timestamp; year/timezone/precision may be absent.
    pub modified: String,
}
impl Metadata {
    pub(super) fn from_columns(fields: [&str; 8]) -> Self {
        Self {
            mode: mode_bits(fields[0]),
            mode_text: display_text(fields[0]),
            owner: display_text(fields[2]),
            group: display_text(fields[3]),
            modified: display_text(&format!("{} {} {}", fields[5], fields[6], fields[7])),
        }
    }
}

pub fn display_text(value: &str) -> String {
    let mut display = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_control()
            || matches!(ch, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
        {
            display.extend(ch.escape_default());
        } else {
            display.push(ch);
        }
    }
    display
}

fn mode_bits(mode: &str) -> Option<u16> {
    let b = mode.as_bytes();
    if b.len() != 10 || !matches!(b[0], b'-' | b'd' | b'l' | b'b' | b'c' | b'p' | b's') {
        return None;
    }
    let mut bits = 0_u16;
    for (i, &ch) in b[1..].iter().enumerate() {
        let pos = 8 - i;
        let expected = b"rwx"[i % 3];
        match ch {
            b'-' => {}
            c if c == expected => bits |= 1 << pos,
            b's' | b'S' if i == 2 || i == 5 => {
                bits |= if i == 2 { 0o4000 } else { 0o2000 };
                if ch == b's' {
                    bits |= 1 << pos;
                }
            }
            b't' | b'T' if i == 8 => {
                bits |= 0o1000;
                if ch == b't' {
                    bits |= 1 << pos;
                }
            }
            _ => return None,
        }
    }
    Some(bits)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Sort {
    #[default]
    Name,
    Size,
    Type,
}

/// The UI uses this local projection and renders only visible row indices. No
/// filesystem handles, network, stat calls, metadata lookups or selection writes.
pub fn visible_indices(
    entries: &[RemoteEntry],
    query: &str,
    show_hidden: bool,
    sort: Sort,
) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut indices: Vec<_> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            (show_hidden || !entry.name.starts_with('.'))
                && (query.is_empty() || entry.name.to_lowercase().contains(&query))
        })
        .map(|(index, _)| index)
        .collect();
    let kind = |kind| match kind {
        EntryKind::Directory => 0,
        EntryKind::File => 1,
        EntryKind::Symlink => 2,
        EntryKind::Other => 3,
    };
    indices.sort_unstable_by(|&a, &b| {
        let x = &entries[a];
        let y = &entries[b];
        let folders = (y.kind == EntryKind::Directory).cmp(&(x.kind == EntryKind::Directory));
        folders
            .then_with(|| match sort {
                Sort::Name => std::cmp::Ordering::Equal,
                Sort::Size => x.size.cmp(&y.size),
                Sort::Type => kind(x.kind).cmp(&kind(y.kind)),
            })
            .then_with(|| x.name.cmp(&y.name))
            .then(a.cmp(&b))
    });
    indices
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sftp::{parse_detailed_listing, parse_listing};
    #[test]
    fn retains_exact_rows_and_reports_modes_without_guessing_acl() {
        let input = "drwxr-sr-t 2 1000 1001 4096 Jan 01 00:00 Dữ liệu\n-rwSr--r-- 1 owner group 7 Dec 31 2025 report final.txt\n-rw-r--r--+ 1 unknown group 1 Jan 02 08:00 ACL extension\nlrwxrwxrwx 1 0 0 4 Jan 02 08:00 alias\n";
        let rows = parse_detailed_listing(input, "/home").unwrap();
        assert_eq!(
            rows.iter().map(|r| r.entry.clone()).collect::<Vec<_>>(),
            parse_listing(input, "/home").unwrap()
        );
        assert_eq!(rows[0].entry.path, "/home/Dữ liệu");
        assert_eq!(rows[0].metadata.mode, Some(0o3755));
        assert_eq!(rows[0].metadata.owner, "1000");
        assert_eq!(rows[1].metadata.mode, Some(0o4644));
        assert_eq!(rows[1].metadata.modified, "Dec 31 2025");
        assert_eq!(rows[2].metadata.mode, None);
        assert_eq!(rows[3].entry.kind, EntryKind::Symlink);
        assert_eq!(display_text("Việt\u{202e}"), "Việt\\u{202e}");
    }
    #[test]
    fn suspicious_file_names_keep_existing_non_actionability() {
        let rows=parse_detailed_listing("-rw-r--r-- 1 u g 1 Jan 1 00:00 bad\\377\n-rw-r--r-- 1 u g 1 Jan 1 00:00 é\n-rw-r--r-- 1 u g 1 Jan 1 00:00 \\303\\251\n","/").unwrap();
        assert!(rows.iter().all(|row| row.entry.path.is_empty()));
    }
    #[test]
    fn ten_thousand_rows_projection_is_local_and_exact() {
        let rows: Vec<_> = (0..10_000)
            .rev()
            .map(|i| RemoteEntry {
                name: if i % 10 == 0 {
                    format!(".ẩn-{i:05}")
                } else {
                    format!("Dữ liệu {i:05}")
                },
                path: format!("/fixture/{i}"),
                kind: if i % 11 == 0 {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                },
                size: i,
            })
            .collect();
        let before = std::time::Instant::now();
        let all = visible_indices(&rows, "", true, Sort::Name);
        let hidden = visible_indices(&rows, "", false, Sort::Size);
        let query = visible_indices(&rows, "DỮ LIỆU 000", false, Sort::Type);
        eprintln!(
            "10k row projection: name + size + Unicode query: {:?}",
            before.elapsed()
        );
        assert_eq!(all.len(), 10_000);
        assert_eq!(hidden.len(), 9_000);
        assert_eq!(query.len(), 90);
        assert!(hidden.iter().all(|&idx| !rows[idx].name.starts_with('.')));
        assert!(
            hidden
                .windows(2)
                .all(|w| rows[w[0]].kind != rows[w[1]].kind || rows[w[0]].size <= rows[w[1]].size)
        );
    }
}

/// In-memory directory history/bookmarks scoped by an exact identity supplied
/// by the caller. A new scope replaces the old one, never merges its paths.
#[derive(Debug)]
pub struct Paths<S, P> {
    scope: Option<S>,
    bookmarks: Vec<P>,
    history: Vec<P>,
    cursor: usize,
}
impl<S, P> Default for Paths<S, P> {
    fn default() -> Self {
        Self {
            scope: None,
            bookmarks: Vec::new(),
            history: Vec::new(),
            cursor: 0,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Visit {
    New,
    Back,
    Forward,
}
impl<S: Eq, P: Eq + Clone> Paths<S, P> {
    pub fn reset(&mut self, scope: S, path: P) {
        *self = Self {
            scope: Some(scope),
            bookmarks: Vec::new(),
            history: vec![path],
            cursor: 0,
        };
    }
    pub fn matches(&self, scope: &S) -> bool {
        self.scope.as_ref() == Some(scope)
    }
    pub fn bookmarks(&self, scope: &S) -> &[P] {
        if self.matches(scope) {
            &self.bookmarks
        } else {
            &[]
        }
    }
    pub fn toggle(&mut self, scope: &S, path: P) -> bool {
        if !self.matches(scope) {
            return false;
        }
        if let Some(i) = self.bookmarks.iter().position(|p| p == &path) {
            self.bookmarks.remove(i);
            return true;
        }
        if self.bookmarks.len() >= 32 {
            return false;
        }
        self.bookmarks.push(path);
        true
    }
    pub fn destination(&self, scope: &S, direction: Visit) -> Option<&P> {
        if !self.matches(scope) {
            return None;
        }
        match direction {
            Visit::New => None,
            Visit::Back => self
                .cursor
                .checked_sub(1)
                .and_then(|index| self.history.get(index)),
            Visit::Forward => self.history.get(self.cursor + 1),
        }
    }
    /// Only call after the exact requested directory has loaded successfully.
    pub fn visit(&mut self, scope: &S, path: P, direction: Visit) {
        if !self.matches(scope) {
            return;
        }
        if direction != Visit::New {
            if self.destination(scope, direction) == Some(&path) {
                self.cursor = if direction == Visit::Back {
                    self.cursor - 1
                } else {
                    self.cursor + 1
                };
            }
            return;
        }
        if self.history.get(self.cursor) == Some(&path) {
            return;
        }
        self.history.truncate(self.cursor + 1);
        self.history.push(path);
        if self.history.len() > 64 {
            self.history.remove(0);
        }
        self.cursor = self.history.len() - 1;
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;
    #[derive(Clone, PartialEq, Eq)]
    struct Scope {
        generation: u64,
        host: &'static str,
        account: &'static str,
        route: &'static str,
        environment: &'static str,
    }
    #[test]
    fn history_is_committed_only_on_success_and_bookmarks_never_cross_scope() {
        let scope = Scope {
            generation: 1,
            host: "fixture",
            account: "a",
            route: "jump-a",
            environment: "DEV",
        };
        let mut paths = Paths::default();
        paths.reset(scope.clone(), "/home/dữ liệu");
        assert!(paths.toggle(&scope, "/home/dữ liệu"));
        paths.visit(&scope, "/dir", Visit::New);
        assert_eq!(
            paths.destination(&scope, Visit::Back),
            Some(&"/home/dữ liệu")
        );
        // A failed or mismatched load never advances the history.
        paths.visit(&scope, "/different", Visit::Back);
        assert_eq!(
            paths.destination(&scope, Visit::Back),
            Some(&"/home/dữ liệu")
        );
        paths.visit(&scope, "/home/dữ liệu", Visit::Back);
        assert_eq!(paths.destination(&scope, Visit::Forward), Some(&"/dir"));
        for new_scope in [
            Scope {
                generation: 2,
                ..scope.clone()
            },
            Scope {
                host: "other",
                ..scope.clone()
            },
            Scope {
                account: "b",
                ..scope.clone()
            },
            Scope {
                route: "jump-b",
                ..scope.clone()
            },
            Scope {
                environment: "PROD",
                ..scope.clone()
            },
        ] {
            assert!(paths.bookmarks(&new_scope).is_empty());
            assert!(!paths.toggle(&new_scope, "/leak"));
            assert!(paths.destination(&new_scope, Visit::Forward).is_none());
        }
        let prod = Scope {
            environment: "PROD",
            ..scope.clone()
        };
        paths.reset(prod.clone(), "/");
        assert!(paths.bookmarks(&prod).is_empty());
        assert!(paths.bookmarks(&scope).is_empty());
    }
    #[test]
    fn bookmarks_and_history_are_bounded_and_exact() {
        let mut paths = Paths::default();
        paths.reset(1, "/".to_owned());
        for i in 0..32 {
            assert!(paths.toggle(&1, format!("/dir {i}")));
        }
        assert!(!paths.toggle(&1, "/another".into()));
        assert!(paths.toggle(&1, "/dir 0".into()));
        assert!(!paths.bookmarks(&1).contains(&"/dir 0".into()));
        for i in 0..80 {
            paths.visit(&1, format!("/dir {i}"), Visit::New);
        }
        assert_eq!(paths.history.len(), 64);
    }
}

/// Preserve exact text, never normalize whitespace, case, Unicode composition,
/// globbing, traversal or ambiguous display controls into a different target.
pub fn literal_absolute_path(path: &str) -> Option<String> {
    if !path.starts_with('/') || path.contains("//") || display_text(path) != path {
        return None;
    }
    super::sanitize_remote_path(path).ok()
}
#[cfg(test)]
#[test]
fn literal_paths_keep_spaces_and_unicode_and_reject_ambiguity() {
    assert_eq!(
        literal_absolute_path("/srv/Dữ liệu  ").as_deref(),
        Some("/srv/Dữ liệu  ")
    );
    assert_eq!(
        literal_absolute_path("/srv/e\u{301}").as_deref(),
        Some("/srv/e\u{301}")
    );
    for path in [
        "relative",
        "/a/../b",
        "/a/./b",
        "/a/*",
        "/a/\u{202e}b",
        "/a//b",
        "/a/b\n",
    ] {
        assert!(literal_absolute_path(path).is_none(), "{path:?}");
    }
}

#[cfg(test)]
#[test]
fn cancellation_is_scoped_before_any_transport() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let client = super::SftpClient::new(
        super::Endpoint::new("fixture.invalid", 22).unwrap(),
        "fixture",
        "/nonexistent",
    )
    .unwrap();
    let token = Arc::new(AtomicBool::new(true));
    assert_eq!(
        client.list_detailed_with_cancellation("/fixture", token),
        Err(super::Error::Cancelled)
    );
    assert!(!client.cancellation().load(Ordering::Acquire));
}
