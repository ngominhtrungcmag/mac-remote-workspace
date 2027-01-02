//! Explicit Windows Registry Editor version 5 PuTTY session export.
use super::PreviewRow;
use super::{
    Fields, FindingKind, ImportError, MAX_TEXT, Preview, Protocol, field_name, finish, push_row,
    report, row, text_value,
};
use std::collections::HashSet;

fn decode_session_name(value: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut input = value.bytes();
    while let Some(b) = input.next() {
        if b == b'%' {
            let h = (input.next()? as char).to_digit(16)?;
            let l = (input.next()? as char).to_digit(16)?;
            bytes.push((h * 16 + l) as u8);
        } else {
            bytes.push(b);
        }
    }
    text_value(&String::from_utf8(bytes).ok()?, MAX_TEXT)
}

fn reg_string(raw: &str) -> Option<String> {
    let mut chars = raw.strip_prefix('"')?.strip_suffix('"')?.chars();
    let mut value = String::new();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let escaped = chars.next()?;
            if !matches!(escaped, '\\' | '"') {
                return None;
            }
            value.push(escaped);
        } else if c == '"' || c.is_control() {
            return None;
        } else {
            value.push(c);
        }
    }
    Some(value)
}
fn reg_number(value: &str) -> Option<u32> {
    let hex = value.strip_prefix("dword:")?;
    if hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}
struct RegistrySession {
    row: PreviewRow,
    fields: Fields,
    fields_seen: HashSet<String>,
    proxy_method: Option<u32>,
    proxy_fields: bool,
}
impl RegistrySession {
    fn new(label: Option<String>) -> Self {
        Self {
            row: row(label),
            fields: Fields::default(),
            fields_seen: HashSet::new(),
            proxy_method: None,
            proxy_fields: false,
        }
    }
    fn take(&mut self, raw: &str) {
        let Some((key, value)) = raw.split_once('=') else {
            self.row
                .report("Registry setting", FindingKind::InvalidRecord, true);
            return;
        };
        let Some(key) = reg_string(key.trim()).map(|s| s.to_ascii_lowercase()) else {
            self.row
                .report("Registry setting", FindingKind::InvalidRecord, true);
            return;
        };
        let value = value.trim();
        let known = matches!(
            key.as_str(),
            "hostname" | "portnumber" | "username" | "protocol" | "publickeyfile" | "proxymethod"
        );
        if known && !self.fields_seen.insert(key.clone()) {
            self.row
                .report("Registry setting", FindingKind::DuplicateField, true);
            return;
        }
        match key.as_str() {
            "hostname" | "username" | "protocol" | "publickeyfile" => {
                let Some(text) = reg_string(value) else {
                    self.row
                        .report("Registry setting", FindingKind::InvalidField, true);
                    return;
                };
                match key.as_str() {
                    "hostname" => self.fields.host = Some(text),
                    "username" => self.fields.account = (!text.is_empty()).then_some(text),
                    "protocol" => {
                        self.fields.protocol =
                            text.eq_ignore_ascii_case("ssh").then_some(Protocol::Ssh);
                        if self.fields.protocol.is_none() {
                            self.row
                                .report("Protocol", FindingKind::UnsupportedProtocol, true);
                        }
                    }
                    "publickeyfile" => self.fields.key = (!text.is_empty()).then_some(text),
                    _ => unreachable!(),
                }
            }
            "portnumber" => {
                self.fields.port = reg_number(value)
                    .and_then(|n| u16::try_from(n).ok())
                    .filter(|n| *n > 0);
                if self.fields.port.is_none() {
                    self.fields.port = Some(0);
                    self.row
                        .report("PortNumber", FindingKind::InvalidField, true);
                }
            }
            "proxymethod" => {
                self.proxy_method = reg_number(value);
                if self.proxy_method.is_none() {
                    self.row
                        .report("ProxyMethod", FindingKind::InvalidField, true);
                }
            }
            "password" | "proxypassword" | "passphrase" | "proxyusername" => {
                self.row
                    .report("Credentials", FindingKind::CredentialIgnored, false)
            }
            "proxyhost" | "proxyport" | "proxytelnetcommand" | "proxycommand"
            | "proxylocalhost" => {
                // Default PuTTY exports may contain inactive proxy settings.
                self.proxy_fields = true;
                self.row
                    .report("Proxy settings", FindingKind::UnsupportedField, false);
            }
            "remotecommand" | "localcommand" | "portforwardings" => {
                if !reg_string(value).is_some_and(|s| s.is_empty()) {
                    self.row
                        .report("Command/forwarding", FindingKind::CommandIgnored, true);
                }
            }
            "hostkey" | "sshhostkeys" | "hostkeyalias" => {
                self.row
                    .report("HostTrust", FindingKind::TrustIgnored, false)
            }
            _ => self
                .row
                .report(field_name(&key), FindingKind::UnsupportedField, false),
        }
    }
    fn complete(mut self) -> PreviewRow {
        if !self.fields_seen.contains("protocol") {
            // Older exports omit a setting and rely on PuTTY's defaults.
            // Show the legacy SSH interpretation but require explicit review.
            self.fields.protocol = Some(Protocol::Ssh);
            self.row
                .report("Protocol", FindingKind::ContextNotEvaluated, true);
        }
        if !self.fields_seen.contains("portnumber") {
            self.row
                .report("PortNumber", FindingKind::ContextNotEvaluated, true);
        }
        if self.proxy_method.is_some_and(|n| n != 0)
            || self.proxy_method.is_none() && self.proxy_fields
        {
            self.row
                .report("ProxyMethod", FindingKind::RouteRequiresReview, true);
        }
        finish(self.row, self.fields, Vec::new())
    }
}

/// Explicit File > Export selection of PuTTY Sessions in Windows Registry
/// Editor v5 .reg format. No registry access, command execution or trust import.
pub(super) fn parse(content: &str, result: &mut Preview) -> Result<(), ImportError> {
    let mut lines = content.lines();
    if lines.by_ref().map(str::trim).find(|line| !line.is_empty())
        != Some("Windows Registry Editor Version 5.00")
    {
        return Err(ImportError::InvalidDocument);
    }
    let mut current: Option<RegistrySession> = None;
    const ROOT: &str = "hkey_current_user\\software\\simontatham\\putty\\sessions\\";
    for raw in lines {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            if let Some(previous) = current.take() {
                push_row(result, previous.complete())?;
            }
            let Some(path) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
                return Err(ImportError::InvalidDocument);
            };
            let path_lower = path.to_ascii_lowercase();
            if path_lower.starts_with(ROOT) {
                let name = &path[ROOT.len()..];
                if name.contains('\\') || name.is_empty() {
                    report(
                        &mut result.findings,
                        "Registry section",
                        FindingKind::UnsupportedField,
                        false,
                    );
                    continue;
                }
                let name = decode_session_name(name);
                if name
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case("Default Settings"))
                {
                    report(
                        &mut result.findings,
                        "Default Settings",
                        FindingKind::ContextNotEvaluated,
                        false,
                    );
                    continue;
                }
                current = Some(RegistrySession::new(name));
            } else {
                report(
                    &mut result.findings,
                    "Non-session registry section",
                    FindingKind::TrustIgnored,
                    false,
                );
            }
        } else if let Some(current) = current.as_mut() {
            current.take(line);
        } else {
            report(
                &mut result.findings,
                "Registry setting outside session",
                FindingKind::UnsupportedField,
                false,
            );
        }
    }
    if let Some(previous) = current {
        push_row(result, previous.complete())?;
    }
    Ok(())
}
