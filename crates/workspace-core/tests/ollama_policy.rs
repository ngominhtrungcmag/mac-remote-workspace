use serde_json::{Value, json};
use workspace_core::ai::{
    ContextLimits, LocalOllamaConfig, LocalOllamaUsage, MAX_AI_FRAME_BYTES,
    MAX_OLLAMA_OUTPUT_TOKENS,
};

fn config() -> LocalOllamaConfig {
    LocalOllamaConfig::new("localhost", 11434, "llama3.2").unwrap()
}

fn reply(text: &str) -> String {
    json!({"model":"llama3.2", "done":true, "response":text}).to_string()
}

fn preview(body: &str) -> Result<String, &'static str> {
    LocalOllamaConfig::parse_generate_response(body)
}

#[test]
fn endpoints_are_pinned_numeric_loopback_not_resolved_or_mutable() {
    for (host, expected) in [
        ("localhost", "127.0.0.1:11434"),
        ("LOCALHOST", "127.0.0.1:11434"),
        ("127.0.0.1", "127.0.0.1:11434"),
        ("::1", "[::1]:11434"),
    ] {
        let local = LocalOllamaConfig::new(host, 11434, "llama3.2").unwrap();
        assert_eq!(local.endpoint().to_string(), expected);
        assert!(local.endpoint().ip().is_loopback());
        assert!(!local.capabilities().can_execute_commands());
    }
    for host in [
        "",
        "0.0.0.0",
        "::",
        "192.0.2.1",
        "localhost.example.test",
        "localhost.",
        "127.0.0.1.example.test",
        "127.0.0.2",
        "127.1",
        "[::1]",
        "http://127.0.0.1",
        "127.0.0.1:11434",
        "127.0.0.1@example.test",
        "::1%eth0",
    ] {
        assert!(LocalOllamaConfig::new(host, 11434, "llama3.2").is_err());
    }
    assert!(LocalOllamaConfig::new("127.0.0.1", 0, "llama3.2").is_err());
}

#[test]
fn model_names_are_bounded_conservative_and_declared_cloud_names_refused() {
    let local = LocalOllamaConfig::new("localhost", 11434, "fixture/model:4b").unwrap();
    assert_eq!(local.model(), "fixture/model:4b");
    for name in [
        "",
        "name with spaces",
        "name\n",
        "fixture:cloud",
        "fixture:4b-CLOUD",
        "http://example.test/model",
        "model?x=y",
        "user@domain",
        "fixture//model",
        "/fixture",
        "fixture/../model",
        "fixture:",
        "fixture:tag:other",
        ".private",
        "fixture\\model",
        "sk-SYNTHETIC_CANARY",
    ] {
        assert!(LocalOllamaConfig::new("127.0.0.1", 11434, name).is_err());
    }
    assert!(LocalOllamaConfig::new("localhost", 11434, &"aa.".repeat(43)).is_err());
    assert!(!format!("{local:?}").contains("fixture/model"));
}

#[test]
fn serde_request_roundtrips_unicode_and_escapes_and_never_includes_context_history() {
    let local = config();
    let text = "Xin chào \"SSH\" \\ ghi chú\n\tđường dẫn.";
    let payload = local.build_generate_payload(text).unwrap();
    let value: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(value["model"], "llama3.2");
    assert_eq!(value["prompt"], text);
    assert_eq!(value["stream"], false);
    assert_eq!(value["think"], false);
    assert_eq!(value["logprobs"], false);
    assert_eq!(value["options"]["num_predict"], MAX_OLLAMA_OUTPUT_TOKENS);
    assert!(value.get("context").is_none());
    assert!(value.get("messages").is_none());
}

#[test]
fn strict_terminal_reply_preserves_utf8_and_json_escaped_text() {
    let raw = r#"{"model":"llama3.2","response":"Xin ch\u00e0o \ud83d\ude00 \"SSH\" \\path\n\twell.","done":true,"done_reason":"stop","created_at":"2027-01-02T10:00:00Z","total_duration":10,"load_duration":2,"prompt_eval_count":7,"prompt_eval_cached_count":2,"prompt_eval_duration":3,"eval_count":9,"eval_duration":4,"context":[42,123]}"#;
    let local = config();
    let parsed = local.parse_reply(raw, ContextLimits::default()).unwrap();
    assert_eq!(parsed.text(), "Xin chào 😀 \"SSH\" \\path\n\twell.");
    assert_eq!(
        parsed.usage(),
        LocalOllamaUsage {
            input_tokens: Some(7),
            cached_input_tokens: Some(2),
            output_tokens: Some(9),
        }
    );
    assert!(!format!("{parsed:?}").contains("Xin chào"));
    assert_eq!(preview(raw).unwrap(), parsed.text());
}

