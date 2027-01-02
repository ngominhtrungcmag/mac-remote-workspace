//! Bounded, pure SFTP v3 response-codec feasibility spike.
//! No transport, request encoder, process, credential store or file I/O.
//! NAME decoding is for READDIR components only, not REALPATH/READLINK.

use std::collections::HashSet;

pub const MAX_PACKET_BYTES: usize = 1024 * 1024;
pub const MAX_NAMES: usize = 4096;
pub const MAX_PATH_BYTES: usize = 4096;
const MAX_LONGNAME_BYTES: usize = 16 * 1024;
const MAX_STATUS_BYTES: usize = 4096;
const MAX_EXTENSIONS: usize = 32;
const MAX_EXTENSION_BYTES: usize = 64 * 1024;
const STATUS: u8 = 101;
const NAME: u8 = 104;
const ATTRS: u8 = 105;
const SIZE: u32 = 1;
const UID_GID: u32 = 2;
const PERMISSIONS: u32 = 4;
const TIMES: u32 = 8;
const EXTENDED: u32 = 0x8000_0000;
const KNOWN_FLAGS: u32 = SIZE | UID_GID | PERMISSIONS | TIMES | EXTENDED;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    Truncated,
    TrailingBytes,
    LimitExceeded,
    UnexpectedRequestId,
    UnexpectedResponse,
    InvalidName,
    InvalidPath,
    DuplicateName,
    UnsupportedAttributeFlags,
    UnexpectedStatus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NameUnavailable {
    NonUtf8,
    UnsafeDisplayControl,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RemoteName(Vec<u8>);

fn unsafe_display_control(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' |
            '\u{2060}'..='\u{206f}' | '\u{feff}')
}

impl RemoteName {
    pub fn new(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() > MAX_PATH_BYTES {
            return Err(DecodeError::LimitExceeded);
        }
        if bytes.is_empty()
            || matches!(bytes, b"." | b"..")
            || bytes.contains(&b'/')
            || bytes.contains(&0)
        {
            return Err(DecodeError::InvalidName);
        }
        Ok(Self(bytes.to_vec()))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// For a future byte-preserving model only. The current UI cannot safely
    /// use non-UTF-8 or invisible/control filenames as actionable text.
    pub fn ui_component(&self) -> Result<&str, NameUnavailable> {
        let name = std::str::from_utf8(&self.0).map_err(|_| NameUnavailable::NonUtf8)?;
        if name.chars().any(unsafe_display_control) {
            return Err(NameUnavailable::UnsafeDisplayControl);
        }
        Ok(name)
    }

    /// Display-only text: never use it to reconstruct an operation path.
    /// Literal backslashes are escaped to distinguish them from byte escapes.
    pub fn escaped_display(&self) -> String {
        if let Ok(name) = std::str::from_utf8(&self.0) {
            let mut shown = String::new();
            for ch in name.chars() {
                if ch == '\\' || unsafe_display_control(ch) {
                    shown.extend(ch.escape_default());
                } else {
                    shown.push(ch);
                }
            }
            shown
        } else {
            use std::fmt::Write;
            let mut shown = String::new();
            for &byte in &self.0 {
                match byte {
                    b'\\' => shown.push_str("\\\\"),
                    b' '..=b'~' => shown.push(char::from(byte)),
                    _ => {
                        // String writes cannot fail.
                        let _ = write!(shown, "\\x{byte:02x}");
                    }
                }
            }
            shown
        }
    }
}

/// Canonical absolute directory selected by a *future* trusted caller.
/// This is lexical containment only; never infer remote symlink confinement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteDirectory(Vec<u8>);

impl RemoteDirectory {
    pub fn new(path: &[u8]) -> Result<Self, DecodeError> {
        if path.len() > MAX_PATH_BYTES {
            return Err(DecodeError::LimitExceeded);
        }
        if path == b"/" {
            return Ok(Self(path.to_vec()));
        }
        let tail = path.strip_prefix(b"/").ok_or(DecodeError::InvalidPath)?;
        if tail.split(|&b| b == b'/').any(|component| {
            component.is_empty() || matches!(component, b"." | b"..") || component.contains(&0)
        }) {
            return Err(DecodeError::InvalidPath);
        }
        Ok(Self(path.to_vec()))
    }

