//! Read-only local MCP (Model Context Protocol) policy and JSON-RPC 2.0 handler.
//!
//! Security boundaries:
//! - Default-deny for all hosts; explicit per-host opt-in is required.
//! - Production hosts are unconditionally denied by default (`allow_production = false`).
//! - Write/exec tools (`terminal_exec`, `sftp_write`, `sftp_remove`, etc.) are never exposed
//!   and are explicitly rejected.
//! - Secrets, credentials, and trust decisions are never returned.

use std::collections::BTreeSet;

pub const MAX_MCP_FRAME_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostEnvironment {
    Development,
    Staging,
    Production,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct McpHostSummary {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub port: u16,
    pub environment: HostEnvironment,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct McpHostPolicy {
    pub allowed_host_ids: BTreeSet<String>,
    pub allow_production: bool,
}

impl Default for McpHostPolicy {
    fn default() -> Self {
        Self {
            allowed_host_ids: BTreeSet::new(),
            allow_production: false,
        }
    }
}

impl McpHostPolicy {
    pub fn is_host_allowed(&self, host: &McpHostSummary) -> bool {
        if host.environment == HostEnvironment::Production && !self.allow_production {
            return false;
        }
        self.allowed_host_ids.contains(&host.id)
    }
}

pub struct McpServer {
    policy: McpHostPolicy,
    hosts: Vec<McpHostSummary>,
}

impl McpServer {
    pub fn new(policy: McpHostPolicy, hosts: Vec<McpHostSummary>) -> Self {
        Self { policy, hosts }
    }

    pub fn handle_line(&self, line: &str) -> String {
        if line.len() > MAX_MCP_FRAME_BYTES {
            return json_error("null", -32600, "MCP frame exceeds 64 KiB limit.");
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return json_error("null", -32600, "Empty MCP request.");
        }
        let id = extract_json_id(trimmed).unwrap_or_else(|| "null".to_owned());
        let Some(method) = extract_json_string(trimmed, "method") else {
            return json_error(&id, -32600, "Missing JSON-RPC method.");
        };

        match method.as_str() {
            "initialize" => format!(
                r#"{{"jsonrpc":"2.0","id":{id},"result":{{"protocolVersion":"2024-11-05","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"remote-workspace-mcp","version":"0.1.0"}}}}}}"#
            ),
            "tools/list" => format!(
                r#"{{"jsonrpc":"2.0","id":{id},"result":{{"tools":[{{"name":"list_hosts","description":"List MCP-authorized hosts (read-only metadata, no secrets)."}},{{"name":"host_diagnostics","description":"Read-only diagnostics summary for an authorized host."}},{{"name":"tunnel_list","description":"List active loopback tunnels for an authorized host."}}]}}}}"#
            ),
            "tools/call" => self.handle_tool_call(&id, trimmed),
            _ => json_error(&id, -32601, "Method not found."),
        }
    }

    fn handle_tool_call(&self, id: &str, body: &str) -> String {
        let Some(tool_name) = extract_json_string(body, "name") else {
            return json_error(id, -32602, "Missing tool name.");
        };

        match tool_name.as_str() {
            "list_hosts" => {
                let mut items = Vec::new();
                for h in &self.hosts {
                    if self.policy.is_host_allowed(h) {
                        let env = match h.environment {
                            HostEnvironment::Development => "development",
                            HostEnvironment::Staging => "staging",
                            HostEnvironment::Production => "production",
                        };
                        items.push(format!(
                            r#"{{"id":"{}","name":"{}","hostname":"{}","port":{},"environment":"{}"}}"#,
                            escape_json(&h.id),
                            escape_json(&h.name),
                            escape_json(&h.hostname),
                            h.port,
                            env
                        ));
                    }
                }
                format!(
                    r#"{{"jsonrpc":"2.0","id":{id},"result":{{"content":[{{"type":"text","text":"[{}]"}}]}}}}"#,
                    items.join(",")
                )
            }
            "host_diagnostics" | "tunnel_list" => {
                let Some(host_id) = extract_json_string(body, "host_id") else {
                    return json_error(id, -32602, "Missing host_id argument.");
                };
                let Some(host) = self.hosts.iter().find(|h| h.id == host_id) else {
                    return json_error(id, -32001, "Host not found or not authorized.");
                };
                if !self.policy.is_host_allowed(host) {
                    return json_error(
                        id,
                        -32001,
                        "Host is not authorized for MCP access (or is Production).",
                    );
                }
                format!(
                    r#"{{"jsonrpc":"2.0","id":{id},"result":{{"content":[{{"type":"text","text":"{{\"host_id\":\"{}\",\"status\":\"ready\",\"secrets\":\"REDACTED\"}}"}}]}}}}"#,
                    escape_json(&host.id)
                )
            }
            "terminal_exec" | "sftp_write" | "sftp_remove" | "terminal_shell_open" => json_error(
                id,
                -32001,
                "Write and command-execution tools are disabled by policy.",
            ),
            _ => json_error(id, -32601, "Unknown tool."),
        }
    }
}

fn json_error(id: &str, code: i32, message: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":{code},"message":"{}"}}}}"#,
        escape_json(message)
    )
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let pattern = format!("\"{key}\"");
    let pos = json.find(&pattern)?;
    let rest = json[pos + pattern.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in rest.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => return Some(out),
            c => out.push(c),
        }
    }
    None
}

fn extract_json_id(json: &str) -> Option<String> {
    let pos = json.find("\"id\"")?;
    let rest = json[pos + 4..].trim_start().strip_prefix(':')?.trim_start();
    if let Some(s) = rest.strip_prefix('"') {
        let end = s.find('"')?;
        return Some(format!("\"{}\"", &s[..end]));
    }
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '-')
        .unwrap_or(rest.len());
    if end == 0 {
        None
    } else {
        Some(rest[..end].to_owned())
    }
}
