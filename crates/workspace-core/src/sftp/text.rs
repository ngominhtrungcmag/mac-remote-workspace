//! Bounded in-memory text proposal from an explicitly chosen *local* reference.
//! This does not read, verify, or write a remote file, and creates no temp file.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, Metadata, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub const MAX_BYTES: usize = 64 * 1024;
pub const MAX_LINES: usize = 2_000;
pub const MAX_LINE_BYTES: usize = 4_096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextError {
    Cancelled,
    UnsafePath,
    NotRegular,
    Changed,
    Io,
    TooLarge,
    TooManyLines,
    LongLine,
    UnsupportedEncoding,
    UnsupportedControl,
    InvalidLine,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ending {
    Lf,
    Crlf,
    None,
}
impl Ending {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Lf => b"\n",
            Self::Crlf => b"\r\n",
            Self::None => b"",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
            Self::None => "No EOL",
        }
    }
}

// No Debug on types containing document bytes.
#[derive(Clone, Eq, PartialEq)]
pub struct Line {
    pub text: String,
    pub ending: Ending,
}

pub struct Proposal {
    original: Vec<Line>,
    candidate: Vec<Line>,
    original_size: usize,
    candidate_size: usize,
    original_hash: [u8; 32],
    changed_lines: usize,
}
impl Proposal {
    /// The input is the bytes from the explicit local reference, never remote
    /// evidence. Binary/ambiguous control formats are rejected rather than lossy
    /// decoded. Existing LF/CRLF and absent final newline are kept exactly.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, TextError> {
        if bytes.len() > MAX_BYTES {
            return Err(TextError::TooLarge);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| TextError::UnsupportedEncoding)?;
        let mut lines = Vec::new();
        if text.is_empty() {
            lines.push(Line {
                text: String::new(),
                ending: Ending::None,
            });
        }
        for raw in text.split_inclusive('\n') {
            if lines.len() >= MAX_LINES {
                return Err(TextError::TooManyLines);
            }
            let (text, ending) = if let Some(text) = raw.strip_suffix("\r\n") {
                (text, Ending::Crlf)
            } else if let Some(text) = raw.strip_suffix('\n') {
                (text, Ending::Lf)
            } else {
                (raw, Ending::None)
            };
            validate_line(text)?;
            lines.push(Line {
                text: text.to_owned(),
                ending,
            });
        }
        Ok(Self {
            candidate: lines.clone(),
            original: lines,
            original_size: bytes.len(),
            candidate_size: bytes.len(),
            original_hash: Sha256::digest(bytes).into(),
            changed_lines: 0,
        })
    }
    pub fn lines(&self) -> usize {
        self.original.len()
    }
    pub fn original(&self, index: usize) -> Option<&Line> {
        self.original.get(index)
    }
    pub fn candidate(&self, index: usize) -> Option<&Line> {
        self.candidate.get(index)
    }
    pub fn line_changed(&self, index: usize) -> bool {
        self.original.get(index) != self.candidate.get(index)
    }
    pub fn changed_lines(&self) -> usize {
        self.changed_lines
    }
    pub fn original_size(&self) -> usize {
        self.original_size
    }
    pub fn candidate_size(&self) -> usize {
        self.candidate_size
    }
    pub fn original_hash(&self) -> [u8; 32] {
        self.original_hash
    }
    pub fn candidate_hash(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        for line in &self.candidate {
            hash.update(line.text.as_bytes());
            hash.update(line.ending.bytes());
        }
        hash.finalize().into()
    }
    /// A single-line replacement only, with an unchanged newline type. Bounds
    /// and validation run before changing the draft, preserving the old draft on error.
    pub fn replace_line(&mut self, index: usize, new: &str) -> Result<(), TextError> {
        validate_line(new)?;
        let old = self.candidate.get(index).ok_or(TextError::InvalidLine)?;
        let next_size = self.candidate_size - old.text.len() + new.len();
        if next_size > MAX_BYTES {
            return Err(TextError::TooLarge);
        }
        let was_changed = self.line_changed(index);
        let next_changed = self.original[index].text != new;
        let line = &mut self.candidate[index];
        line.text = new.to_owned();
        self.changed_lines =
            self.changed_lines - usize::from(was_changed) + usize::from(next_changed);
        self.candidate_size = next_size;
        Ok(())
    }
    pub fn reset_line(&mut self, index: usize) -> Result<(), TextError> {
        let reference = self
            .original(index)
            .ok_or(TextError::InvalidLine)?
            .text
            .clone();
        self.replace_line(index, &reference)
    }
    pub fn reset(&mut self) {
        self.candidate.clone_from(&self.original);
        self.candidate_size = self.original_size;
        self.changed_lines = 0;
    }
    /// Useful for deterministic tests, not an authorization to persist/upload.
    pub fn candidate_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.candidate_size);
        for line in &self.candidate {
            bytes.extend_from_slice(line.text.as_bytes());
            bytes.extend_from_slice(line.ending.bytes());
        }
        bytes
    }
}

