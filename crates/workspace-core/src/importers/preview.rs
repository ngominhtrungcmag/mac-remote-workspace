//! FR-014 / UJ-05 / BR-08: metadata-only migration preview. This module accepts
//! only caller-supplied bytes. It never reads saved sessions, files referenced
//! within them, credentials, or known_hosts; it never launches a process.
use crate::tunnel::ProxyJumpChain;
mod mobaxterm;
mod mremote;
mod openssh;
mod putty;
use std::{collections::HashSet, net::IpAddr};

pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;
const MAX_ROWS: usize = 5_000;
const MAX_GROUP_DEPTH: usize = 16;
const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_TEXT: usize = 512;
const MAX_FINDINGS: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceFormat {
    OpenSsh,
    PuttyRegistry,
    MRemoteNgXml,
    MobaXtermSessions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportError {
    TooLarge,
    TooManyRows,
    InvalidEncoding,
    UnknownFormat,
    InvalidDocument,
    EncryptedDocument,
    TooDeep,
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "The export exceeds the supported size or structure limit.",
            Self::TooManyRows => "The export contains too many connection entries. Export a smaller selection.",
            Self::InvalidEncoding => "Choose a UTF-8 or BOM-marked UTF-16 text export.",
            Self::UnknownFormat => "Choose an OpenSSH config, PuTTY Registry Editor v5 export, mRemoteNG XML export, or MobaXterm bookmark export.",
            Self::InvalidDocument => "The export or selection is invalid. Review the source and blocked rows.",
            Self::EncryptedDocument => "Encrypted exports are unsupported. Export only connection metadata.",
            Self::TooDeep => "The export has too many nested groups.",
        })
    }
}
impl std::error::Error for ImportError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Protocol {
    Ssh,
    Rdp,
}

/// Identity excludes display name, group, key reference and trust. An account
/// not specified by the source cannot collide with a named account.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct ProfileIdentity {
    protocol: Protocol,
    address: String,
    port: u16,
    account: Option<String>,
    domain: Option<String>,
    route: Vec<(String, u16, String)>,
}

