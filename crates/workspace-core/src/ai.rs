//! Provider-neutral, draft-first AI contracts.
//!
//! Only the on-device adapter starts a process. It receives a bounded request,
//! never a session handle, credentials, filesystem or terminal access.

use crate::diagnostics::Report;

pub mod broker;
pub mod delegation;
pub mod file_review;
pub mod multi_host;
mod on_device;
pub mod rdp_observation;
pub mod task_runtime;
pub use on_device::OnDeviceProvider;

const DEFAULT_MAX_INPUT_BYTES: usize = 16 * 1024;
const DEFAULT_MAX_OUTPUT_BYTES: usize = 8 * 1024;
const DEFAULT_MAX_SELECTION_BYTES: usize = 8 * 1024;
const DEFAULT_MAX_SELECTION_LINES: usize = 200;
pub const AI_PROTOCOL_VERSION: u8 = 1;
pub const MAX_AI_FRAME_BYTES: usize = 64 * 1024;
const AI_FRAME_HEADER_BYTES: usize = 18;
// V1 payload overhead: task + two limits + string length, or outcome + string length.
const MAX_WIRE_INPUT: usize = MAX_AI_FRAME_BYTES - AI_FRAME_HEADER_BYTES - 11;
const MAX_WIRE_OUTPUT: usize = MAX_AI_FRAME_BYTES - AI_FRAME_HEADER_BYTES - 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AiTask {
    ExplainDiagnostics,
    ExplainTerminalSelection,
    ExplainTransferFailure,
    SearchHosts,
    DraftCommand,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AiContext {
    Diagnostics(Report),
    TerminalSelection(TerminalSelectionContext),
    TransferFailure {
        summary: String,
        remote_path: Option<String>,
        detail: Option<String>,
    },
    HostSearch {
        query: String,
    },
    CommandRequest(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextLimits {
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
}

impl Default for ContextLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderKind {
    OnDevice,
    Local,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AiCapabilities {
    pub provider: ProviderKind,
    pub explanation: bool,
    pub command_drafts: bool,
}

impl AiCapabilities {
    pub const fn new(provider: ProviderKind, explanation: bool, command_drafts: bool) -> Self {
        Self {
            provider,
            explanation,
            command_drafts,
        }
    }

    /// AI never receives authority to execute commands through this contract.
    pub const fn can_execute_commands(self) -> bool {
        false
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AiRequest {
    task: AiTask,
    prompt: String,
    limits: ContextLimits,
}

/// Runtime availability of the signed on-device helper. `Available` is
/// only a capability result; it does not authorize execution or tool access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AiAvailability {
    Available,
    UnsupportedOs,
    IneligibleDevice,
    ModelUnavailable,
    ModelNotReady,
    Disabled,
    HelperMissing,
    Timeout,
    Cancelled,
    MalformedResponse,
    ProtocolError,
}

impl AiAvailability {
    pub const fn is_available(self) -> bool {
        matches!(self, Self::Available)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AiHelperMessage {
    Request {
        request_id: u64,
        request: AiRequest,
    },
    Response {
        request_id: u64,
        outcome: AiHelperOutcome,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AiHelperOutcome {
    Response(AiResponse),
    Unavailable(AiAvailability),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AiProtocolError {
    Empty,
    Oversized,
    Truncated,
    InvalidMagic,
    VersionMismatch,
    UnknownMessage,
    InvalidPayload,
    TrailingBytes,
}

impl AiHelperMessage {
    /// Encodes only bounded `AiRequest`/`AiResponse` data. A helper must
    /// be signed and validated at the process boundary before this protocol is
    /// used; this codec does not spawn or authenticate a helper.
    pub fn encode(&self) -> Result<Vec<u8>, AiProtocolError> {
        let (kind, request_id, payload) = match self {
            Self::Request {
                request_id,
                request,
            } => (1, *request_id, encode_request(request)?),
            Self::Response {
                request_id,
                outcome,
            } => (2, *request_id, encode_outcome(outcome)?),
        };
        let total = AI_FRAME_HEADER_BYTES
            .checked_add(payload.len())
            .ok_or(AiProtocolError::Oversized)?;
        if total > MAX_AI_FRAME_BYTES {
            return Err(AiProtocolError::Oversized);
        }
        let mut bytes = Vec::with_capacity(total);
        bytes.extend_from_slice(b"MRWA");
        bytes.push(AI_PROTOCOL_VERSION);
        bytes.push(kind);
        bytes.extend_from_slice(&request_id.to_be_bytes());
        bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, AiProtocolError> {
        Self::decode_with_limits(bytes, ContextLimits::default())
    }

    /// For replies, supply the original request's limits. The helper cannot
    /// raise the local response ceiling. Correlate the request ID before use.
    pub fn decode_with_limits(
        bytes: &[u8],
        limits: ContextLimits,
    ) -> Result<Self, AiProtocolError> {
        if bytes.is_empty() {
            return Err(AiProtocolError::Empty);
        }
        if bytes.len() > MAX_AI_FRAME_BYTES {
            return Err(AiProtocolError::Oversized);
        }
        if bytes.len() < AI_FRAME_HEADER_BYTES {
            return Err(AiProtocolError::Truncated);
        }
        if &bytes[..4] != b"MRWA" {
            return Err(AiProtocolError::InvalidMagic);
        }
        if bytes[4] != AI_PROTOCOL_VERSION {
            return Err(AiProtocolError::VersionMismatch);
        }
        let kind = bytes[5];
        let request_id = u64::from_be_bytes(bytes[6..14].try_into().unwrap());
        let payload_len = u32::from_be_bytes(bytes[14..18].try_into().unwrap()) as usize;
        if payload_len > MAX_AI_FRAME_BYTES - AI_FRAME_HEADER_BYTES {
            return Err(AiProtocolError::Oversized);
        }
        let end = AI_FRAME_HEADER_BYTES
            .checked_add(payload_len)
            .ok_or(AiProtocolError::Oversized)?;
        if bytes.len() < end {
            return Err(AiProtocolError::Truncated);
        }
        if bytes.len() > end {
            return Err(AiProtocolError::TrailingBytes);
        }
        let payload = &bytes[AI_FRAME_HEADER_BYTES..end];
        match kind {
            1 => Ok(Self::Request {
                request_id,
                request: decode_request(payload)?,
            }),
            2 => Ok(Self::Response {
                request_id,
                outcome: decode_outcome(payload, limits)?,
            }),
            _ => Err(AiProtocolError::UnknownMessage),
        }
    }
}

fn put_string(output: &mut Vec<u8>, value: &str) -> Result<(), AiProtocolError> {
    let length = u16::try_from(value.len()).map_err(|_| AiProtocolError::Oversized)?;
    output.extend_from_slice(&length.to_be_bytes());
    output.extend_from_slice(value.as_bytes());
    Ok(())
}

fn take_string<'a>(bytes: &'a [u8], offset: &mut usize) -> Result<&'a str, AiProtocolError> {
    let length = take_u16(bytes, offset)? as usize;
    let end = offset
        .checked_add(length)
        .ok_or(AiProtocolError::InvalidPayload)?;
    if end > bytes.len() {
        return Err(AiProtocolError::Truncated);
    }
    let value =
        std::str::from_utf8(&bytes[*offset..end]).map_err(|_| AiProtocolError::InvalidPayload)?;
    *offset = end;
    Ok(value)
}

fn take_u8(bytes: &[u8], offset: &mut usize) -> Result<u8, AiProtocolError> {
    let value = *bytes.get(*offset).ok_or(AiProtocolError::Truncated)?;
    *offset += 1;
    Ok(value)
}

fn take_u16(bytes: &[u8], offset: &mut usize) -> Result<u16, AiProtocolError> {
    let end = offset
        .checked_add(2)
        .ok_or(AiProtocolError::InvalidPayload)?;
    let value = u16::from_be_bytes(
        bytes
            .get(*offset..end)
            .ok_or(AiProtocolError::Truncated)?
            .try_into()
            .unwrap(),
    );
    *offset = end;
    Ok(value)
}

fn finish_payload(bytes: &[u8], offset: usize) -> Result<(), AiProtocolError> {
    if offset == bytes.len() {
        Ok(())
    } else {
        Err(AiProtocolError::TrailingBytes)
    }
}

fn task_code(task: AiTask) -> u8 {
    match task {
        AiTask::ExplainDiagnostics => 1,
        AiTask::ExplainTerminalSelection => 2,
        AiTask::ExplainTransferFailure => 3,
        AiTask::SearchHosts => 4,
        AiTask::DraftCommand => 5,
    }
}

fn decode_task(code: u8) -> Result<AiTask, AiProtocolError> {
    match code {
        1 => Ok(AiTask::ExplainDiagnostics),
        2 => Ok(AiTask::ExplainTerminalSelection),
        3 => Ok(AiTask::ExplainTransferFailure),
        4 => Ok(AiTask::SearchHosts),
        5 => Ok(AiTask::DraftCommand),
        _ => Err(AiProtocolError::InvalidPayload),
    }
}

fn validate_wire_request(prompt: &str, limits: ContextLimits) -> Result<(), AiProtocolError> {
    if !(1..=MAX_WIRE_INPUT).contains(&limits.max_input_bytes)
        || !(1..=MAX_WIRE_OUTPUT).contains(&limits.max_output_bytes)
    {
        return Err(AiProtocolError::InvalidPayload);
    }
    validate_plain_text(prompt, limits.max_input_bytes).map_err(|_| AiProtocolError::InvalidPayload)
}

fn encode_request(request: &AiRequest) -> Result<Vec<u8>, AiProtocolError> {
    validate_wire_request(&request.prompt, request.limits)?;
    let mut payload = vec![task_code(request.task)];
    for limit in [
        request.limits.max_input_bytes,
        request.limits.max_output_bytes,
    ] {
        let value = u32::try_from(limit).map_err(|_| AiProtocolError::Oversized)?;
        payload.extend_from_slice(&value.to_be_bytes());
    }
    put_string(&mut payload, &request.prompt)?;
    Ok(payload)
}

fn decode_request(bytes: &[u8]) -> Result<AiRequest, AiProtocolError> {
    let mut offset = 0;
    let task = decode_task(take_u8(bytes, &mut offset)?)?;
    let max_input_bytes = u32::from_be_bytes(
        bytes
            .get(offset..offset + 4)
            .ok_or(AiProtocolError::Truncated)?
            .try_into()
            .unwrap(),
    ) as usize;
    offset += 4;
    let max_output_bytes = u32::from_be_bytes(
        bytes
            .get(offset..offset + 4)
            .ok_or(AiProtocolError::Truncated)?
            .try_into()
            .unwrap(),
    ) as usize;
    offset += 4;
    let prompt = take_string(bytes, &mut offset)?;
    finish_payload(bytes, offset)?;
    let limits = ContextLimits {
        max_input_bytes,
        max_output_bytes,
    };
    validate_wire_request(prompt, limits)?;
    Ok(AiRequest {
        task,
        prompt: prompt.to_owned(),
        limits,
    })
}

fn availability_code(availability: AiAvailability) -> u8 {
    match availability {
        AiAvailability::Available => 0,
        AiAvailability::UnsupportedOs => 1,
        AiAvailability::IneligibleDevice => 2,
        AiAvailability::ModelUnavailable => 3,
        AiAvailability::ModelNotReady => 4,
        AiAvailability::Disabled => 5,
        AiAvailability::HelperMissing => 6,
        AiAvailability::Timeout => 7,
        AiAvailability::Cancelled => 8,
        AiAvailability::MalformedResponse => 9,
        AiAvailability::ProtocolError => 10,
    }
}

fn decode_availability(code: u8) -> Result<AiAvailability, AiProtocolError> {
    match code {
        0 => Ok(AiAvailability::Available),
        1 => Ok(AiAvailability::UnsupportedOs),
        2 => Ok(AiAvailability::IneligibleDevice),
        3 => Ok(AiAvailability::ModelUnavailable),
        4 => Ok(AiAvailability::ModelNotReady),
        5 => Ok(AiAvailability::Disabled),
        6 => Ok(AiAvailability::HelperMissing),
        7 => Ok(AiAvailability::Timeout),
        8 => Ok(AiAvailability::Cancelled),
        9 => Ok(AiAvailability::MalformedResponse),
        10 => Ok(AiAvailability::ProtocolError),
        _ => Err(AiProtocolError::InvalidPayload),
    }
}

fn encode_outcome(outcome: &AiHelperOutcome) -> Result<Vec<u8>, AiProtocolError> {
    match outcome {
        AiHelperOutcome::Unavailable(reason) => Ok(vec![0, availability_code(*reason)]),
        AiHelperOutcome::Response(response) => {
            response
                .validate()
                .map_err(|_| AiProtocolError::InvalidPayload)?;
            match response {
                AiResponse::Explanation(text) => {
                    let mut output = vec![1];
                    put_string(&mut output, text)?;
                    Ok(output)
                }
                AiResponse::CommandDraft(draft) => {
                    let mut output = vec![2];
                    put_string(&mut output, draft.as_str())?;
                    Ok(output)
                }
                AiResponse::HostMatches(matches) => {
                    let count =
                        u16::try_from(matches.len()).map_err(|_| AiProtocolError::Oversized)?;
                    let mut output = vec![3];
                    output.extend_from_slice(&count.to_be_bytes());
                    for item in matches {
                        put_string(&mut output, item)?;
                    }
                    Ok(output)
                }
            }
        }
    }
}

fn decode_outcome(
    bytes: &[u8],
    mut limits: ContextLimits,
) -> Result<AiHelperOutcome, AiProtocolError> {
    limits.max_output_bytes = limits.max_output_bytes.min(DEFAULT_MAX_OUTPUT_BYTES);
    let mut offset = 0;
    let kind = take_u8(bytes, &mut offset)?;
    let outcome = match kind {
        0 => AiHelperOutcome::Unavailable(decode_availability(take_u8(bytes, &mut offset)?)?),
        1 => AiHelperOutcome::Response(AiResponse::raw(take_string(bytes, &mut offset)?)),
        2 => AiHelperOutcome::Response(AiResponse::CommandDraft(
            CommandDraft::new(take_string(bytes, &mut offset)?)
                .map_err(|_| AiProtocolError::InvalidPayload)?,
        )),
        3 => {
            let count = take_u16(bytes, &mut offset)? as usize;
            // Each valid item needs two length bytes and at least one text byte.
            if count > limits.max_output_bytes || count > (bytes.len() - offset) / 3 {
                return Err(AiProtocolError::InvalidPayload);
            }
            let mut matches = Vec::with_capacity(count);
            for _ in 0..count {
                matches.push(take_string(bytes, &mut offset)?.to_owned());
            }
            AiHelperOutcome::Response(AiResponse::HostMatches(matches))
        }
        _ => return Err(AiProtocolError::UnknownMessage),
    };
    finish_payload(bytes, offset)?;
    if let AiHelperOutcome::Response(response) = &outcome {
        response
            .validate_with_limits(limits)
            .map_err(|_| AiProtocolError::InvalidPayload)?;
    }
    Ok(outcome)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectionLimits {
    pub max_bytes: usize,
    pub max_lines: usize,
}

impl Default for SelectionLimits {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_SELECTION_BYTES,
            max_lines: DEFAULT_MAX_SELECTION_LINES,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminalSelectionContext {
    text: String,
    limits: SelectionLimits,
}

impl TerminalSelectionContext {
    /// Builds context from only the caller's selected text. It never reads a
    /// terminal transcript. Selection text remains untrusted data and is
    /// redacted when an AI request is rendered.
    pub fn new(text: &str) -> Result<Self, AiError> {
        Self::with_limits(text, SelectionLimits::default())
    }

    pub fn with_limits(text: &str, limits: SelectionLimits) -> Result<Self, AiError> {
        if limits.max_bytes == 0 || limits.max_lines == 0 {
            return Err(AiError::InvalidLimits);
        }
        if text.trim().is_empty() {
            return Err(AiError::EmptyValue);
        }
        if text.len() > limits.max_bytes {
            return Err(AiError::InputTooLarge);
        }
        let lines = text.split('\n').count();
        if lines > limits.max_lines {
            return Err(AiError::InputTooLarge);
        }
        if text
            .chars()
            .any(|character| character.is_control() && character != '\n')
        {
            return Err(AiError::ControlCharacter);
        }
        Ok(Self {
            text: text.to_owned(),
            limits,
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub const fn limits(&self) -> SelectionLimits {
        self.limits
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AiResponse {
    Explanation(String),
    CommandDraft(CommandDraft),
    HostMatches(Vec<String>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandDraft {
    command: String,
    risks: Vec<CommandRisk>,
}

/// A user-reviewable command draft. Confirmation is the only operation that
/// produces terminal bytes, and it delegates to the shared snippet validator.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandDraftReview {
    draft: CommandDraft,
    target: String,
    environment: String,
    confirmed: bool,
    production_confirmed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandRisk {
    PrivilegeEscalation,
    DestructiveCommand,
    NetworkDownload,
    PipedExecution,
    FileOverwrite,
    UnknownHighRiskPattern,
}

impl CommandRisk {
    /// Classifies untrusted command text for advisory review only. A returned
    /// risk flag never approves the command or grants execution authority.
    /// Oversized or control-containing input is classified as high risk.
    pub fn classify(command: &str) -> Vec<Self> {
        if command.is_empty()
            || command.len() > DEFAULT_MAX_OUTPUT_BYTES
            || command.chars().any(char::is_control)
        {
            return vec![Self::UnknownHighRiskPattern];
        }
        classify_command_risks(command)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AiError {
    TaskContextMismatch,
    InvalidLimits,
    InputTooLarge,
    OutputTooLarge,
    EmptyValue,
    ControlCharacter,
    SensitiveData,
    UnsafeCommand,
    ProductionConfirmationRequired,
    InvalidTarget,
}

impl CommandDraftReview {
    pub fn new(draft: CommandDraft, target: &str, environment: &str) -> Result<Self, AiError> {
        validate_review_field(target)?;
        validate_review_field(environment)?;
        Ok(Self {
            draft,
            target: target.to_owned(),
            environment: environment.trim().to_owned(),
            confirmed: false,
            production_confirmed: false,
        })
    }

    pub fn command(&self) -> &str {
        self.draft.as_str()
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn environment(&self) -> &str {
        &self.environment
    }

    pub fn risks(&self) -> &[CommandRisk] {
        self.draft.risks()
    }

    pub fn edit(&mut self, command: &str) -> Result<(), AiError> {
        self.confirmed = false;
        self.production_confirmed = false;
        self.draft = CommandDraft::new(command)?;
        Ok(())
    }

    pub fn confirm(&mut self) -> Result<Vec<u8>, AiError> {
        if self.environment.eq_ignore_ascii_case("production") {
            return Err(AiError::ProductionConfirmationRequired);
        }
        self.confirmed = true;
        self.terminal_bytes()
    }

    pub fn confirm_production(&mut self) -> Result<Vec<u8>, AiError> {
        self.production_confirmed = true;
        self.confirmed = true;
        self.terminal_bytes()
    }

    pub fn confirmed_bytes(&mut self) -> Result<Vec<u8>, AiError> {
        if self.environment.eq_ignore_ascii_case("production") && !self.production_confirmed {
            return Err(AiError::ProductionConfirmationRequired);
        }
        if !self.confirmed {
            Err(AiError::UnsafeCommand)
        } else {
            self.terminal_bytes()
        }
    }

    fn terminal_bytes(&self) -> Result<Vec<u8>, AiError> {
        crate::snippets::terminal_input(self.command()).map_err(|_| AiError::UnsafeCommand)
    }
}

fn validate_review_field(value: &str) -> Result<(), AiError> {
    if value.trim().is_empty() || value.len() > 128 || value.chars().any(unsafe_char) {
        return Err(AiError::InvalidTarget);
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum DiagnosticsAiState {
    #[default]
    Unavailable,
    Loading,
    Error(String),
    Cancelled,
    Ready(AiResponse),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AiProviderError {
    Unavailable,
    Cancelled,
    Timeout,
}

/// Explicit fallback for builds without a configured provider.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UnavailableAiProvider;

impl UnavailableAiProvider {
    pub fn explain_diagnostics(&self, _request: AiRequest) -> Result<AiResponse, AiProviderError> {
        Err(AiProviderError::Unavailable)
    }
}

impl DiagnosticsAiState {
    pub const fn unavailable() -> Self {
        Self::Unavailable
    }

    pub fn begin(&mut self, provider_available: bool) -> bool {
        if provider_available {
            *self = Self::Loading;
            true
        } else {
            *self = Self::Unavailable;
            false
        }
    }

    pub fn cancel(&mut self) {
        if matches!(self, Self::Loading) {
            *self = Self::Cancelled;
        }
    }

    pub fn fail(&mut self, error: AiProviderError) {
        *self = match error {
            AiProviderError::Unavailable => Self::Unavailable,
            AiProviderError::Cancelled => Self::Cancelled,
            AiProviderError::Timeout => Self::Error("AI explanation timed out.".into()),
        };
    }

    pub fn complete(&mut self, response: AiResponse, limits: ContextLimits) -> Result<(), AiError> {
        response.validate_with_limits(limits)?;
        *self = Self::Ready(response);
        Ok(())
    }
}

impl AiRequest {
    pub fn new(task: AiTask, context: AiContext, limits: ContextLimits) -> Result<Self, AiError> {
        if limits.max_input_bytes == 0 || limits.max_output_bytes == 0 {
            return Err(AiError::InvalidLimits);
        }
        if !matches_task(task, &context) {
            return Err(AiError::TaskContextMismatch);
        }
        if let AiContext::CommandRequest(text) = &context {
            validate_plain_text(text, 1024)?;
        }
        let prompt = render_context(&context);
        if prompt.len() > limits.max_input_bytes {
            return Err(AiError::InputTooLarge);
        }
        Ok(Self {
            task,
            prompt,
            limits,
        })
    }

    pub const fn task(&self) -> AiTask {
        self.task
    }
    pub fn prompt(&self) -> &str {
        &self.prompt
    }
    pub const fn limits(&self) -> ContextLimits {
        self.limits
    }
}

impl CommandDraft {
    /// Only exact inspection commands, including their arguments, are eligible
    /// for insertion from the on-device assistant, even after a manual edit.
    pub fn inspection(command: &str) -> Result<Self, AiError> {
        if !matches!(
            command,
            "df" | "df -h"
                | "df -i"
                | "du -sh ."
                | "ls"
                | "ls -l"
                | "ls -la"
                | "ls -lah"
                | "pwd"
                | "whoami"
                | "id"
                | "hostname"
                | "uname -a"
                | "uptime"
                | "date"
                | "ps aux"
                | "free -h"
                | "sw_vers"
                | "vm_stat"
                | "journalctl -n 50 --no-pager"
        ) {
            return Err(AiError::UnsafeCommand);
        }
        Self::new(command)
    }

    pub fn new(command: &str) -> Result<Self, AiError> {
        validate_plain_text(command, DEFAULT_MAX_OUTPUT_BYTES)?;
        let risks = CommandRisk::classify(command);
        if command.chars().any(|c| ";&|$`()<>\"'\\".contains(c))
            || command
                .split_whitespace()
                .any(|part| matches!(part, "rm" | "sudo" | "shutdown" | "reboot" | "mkfs" | "dd"))
        {
            return Err(AiError::UnsafeCommand);
        }
        let command = command.trim().to_owned();
        Ok(Self { risks, command })
    }

    pub fn as_str(&self) -> &str {
        &self.command
    }

    pub fn risks(&self) -> &[CommandRisk] {
        &self.risks
    }

    pub fn has_risk(&self, risk: CommandRisk) -> bool {
        self.risks.contains(&risk)
    }
}

impl AiResponse {
    pub fn raw(text: &str) -> Self {
        Self::Explanation(text.to_owned())
    }
    pub fn command_draft(command: CommandDraft) -> Self {
        Self::CommandDraft(command)
    }

    pub fn validate(&self) -> Result<(), AiError> {
        self.validate_with_limits(ContextLimits::default())
    }

    /// Validates model output against the caller's request limits.
    pub fn validate_with_limits(&self, limits: ContextLimits) -> Result<(), AiError> {
        if limits.max_output_bytes == 0 {
            return Err(AiError::InvalidLimits);
        }
        match self {
            Self::Explanation(text) => validate_plain_text(text, limits.max_output_bytes),
            Self::CommandDraft(command) => {
                if command.as_str().len() > limits.max_output_bytes {
                    return Err(AiError::OutputTooLarge);
                }
                CommandDraft::new(command.as_str()).map(|_| ())
            }
            Self::HostMatches(matches) => {
                let total_bytes = matches.iter().map(String::len).sum::<usize>();
                if total_bytes > limits.max_output_bytes {
                    return Err(AiError::OutputTooLarge);
                }
                for item in matches {
                    validate_plain_text(item, limits.max_output_bytes)?;
                }
                Ok(())
            }
        }
    }
}

fn matches_task(task: AiTask, context: &AiContext) -> bool {
    matches!(
        (task, context),
        (AiTask::ExplainDiagnostics, AiContext::Diagnostics(_))
            | (
                AiTask::ExplainTerminalSelection,
                AiContext::TerminalSelection(_)
            )
            | (
                AiTask::ExplainTransferFailure,
                AiContext::TransferFailure { .. }
            )
            | (AiTask::SearchHosts, AiContext::HostSearch { .. })
            | (AiTask::DraftCommand, AiContext::CommandRequest(_))
    )
}

fn classify_command_risks(command: &str) -> Vec<CommandRisk> {
    let lower = command.to_ascii_lowercase();
    let first = lower.split_whitespace().next().unwrap_or_default();
    let mut risks = Vec::new();
    if first == "sudo" || first == "doas" || first == "su" {
        risks.push(CommandRisk::PrivilegeEscalation);
    }
    if matches!(first, "rm" | "rmdir" | "mkfs" | "shred" | "truncate") {
        risks.push(CommandRisk::DestructiveCommand);
    }
    if matches!(first, "curl" | "wget" | "fetch" | "aria2c") {
        risks.push(CommandRisk::NetworkDownload);
    }
    if lower.contains(" | ") || lower.contains("|&") {
        risks.push(CommandRisk::PipedExecution);
    }
    if lower.contains(" > ") || lower.contains(">>") {
        risks.push(CommandRisk::FileOverwrite);
    }
    if matches!(
        first,
        "sh" | "bash" | "zsh" | "fish" | "python" | "python3" | "perl" | "ruby"
    ) || lower.contains("/dev/tcp/")
    {
        risks.push(CommandRisk::UnknownHighRiskPattern);
    }
    risks
}

fn render_context(context: &AiContext) -> String {
    let body = match context {
        AiContext::Diagnostics(report) => format!(
            "diagnostics: endpoint={} results={:?}",
            report.endpoint(),
            report.results()
        ),
        AiContext::TerminalSelection(selection) => {
            format!(
                "terminal selection (untrusted data): {}",
                sanitize(selection.text())
            )
        }
        AiContext::TransferFailure {
            summary,
            remote_path,
            detail,
        } => format!(
            "transfer failure (untrusted data): summary={} path={} detail={}",
            sanitize(summary),
            remote_path
                .as_deref()
                .map(sanitize)
                .unwrap_or_else(|| "(none)".into()),
            detail
                .as_deref()
                .map(sanitize)
                .unwrap_or_else(|| "(none)".into())
        ),
        AiContext::HostSearch { query } => {
            format!("host search (untrusted data): {}", sanitize(query))
        }
        AiContext::CommandRequest(text) => format!("command request (untrusted data): {text}"),
    };
    sanitize(&body)
}

fn sanitize(input: &str) -> String {
    // A value can span lines or contain spaces. Drop the remainder at the
    // first marker instead of guessing where a secret ends.
    let text: String = input
        .chars()
        .map(|c| if unsafe_char(c) { ' ' } else { c })
        .collect();
    match sensitive_start(&text) {
        Some(index) => format!("{}[REDACTED]", &text[..index]),
        None => text,
    }
}

fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

fn validate_plain_text(text: &str, max: usize) -> Result<(), AiError> {
    if text.trim().is_empty() {
        return Err(AiError::EmptyValue);
    }
    if text.len() > max {
        return Err(AiError::OutputTooLarge);
    }
    if text.chars().any(unsafe_char) {
        return Err(AiError::ControlCharacter);
    }
    if sensitive_start(text).is_some() {
        return Err(AiError::SensitiveData);
    }
    Ok(())
}

fn sensitive_start(text: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    let marker = [
        "-----begin",
        "-----end",
        "password",
        "passwd",
        "passphrase",
        "bearer ",
        "basic ",
        "token",
        "api_key",
        "api-key",
        "api key",
        "apikey",
        "credential",
        "keychain:",
        "private key",
        "private_key",
        "secret",
        "authorization:",
        "cookie:",
        "sk-",
        "ghp_",
        "github_pat_",
        "xoxb-",
        "akia",
        "eyj",
    ]
    .iter()
    .filter_map(|marker| lower.find(marker))
    .min();
    for word in lower.split_whitespace() {
        if (word.contains("://") && word.contains('@'))
            || (word.len() >= 32
                && word
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"+/_=-".contains(&c)))
        {
            return Some(0);
        }
    }
    marker
}

/// Loopback-only configuration for a local Ollama instance (`127.0.0.1`, `::1`, or `localhost`).
///
/// Never connects to remote hosts and never authorizes command execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalOllamaConfig {
    pub host: String,
    pub port: u16,
    pub model: String,
}

impl LocalOllamaConfig {
    pub fn new(host: &str, port: u16, model: &str) -> Result<Self, &'static str> {
        let h = host.trim();
        let is_loopback = h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "::1";
        if !is_loopback || port == 0 {
            return Err("Local LLM endpoint must be a loopback address with a valid port.");
        }
        let m = model.trim();
        if m.is_empty() || m.len() > 128 || m.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("Enter a valid local LLM model name.");
        }
        Ok(Self {
            host: h.to_owned(),
            port,
            model: m.to_owned(),
        })
    }

    pub const fn capabilities(&self) -> AiCapabilities {
        AiCapabilities::new(ProviderKind::Local, true, true)
    }

    pub fn build_generate_payload(&self, prompt: &str) -> Result<String, &'static str> {
        if prompt.len() > DEFAULT_MAX_INPUT_BYTES {
            return Err("Prompt exceeds maximum input size.");
        }
        if sensitive_start(prompt).is_some() {
            return Err("Prompt contains sensitive markers and was blocked.");
        }
        let escaped_model = escape_json_str(&self.model);
        let escaped_prompt = escape_json_str(prompt);
        Ok(format!(
            r#"{{"model":"{escaped_model}","prompt":"{escaped_prompt}","stream":false}}"#
        ))
    }

    pub fn parse_generate_response(body: &str) -> Result<String, &'static str> {
        if body.len() > MAX_AI_FRAME_BYTES {
            return Err("Local LLM response exceeds maximum frame size.");
        }
        let key = "\"response\"";
        let pos = body.find(key).ok_or("Missing response field.")?;
        let rest = body[pos + key.len()..]
            .trim_start()
            .strip_prefix(':')
            .ok_or("Malformed JSON response.")?
            .trim_start()
            .strip_prefix('"')
            .ok_or("Expected string response.")?;
        let mut out = String::new();
        let mut escaped = false;
        for ch in rest.chars() {
            if out.len() >= DEFAULT_MAX_OUTPUT_BYTES {
                break;
            }
            if escaped {
                match ch {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    c => out.push(c),
                }
                escaped = false;
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '"' => return Ok(out),
                c => out.push(c),
            }
        }
        Err("Unterminated response string.")
    }
}

fn escape_json_str(s: &str) -> String {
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
