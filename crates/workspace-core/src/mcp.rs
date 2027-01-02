//! Unlaunched read-only MCP policy and bounded JSON-RPC message helper.
//!
//! Explicit per-host opt-in is required. Production is denied by default.
//! No transport, credentials, execution, writes, or live diagnostics are attached.

use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Value, json, value::RawValue};
use std::collections::BTreeSet;

pub const MAX_MCP_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_MCP_HOSTS: usize = 100;
const MAX_ID_BYTES: usize = 256;
const MAX_METADATA_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HostEnvironment {
    Development,
    Staging,
    Production,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct McpHostSummary {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub port: u16,
    pub environment: HostEnvironment,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct McpHostPolicy {
    pub allowed_host_ids: BTreeSet<String>,
    pub allow_production: bool,
}

impl McpHostPolicy {
    pub fn is_host_allowed(&self, host: &McpHostSummary) -> bool {
        if host.environment == HostEnvironment::Production && !self.allow_production {
            return false;
        }
        self.allowed_host_ids.contains(&host.id)
    }
}

// Explicit null is a response ID; absent ID denotes a notification. Floats,
// objects, booleans and arrays are not accepted as IDs.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(untagged)]
enum RequestId {
    #[default]
    #[serde(skip)]
    Missing,
    Null,
    Signed(i64),
    Unsigned(u64),
    String(String),
}

impl RequestId {
    fn valid(&self) -> bool {
        !matches!(self, Self::String(id) if id.len() > MAX_ID_BYTES)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    jsonrpc: String,
    #[serde(default)]
    id: RequestId,
    method: String,
    // Keep raw JSON until typed method-specific decoding. Decoding to Value
    // first would silently discard duplicate keys.
    #[serde(default, deserialize_with = "present_params")]
    params: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolCall {
    name: String,
    arguments: Box<RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostArgs {
    host_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyArgs {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClientInfo {
    name: String,
    version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InitializeArgs {
    protocol_version: String,
    capabilities: Box<RawValue>,
    client_info: Box<RawValue>,
}

pub struct McpServer {
    policy: McpHostPolicy,
    hosts: Vec<McpHostSummary>,
}

fn present_params<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Box<RawValue>>, D::Error> {
    Box::<RawValue>::deserialize(deserializer).map(Some)
}

fn parse<T: DeserializeOwned>(body: &RawValue) -> Option<T> {
    // Struct deserialization also accepts positional JSON arrays; reject them.
    if !body.get().trim_start().starts_with('{') {
        return None;
    }
    serde_json::from_str(body.get()).ok()
}

fn valid_metadata(host: &McpHostSummary) -> bool {
    !host.id.is_empty()
        && host.id.len() <= MAX_ID_BYTES
        && host.name.len() <= MAX_METADATA_BYTES
        && host.hostname.len() <= MAX_METADATA_BYTES
        && host.port != 0
}

impl McpServer {
    pub fn new(policy: McpHostPolicy, hosts: Vec<McpHostSummary>) -> Self {
        Self { policy, hosts }
    }

    /// Process one JSON object. A valid notification produces no response.
    /// No messages trigger any I/O; the caller owns the bounded frame transport.
    pub fn handle_line(&self, line: &str) -> String {
        if line.len() > MAX_MCP_FRAME_BYTES {
            return json_error(&RequestId::Null, -32600, "MCP frame exceeds 64 KiB limit.");
        }
        let raw: &RawValue = match serde_json::from_str(line) {
            Ok(raw) => raw,
            Err(_) => return json_error(&RequestId::Null, -32700, "Invalid JSON."),
        };
        let Some(request) = parse::<Request>(raw) else {
            return json_error(&RequestId::Null, -32600, "Invalid JSON-RPC request.");
        };
        if request.jsonrpc != "2.0" || request.method.is_empty() || !request.id.valid() {
            return json_error(&RequestId::Null, -32600, "Invalid JSON-RPC request.");
        }
        if matches!(request.id, RequestId::Missing) {
            return String::new();
        }
        let id = &request.id;
        let params = request.params.as_deref();
        match request.method.as_str() {
            "initialize" => {
                // The policy helper supports the original protocol version and
                // the empty capabilities subset only. No transport/session is enabled.
                let Some(args) = params.and_then(parse::<InitializeArgs>) else {
                    return invalid_params(id);
                };
                let Some(client) = parse::<ClientInfo>(&args.client_info) else {
                    return invalid_params(id);
                };
                if args.protocol_version != "2024-11-05"
                    || parse::<EmptyArgs>(&args.capabilities).is_none()
                    || client.name.is_empty()
                    || client.version.is_empty()
                {
                    return invalid_params(id);
                }
                json_result(
                    id,
                    json!({
                        "protocolVersion": "2024-11-05",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "remote-workspace-mcp", "version": "0.1.0"}
                    }),
                )
            }
            "tools/list" => {
                if params.is_some_and(|p| parse::<EmptyArgs>(p).is_none()) {
                    return invalid_params(id);
                }
                json_result(
                    id,
                    json!({"tools": [
                        {"name":"list_hosts","description":"List explicitly authorized host metadata only.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
                        {"name":"host_diagnostics","description":"Reports that live diagnostics are not attached for an authorized host.","inputSchema":host_schema()},
                        {"name":"tunnel_list","description":"Reports that live tunnel data is not attached for an authorized host.","inputSchema":host_schema()}
                    ]}),
                )
            }
            "tools/call" => match params.and_then(parse::<ToolCall>) {
                Some(call) => self.handle_tool_call(id, call),
                None => invalid_params(id),
            },
            _ => json_error(id, -32601, "Method not found."),
        }
    }

    fn allowed_unique_host(&self, host_id: &str) -> Option<&McpHostSummary> {
        let mut matches = self.hosts.iter().filter(|host| host.id == host_id);
        let host = matches.next()?;
        if matches.next().is_some() || !self.policy.is_host_allowed(host) || !valid_metadata(host) {
            return None;
        }
        Some(host)
    }

    fn handle_tool_call(&self, id: &RequestId, call: ToolCall) -> String {
        match call.name.as_str() {
            "list_hosts" => {
                if parse::<EmptyArgs>(&call.arguments).is_none() {
                    return invalid_params(id);
                }
                let mut items = Vec::new();
                for host in self
                    .hosts
                    .iter()
                    .filter(|host| self.policy.is_host_allowed(host))
                {
                    if items.len() == MAX_MCP_HOSTS || self.allowed_unique_host(&host.id).is_none()
                    {
                        return json_error(
                            id,
                            -32002,
                            "Authorized host metadata exceeds limits or is ambiguous.",
                        );
                    }
                    items.push(host);
                }
                text_result(id, &items)
            }
            "host_diagnostics" | "tunnel_list" => {
                let Some(args) = parse::<HostArgs>(&call.arguments) else {
                    return invalid_params(id);
                };
                let Some(host) = self.allowed_unique_host(&args.host_id) else {
                    return json_error(id, -32001, "Host not found or not authorized.");
                };
                // Do not invent a live status or tunnel list; only metadata is connected.
                text_result(
                    id,
                    &json!({"host_id":host.id,"status":"unavailable","reason":"Live data is not attached."}),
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

fn host_schema() -> Value {
    json!({"type":"object","properties":{"host_id":{"type":"string","maxLength":MAX_ID_BYTES}},"required":["host_id"],"additionalProperties":false})
}

fn invalid_params(id: &RequestId) -> String {
    json_error(id, -32602, "Invalid tool or method parameters.")
}

fn json_error(id: &RequestId, code: i32, message: &str) -> String {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}).to_string()
}

fn json_result(id: &RequestId, result: Value) -> String {
    let response = json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
    if response.len() > MAX_MCP_FRAME_BYTES {
        json_error(id, -32002, "MCP result exceeds 64 KiB limit.")
    } else {
        response
    }
}

fn text_result(id: &RequestId, result: &impl Serialize) -> String {
    match serde_json::to_string(result) {
        Ok(text) if text.len() <= MAX_MCP_FRAME_BYTES => {
            json_result(id, json!({"content":[{"type":"text","text":text}]}))
        }
        _ => json_error(id, -32002, "MCP result exceeds 64 KiB limit."),
    }
}