impl ProfileIdentity {
    pub fn new(
        protocol: Protocol,
        address: &str,
        port: u16,
        account: Option<&str>,
        domain: Option<&str>,
        jump: Option<&str>,
    ) -> Result<Self, ImportError> {
        let address = canonical_host(address).ok_or(ImportError::InvalidDocument)?;
        if port == 0 {
            return Err(ImportError::InvalidDocument);
        }
        let account = account.filter(|s| !s.is_empty());
        let domain = domain.filter(|s| !s.is_empty());
        if let Some(account) = account {
            match protocol {
                Protocol::Ssh => {
                    crate::ssh::validate_user(account).map_err(|_| ImportError::InvalidDocument)?
                }
                Protocol::Rdp => {
                    let endpoint = crate::rdp::Endpoint::new(&address, port)
                        .map_err(|_| ImportError::InvalidDocument)?;
                    crate::rdp::ConnectionOptions::new(endpoint, account)
                        .map_err(|_| ImportError::InvalidDocument)?;
                }
            }
        }
        if domain.is_some_and(|d| {
            protocol != Protocol::Rdp
                || d.len() > 128
                || !d
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        }) {
            return Err(ImportError::InvalidDocument);
        }
        let route = if let Some(jump) = jump {
            if protocol != Protocol::Ssh {
                return Err(ImportError::InvalidDocument);
            }
            let account = account.unwrap_or("");
            ProxyJumpChain::parse(jump, account)
                .map_err(|_| ImportError::InvalidDocument)?
                .hops()
                .iter()
                .map(|hop| (hop.host.clone(), hop.port, hop.user.clone()))
                .collect()
        } else {
            Vec::new()
        };
        Ok(Self {
            protocol,
            address,
            port,
            account: account.map(str::to_owned),
            domain: domain.map(str::to_owned),
            route,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MetadataProfile {
    pub name: String,
    pub groups: Vec<String>,
    pub protocol: Protocol,
    pub address: String,
    pub port: u16,
    pub account: Option<String>,
    /// A Windows domain is kept separate. Mapping it to a supported sign-in
    /// format is an explicit step, never an assumed user@domain conversion.
    pub domain: Option<String>,
    pub proxy_jump: Option<String>,
    /// Reference only; consumer must explicitly review/relink. No key bytes.
    pub key_reference: Option<String>,
}

impl MetadataProfile {
    pub fn identity(&self) -> Result<ProfileIdentity, ImportError> {
        ProfileIdentity::new(
            self.protocol,
            &self.address,
            self.port,
            self.account.as_deref(),
            self.domain.as_deref(),
            self.proxy_jump.as_deref(),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FindingKind {
    InvalidField,
    UnsupportedField,
    UnsupportedProtocol,
    CommandIgnored,
    RouteRequiresReview,
    ContextNotEvaluated,
    CredentialIgnored,
    TrustIgnored,
    KeyReferenceRequiresReview,
    AccountRequiresReview,
    DuplicateField,
    InvalidRecord,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Finding {
    /// Fixed or bounded syntactic field identifier, never a field value.
    pub field: String,
    pub kind: FindingKind,
    pub blocking: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreviewRow {
    pub label: String,
    pub profile: Option<MetadataProfile>,
    pub findings: Vec<Finding>,
}

impl PreviewRow {
    pub fn selectable(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| p.identity().is_ok())
            && !self.findings.iter().any(|w| w.blocking)
    }
    fn report(&mut self, field: &str, kind: FindingKind, blocking: bool) {
        report(&mut self.findings, field, kind, blocking);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Preview {
    pub source: SourceFormat,
    pub rows: Vec<PreviewRow>,
    pub findings: Vec<Finding>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowStatus {
    Ready,
    Blocked,
    DuplicateExisting,
    DuplicateInPreview,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdditionPlan {
    pub additions: Vec<MetadataProfile>,
    pub skipped_duplicates: usize,
}

impl Preview {
    /// Selection is computed again against the caller's latest inventory when
    /// building the plan. Duplicate aliases are skipped, not overwritten.
    pub fn row_statuses(&self, existing: &[ProfileIdentity]) -> Vec<RowStatus> {
        let present: HashSet<_> = existing.iter().cloned().collect();
        let mut introduced = HashSet::new();
        self.rows
            .iter()
            .map(|row| {
                if !row.selectable() {
                    return RowStatus::Blocked;
                }
                let Some(identity) = row.profile.as_ref().and_then(|p| p.identity().ok()) else {
                    return RowStatus::Blocked;
                };
                if present.contains(&identity) {
                    RowStatus::DuplicateExisting
                } else if !introduced.insert(identity) {
                    RowStatus::DuplicateInPreview
                } else {
                    RowStatus::Ready
                }
            })
            .collect()
    }

    pub fn default_selection(&self, existing: &[ProfileIdentity]) -> Vec<bool> {
        self.row_statuses(existing)
            .into_iter()
            .map(|status| status == RowStatus::Ready)
            .collect()
    }

    /// Pure add/skip plan; cancellation drops it. A future store adapter must
    /// reload identities and apply the plan atomically with its own transaction.
    pub fn plan_additions(
        &self,
        selected: &[bool],
        existing: &[ProfileIdentity],
    ) -> Result<AdditionPlan, ImportError> {
        if selected.len() != self.rows.len() {
            return Err(ImportError::InvalidDocument);
        }
        let mut seen: HashSet<_> = existing.iter().cloned().collect();
        let mut out = AdditionPlan {
            additions: Vec::new(),
            skipped_duplicates: 0,
        };
        for (row, selected) in self.rows.iter().zip(selected) {
            if !selected {
                continue;
            }
            if !row.selectable() {
                return Err(ImportError::InvalidDocument);
            }
            let profile = row.profile.as_ref().ok_or(ImportError::InvalidDocument)?;
            if seen.insert(profile.identity()?) {
                out.additions.push(profile.clone());
            } else {
                out.skipped_duplicates += 1;
            }
        }
        Ok(out)
    }
}

fn report(findings: &mut Vec<Finding>, field: &str, kind: FindingKind, blocking: bool) {
    let finding = Finding {
        field: field.to_owned(),
        kind,
        blocking,
    };
    if findings.contains(&finding) {
        return;
    }
    if findings.len() < MAX_FINDINGS {
        findings.push(finding);
    } else if let Some(summary) = findings
        .iter_mut()
        .find(|f| f.field == "Additional settings")
    {
        summary.blocking |= blocking;
    } else {
        findings.push(Finding {
            field: "Additional settings".into(),
            kind: FindingKind::UnsupportedField,
            blocking,
        });
    }
}

fn field_name(name: &str) -> &str {
    if name.len() <= 80
        && !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        name
    } else {
        "Unknown setting"
    }
}

fn canonical_host(address: &str) -> Option<String> {
    let address = address.trim();
    let address = if let Some(ip) = address.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        ip.parse::<std::net::Ipv6Addr>().ok()?.to_string()
    } else if let Ok(ip) = address.parse::<IpAddr>() {
        ip.to_string()
    } else {
        address.to_ascii_lowercase()
    };
    crate::ssh::Endpoint::new(&address, 22).ok()?;
    Some(address)
}

fn text_value(value: &str, max: usize) -> Option<String> {
    (!value.is_empty() && value.len() <= max && !value.chars().any(char::is_control))
        .then(|| value.to_owned())
}

fn decode(bytes: &[u8]) -> Result<String, ImportError> {
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(ImportError::TooLarge);
    }
    let string = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        if !bytes[2..].len().is_multiple_of(2) {
            return Err(ImportError::InvalidEncoding);
        }
        let units: Vec<_> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| {
                if little {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            })
            .collect();
        String::from_utf16(&units).map_err(|_| ImportError::InvalidEncoding)?
    } else {
        std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .map_err(|_| ImportError::InvalidEncoding)?
            .to_owned()
    };
    if string.len() > MAX_SOURCE_BYTES {
        return Err(ImportError::TooLarge);
    }
    if string.contains('\0')
        || string
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(ImportError::InvalidEncoding);
    }
    Ok(string)
}

pub fn preview(bytes: &[u8]) -> Result<Preview, ImportError> {
    let content = decode(bytes)?;
    let source = if content
        .trim_start()
        .starts_with("Windows Registry Editor Version 5.00")
    {
        SourceFormat::PuttyRegistry
    } else if content.lines().any(|line| {
        let line = line.trim();
        line == "[Bookmarks]" || line.starts_with("[Bookmarks_") && line.ends_with(']')
    }) {
        SourceFormat::MobaXtermSessions
    } else if content.trim_start().starts_with('<') {
        SourceFormat::MRemoteNgXml
    } else if content
        .lines()
        .filter_map(openssh::directive)
        .any(|(key, _)| key.eq_ignore_ascii_case("host"))
    {
        SourceFormat::OpenSsh
    } else {
        return Err(ImportError::UnknownFormat);
    };
    parse_content(source, &content)
}

pub fn preview_as(source: SourceFormat, bytes: &[u8]) -> Result<Preview, ImportError> {
    parse_content(source, &decode(bytes)?)
}

fn parse_content(source: SourceFormat, content: &str) -> Result<Preview, ImportError> {
    if source != SourceFormat::MRemoteNgXml && content.lines().any(|s| s.len() > MAX_LINE_BYTES) {
        return Err(ImportError::TooLarge);
    }
    let mut result = Preview {
        source,
        rows: Vec::new(),
        findings: Vec::new(),
    };
    match source {
        SourceFormat::OpenSsh => openssh::parse(content, &mut result)?,
        SourceFormat::PuttyRegistry => putty::parse(content, &mut result)?,
        SourceFormat::MRemoteNgXml => mremote::parse(content, &mut result)?,
        SourceFormat::MobaXtermSessions => mobaxterm::parse(content, &mut result)?,
    }
    if result.rows.is_empty() {
        return Err(ImportError::InvalidDocument);
    }
    Ok(result)
}

fn push_row(result: &mut Preview, row: PreviewRow) -> Result<(), ImportError> {
    if result.rows.len() >= MAX_ROWS {
        return Err(ImportError::TooManyRows);
    }
    result.rows.push(row);
    Ok(())
}

fn row(label: Option<String>) -> PreviewRow {
    let label_valid = label.is_some();
    let mut row = PreviewRow {
        label: label.unwrap_or_else(|| "Invalid record".into()),
        profile: None,
        findings: Vec::new(),
    };
    if !label_valid {
        row.report("Name", FindingKind::InvalidField, true);
    }
    row
}

#[derive(Default)]
struct Fields {
    protocol: Option<Protocol>,
    host: Option<String>,
    port: Option<u16>,
    account: Option<String>,
    domain: Option<String>,
    jump: Option<String>,
    key: Option<String>,
}

fn finish(mut row: PreviewRow, fields: Fields, groups: Vec<String>) -> PreviewRow {
    let Some(protocol) = fields.protocol else {
        row.report("Protocol", FindingKind::UnsupportedProtocol, true);
        return row;
    };
    let Some(address) = fields.host.as_deref().and_then(canonical_host) else {
        row.report("HostName", FindingKind::InvalidField, true);
        return row;
    };
    if fields.port == Some(0) {
        row.report("Port", FindingKind::InvalidField, true);
        return row;
    }
    let port = fields.port.unwrap_or(match protocol {
        Protocol::Ssh => 22,
        Protocol::Rdp => 3389,
    });
    let key_reference = fields.key.as_deref().and_then(|s| {
        let path_like = s.starts_with('/')
            || s.starts_with("~/")
            || s.starts_with("\\\\")
            || (s.as_bytes().get(1) == Some(&b':')
                && s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && s.as_bytes()
                    .get(2)
                    .is_some_and(|b| matches!(b, b'/' | b'\\')));
        text_value(s, 1024).filter(|s| path_like && !s.contains("-----BEGIN"))
    });
    if fields.key.is_some() {
        row.report(
            "PrivateKeyPath",
            FindingKind::KeyReferenceRequiresReview,
            false,
        );
        if key_reference.is_none() {
            row.report("PrivateKeyPath", FindingKind::InvalidField, true);
        }
    }
    if fields.domain.is_some() {
        row.report("Domain", FindingKind::AccountRequiresReview, true);
    }
    if fields.account.is_none() {
        row.report("UserName", FindingKind::AccountRequiresReview, false);
    }
    let profile = MetadataProfile {
        name: row.label.clone(),
        groups,
        protocol,
        address,
        port,
        account: fields.account,
        domain: fields.domain,
        proxy_jump: fields.jump,
        key_reference,
    };
    if profile.identity().is_err() {
        row.report("Endpoint/Account/Route", FindingKind::InvalidField, true);
    }
    row.profile = Some(profile);
    row
}
