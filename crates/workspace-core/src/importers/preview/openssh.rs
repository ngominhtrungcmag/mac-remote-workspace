//! Explicit-host static OpenSSH metadata subset.
use super::{
    Fields, FindingKind, ImportError, MAX_TEXT, Preview, Protocol, field_name, finish, push_row,
    report, row, text_value,
};
use super::{Finding, MAX_ROWS};
use crate::ssh_config;
use std::collections::HashSet;

pub(super) fn directive(raw: &str) -> Option<(&str, &str)> {
    let line = raw.split('#').next()?.trim();
    if line.is_empty() {
        return None;
    }
    let (key, value) = line
        .split_once(|c: char| c.is_ascii_whitespace() || c == '=')
        .unwrap_or((line, ""));
    Some((key, value.trim().trim_start_matches('=').trim()))
}

/// Static, explicit-host subset. Shared/wildcard rules and Includes/Match
/// require review; they are never evaluated by invoking ssh or opening a file.
pub(super) fn parse(content: &str, result: &mut Preview) -> Result<(), ImportError> {
    let mut blocks: Vec<(String, String, Vec<Finding>)> = Vec::new();
    let mut context = false;
    let mut in_shared = true;
    let mut alias_count = 0usize;
    for raw in content.lines() {
        let Some((key, value)) = directive(raw) else {
            continue;
        };
        let key = key.to_ascii_lowercase();
        if key == "host" {
            in_shared = value.is_empty()
                || value
                    .split_whitespace()
                    .any(|s| s.contains(['*', '?', '!']));
            context |= in_shared;
            if !in_shared {
                let count = value.split_whitespace().count();
                if count > 64 {
                    return Err(ImportError::TooManyRows);
                }
                alias_count += count;
                if alias_count > MAX_ROWS {
                    return Err(ImportError::TooManyRows);
                }
                blocks.push((value.to_owned(), format!("{raw}\n"), Vec::new()));
            }
            continue;
        }
        if matches!(key.as_str(), "match" | "include") {
            context = true;
            if key == "match" {
                in_shared = true;
            }
        }
        if in_shared {
            context = true;
            continue;
        }
        let Some((_, text, findings)) = blocks.last_mut() else {
            continue;
        };
        text.push_str(raw);
        text.push('\n');
        match key.as_str() {
            "hostname" | "port" | "user" | "proxyjump" | "identityfile" => {}
            "proxycommand" | "localcommand" | "remotecommand" | "permitlocalcommand"
                if !value.eq_ignore_ascii_case("none") =>
            {
                report(findings, "Command", FindingKind::CommandIgnored, true)
            }
            "stricthostkeychecking"
            | "userknownhostsfile"
            | "globalknownhostsfile"
            | "hostkeyalias" => report(findings, "HostTrust", FindingKind::TrustIgnored, false),
            _ if key.contains("password") || key.contains("passphrase") => report(
                findings,
                "Credentials",
                FindingKind::CredentialIgnored,
                false,
            ),
            "include" | "match" => report(
                findings,
                "Shared rules",
                FindingKind::ContextNotEvaluated,
                true,
            ),
            _ => report(
                findings,
                field_name(&key),
                FindingKind::UnsupportedField,
                key.starts_with("proxy") || key.starts_with("canonicalize"),
            ),
        }
    }
    if context {
        report(
            &mut result.findings,
            "Shared rules",
            FindingKind::ContextNotEvaluated,
            true,
        );
    }
    let mut valid = String::new();
    let mut entries = Vec::new();
    let mut broken = false;
    let mut aliases = HashSet::new();
    let mut repeated = HashSet::new();
    for (_, text, _) in &blocks {
        match ssh_config::parse_config(text) {
            Ok(parsed) => {
                for entry in &parsed {
                    if !aliases.insert(entry.host.clone()) {
                        repeated.insert(entry.host.clone());
                    }
                }
                valid.push_str(text);
                entries.push(Some(parsed.len()));
            }
            Err(_) => {
                broken = true;
                entries.push(None);
            }
        }
    }
    let all = ssh_config::parse_config(&valid).map_err(|_| ImportError::InvalidDocument)?;
    let mut all = all.into_iter();
    for ((name, _, findings), count) in blocks.into_iter().zip(entries) {
        let Some(count) = count else {
            let mut row = row(text_value(&name, MAX_TEXT));
            row.findings.extend(findings);
            row.report("SSH host", FindingKind::InvalidRecord, true);
            push_row(result, row)?;
            continue;
        };
        for entry in all.by_ref().take(count) {
            let mut row = row(text_value(&entry.host, MAX_TEXT));
            row.findings.extend(findings.clone());
            if context || repeated.contains(&entry.host) {
                row.report("Effective config", FindingKind::ContextNotEvaluated, true);
            }
            if (broken || !repeated.is_empty()) && entry.proxy_jump.is_some() {
                row.report("ProxyJump", FindingKind::RouteRequiresReview, true);
            }
            if let Some(warning) = entry.warning {
                use ssh_config::ImportWarning::*;
                match warning {
                    ProxyCommand => row.report("ProxyCommand", FindingKind::CommandIgnored, true),
                    ProxySyntax | ProxyAlias => {
                        row.report("ProxyJump", FindingKind::RouteRequiresReview, true)
                    }
                    IdentityPath | MultipleIdentityFiles => row.report(
                        "IdentityFile",
                        FindingKind::KeyReferenceRequiresReview,
                        true,
                    ),
                    Context => {
                        row.report("Effective config", FindingKind::ContextNotEvaluated, true)
                    }
                }
            }
            let fields = Fields {
                protocol: Some(Protocol::Ssh),
                host: Some(entry.hostname),
                port: Some(entry.port),
                account: entry.user,
                jump: entry.proxy_jump,
                key: entry.identity_file,
                ..Default::default()
            };
            push_row(result, finish(row, fields, Vec::new()))?;
        }
    }
    Ok(())
}