#[test]
fn malformed_duplicate_nested_positional_or_incomplete_frames_fail_closed() {
    for body in [
        r#"{"model":"llama3.2","response":"ok","done":true} trailing"#,
        r#"{"model":"llama3.2","response":"ok","done":true}{"done":true}"#,
        r#"{"wrapper":{"model":"llama3.2","response":"ok","done":true}}"#,
        r#"["llama3.2","ok",true]"#,
        r#"{"model":"llama3.2","response":"a","response":"b","done":true}"#,
        r#"{"model":"llama3.2","response":"ok","done":true,"done":false}"#,
        r#"{"model":"llama3.2","response":"ok","done":true,"eval_count":null,"eval_count":1}"#,
        r#"{"model":"llama3.2","response":"ok","done":true,"unexpected":1}"#,
        r#"{"model":"llama3.2","response":"ok"}"#,
        r#"{"model":"llama3.2","response":"ok","done":false}"#,
        r#"{"model":"llama3.2","response":"ok","done":true,"done_reason":"length"}"#,
        r#"{"model":"llama3.2","response":"ok","done":"true"}"#,
        r#"{"model":"llama3.2","response":42,"done":true}"#,
        r#"{"response":"ok","done":true}"#,
        r#"{"model":"llama3.2","response":"\ud800","done":true}"#,
        r#"{"model":"llama3.2","response":"\x42","done":true}"#,
        r#"{"model":"llama3.2","response":"ok","done":true,"context":["not a number"]}"#,
        r#"{"error":"SYNTHETIC_CANARY"}"#,
    ] {
        let err = preview(body).expect_err("invalid frame");
        assert!(!err.contains("SYNTHETIC_CANARY"));
    }
}

#[test]
fn response_model_must_match_selection_without_silent_fallback() {
    let local = config();
    let same_alias = r#"{"model":"llama3.2:latest","response":"ok","done":true}"#;
    assert!(
        local
            .parse_reply(same_alias, ContextLimits::default())
            .is_ok()
    );
    for model in ["other-model", "llama3.2:other", "llama3.2:cloud"] {
        let body = json!({"model": model, "response": "ok", "done": true}).to_string();
        assert!(local.parse_reply(&body, ContextLimits::default()).is_err());
    }
}

#[test]
fn request_and_decoded_output_bytes_have_independent_hard_caps() {
    let local = config();
    let limits = ContextLimits {
        max_input_bytes: 8,
        max_output_bytes: 6,
    };
    let input = "éééé";
    assert_eq!(input.len(), 8);
    assert!(
        local
            .build_generate_payload_with_limits(input, limits)
            .is_ok()
    );
    assert!(
        local
            .build_generate_payload_with_limits("ééééé", limits)
            .is_err()
    );
    assert!(local.parse_reply(&reply("ééé"), limits).is_ok());
    assert!(local.parse_reply(&reply("éééé"), limits).is_err());

    // JSON-escaped code points are measured after decoding, not as wire hex.
    assert!(
        local
            .parse_reply(
                r#"{"model":"llama3.2","response":"\u00e9\u00e9\u00e9","done":true}"#,
                limits,
            )
            .is_ok()
    );
    let default = ContextLimits::default();
    let too_big_input = "a ".repeat(default.max_input_bytes / 2 + 1);
    let too_big_output = "é".repeat(default.max_output_bytes / 2 + 1);
    assert!(local.build_generate_payload(&too_big_input).is_err());
    assert!(preview(&reply(&too_big_output)).is_err());
    let oversized_frame = " ".repeat(MAX_AI_FRAME_BYTES + 1);
    assert!(preview(&oversized_frame).is_err());
    for invalid in [
        ContextLimits {
            max_input_bytes: 0,
            ..default
        },
        ContextLimits {
            max_output_bytes: 0,
            ..default
        },
        ContextLimits {
            max_input_bytes: default.max_input_bytes + 1,
            ..default
        },
        ContextLimits {
            max_output_bytes: default.max_output_bytes + 1,
            ..default
        },
    ] {
        assert!(
            local
                .build_generate_payload_with_limits("ok", invalid)
                .is_err()
        );
        assert!(local.parse_reply(&reply("ok"), invalid).is_err());
    }
}

