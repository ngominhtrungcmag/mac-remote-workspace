use std::collections::BTreeSet;
use workspace_core::mcp::{
    HostEnvironment, MAX_MCP_FRAME_BYTES, McpHostPolicy, McpHostSummary, McpServer,
};

fn sample_hosts() -> Vec<McpHostSummary> {
    vec![
        McpHostSummary {
            id: "dev-1".into(),
            name: "Dev API".into(),
            hostname: "10.0.0.10".into(),
            port: 22,
            environment: HostEnvironment::Development,
        },
        McpHostSummary {
            id: "prod-1".into(),
            name: "Prod DB".into(),
            hostname: "10.0.1.10".into(),
            port: 22,
            environment: HostEnvironment::Production,
        },
    ]
}

#[test]
fn default_deny_and_production_block_are_enforced() {
    let mut allowed = BTreeSet::new();
    allowed.insert("dev-1".into());
    allowed.insert("prod-1".into());
    let policy = McpHostPolicy {
        allowed_host_ids: allowed,
        allow_production: false,
    };
    let server = McpServer::new(policy, sample_hosts());

    let list_resp = server.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_hosts","arguments":{}}}"#);
    assert!(list_resp.contains("dev-1"));
    assert!(!list_resp.contains("prod-1"));

    let prod_resp = server.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"host_diagnostics","arguments":{"host_id":"prod-1"}}}"#);
    assert!(prod_resp.contains("\"error\""));
    assert!(prod_resp.contains("-32001"));
}

#[test]
fn write_and_exec_tools_are_rejected_and_frames_are_bounded() {
    let server = McpServer::new(McpHostPolicy::default(), sample_hosts());

    let exec_resp = server.handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"terminal_exec","arguments":{"host_id":"dev-1"}}}"#);
    assert!(exec_resp.contains("\"error\""));
    assert!(exec_resp.contains("disabled by policy"));

    let write_resp = server.handle_line(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"sftp_write","arguments":{"host_id":"dev-1"}}}"#);
    assert!(write_resp.contains("\"error\""));

    let oversized = "x".repeat(MAX_MCP_FRAME_BYTES + 1);
    let big_resp = server.handle_line(&oversized);
    assert!(big_resp.contains("-32600"));
}
