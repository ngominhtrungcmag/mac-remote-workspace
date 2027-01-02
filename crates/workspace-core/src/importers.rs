//! Read-only importers for third-party host metadata. The preview module also
//! supports OpenSSH and mRemoteNG; existing projections remain compatible.
//!
//! Embedded passwords, private key bytes, and proxy commands are never imported.

pub mod preview;
use std::fmt;

pub const MAX_IMPORT_BYTES: usize = preview::MAX_SOURCE_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportedProtocol {
    Ssh,
    Rdp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportSource {
    Putty,
    MobaXterm,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportWarning {
    SkippedSecretOrKey,
    SkippedProxyCommand,
    UnsupportedProtocol,
    UnsupportedDirective,
    InvalidEntrySkipped,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportedHost {
    pub name: String,
    pub hostname: String,
    pub port: u16,
    pub user: Option<String>,
    pub protocol: ImportedProtocol,
    pub source: ImportSource,
    pub warnings: Vec<ImportWarning>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ImportError {
    TooLarge,
    InvalidEncoding,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("Import file is larger than the 1 MiB limit."),
            Self::InvalidEncoding => {
                f.write_str("Import file contains invalid control characters.")
            }
        }
    }
}

impl std::error::Error for ImportError {}

/// Legacy read-only metadata projection. New inventory writes must use the
/// preview row statuses and transactional store boundary, not this list.
pub fn parse_putty_reg(content: &str) -> Result<Vec<ImportedHost>, ImportError> {
    legacy_preview(
        content,
        preview::SourceFormat::PuttyRegistry,
        ImportSource::Putty,
    )
}

/// Legacy read-only metadata projection; opaque bookmark settings are not
/// interpreted. The richer preview exposes blocked rows and review reasons.
pub fn parse_mobaxterm_sessions(content: &str) -> Result<Vec<ImportedHost>, ImportError> {
    legacy_preview(
        content,
        preview::SourceFormat::MobaXtermSessions,
        ImportSource::MobaXterm,
    )
}

fn legacy_preview(
    content: &str,
    format: preview::SourceFormat,
    source: ImportSource,
) -> Result<Vec<ImportedHost>, ImportError> {
    use preview::{FindingKind as K, ImportError as E, Protocol};
    let input = if format == preview::SourceFormat::PuttyRegistry
        && content.trim_start().starts_with('[')
        && content.len() <= MAX_IMPORT_BYTES
    {
        // Older caller API accepted section-only strings too.
        std::borrow::Cow::Owned(format!("Windows Registry Editor Version 5.00\n{content}"))
    } else {
        std::borrow::Cow::Borrowed(content)
    };
    let result = match preview::preview_as(format, input.as_bytes()) {
        Ok(result) => result,
        Err(E::TooLarge | E::TooManyRows | E::TooDeep) => return Err(ImportError::TooLarge),
        Err(E::InvalidEncoding) => return Err(ImportError::InvalidEncoding),
        Err(_) => return Ok(Vec::new()),
    };
    let mut hosts = Vec::new();
    for row in result.rows {
        let Some(profile) = row.profile else {
            continue;
        };
        if profile.name.len() > 128
            || profile.identity().is_err()
            || row.findings.iter().any(|f| {
                matches!(
                    f.kind,
                    K::InvalidRecord | K::DuplicateField | K::UnsupportedProtocol
                ) || (f.kind == K::InvalidField && f.field != "PrivateKeyPath")
            })
        {
            continue;
        }
        let mut warnings = Vec::new();
        for finding in row.findings {
            let warning = match finding.kind {
                K::KeyReferenceRequiresReview | K::CredentialIgnored => {
                    ImportWarning::SkippedSecretOrKey
                }
                K::CommandIgnored | K::RouteRequiresReview => ImportWarning::SkippedProxyCommand,
                K::UnsupportedProtocol => ImportWarning::UnsupportedProtocol,
                K::InvalidField | K::InvalidRecord | K::DuplicateField => {
                    ImportWarning::InvalidEntrySkipped
                }
                _ => ImportWarning::UnsupportedDirective,
            };
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
        hosts.push(ImportedHost {
            name: profile.name,
            hostname: profile.address,
            port: profile.port,
            user: profile.account,
            protocol: match profile.protocol {
                Protocol::Ssh => ImportedProtocol::Ssh,
                Protocol::Rdp => ImportedProtocol::Rdp,
            },
            source,
            warnings,
        });
    }
    Ok(hosts)
}
