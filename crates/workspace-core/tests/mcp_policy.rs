use std::collections::BTreeSet;
use workspace_core::mcp::{
    HostEnvironment, MAX_MCP_FRAME_BYTES, McpHostPolicy, McpHostSummary, McpServer,
};

fn sample_hosts() -> Vec<McpHostSummary> {
    vec![
        McpHostSummary {
            id: "dev-1".into(),
            name: "Dev API".into(),
            hostname: "192.0.2.10".into(),
            port: 22,
            environment: HostEnvironment::Development,
        },
        McpHostSummary {
            id: "prod-1".into(),
            name: "Prod DB".into(),
            hostname: "198.51.100.10".into(),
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

fn response(server: &McpServer, request: &str) -> serde_json::Value {
    let line = server.handle_line(request);
    assert!(line.len() <= MAX_MCP_FRAME_BYTES, "oversized response");
    serde_json::from_str(&line).expect("valid outer JSON")
}

fn authorized(hosts: Vec<McpHostSummary>) -> McpServer {
    let policy = McpHostPolicy {
        allowed_host_ids: hosts.iter().map(|host| host.id.clone()).collect(),
        allow_production: false,
    };
    McpServer::new(policy, hosts)
}

const LIST: &str = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_hosts","arguments":{}}}"#;

#[test]
fn list_roundtrips_nested_text_host_fields_and_escaped_id() {
    let mut hosts = sample_hosts();
    hosts[0].name = "synthetic \"quoted\" \\ label\n\t\u{0001} tiếng Việt".into();
    let server = authorized(hosts.clone());
    let request = LIST.replace("\"id\":1", r#""id":"id\"\\\n\u0031""#);
    let reply = response(&server, &request);
    assert_eq!(reply["id"], "id\"\\\n1");
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    let rows: serde_json::Value = serde_json::from_str(text).expect("valid inner JSON");
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["name"], hosts[0].name);
    assert_eq!(rows[0]["id"], "dev-1");
    assert_eq!(rows[0]["environment"], "development");
    assert_eq!(rows[0].as_object().unwrap().len(), 5);
}

#[test]
fn strictly_rejects_duplicate_nested_wrong_shape_or_trailing_fields() {
    let server = authorized(sample_hosts());
    for request in [
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","method":"tools/call"}"#,
        r#"{"jsonrpc":"2.0","id":1,"id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_hosts","name":"host_diagnostics","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"host_diagnostics","arguments":{"host_id":"dev-1","host_id":"prod-1"}}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_hosts","arguments":{"nested":{"host_id":"dev-1"}}}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"host_diagnostics","host_id":"dev-1","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":1,"params":{"method":"tools/list"}}"#,
        r#"{"jsonrpc":"1.0","id":1,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":1.5,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":true,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":{},"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":null}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":[]}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"} trailing"#,
        r#"[{"jsonrpc":"2.0","id":1,"method":"tools/list"}]"#,
        r#"["2.0",1,"tools/list",{}]"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_hosts","arguments":[]}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"host_diagnostics","arguments":["dev-1"]}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":[],"clientInfo":{"name":"fixture","version":"1"}}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":["fixture","1"]}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","extra":true}"#,
    ] {
        let reply = response(&server, request);
        assert!(
            reply["error"].is_object(),
            "accepted malformed request: {request}"
        );
        assert!(reply.get("result").is_none());
    }
}

#[test]
fn null_integer_and_notifications_have_exact_id_semantics() {
    let server = authorized(sample_hosts());
    let reply = response(&server, &LIST.replace("\"id\":1", "\"id\":null"));
    assert!(reply["id"].is_null() && reply["result"].is_object());
    let reply = response(
        &server,
        &LIST.replace("\"id\":1", "\"id\":18446744073709551615"),
    );
    assert_eq!(reply["id"].as_u64(), Some(u64::MAX));
    let reply = response(&server, &LIST.replace("\"id\":1", "\"id\":-17"));
    assert_eq!(reply["id"].as_i64(), Some(-17));
    assert_eq!(
        server.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
        ""
    );
}

#[test]
fn exact_host_scope_and_ambiguous_id_fail_closed() {
    let mut hosts = sample_hosts();
    let server = authorized(hosts.clone());
    let call = |id: &str| {
        serde_json::json!({
            "jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"host_diagnostics","arguments":{"host_id":id}}
        })
        .to_string()
    };
    for id in ["DEV-1", "dev", "dev-1 ", "prod-1", "not-found"] {
        let reply = response(&server, &call(id));
        assert_eq!(reply["error"]["code"], -32001);
    }
    let reply = response(&server, &call("dev-1"));
    let metadata: serde_json::Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(metadata["status"], "unavailable");
    hosts[1].id = "dev-1".into();
    let server = authorized(hosts);
    assert_eq!(response(&server, &call("dev-1"))["error"]["code"], -32001);
    assert_eq!(response(&server, LIST)["error"]["code"], -32002);
}

#[test]
fn list_caps_count_fields_and_escaped_response_size() {
    let make = |count: usize, name: &str| {
        let hosts = (0..count)
            .map(|i| McpHostSummary {
                id: format!("fixture-{i}"),
                name: name.into(),
                hostname: "192.0.2.10".into(),
                port: 22,
                environment: HostEnvironment::Development,
            })
            .collect();
        authorized(hosts)
    };
    assert_eq!(
        response(&make(101, "fixture"), LIST)["error"]["code"],
        -32002
    );
    assert_eq!(
        response(&make(1, &"x".repeat(513)), LIST)["error"]["code"],
        -32002
    );
    assert_eq!(
        response(&make(100, &"\\\"".repeat(256)), LIST)["error"]["code"],
        -32002
    );
    assert!(response(&make(100, "fixture"), LIST)["result"].is_object());
    let huge_id = serde_json::json!({"jsonrpc":"2.0","id":"x".repeat(257),"method":"tools/list"});
    assert_eq!(
        response(&make(1, "fixture"), &huge_id.to_string())["error"]["code"],
        -32600
    );
}

#[test]
fn tools_list_is_read_only_and_initialize_uses_typed_params() {
    let server = McpServer::new(McpHostPolicy::default(), sample_hosts());
    let reply = response(&server, r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
    let tools = reply["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[0]["name"], "list_hosts");
    assert!(
        tools
            .iter()
            .all(|t| t["inputSchema"]["additionalProperties"] == false)
    );
    let reply = response(
        &server,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}"#,
    );
    assert_eq!(reply["result"]["protocolVersion"], "2024-11-05");
    let reply = response(
        &server,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"fixture","name":"duplicate","version":"1"}}}"#,
    );
    assert_eq!(reply["error"]["code"], -32602);
    let reply = response(&server, LIST);
    assert_eq!(reply["result"]["content"][0]["text"], "[]");
}

#[test]
fn malformed_json_and_invalid_envelope_have_distinct_codes() {
    let server = authorized(sample_hosts());
    for line in [
        "",
        "not-json",
        "{",
        r#"{"jsonrpc":"2.0","method":"tools/list"} trailing"#,
    ] {
        let reply = response(&server, line);
        assert_eq!(reply["error"]["code"], -32700);
        assert!(reply["id"].is_null());
    }
    for line in ["null", "true", "[]", "{}"] {
        let reply = response(&server, line);
        assert_eq!(reply["error"]["code"], -32600);
        assert!(reply["id"].is_null());
    }
}
