//! Metadata-only projection of the existing explicit MobaXterm bookmark layouts.
use super::{
    Fields, FindingKind, ImportError, MAX_GROUP_DEPTH, MAX_TEXT, Preview, Protocol, finish,
    push_row, report, row, text_value,
};

pub(super) fn parse(content: &str, result: &mut Preview) -> Result<(), ImportError> {
    let mut in_bookmarks = false;
    let mut groups = Vec::new();
    let mut group_valid = true;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_bookmarks = section == "Bookmarks"
                || section
                    .strip_prefix("Bookmarks_")
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
            groups.clear();
            group_valid = true;
            continue;
        }
        if !in_bookmarks {
            continue;
        }
        let Some((name, raw)) = line.split_once('=') else {
            let mut bad = row(None);
            bad.report("Bookmark", FindingKind::InvalidRecord, true);
            push_row(result, bad)?;
            continue;
        };
        match name.trim() {
            "ImgNum" => {
                report(
                    &mut result.findings,
                    "ImgNum",
                    FindingKind::UnsupportedField,
                    false,
                );
                continue;
            }
            "SubRep" => {
                let parts: Vec<_> = raw.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
                if parts.len() > MAX_GROUP_DEPTH {
                    return Err(ImportError::TooDeep);
                }
                let parsed: Option<Vec<_>> =
                    parts.into_iter().map(|s| text_value(s, MAX_TEXT)).collect();
                if let Some(parsed) = parsed {
                    groups = parsed;
                    group_valid = true;
                } else {
                    group_valid = false;
                    groups.clear();
                }
                continue;
            }
            _ => {}
        }
        let mut row = row(text_value(name.trim(), MAX_TEXT));
        if !group_valid {
            row.report("SubRep", FindingKind::InvalidField, true);
        }
        let (protocol, tail) = if let Some(tail) = raw.strip_prefix("#109#") {
            (Protocol::Ssh, tail)
        } else if let Some(tail) = raw.strip_prefix("#91#") {
            (Protocol::Rdp, tail)
        } else {
            row.report("Protocol", FindingKind::UnsupportedProtocol, true);
            push_row(result, row)?;
            continue;
        };
        // The existing documented subset is 0%host%port%user%. The opaque tail
        // may hold gateway, credential and application data; do not interpret
        // or copy it. Route review is required before creating a direct host.
        let mut fields = tail.splitn(5, '%');
        let kind = fields.next();
        let host = fields.next();
        let port_raw = fields.next();
        let user = fields.next();
        let opaque = fields.next();
        if kind != Some("0") || host.is_none() || port_raw.is_none() {
            row.report("Bookmark", FindingKind::InvalidRecord, true);
        }
        let port = port_raw
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|p| *p > 0);
        if port.is_none() {
            row.report("Port", FindingKind::InvalidField, true);
        }
        if opaque.is_some_and(|s| !s.trim_matches('%').is_empty()) {
            row.report(
                "Opaque bookmark settings",
                FindingKind::CredentialIgnored,
                false,
            );
            row.report(
                "Bookmark route/settings",
                FindingKind::ContextNotEvaluated,
                true,
            );
        }
        push_row(
            result,
            finish(
                row,
                Fields {
                    protocol: Some(protocol),
                    host: host.map(str::to_owned),
                    port,
                    account: user.filter(|s| !s.is_empty()).map(str::to_owned),
                    ..Default::default()
                },
                groups.clone(),
            ),
        )?;
    }
    Ok(())
}