#[test]
fn suspicious_sources_and_provider_output_are_rejected_with_no_canary_in_errors() {
    let local = config();
    for value in [
        "-----BEGIN PRIVATE KEY-----\nSYNTHETIC_CANARY\n-----END PRIVATE KEY-----",
        "ghp_SYNTHETIC_CANARY",
        "sk-SYNTHETIC_CANARY",
        "https://user:SYNTHETIC_CANARY@example.test",
        "Authorization: Bearer SYNTHETIC_CANARY",
        "Login: SYNTHETIC_CANARY",
        "verification code: SYNTHETIC_CANARY",
        "ssh-ed25519 SYNTHETIC_CANARY",
        "password = SYNTHETIC_CANARY",
        "SYNTHETIC_CANARY\x1b[0m",
        "SYNTHETIC_CANARY\rhidden",
        "SYNTHETIC_CANARY\u{202e}",
        "SYNTHETIC_CANARY\0",
    ] {
        let request_err = local.build_generate_payload(value).unwrap_err();
        let response_err = preview(&reply(value)).unwrap_err();
        assert!(!request_err.contains("SYNTHETIC_CANARY"));
        assert!(!response_err.contains("SYNTHETIC_CANARY"));
    }
    // Validate semantic decoded content; escaping cannot hide known markers.
    assert!(
        preview(r#"{"model":"llama3.2","response":"pass\u0077ord=SYNTHETIC_CANARY","done":true}"#)
            .is_err()
    );
    assert!(
        preview(r#"{"model":"llama3.2","response":"gh\u0070_SYNTHETIC_CANARY","done":true}"#)
            .is_err()
    );
    assert!(local.build_generate_payload(" \t\n").is_err());
    assert!(preview(&reply(" \t\n")).is_err());
}

#[test]
fn absent_usage_stays_unknown_and_no_context_or_thinking_is_reused() {
    let local = config();
    let plain = local
        .parse_reply(&reply("ok"), ContextLimits::default())
        .unwrap();
    assert_eq!(plain.usage(), LocalOllamaUsage::default());
    let zero = local
        .parse_reply(
            r#"{"model":"llama3.2","response":"ok","done":true,"eval_count":0}"#,
            ContextLimits::default(),
        )
        .unwrap();
    assert_eq!(zero.usage().output_tokens, Some(0));
    assert_eq!(zero.usage().input_tokens, None);
    for raw in [
        r#"{"model":"llama3.2","response":"ok","done":true,"thinking":"SYNTHETIC_CANARY"}"#,
        r#"{"model":"llama3.2","response":"ok","done":true,"logprobs":[]}"#,
        r#"{"model":"llama3.2","response":"ok","done":true,"prompt_eval_count":3,"prompt_eval_cached_count":4}"#,
        r#"{"model":"llama3.2","response":"ok","done":true,"eval_count":-1}"#,
        r#"{"model":"llama3.2","response":"ok","done":true,"eval_count":1.5}"#,
    ] {
        assert!(preview(raw).is_err());
    }
    let token_overrun = json!({"model":"llama3.2","response":"ok","done":true,
        "eval_count":MAX_OLLAMA_OUTPUT_TOKENS+1})
    .to_string();
    assert!(preview(&token_overrun).is_err());
    let context_overrun = json!({"model":"llama3.2","response":"ok","done":true,
        "context":vec![1;4097]})
    .to_string();
    assert!(preview(&context_overrun).is_err());
}

#[test]
fn typed_draft_context_and_inspection_validation_remain_mandatory() {
    use workspace_core::ai::{AiContext, AiRequest, AiResponse, AiTask};
    let local = config();
    let request = AiRequest::new(
        AiTask::DraftCommand,
        AiContext::CommandRequest("Show disk free space".into()),
        ContextLimits::default(),
    )
    .unwrap();
    let payload: Value =
        serde_json::from_str(&local.build_draft_payload(&request).unwrap()).unwrap();
    assert_eq!(payload["prompt"], request.prompt());
    assert!(matches!(
        local
            .decode_draft_reply(&request, &reply("df -h"))
            .unwrap()
            .0,
        AiResponse::CommandDraft(_)
    ));
    // A valid JSON preview is not necessarily a valid typed command draft.
    for invalid in [
        "rm -rf /fixture",
        "sudo df -h",
        "df -h\nprintf changed",
        "df -h; echo changed",
    ] {
        assert!(preview(&reply(invalid)).is_ok());
        assert!(local.decode_draft_reply(&request, &reply(invalid)).is_err());
    }
    let host_search = AiRequest::new(
        AiTask::SearchHosts,
        AiContext::HostSearch {
            query: "fixture".into(),
        },
        ContextLimits::default(),
    )
    .unwrap();
    assert!(local.build_draft_payload(&host_search).is_err());
    assert!(
        local
            .decode_draft_reply(&host_search, &reply("ok"))
            .is_err()
    );
}
