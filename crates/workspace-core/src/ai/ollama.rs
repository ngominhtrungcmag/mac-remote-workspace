//! Bounded draft-only Ollama message helpers, with no transport or execution.
//! See docs/adr/local-ai-context-privacy.md for qualification limits.

use super::{
    AiCapabilities, AiRequest, AiResponse, AiTask, CommandDraft, ContextLimits,
    DEFAULT_MAX_INPUT_BYTES, DEFAULT_MAX_OUTPUT_BYTES, MAX_AI_FRAME_BYTES, ProviderKind,
    sensitive_start, unsafe_char,
};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, SeqAccess, Visitor},
};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Generation ceiling requested separately from decoded UTF-8 byte limits.
/// This is not an estimate or proof of the provider's token usage.
pub const MAX_OLLAMA_OUTPUT_TOKENS: u64 = 2048;
const MAX_MODEL_BYTES: usize = 128;
const MAX_LEGACY_CONTEXT_TOKENS: usize = 4096;

/// Validated literal-loopback endpoint. No DNS, URL, credentials, proxy,
/// redirect, remote fallback or model execution in this type.
///
/// Invalid endpoints cannot bypass the constructor through struct literals:
/// ```compile_fail
/// use workspace_core::ai::LocalOllamaConfig;
/// let config = LocalOllamaConfig { endpoint: "192.0.2.1:11434".parse().unwrap(), model: "local".into() };
/// ```
#[derive(Clone, Eq, PartialEq)]
pub struct LocalOllamaConfig {
    endpoint: SocketAddr,
    model: String,
}

impl fmt::Debug for LocalOllamaConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalOllamaConfig")
            .field("endpoint", &self.endpoint)
            .field("model", &"[redacted]")
            .finish()
    }
}

#[derive(Serialize)]
struct GenerateRequest<'a> {
    model: &'a str,
    prompt: &'a str,
    stream: bool,
    think: bool,
    logprobs: bool,
    options: GenerateOptions,
}

#[derive(Serialize)]
struct GenerateOptions {
    num_predict: u64,
}

/// Strict subset of the documented non-streaming /api/generate response.
/// Known metadata is decoded by type, then discarded. Unknown fields and
/// duplicate keys are not silently accepted. No raw serde error is exposed
/// because it may quote sensitive model content.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerateReply {
    model: String,
    response: String,
    done: bool,
    done_reason: Option<String>,
    created_at: Option<String>,
    thinking: Option<String>,
    #[serde(rename = "context")]
    _context: Option<DiscardedContext>,
    #[serde(rename = "total_duration")]
    _total_duration: Option<u64>,
    #[serde(rename = "load_duration")]
    _load_duration: Option<u64>,
    #[serde(rename = "prompt_eval_duration")]
    _prompt_eval_duration: Option<u64>,
    #[serde(rename = "eval_duration")]
    _eval_duration: Option<u64>,
    prompt_eval_count: Option<u64>,
    prompt_eval_cached_count: Option<u64>,
    eval_count: Option<u64>,
}

/// Some older daemons send a legacy token-context array. Validate a narrow
/// bounded sequence without building a token vector or reusing its contents.
struct DiscardedContext;

impl<'de> Deserialize<'de> for DiscardedContext {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ContextVisitor;

        impl<'de> Visitor<'de> for ContextVisitor {
            type Value = DiscardedContext;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a bounded sequence of unsigned token identifiers")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut count = 0;
                while seq.next_element::<u32>()?.is_some() {
                    count += 1;
                    if count > MAX_LEGACY_CONTEXT_TOKENS {
                        return Err(de::Error::custom("legacy context exceeds its limit"));
                    }
                }
                Ok(DiscardedContext)
            }
        }

        deserializer.deserialize_seq(ContextVisitor)
    }
}

/// Only counters actually present in a provider reply. Absent stays unknown;
/// neither byte lengths nor reserved generation limits are token estimates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LocalOllamaUsage {
    pub input_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

/// Validated local preview text and reported counters. The caller must still
/// construct and validate the task-specific AiResponse (e.g. CommandDraft),
/// obtain user review for insertion, and never interpret text as authority.
#[derive(Clone, Eq, PartialEq)]
pub struct LocalOllamaReply {
    text: String,
    usage: LocalOllamaUsage,
}

impl fmt::Debug for LocalOllamaReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalOllamaReply")
            .field("text", &"[redacted]")
            .field("usage", &self.usage)
            .finish()
    }
}