fn validate_line(line: &str) -> Result<(), TextError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(TextError::LongLine);
    }
    if line.chars().any(|ch| (ch.is_control() && ch!='\t') || matches!(ch,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{2069}'|'\u{feff}')) {
        return Err(TextError::UnsupportedControl);
    }
    Ok(())
}

/// Make tabs and trailing spaces visible in a proposal without modifying bytes.
pub fn display_line(line: &str) -> String {
    let end = line.trim_end_matches(' ').len();
    let mut out = String::with_capacity(line.len());
    for (index, ch) in line.char_indices() {
        match ch {
            '\t' => out.push_str("\\t"),
            ' ' if index >= end => out.push('␣'),
            _ => out.push(ch),
        }
    }
    out
}

#[derive(PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}
impl Identity {
    fn from_metadata(meta: &Metadata) -> Result<Self, TextError> {
        if !meta.is_file() {
            return Err(TextError::NotRegular);
        }
        if meta.len() > MAX_BYTES as u64 {
            return Err(TextError::TooLarge);
        }
        Ok(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        })
    }
    fn at(path: &Path) -> Result<Self, TextError> {
        Self::from_metadata(&fs::symlink_metadata(path).map_err(|_| TextError::Io)?)
    }
}

/// Load only one explicitly chosen local reference. Reject symlink/ancestor
/// substitution, special files, oversized files and a file changing during the
/// read. Open nonblocking, no-follow; bound exact bytes in memory, never stage
/// a second local file. This is not evidence that remote bytes match.
pub fn load_local_reference(
    path: &Path,
    cancelled: impl Fn() -> bool,
) -> Result<Proposal, TextError> {
    if cancelled() {
        return Err(TextError::Cancelled);
    }
    if !path.is_absolute()
        || path
            .to_str()
            .is_none_or(|s| super::metadata::display_text(s) != s)
    {
        return Err(TextError::UnsafePath);
    }
    let before = Identity::at(path)?;
    if path.canonicalize().map_err(|_| TextError::Io)? != path {
        return Err(TextError::UnsafePath);
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| TextError::Io)?;
    if Identity::from_metadata(&file.metadata().map_err(|_| TextError::Io)?)? != before {
        return Err(TextError::Changed);
    }
    let mut data = Vec::with_capacity(before.size as usize);
    let mut chunk = [0u8; 4096];
    let mut bounded = (&mut file).take((MAX_BYTES + 1) as u64);
    loop {
        if cancelled() {
            return Err(TextError::Cancelled);
        }
        let count = bounded.read(&mut chunk).map_err(|_| TextError::Io)?;
        if count == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..count]);
        if data.len() > MAX_BYTES {
            return Err(TextError::TooLarge);
        }
    }
    if cancelled() {
        return Err(TextError::Cancelled);
    }
    if data.len() as u64 != before.size
        || Identity::from_metadata(&file.metadata().map_err(|_| TextError::Io)?)? != before
        || Identity::at(path)? != before
        || path.canonicalize().map_err(|_| TextError::Io)? != path
    {
        return Err(TextError::Changed);
    }
    Proposal::from_bytes(&data)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn error(input: &[u8]) -> TextError {
        Proposal::from_bytes(input).err().unwrap()
    }
    #[test]
    fn exact_unicode_mixed_endings_and_dirty_diff_are_transactional() {
        let input = "host=fixture\r\nname=Dữ liệu  \n\tlast".as_bytes();
        let mut p = Proposal::from_bytes(input).unwrap();
        assert_eq!(p.candidate_bytes(), input);
        assert_eq!(p.original_hash(), p.candidate_hash());
        assert_eq!(p.lines(), 3);
        assert_eq!(p.original(0).unwrap().ending, Ending::Crlf);
        assert_eq!(p.original(2).unwrap().ending, Ending::None);
        assert!(p.replace_line(1, "name=Việt").is_ok());
        assert_eq!(
            p.candidate_bytes(),
            "host=fixture\r\nname=Việt\n\tlast".as_bytes()
        );
        assert_eq!(p.changed_lines(), 1);
        assert_ne!(p.candidate_hash(), p.original_hash());
        assert_eq!(
            p.replace_line(1, "inject\nnew"),
            Err(TextError::UnsupportedControl)
        );
        assert_eq!(p.candidate(1).unwrap().text, "name=Việt");
        p.reset_line(1).unwrap();
        assert_eq!(p.changed_lines(), 0);
        assert_eq!(p.candidate_bytes(), input);
        assert_eq!(display_line("\tvalue  "), "\\tvalue␣␣");
    }
    #[test]
    fn rejects_unbounded_or_non_text_without_lossy_conversion() {
        assert_eq!(error(&vec![b'x'; MAX_BYTES + 1]), TextError::TooLarge);
        assert_eq!(error(&vec![b'x'; MAX_LINE_BYTES + 1]), TextError::LongLine);
        assert_eq!(error(&vec![b'\n'; MAX_LINES + 1]), TextError::TooManyLines);
        for bytes in [
            &[0_u8][..],
            b"a\rb",
            b"x\x1b[31m",
            "spoof\u{202e}".as_bytes(),
            "\u{feff}bom".as_bytes(),
        ] {
            assert_eq!(error(bytes), TextError::UnsupportedControl);
        }
        assert_eq!(error(&[0xff, 0xfe, 0x00]), TextError::UnsupportedEncoding);
        let mut p = Proposal::from_bytes(b"").unwrap();
        assert_eq!(p.lines(), 1);
        p.replace_line(0, "new").unwrap();
        assert_eq!(p.candidate_bytes(), b"new");
        p.reset();
        assert!(p.candidate_bytes().is_empty());
    }
    #[test]
    fn draft_total_limit_is_enforced_before_commit() {
        let mut reference = vec![b'a'; MAX_LINE_BYTES - 1];
        reference.push(b'\n');
        let bytes = reference.repeat(MAX_BYTES / MAX_LINE_BYTES);
        let mut p = Proposal::from_bytes(&bytes).unwrap();
        assert_eq!(
            p.replace_line(0, &"b".repeat(MAX_LINE_BYTES)),
            Err(TextError::TooLarge)
        );
        assert_eq!(p.candidate_bytes(), bytes);
        assert_eq!(p.changed_lines(), 0);
        assert_eq!(p.replace_line(1000, "x"), Err(TextError::InvalidLine));
    }
    #[test]
    fn local_reference_accepts_exact_file_and_rejects_symlink_special_and_size() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let path = root.join("ref Dữ liệu.txt");
        fs::write(&path, b"a\r\nb\n").unwrap();
        let p = load_local_reference(&path, || false).unwrap();
        assert_eq!(p.candidate_bytes(), b"a\r\nb\n");
        assert_eq!(fs::read(&path).unwrap(), b"a\r\nb\n");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let link = root.join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(
            load_local_reference(&link, || false).err(),
            Some(TextError::NotRegular)
        );
        let ancestor = root.join("ancestor");
        std::os::unix::fs::symlink(&root, &ancestor).unwrap();
        assert_eq!(
            load_local_reference(&ancestor.join(path.file_name().unwrap()), || false).err(),
            Some(TextError::UnsafePath)
        );
        assert_eq!(
            load_local_reference(&root, || false).err(),
            Some(TextError::NotRegular)
        );
        let size = root.join("large");
        fs::File::create(&size)
            .unwrap()
            .set_len((MAX_BYTES + 1) as u64)
            .unwrap();
        assert_eq!(
            load_local_reference(&size, || false).err(),
            Some(TextError::TooLarge)
        );
        assert_eq!(
            load_local_reference(&path, || true).err(),
            Some(TextError::Cancelled)
        );
    }
    #[test]
    fn mutation_during_bounded_read_rejects_instead_of_returning_mixed_bytes() {
        use std::cell::Cell;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("fixture");
        fs::write(&path, b"before").unwrap();
        let count = Cell::new(0);
        let result = load_local_reference(&path, || {
            let n = count.get() + 1;
            count.set(n);
            if n == 2 {
                fs::write(&path, b"after a different length").unwrap();
            }
            false
        });
        assert_eq!(result.err(), Some(TextError::Changed));
    }
}