    /// Exact length-delimited path bytes, no normalization, quoting or patterns.
    /// No live operation is generated or performed.
    pub fn child_path(&self, name: &RemoteName) -> Result<Vec<u8>, DecodeError> {
        let separator = usize::from(self.0 != b"/");
        if self.0.len() + separator + name.0.len() > MAX_PATH_BYTES {
            return Err(DecodeError::LimitExceeded);
        }
        let mut path = self.0.clone();
        if separator != 0 {
            path.push(b'/');
        }
        path.extend_from_slice(name.bytes());
        Ok(path)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKind {
    File,
    Directory,
    Symlink,
    Other,
    Unknown,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Attributes {
    pub size: Option<u64>,
    pub uid_gid: Option<(u32, u32)>,
    pub permissions: Option<u32>,
    pub times: Option<(u32, u32)>,
}

impl Attributes {
    pub fn kind(&self) -> FileKind {
        match self.permissions.map(|mode| mode & 0o170000) {
            Some(0o100000) => FileKind::File,
            Some(0o040000) => FileKind::Directory,
            Some(0o120000) => FileKind::Symlink,
            None | Some(0) => FileKind::Unknown,
            Some(_) => FileKind::Other,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectoryEntry {
    pub name: RemoteName,
    pub attributes: Attributes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusCode {
    Ok,
    Eof,
    NoSuchFile,
    PermissionDenied,
    Failure,
    BadMessage,
    OperationUnsupported,
    Other(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExpectedResponse {
    ReadDir,
    Attributes,
    Status,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Response {
    Names(Vec<DirectoryEntry>),
    Attributes(Attributes),
    Status(StatusCode),
}

struct Reader<'a> {
    remaining: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let (value, tail) = self
            .remaining
            .split_at_checked(n)
            .ok_or(DecodeError::Truncated)?;
        self.remaining = tail;
        Ok(value)
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64, DecodeError> {
        let bytes = self.take(8)?;
        Ok(u64::from_be_bytes(
            bytes.try_into().map_err(|_| DecodeError::Truncated)?,
        ))
    }

    fn string(&mut self, limit: usize) -> Result<&'a [u8], DecodeError> {
        let len = self.u32()? as usize;
        if len > limit {
            return Err(DecodeError::LimitExceeded);
        }
        self.take(len)
    }

    fn attrs(&mut self) -> Result<Attributes, DecodeError> {
        let flags = self.u32()?;
        if flags & !KNOWN_FLAGS != 0 {
            return Err(DecodeError::UnsupportedAttributeFlags);
        }
        let mut attrs = Attributes::default();
        if flags & SIZE != 0 {
            attrs.size = Some(self.u64()?);
        }
        if flags & UID_GID != 0 {
            attrs.uid_gid = Some((self.u32()?, self.u32()?));
        }
        if flags & PERMISSIONS != 0 {
            attrs.permissions = Some(self.u32()?);
        }
        if flags & TIMES != 0 {
            attrs.times = Some((self.u32()?, self.u32()?));
        }
        if flags & EXTENDED != 0 {
            let count = self.u32()? as usize;
            if count > MAX_EXTENSIONS {
                return Err(DecodeError::LimitExceeded);
            }
            for _ in 0..count {
                // Unknown vendor extensions are length-bounded and ignored.
                self.string(MAX_EXTENSION_BYTES)?;
                self.string(MAX_EXTENSION_BYTES)?;
            }
        }
        Ok(attrs)
    }

    fn names(&mut self) -> Result<Vec<DirectoryEntry>, DecodeError> {
        let count = self.u32()? as usize;
        if count > MAX_NAMES {
            return Err(DecodeError::LimitExceeded);
        }
        if count == 0 {
            return Err(DecodeError::UnexpectedResponse);
        }
        // Validate minimum possible bytes before reserving attacker-provided count.
        if count > self.remaining.len() / 12 {
            return Err(DecodeError::Truncated);
        }
        let mut names = Vec::with_capacity(count);
        let mut seen = HashSet::with_capacity(count);
        for _ in 0..count {
            let raw = self.string(MAX_PATH_BYTES)?;
            self.string(MAX_LONGNAME_BYTES)?; // untrusted longname is never parsed/displayed
            let attributes = self.attrs()?;
            if matches!(raw, b"." | b"..") {
                continue;
            }
            let name = RemoteName::new(raw)?;
            if !seen.insert(raw) {
                return Err(DecodeError::DuplicateName);
            }
            names.push(DirectoryEntry { name, attributes });
        }
        Ok(names)
    }

    fn status(&mut self, expected: ExpectedResponse) -> Result<StatusCode, DecodeError> {
        let code = self.u32()?;
        self.string(MAX_STATUS_BYTES)?; // do not propagate arbitrary server messages/log data
        self.string(MAX_STATUS_BYTES)?;
        match code {
            0 if expected == ExpectedResponse::Status => Ok(StatusCode::Ok),
            0 => Err(DecodeError::UnexpectedStatus),
            1 if expected == ExpectedResponse::ReadDir => Ok(StatusCode::Eof),
            1 => Err(DecodeError::UnexpectedStatus),
            2 => Ok(StatusCode::NoSuchFile),
            3 => Ok(StatusCode::PermissionDenied),
            4 => Ok(StatusCode::Failure),
            5 => Ok(StatusCode::BadMessage),
            6 | 7 => Err(DecodeError::UnexpectedStatus), // client-generated pseudo-errors
            8 => Ok(StatusCode::OperationUnsupported),
            other => Ok(StatusCode::Other(other)),
        }
    }
}

/// Decode exactly one length-prefixed, request-bound v3 response packet.
/// No stream buffer or request table is implemented; callers cannot treat
/// partial or concatenated packets as success.
pub fn decode_response(
    frame: &[u8],
    expected_id: u32,
    expected: ExpectedResponse,
) -> Result<Response, DecodeError> {
    let mut reader = Reader { remaining: frame };
    let len = reader.u32()? as usize;
    if len > MAX_PACKET_BYTES {
        return Err(DecodeError::LimitExceeded);
    }
    if len < 5 || reader.remaining.len() < len {
        return Err(DecodeError::Truncated);
    }
    if reader.remaining.len() != len {
        return Err(DecodeError::TrailingBytes);
    }
    let kind = reader.take(1)?[0];
    if reader.u32()? != expected_id {
        return Err(DecodeError::UnexpectedRequestId);
    }
    let result = match (kind, expected) {
        (NAME, ExpectedResponse::ReadDir) => Response::Names(reader.names()?),
        (ATTRS, ExpectedResponse::Attributes) => Response::Attributes(reader.attrs()?),
        (STATUS, _) => Response::Status(reader.status(expected)?),
        _ => return Err(DecodeError::UnexpectedResponse),
    };
    if !reader.remaining.is_empty() {
        return Err(DecodeError::TrailingBytes);
    }
    Ok(result)
}