impl LocalOllamaReply {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn usage(&self) -> LocalOllamaUsage {
        self.usage
    }
}

impl LocalOllamaConfig {
    /// Preserve the supported localhost spelling, but pin it to a literal
    /// loopback address instead of resolving it through mutable DNS/hosts.
    pub fn new(host: &str, port: u16, model: &str) -> Result<Self, &'static str> {
        if host.chars().any(unsafe_char) || model.chars().any(unsafe_char) {
            return Err("Local configuration contains unsafe control characters.");
        }
        let host = host.trim();
        let address = if host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else if host == "::1" {
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        } else {
            return Err("Local LLM endpoint must be a literal loopback address.");
        };
        if port == 0 {
            return Err("Local LLM endpoint must have a valid port.");
        }
        let model = model.trim();
        if !valid_model(model) {
            return Err("Enter a supported local LLM model name.");
        }
        Ok(Self {
            endpoint: SocketAddr::new(address, port),
            model: model.to_owned(),
        })
    }

    pub const fn endpoint(&self) -> SocketAddr {
        self.endpoint
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub const fn capabilities(&self) -> AiCapabilities {
        AiCapabilities::new(ProviderKind::Local, true, true)
    }

    pub fn build_generate_payload(&self, prompt: &str) -> Result<String, &'static str> {
        self.build_generate_payload_with_limits(prompt, ContextLimits::default())
    }

    pub fn build_generate_payload_with_limits(
        &self,
        prompt: &str,
        limits: ContextLimits,
    ) -> Result<String, &'static str> {
        validate_limits(limits)?;
        validate_preview(prompt, limits.max_input_bytes)?;
        let request = GenerateRequest {
            model: &self.model,
            prompt,
            stream: false,
            think: false,
            logprobs: false,
            options: GenerateOptions {
                num_predict: MAX_OLLAMA_OUTPUT_TOKENS,
            },
        };
        let json =
            serde_json::to_string(&request).map_err(|_| "Could not encode local request.")?;
        if json.len() > MAX_AI_FRAME_BYTES {
            return Err("Local request exceeds maximum frame size.");
        }
        Ok(json)
    }

    /// Future integrations should build from the existing typed, reviewed
    /// context request, not arbitrary concatenated host transcripts.
    pub fn build_draft_payload(&self, request: &AiRequest) -> Result<String, &'static str> {
        if request.task() == AiTask::SearchHosts {
            return Err("This local helper only supports explanation and command-draft tasks.");
        }
        self.build_generate_payload_with_limits(request.prompt(), request.limits())
    }

    /// Preserve the original task contract and draft inspection allowlist.
    /// No provider response (even a valid JSON preview) grants execution.
    pub fn decode_draft_reply(
        &self,
        request: &AiRequest,
        body: &str,
    ) -> Result<(AiResponse, LocalOllamaUsage), &'static str> {
        let reply = self.parse_reply(body, request.limits())?;
        let response = match request.task() {
            AiTask::DraftCommand => AiResponse::command_draft(
                CommandDraft::inspection(reply.text())
                    .map_err(|_| "Local command draft is not an allowed inspection.")?,
            ),
            AiTask::ExplainDiagnostics
            | AiTask::ExplainTerminalSelection
            | AiTask::ExplainTransferFailure => AiResponse::raw(reply.text()),
            AiTask::SearchHosts => {
                return Err("This local helper only supports explanation and command-draft tasks.");
            }
        };
        response
            .validate_with_limits(request.limits())
            .map_err(|_| "Local draft response violates the task contract.")?;
        Ok((response, reply.usage()))
    }

    /// Compatibility helper for preview-only callers. Real integrations
    /// should use parse_reply to also verify selected model identity.
    pub fn parse_generate_response(body: &str) -> Result<String, &'static str> {
        Ok(parse_reply(body, ContextLimits::default(), None)?.text)
    }

    /// The selected model must match the terminal reply; only the implicit
    /// ':latest' spelling is treated as an equivalent model alias.
    pub fn parse_reply(
        &self,
        body: &str,
        limits: ContextLimits,
    ) -> Result<LocalOllamaReply, &'static str> {
        parse_reply(body, limits, Some(&self.model))
    }
}

fn validate_limits(limits: ContextLimits) -> Result<(), &'static str> {
    if !(1..=DEFAULT_MAX_INPUT_BYTES).contains(&limits.max_input_bytes)
        || !(1..=DEFAULT_MAX_OUTPUT_BYTES).contains(&limits.max_output_bytes)
    {
        return Err("Local preview limits are invalid.");
    }
    Ok(())
}

/// A conservative name grammar, not proof that a model is installed locally.
/// Names explicitly advertising the cloud convention are refused; a loopback
/// daemon may still relay requests. Native runtime qualification is separate.
fn valid_model(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_MODEL_BYTES
        || sensitive_start(value).is_some()
        || value.to_ascii_lowercase().contains("cloud")
        || value.contains("://")
    {
        return false;
    }
    let (name, tag) = value
        .split_once(':')
        .map_or((value, None), |(name, tag)| (name, Some(tag)));
    let component = |part: &str| {
        part.as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    };
    name.split('/').all(component) && tag.is_none_or(component)
}

fn same_model(expected: &str, actual: &str) -> bool {
    expected == actual
        || (!expected.contains(':') && actual.strip_suffix(":latest") == Some(expected))
        || (!actual.contains(':') && expected.strip_suffix(":latest") == Some(actual))
}

fn validate_preview(text: &str, max_bytes: usize) -> Result<(), &'static str> {
    if text.trim().is_empty() {
        return Err("Local preview text must not be empty.");
    }
    if text.len() > max_bytes {
        return Err("Local preview text exceeds its byte limit.");
    }
    // Newline/tab preserve explanation formatting. CR, terminal escapes,
    // invisible bidi/control characters are rejected. Existing draft
    // validation remains stricter for typed responses and command insertion.
    if text
        .chars()
        .any(|ch| !matches!(ch, '\n' | '\t') && unsafe_char(ch))
    {
        return Err("Local preview contains unsafe control characters.");
    }
    let lower = text.to_ascii_lowercase();
    if sensitive_start(text).is_some()
        || [
            "login:",
            "username:",
            "enter pin",
            "pin:",
            "otp:",
            "verification code",
            "one-time code",
            "one time code",
            "authentication code",
            "ssh-rsa ",
            "ssh-ed25519 ",
            "ecdsa-sha2-",
            "putty-user-key-file-",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        // Do not guess how much of a credential to keep or report the marker.
        // Reject the whole source/preview; the user can review/remove it.
        return Err("Local preview may contain sensitive data and was blocked.");
    }
    Ok(())
}

fn parse_reply(
    body: &str,
    limits: ContextLimits,
    expected_model: Option<&str>,
) -> Result<LocalOllamaReply, &'static str> {
    validate_limits(limits)?;
    if body.len() > MAX_AI_FRAME_BYTES {
        return Err("Local response exceeds maximum frame size.");
    }
    // Serde structs can also deserialize positionally from arrays. The
    // non-stream API must return exactly one top-level JSON object.
    if !body.trim_start().starts_with('{') {
        return Err("Expected one local response object.");
    }
    let reply: GenerateReply =
        serde_json::from_str(body).map_err(|_| "Malformed or unsupported local response.")?;
    if !reply.done
        || reply
            .done_reason
            .as_deref()
            .is_some_and(|reason| reason != "stop")
        || !valid_model(&reply.model)
        || expected_model.is_some_and(|model| !same_model(model, &reply.model))
    {
        return Err("Local response is incomplete or has an unexpected model.");
    }
    // Never expose/reuse hidden model traces or token-context checkpoints.
    // The request disables thinking/logprobs and accepts no other payload
    // structure; bounded legacy context is intentionally discarded.
    if reply
        .thinking
        .as_deref()
        .is_some_and(|thinking| !thinking.is_empty())
        || reply
            .created_at
            .as_ref()
            .is_some_and(|created| created.len() > 64 || created.chars().any(unsafe_char))
    {
        return Err("Local response contains unsupported metadata.");
    }
    validate_preview(&reply.response, limits.max_output_bytes)?;
    if reply
        .eval_count
        .is_some_and(|count| count > MAX_OLLAMA_OUTPUT_TOKENS)
        || matches!((reply.prompt_eval_count, reply.prompt_eval_cached_count),
            (Some(total), Some(cached)) if cached > total)
    {
        return Err("Local response reports inconsistent or excessive usage.");
    }
    Ok(LocalOllamaReply {
        text: reply.response,
        usage: LocalOllamaUsage {
            input_tokens: reply.prompt_eval_count,
            cached_input_tokens: reply.prompt_eval_cached_count,
            output_tokens: reply.eval_count,
        },
    })
}
