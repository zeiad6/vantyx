//! A bounded agent loop. Every run has deterministic step, tool, token, and
//! wall-clock limits plus cooperative cancellation.

use super::budget::Budget;
use super::json::{self, Json};
use super::model::Sha256;
use super::provider::{
    AI_E_CANCELLED, AI_E_INVALID_REQUEST, AI_E_IO, AI_E_JSON, AI_E_LOOP, AI_E_PROVIDER,
    AI_E_RESPONSE_TOO_LARGE, AiError, ChatRequest, ChatResponse, ContentPart, FinishReason,
    Message, Provider, Role, ToolCall, Usage,
};
use super::stream::{
    CancellationToken, MAX_TOOL_CALL_ARGUMENT_BYTES, MAX_TOOL_CALL_ID_BYTES,
    MAX_TOOL_CALL_NAME_BYTES, MAX_TOOL_CALLS_PER_RESPONSE, StreamEvent,
};
use super::tools::{CapabilitySet, ToolContext, ToolRegistry};
use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct AgentConfig {
    pub model: String,
    pub system_prompt: String,
    pub max_steps: u32,
    pub max_tool_calls: u32,
    pub max_tokens: Option<u64>,
    pub max_wall_time: Option<Duration>,
    pub max_completion_tokens: Option<u32>,
    pub approved_tools: Vec<String>,
    pub capabilities: CapabilitySet,
    /// Maximum occurrences of one identical tool batch within the recent
    /// batch window before the run stops with `AI_E_LOOP`. The window is the
    /// last `2 * (limit + 1)` batches, so alternating cycles such as A, B, A,
    /// B are detected as well as consecutive repeats. Zero disables loop
    /// detection; step and tool-call limits still apply.
    pub max_repeated_tool_batches: u32,
    /// Per-provider-request timeout. The effective value is the smaller of this
    /// and the remaining wall-clock budget, so one slow response cannot outlive
    /// the run deadline.
    pub request_timeout: Option<Duration>,
    /// Use the provider's event stream instead of one buffered response.
    /// Tool calls are still executed only after argument assembly completes.
    pub stream: bool,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            model: "mock".into(),
            system_prompt: "You are a bounded assistant. Use tools only when needed.".into(),
            max_steps: 8,
            max_tool_calls: 16,
            max_tokens: None,
            max_wall_time: None,
            max_completion_tokens: Some(1024),
            approved_tools: Vec::new(),
            capabilities: CapabilitySet::new(),
            max_repeated_tool_batches: DEFAULT_MAX_REPEATED_TOOL_BATCHES,
            request_timeout: None,
            stream: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentResult {
    pub text: String,
    pub steps: u32,
    pub tool_calls: u32,
    pub usage: Usage,
    /// Metadata-only trace of the run. It never contains prompts, tool
    /// arguments, tool results, or provider payloads.
    pub trace: Vec<AgentTraceEvent>,
}

/// One bounded, metadata-only record from an agent run.
///
/// A trace event carries a step number and one of: a provider response summary,
/// a tool name with an outcome code, or the terminal stop code. It is safe to
/// log or persist because it excludes message text, arguments, and results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentTraceEvent {
    pub step: u32,
    pub kind: AgentTraceKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentTraceKind {
    Provider {
        tool_calls: u32,
        finish_reason: FinishReason,
    },
    Tool {
        name: String,
        outcome: AgentTraceOutcome,
    },
    Stopped {
        code: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentTraceOutcome {
    Ok,
    Error { code: String },
}

impl AgentTraceOutcome {
    fn error(code: &str) -> Self {
        Self::Error {
            code: bounded_label(code, TRACE_CODE_MAX_CHARS),
        }
    }
}

/// Maximum characters retained for a model- or provider-supplied trace label.
const TRACE_LABEL_MAX_CHARS: usize = 128;
/// Maximum characters retained for a trace error or stop code.
const TRACE_CODE_MAX_CHARS: usize = 64;

/// Truncates a metadata label so an adversarial provider cannot make a trace
/// grow with model-controlled text.
fn bounded_label(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut bounded: String = value.chars().take(max_chars).collect();
    bounded.push('…');
    bounded
}

fn bounded_finish_reason(reason: &FinishReason) -> FinishReason {
    match reason {
        FinishReason::Other(value) => {
            FinishReason::Other(bounded_label(value, TRACE_LABEL_MAX_CHARS))
        }
        other => other.clone(),
    }
}

impl AgentTraceEvent {
    fn provider(step: u32, tool_calls: usize, finish_reason: FinishReason) -> Self {
        Self {
            step,
            kind: AgentTraceKind::Provider {
                tool_calls: u32::try_from(tool_calls).unwrap_or(u32::MAX),
                finish_reason: bounded_finish_reason(&finish_reason),
            },
        }
    }

    fn tool(step: u32, name: &str, outcome: AgentTraceOutcome) -> Self {
        Self {
            step,
            kind: AgentTraceKind::Tool {
                name: bounded_label(name, TRACE_LABEL_MAX_CHARS),
                outcome,
            },
        }
    }

    fn stopped(step: u32, code: &str) -> Self {
        Self {
            step,
            kind: AgentTraceKind::Stopped {
                code: bounded_label(code, TRACE_CODE_MAX_CHARS),
            },
        }
    }
}

/// Version of the persisted agent-state format.
pub const AGENT_STATE_VERSION: u32 = 1;

/// Maximum serialized checkpoint size. A checkpoint contains the full
/// conversation, so the bound is generous but finite.
pub const MAX_AGENT_STATE_BYTES: usize = 4 * 1024 * 1024;

/// Default number of occurrences of one identical tool batch allowed within
/// the recent batch window before the agent stops with `AI_E_LOOP`.
pub const DEFAULT_MAX_REPEATED_TOOL_BATCHES: u32 = 3;

/// Largest recent-batch window inspected for repeated batches. Each entry is a
/// 32-byte fingerprint, so loop detection never retains tool arguments or more
/// than 128 KiB of history.
const MAX_LOOP_WINDOW: usize = 4096;

/// Number of recent batches inspected for repeats. Twice the allowed
/// occurrences is enough to see a repeated batch even when a second batch is
/// interleaved, while keeping the check O(window) per step.
fn loop_window(max_repeated: u32) -> usize {
    usize::try_from(max_repeated)
        .unwrap_or(usize::MAX)
        .saturating_add(1)
        .saturating_mul(2)
        .min(MAX_LOOP_WINDOW)
}

/// A stable, collision-resistant fingerprint of one tool batch. Tool
/// arguments can be large and are already stored in the conversation, so the
/// loop detector keeps only a SHA-256 digest. Length prefixes keep the
/// encoding unambiguous.
fn tool_batch_fingerprint(batch: &[(String, String)]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"vantyx-agent-tool-batch-v1");
    hasher.update(&(batch.len() as u64).to_be_bytes());
    for (name, arguments) in batch {
        hasher.update(&(name.len() as u64).to_be_bytes());
        hasher.update(name.as_bytes());
        hasher.update(&(arguments.len() as u64).to_be_bytes());
        hasher.update(arguments.as_bytes());
    }
    hasher.finalize()
}

/// Maximum compact-JSON bytes from one tool result. A larger result is
/// replaced by an explicit error message so a tool cannot silently bloat the
/// conversation context.
pub const MAX_TOOL_RESULT_BYTES: usize = 256 * 1024;

const MAX_STATE_MESSAGES: usize = 1024;
const MAX_STATE_CONTENT_PARTS: usize = 64;
const MAX_STATE_TOOL_CALLS_PER_MESSAGE: usize = 256;
const MAX_STATE_TRACE_EVENTS: usize = 4096;
const MAX_STATE_LABEL_CHARS: usize = 256;
const MAX_STATE_TEXT_CHARS: usize = 1024 * 1024;
const MAX_STATE_URL_CHARS: usize = 8192;

/// A resumable snapshot of an agent run at a completed tool boundary.
///
/// It contains the full message history, including prompts and tool results.
/// Treat the file as sensitive: [`AgentState::save`] writes it atomically with
/// owner-only permissions on Unix.
///
/// Checkpoints are taken after every tool result for a step has been appended.
/// A crash *during* a tool batch can repeat that batch on resume; completed
/// batches are never re-executed.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentState {
    pub provider: String,
    pub model: String,
    pub messages: Vec<Message>,
    pub steps: u32,
    pub tool_calls: u32,
    pub usage: Usage,
    pub trace: Vec<AgentTraceEvent>,
}

impl AgentState {
    pub fn to_json(&self) -> Json {
        Json::object([
            ("version", Json::from(u64::from(AGENT_STATE_VERSION))),
            ("provider", Json::from(self.provider.clone())),
            ("model", Json::from(self.model.clone())),
            (
                "messages",
                Json::Array(self.messages.iter().map(message_to_json).collect()),
            ),
            ("steps", Json::from(u64::from(self.steps))),
            ("tool_calls", Json::from(u64::from(self.tool_calls))),
            (
                "usage",
                Json::object([
                    ("prompt_tokens", Json::from(self.usage.prompt_tokens)),
                    (
                        "completion_tokens",
                        Json::from(self.usage.completion_tokens),
                    ),
                    ("total_tokens", Json::from(self.usage.total_tokens)),
                ]),
            ),
            (
                "trace",
                Json::Array(self.trace.iter().map(trace_event_to_json).collect()),
            ),
        ])
    }

    pub fn from_json(value: &Json) -> Result<Self, AiError> {
        let version = value
            .get("version")
            .and_then(Json::as_u64)
            .ok_or_else(|| state_error("missing integer `version`"))?;
        if version != u64::from(AGENT_STATE_VERSION) {
            return Err(state_error(format!(
                "unsupported version {version}; expected {AGENT_STATE_VERSION}"
            )));
        }
        let provider = state_string(value, "provider")?;
        let model = state_string(value, "model")?;
        let messages = value
            .get("messages")
            .and_then(Json::as_array)
            .ok_or_else(|| state_error("missing `messages` array"))?
            .iter()
            .map(message_from_json)
            .collect::<Result<Vec<_>, _>>()?;
        let steps = state_u32(value, "steps")?;
        let tool_calls = state_u32(value, "tool_calls")?;
        let usage_value = value
            .get("usage")
            .ok_or_else(|| state_error("missing `usage` object"))?;
        let usage = Usage {
            prompt_tokens: state_u64(usage_value, "prompt_tokens")?,
            completion_tokens: state_u64(usage_value, "completion_tokens")?,
            total_tokens: state_u64(usage_value, "total_tokens")?,
        };
        let trace = value
            .get("trace")
            .and_then(Json::as_array)
            .ok_or_else(|| state_error("missing `trace` array"))?
            .iter()
            .map(trace_event_from_json)
            .collect::<Result<Vec<_>, _>>()?;
        let state = Self {
            provider,
            model,
            messages,
            steps,
            tool_calls,
            usage,
            trace,
        };
        state.validate()?;
        Ok(state)
    }

    /// Checks the structural and safety invariants of a checkpoint.
    pub fn validate(&self) -> Result<(), AiError> {
        validate_chars("provider", &self.provider, MAX_STATE_LABEL_CHARS)?;
        validate_chars("model", &self.model, MAX_STATE_LABEL_CHARS)?;
        if self.messages.len() < 4 || self.messages.len() > MAX_STATE_MESSAGES {
            return Err(state_error(format!(
                "expected 4..={MAX_STATE_MESSAGES} messages, found {}",
                self.messages.len()
            )));
        }
        if self.messages[0].role != Role::System {
            return Err(state_error("the first message must be a system message"));
        }
        if self.messages[1].role != Role::User {
            return Err(state_error("the second message must be a user message"));
        }
        if self.steps == 0 {
            return Err(state_error(
                "a checkpoint must contain at least one completed step",
            ));
        }
        if self.usage.total_tokens
            < self
                .usage
                .prompt_tokens
                .saturating_add(self.usage.completion_tokens)
        {
            return Err(state_error(format!(
                "usage total_tokens {} is less than prompt_tokens {} plus completion_tokens {}",
                self.usage.total_tokens, self.usage.prompt_tokens, self.usage.completion_tokens
            )));
        }
        if self.trace.is_empty() || self.trace.len() > MAX_STATE_TRACE_EVENTS {
            return Err(state_error(format!(
                "expected 1..={MAX_STATE_TRACE_EVENTS} trace events, found {}",
                self.trace.len()
            )));
        }
        if !matches!(
            self.trace.last().map(|event| &event.kind),
            Some(AgentTraceKind::Tool { .. })
        ) {
            return Err(state_error("the last trace event must be a tool result"));
        }
        for (index, message) in self.messages.iter().enumerate() {
            validate_message(message, index)?;
        }
        self.validate_sequence()?;
        for event in &self.trace {
            validate_trace_event(event, self.steps)?;
        }
        Ok(())
    }

    fn validate_sequence(&self) -> Result<(), AiError> {
        let mut index = 2;
        while index < self.messages.len() {
            let message = &self.messages[index];
            match message.role {
                Role::System | Role::User => {
                    return Err(state_error(format!(
                        "message {index} is a {} message; only the first system and user messages are allowed",
                        message.role.as_str()
                    )));
                }
                Role::Tool => {
                    return Err(state_error(format!(
                        "message {index} is a tool result without a preceding assistant tool call"
                    )));
                }
                Role::Assistant => {
                    if message.tool_calls.is_empty() {
                        return Err(state_error(format!(
                            "assistant message {index} has no tool calls; a checkpoint must continue with a tool batch"
                        )));
                    }
                    if message.tool_calls.len() > MAX_STATE_TOOL_CALLS_PER_MESSAGE {
                        return Err(state_error(format!(
                            "assistant message {index} has {} tool calls; the limit is {MAX_STATE_TOOL_CALLS_PER_MESSAGE}",
                            message.tool_calls.len()
                        )));
                    }
                    for (offset, call) in message.tool_calls.iter().enumerate() {
                        if message.tool_calls[..offset]
                            .iter()
                            .any(|earlier| earlier.id == call.id)
                        {
                            return Err(state_error(format!(
                                "assistant message {index} repeats tool call id `{}`",
                                call.id
                            )));
                        }
                        let result_index = index + 1 + offset;
                        let result = self.messages.get(result_index).ok_or_else(|| {
                            state_error(format!("tool call `{}` has no result message", call.id))
                        })?;
                        if result.role != Role::Tool
                            || result.tool_call_id.as_deref() != Some(call.id.as_str())
                        {
                            return Err(state_error(format!(
                                "tool call `{}` is not followed by its matching tool result",
                                call.id
                            )));
                        }
                    }
                    index += 1 + message.tool_calls.len();
                }
            }
        }
        if self.messages.last().map(|message| message.role) != Some(Role::Tool) {
            return Err(state_error("the final message must be a tool result"));
        }
        Ok(())
    }

    /// Writes the checkpoint atomically with owner-only permissions on Unix.
    pub fn save(&self, path: &Path) -> Result<(), AiError> {
        self.validate()?;
        let text = self.to_json().to_string();
        if text.len() > MAX_AGENT_STATE_BYTES {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "serialized agent state is {} bytes; the limit is {MAX_AGENT_STATE_BYTES}",
                    text.len()
                ),
            ));
        }
        super::atomic::write_private_atomic(path, text.as_bytes())
    }

    /// Loads and validates a checkpoint without executing anything.
    pub fn load(path: &Path) -> Result<Self, AiError> {
        let metadata = fs::metadata(path).map_err(|error| state_io("read", path, error))?;
        if metadata.len() > MAX_AGENT_STATE_BYTES as u64 {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "agent state `{}` is {} bytes; the limit is {MAX_AGENT_STATE_BYTES}",
                    path.display(),
                    metadata.len()
                ),
            ));
        }
        let text = super::bounded_io::read_to_string_bounded(path, MAX_AGENT_STATE_BYTES)
            .map_err(|error| state_io("read", path, error))?
            .ok_or_else(|| {
                AiError::new(
                    AI_E_INVALID_REQUEST,
                    format!(
                        "agent state `{}` exceeds the {MAX_AGENT_STATE_BYTES} byte limit",
                        path.display()
                    ),
                )
            })?;
        let value = json::parse(&text).map_err(|error| {
            AiError::new(
                AI_E_JSON,
                format!("invalid agent state `{}`: {error}", path.display()),
            )
        })?;
        Self::from_json(&value)
    }
}

fn state_error(message: impl Into<String>) -> AiError {
    AiError::new(
        AI_E_INVALID_REQUEST,
        format!("invalid agent state: {}", message.into()),
    )
}

fn state_io(action: &str, path: &Path, error: std::io::Error) -> AiError {
    AiError::new(
        AI_E_IO,
        format!(
            "failed to {action} agent state `{}`: {error}",
            path.display()
        ),
    )
}

fn validate_chars(field: &str, value: &str, max_chars: usize) -> Result<(), AiError> {
    if value.is_empty() {
        return Err(state_error(format!("`{field}` must not be empty")));
    }
    if value.chars().count() > max_chars {
        return Err(state_error(format!(
            "`{field}` exceeds {max_chars} characters"
        )));
    }
    Ok(())
}

fn validate_message(message: &Message, index: usize) -> Result<(), AiError> {
    if message.content.len() > MAX_STATE_CONTENT_PARTS {
        return Err(state_error(format!(
            "message {index} has {} content parts; the limit is {MAX_STATE_CONTENT_PARTS}",
            message.content.len()
        )));
    }
    for part in &message.content {
        match part {
            ContentPart::Text(text) => {
                if text.chars().count() > MAX_STATE_TEXT_CHARS {
                    return Err(state_error(format!(
                        "message {index} text exceeds {MAX_STATE_TEXT_CHARS} characters"
                    )));
                }
            }
            ContentPart::ImageUrl { url, detail } => {
                validate_chars("image url", url, MAX_STATE_URL_CHARS)?;
                if let Some(detail) = detail {
                    validate_chars("image detail", detail, MAX_STATE_LABEL_CHARS)?;
                }
            }
            ContentPart::AudioUrl { url } => {
                validate_chars("audio url", url, MAX_STATE_URL_CHARS)?;
            }
            ContentPart::VideoUrl { url } => {
                validate_chars("video url", url, MAX_STATE_URL_CHARS)?;
            }
        }
    }
    if let Some(name) = &message.name {
        validate_chars("message name", name, MAX_STATE_LABEL_CHARS)?;
    }
    if let Some(call_id) = &message.tool_call_id {
        validate_chars("tool call id", call_id, MAX_STATE_LABEL_CHARS)?;
    }
    for call in &message.tool_calls {
        validate_chars("tool call id", &call.id, MAX_STATE_LABEL_CHARS)?;
        validate_chars("tool call name", &call.name, MAX_STATE_LABEL_CHARS)?;
        if call.arguments.chars().count() > MAX_STATE_TEXT_CHARS {
            return Err(state_error(format!(
                "tool call `{}` arguments exceed {MAX_STATE_TEXT_CHARS} characters",
                call.id
            )));
        }
    }
    if message.role != Role::Assistant && !message.tool_calls.is_empty() {
        return Err(state_error(format!(
            "message {index} is a {} message and must not contain tool calls",
            message.role.as_str()
        )));
    }
    if message.role != Role::Tool && message.tool_call_id.is_some() {
        return Err(state_error(format!(
            "message {index} is a {} message and must not have a tool call id",
            message.role.as_str()
        )));
    }
    if message.role == Role::Tool {
        if message.tool_call_id.as_deref().is_none_or(str::is_empty) {
            return Err(state_error(format!(
                "tool result {index} is missing its tool call id"
            )));
        }
        if !message.tool_calls.is_empty() {
            return Err(state_error(format!(
                "tool result {index} must not contain tool calls"
            )));
        }
        if message
            .content
            .iter()
            .any(|part| !matches!(part, ContentPart::Text(_)))
        {
            return Err(state_error(format!(
                "tool result {index} must be text-only"
            )));
        }
    }
    Ok(())
}

fn validate_trace_event(event: &AgentTraceEvent, steps: u32) -> Result<(), AiError> {
    if event.step == 0 || event.step > steps {
        return Err(state_error(format!(
            "trace event step {} is outside 1..={steps}",
            event.step
        )));
    }
    match &event.kind {
        AgentTraceKind::Provider {
            tool_calls,
            finish_reason,
        } => {
            if *tool_calls as usize > MAX_STATE_TOOL_CALLS_PER_MESSAGE {
                return Err(state_error(format!(
                    "provider trace event has {tool_calls} tool calls; the limit is {MAX_STATE_TOOL_CALLS_PER_MESSAGE}"
                )));
            }
            if finish_reason.as_str().chars().count() > TRACE_LABEL_MAX_CHARS + 1 {
                return Err(state_error(
                    "provider finish reason exceeds the trace label limit",
                ));
            }
        }
        AgentTraceKind::Tool { name, outcome } => {
            validate_chars("tool trace name", name, TRACE_LABEL_MAX_CHARS + 1)?;
            if let AgentTraceOutcome::Error { code } = outcome {
                validate_chars("tool trace error code", code, TRACE_CODE_MAX_CHARS + 1)?;
            }
        }
        AgentTraceKind::Stopped { code } => {
            validate_chars("stopped trace code", code, TRACE_CODE_MAX_CHARS + 1)?;
            return Err(state_error(
                "a checkpoint cannot contain a stopped trace event",
            ));
        }
    }
    Ok(())
}

fn message_to_json(message: &Message) -> Json {
    let content = message.content.iter().map(content_part_to_json).collect();
    let mut entries: Vec<(String, Json)> = vec![
        ("role".to_string(), Json::from(message.role.as_str())),
        ("content".to_string(), Json::Array(content)),
    ];
    if let Some(name) = &message.name {
        entries.push(("name".to_string(), Json::from(name.clone())));
    }
    if let Some(call_id) = &message.tool_call_id {
        entries.push(("tool_call_id".to_string(), Json::from(call_id.clone())));
    }
    if !message.tool_calls.is_empty() {
        entries.push((
            "tool_calls".to_string(),
            Json::Array(message.tool_calls.iter().map(tool_call_to_json).collect()),
        ));
    }
    Json::Object(entries)
}

fn message_from_json(value: &Json) -> Result<Message, AiError> {
    let role = match value.get("role").and_then(Json::as_str) {
        Some("system") => Role::System,
        Some("user") => Role::User,
        Some("assistant") => Role::Assistant,
        Some("tool") => Role::Tool,
        Some(other) => return Err(state_error(format!("unknown message role `{other}`"))),
        None => return Err(state_error("message is missing a string `role`")),
    };
    let content = value
        .get("content")
        .and_then(Json::as_array)
        .ok_or_else(|| state_error("message is missing a `content` array"))?
        .iter()
        .map(content_part_from_json)
        .collect::<Result<Vec<_>, _>>()?;
    let name = optional_state_string(value, "name")?;
    let tool_call_id = optional_state_string(value, "tool_call_id")?;
    let tool_calls = match value.get("tool_calls") {
        Some(raw) => raw
            .as_array()
            .ok_or_else(|| state_error("`tool_calls` must be an array"))?
            .iter()
            .map(tool_call_from_json)
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    Ok(Message {
        role,
        content,
        name,
        tool_call_id,
        tool_calls,
    })
}

fn content_part_to_json(part: &ContentPart) -> Json {
    match part {
        ContentPart::Text(text) => Json::object([
            ("type", Json::from("text")),
            ("text", Json::from(text.clone())),
        ]),
        ContentPart::ImageUrl { url, detail } => {
            let mut entries: Vec<(String, Json)> = vec![
                ("type".to_string(), Json::from("image_url")),
                ("url".to_string(), Json::from(url.clone())),
            ];
            if let Some(detail) = detail {
                entries.push(("detail".to_string(), Json::from(detail.clone())));
            }
            Json::Object(entries)
        }
        ContentPart::AudioUrl { url } => Json::object([
            ("type", Json::from("audio_url")),
            ("url", Json::from(url.clone())),
        ]),
        ContentPart::VideoUrl { url } => Json::object([
            ("type", Json::from("video_url")),
            ("url", Json::from(url.clone())),
        ]),
    }
}

fn content_part_from_json(value: &Json) -> Result<ContentPart, AiError> {
    let kind = value
        .get("type")
        .and_then(Json::as_str)
        .ok_or_else(|| state_error("content part is missing a string `type`"))?;
    match kind {
        "text" => Ok(ContentPart::Text(state_string(value, "text")?)),
        "image_url" => Ok(ContentPart::ImageUrl {
            url: state_string(value, "url")?,
            detail: optional_state_string(value, "detail")?,
        }),
        "audio_url" => Ok(ContentPart::AudioUrl {
            url: state_string(value, "url")?,
        }),
        "video_url" => Ok(ContentPart::VideoUrl {
            url: state_string(value, "url")?,
        }),
        other => Err(state_error(format!("unknown content part type `{other}`"))),
    }
}

fn tool_call_to_json(call: &ToolCall) -> Json {
    Json::object([
        ("id", Json::from(call.id.clone())),
        ("name", Json::from(call.name.clone())),
        ("arguments", Json::from(call.arguments.clone())),
    ])
}

fn tool_call_from_json(value: &Json) -> Result<ToolCall, AiError> {
    Ok(ToolCall {
        id: state_string(value, "id")?,
        name: state_string(value, "name")?,
        arguments: state_string(value, "arguments")?,
    })
}

fn trace_event_to_json(event: &AgentTraceEvent) -> Json {
    let mut entries: Vec<(String, Json)> =
        vec![("step".to_string(), Json::from(u64::from(event.step)))];
    match &event.kind {
        AgentTraceKind::Provider {
            tool_calls,
            finish_reason,
        } => {
            entries.push(("kind".to_string(), Json::from("provider")));
            entries.push(("tool_calls".to_string(), Json::from(u64::from(*tool_calls))));
            entries.push((
                "finish_reason".to_string(),
                Json::from(finish_reason.as_str()),
            ));
        }
        AgentTraceKind::Tool { name, outcome } => {
            entries.push(("kind".to_string(), Json::from("tool")));
            entries.push(("name".to_string(), Json::from(name.clone())));
            match outcome {
                AgentTraceOutcome::Ok => {
                    entries.push(("outcome".to_string(), Json::from("ok")));
                }
                AgentTraceOutcome::Error { code } => {
                    entries.push(("outcome".to_string(), Json::from("error")));
                    entries.push(("code".to_string(), Json::from(code.clone())));
                }
            }
        }
        AgentTraceKind::Stopped { code } => {
            entries.push(("kind".to_string(), Json::from("stopped")));
            entries.push(("code".to_string(), Json::from(code.clone())));
        }
    }
    Json::Object(entries)
}

fn trace_event_from_json(value: &Json) -> Result<AgentTraceEvent, AiError> {
    let step = state_u32(value, "step")?;
    let kind = match value.get("kind").and_then(Json::as_str) {
        Some("provider") => {
            let tool_calls = state_u32(value, "tool_calls")?;
            let finish_reason = value
                .get("finish_reason")
                .and_then(Json::as_str)
                .ok_or_else(|| state_error("provider trace event is missing `finish_reason`"))?;
            AgentTraceKind::Provider {
                tool_calls,
                finish_reason: FinishReason::from_wire(Some(finish_reason)),
            }
        }
        Some("tool") => {
            let name = state_string(value, "name")?;
            let outcome = match value.get("outcome").and_then(Json::as_str) {
                Some("ok") => AgentTraceOutcome::Ok,
                Some("error") => AgentTraceOutcome::Error {
                    code: state_string(value, "code")?,
                },
                Some(other) => {
                    return Err(state_error(format!("unknown tool outcome `{other}`")));
                }
                None => return Err(state_error("tool trace event is missing `outcome`")),
            };
            AgentTraceKind::Tool { name, outcome }
        }
        Some("stopped") => AgentTraceKind::Stopped {
            code: state_string(value, "code")?,
        },
        Some(other) => return Err(state_error(format!("unknown trace kind `{other}`"))),
        None => return Err(state_error("trace event is missing a string `kind`")),
    };
    Ok(AgentTraceEvent { step, kind })
}

fn state_string(value: &Json, field: &str) -> Result<String, AiError> {
    value
        .get(field)
        .and_then(Json::as_str)
        .map(str::to_string)
        .ok_or_else(|| state_error(format!("missing string `{field}`")))
}

fn optional_state_string(value: &Json, field: &str) -> Result<Option<String>, AiError> {
    match value.get(field) {
        None | Some(Json::Null) => Ok(None),
        Some(raw) => raw
            .as_str()
            .map(|text| Some(text.to_string()))
            .ok_or_else(|| state_error(format!("`{field}` must be a string"))),
    }
}

fn state_u32(value: &Json, field: &str) -> Result<u32, AiError> {
    let raw = value
        .get(field)
        .and_then(Json::as_u64)
        .ok_or_else(|| state_error(format!("missing integer `{field}`")))?;
    u32::try_from(raw).map_err(|_| state_error(format!("`{field}` exceeds u32")))
}

fn state_u64(value: &Json, field: &str) -> Result<u64, AiError> {
    value
        .get(field)
        .and_then(Json::as_u64)
        .ok_or_else(|| state_error(format!("missing integer `{field}`")))
}

pub struct Agent {
    provider: Box<dyn Provider>,
    tools: ToolRegistry,
    config: AgentConfig,
    cancel: Option<Arc<AtomicBool>>,
    trace: Vec<AgentTraceEvent>,
}

impl Agent {
    pub fn new(provider: Box<dyn Provider>, tools: ToolRegistry, config: AgentConfig) -> Self {
        Self {
            provider,
            tools,
            config,
            cancel: None,
            trace: Vec::new(),
        }
    }

    pub fn with_cancel_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.cancel = Some(flag);
        self
    }

    pub fn tools(&self) -> &ToolRegistry {
        &self.tools
    }

    /// The trace of the most recent run, including a failed run. It is cleared
    /// at the start of each call to [`Agent::run`].
    pub fn last_trace(&self) -> &[AgentTraceEvent] {
        &self.trace
    }

    pub fn run(&mut self, task: &str) -> Result<AgentResult, AiError> {
        self.run_with_events(task, &mut |_| {})
    }

    /// Runs the agent and forwards provider stream events when
    /// [`AgentConfig::stream`] is enabled. Events are observational: tool
    /// calls run only after the provider has assembled complete arguments,
    /// and a cancelled run never executes another tool.
    pub fn run_with_events(
        &mut self,
        task: &str,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<AgentResult, AiError> {
        self.trace.clear();
        let messages = self.initial_messages(task);
        let budget = self.fresh_budget();
        self.run_inner(
            messages,
            budget,
            Usage::default(),
            on_event,
            &mut |_| Ok(()),
        )
    }

    /// Runs the agent and checkpoints after each complete tool batch.
    ///
    /// The callback runs only when every tool call from the completed step has
    /// a result message. Returning an error aborts the run. A crash *during* a
    /// tool batch can repeat that batch on resume; completed batches are never
    /// re-executed.
    pub fn run_with_checkpoint(
        &mut self,
        task: &str,
        checkpoint: &mut dyn FnMut(&AgentState) -> Result<(), AiError>,
    ) -> Result<AgentResult, AiError> {
        self.run_with_events_and_checkpoint(task, &mut |_| {}, checkpoint)
    }

    /// Runs with provider event forwarding and step-boundary checkpoints.
    pub fn run_with_events_and_checkpoint(
        &mut self,
        task: &str,
        on_event: &mut dyn FnMut(StreamEvent),
        checkpoint: &mut dyn FnMut(&AgentState) -> Result<(), AiError>,
    ) -> Result<AgentResult, AiError> {
        self.trace.clear();
        let messages = self.initial_messages(task);
        let budget = self.fresh_budget();
        self.run_inner(messages, budget, Usage::default(), on_event, checkpoint)
    }

    /// Resumes a run from a checkpoint created by a previous agent.
    ///
    /// The provider identity, model, and system prompt must match the agent
    /// that wrote the checkpoint. The tool registry is caller-supplied and must
    /// expose the same tools for the resumed steps.
    pub fn resume(
        &mut self,
        state: AgentState,
        checkpoint: &mut dyn FnMut(&AgentState) -> Result<(), AiError>,
    ) -> Result<AgentResult, AiError> {
        self.resume_with_events(state, &mut |_| {}, checkpoint)
    }

    /// Resumes a run with provider event forwarding and further checkpoints.
    pub fn resume_with_events(
        &mut self,
        state: AgentState,
        on_event: &mut dyn FnMut(StreamEvent),
        checkpoint: &mut dyn FnMut(&AgentState) -> Result<(), AiError>,
    ) -> Result<AgentResult, AiError> {
        self.validate_resume_state(&state)?;
        let budget =
            self.fresh_budget()
                .with_usage(state.usage.total_tokens, state.steps, state.tool_calls);
        let usage = state.usage;
        self.trace = state.trace.clone();
        self.run_inner(state.messages, budget, usage, on_event, checkpoint)
    }

    fn initial_messages(&self, task: &str) -> Vec<Message> {
        vec![
            Message::system(self.config.system_prompt.clone()),
            Message::user(task),
        ]
    }

    fn fresh_budget(&self) -> Budget {
        Budget::new(
            self.config.max_tokens,
            self.config.max_steps,
            self.config.max_tool_calls,
            self.config.max_wall_time,
        )
    }

    fn validate_resume_state(&self, state: &AgentState) -> Result<(), AiError> {
        state.validate()?;
        if state.provider != self.provider.id() {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "agent state was written by provider `{}`; this agent uses `{}`",
                    state.provider,
                    self.provider.id()
                ),
            ));
        }
        if state.model != self.config.model {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "agent state was written for model `{}`; this agent uses `{}`",
                    state.model, self.config.model
                ),
            ));
        }
        if state.messages[0].text_content() != self.config.system_prompt {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                "agent state system prompt does not match the configured system prompt",
            ));
        }
        if state.steps > self.config.max_steps {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "agent state has {} steps; max_steps is {}",
                    state.steps, self.config.max_steps
                ),
            ));
        }
        if state.tool_calls > self.config.max_tool_calls {
            return Err(AiError::new(
                AI_E_INVALID_REQUEST,
                format!(
                    "agent state has {} tool calls; max_tool_calls is {}",
                    state.tool_calls, self.config.max_tool_calls
                ),
            ));
        }
        Ok(())
    }

    fn run_inner(
        &mut self,
        mut messages: Vec<Message>,
        mut budget: Budget,
        mut usage: Usage,
        on_event: &mut dyn FnMut(StreamEvent),
        checkpoint: &mut dyn FnMut(&AgentState) -> Result<(), AiError>,
    ) -> Result<AgentResult, AiError> {
        let mut recent_tool_batches: VecDeque<[u8; 32]> = VecDeque::new();
        let recent_window = loop_window(self.config.max_repeated_tool_batches);
        loop {
            if let Err(error) = self.check_cancel() {
                self.trace
                    .push(AgentTraceEvent::stopped(budget.steps(), &error.code));
                return Err(error);
            }
            if let Err(error) = budget.begin_step() {
                self.trace
                    .push(AgentTraceEvent::stopped(budget.steps(), &error.code));
                return Err(error);
            }
            let mut request = ChatRequest::new(&self.config.model, messages.clone());
            request.tools = self.tools.specs_for(&self.config.capabilities);
            request.max_tokens = self.config.max_completion_tokens;
            request.timeout_ms = request_timeout_ms(self.config.request_timeout, &budget);
            let response = if self.config.stream {
                let cancel = self
                    .cancel
                    .as_ref()
                    .map_or_else(CancellationToken::new, |flag| {
                        CancellationToken::from_flag(flag.clone())
                    });
                let mut cancelled = false;
                let mut stream_event = |event: StreamEvent| {
                    if cancel.is_cancelled() {
                        cancelled = true;
                    }
                    on_event(event);
                };
                let result = self.provider.chat_stream_events_cancellable(
                    &request,
                    &mut budget,
                    &cancel,
                    &mut stream_event,
                );
                match result {
                    Ok(response) => {
                        if cancelled || cancel.is_cancelled() {
                            let error = AiError::new(AI_E_CANCELLED, "agent run cancelled");
                            self.trace
                                .push(AgentTraceEvent::stopped(budget.steps(), &error.code));
                            return Err(error);
                        }
                        response
                    }
                    Err(error) => {
                        self.trace
                            .push(AgentTraceEvent::stopped(budget.steps(), &error.code));
                        return Err(error);
                    }
                }
            } else {
                match self.provider.chat(&request, &mut budget) {
                    Ok(response) => response,
                    Err(error) => {
                        self.trace
                            .push(AgentTraceEvent::stopped(budget.steps(), &error.code));
                        return Err(error);
                    }
                }
            };
            add_usage(&mut usage, response.usage);
            let step = budget.steps();
            self.trace.push(AgentTraceEvent::provider(
                step,
                response.message.tool_calls.len(),
                response.finish_reason.clone(),
            ));
            if let Err(error) = validate_provider_response(&response) {
                self.trace.push(AgentTraceEvent::stopped(step, &error.code));
                return Err(error);
            }

            if response.message.tool_calls.is_empty() {
                return Ok(AgentResult {
                    text: response.message.text_content(),
                    steps: budget.steps(),
                    tool_calls: budget.tool_calls(),
                    usage,
                    trace: self.trace.clone(),
                });
            }

            let batch: Vec<(String, String)> = response
                .message
                .tool_calls
                .iter()
                .map(|call| (call.name.clone(), call.arguments.clone()))
                .collect();
            let fingerprint = tool_batch_fingerprint(&batch);
            recent_tool_batches.push_back(fingerprint);
            while recent_tool_batches.len() > recent_window {
                recent_tool_batches.pop_front();
            }
            let repeated = recent_tool_batches
                .iter()
                .filter(|seen| **seen == fingerprint)
                .count();
            if self.config.max_repeated_tool_batches > 0
                && repeated > self.config.max_repeated_tool_batches as usize
            {
                let error = AiError::new(
                    AI_E_LOOP,
                    format!(
                        "agent repeated the same tool batch {repeated} times within the last {} batches; the limit is {}",
                        recent_tool_batches.len(),
                        self.config.max_repeated_tool_batches
                    ),
                );
                self.trace.push(AgentTraceEvent::stopped(step, &error.code));
                return Err(error);
            }

            messages.push(response.message.clone());
            for call in &response.message.tool_calls {
                if let Err(error) = self.check_cancel() {
                    self.trace
                        .push(AgentTraceEvent::stopped(budget.steps(), &error.code));
                    return Err(error);
                }
                if let Err(error) = budget.record_tool_call() {
                    self.trace
                        .push(AgentTraceEvent::stopped(budget.steps(), &error.code));
                    return Err(error);
                }
                let arguments = match json::parse(&call.arguments) {
                    Ok(value) => value,
                    Err(error) => {
                        self.trace.push(AgentTraceEvent::tool(
                            step,
                            &call.name,
                            AgentTraceOutcome::error(AI_E_JSON),
                        ));
                        messages.push(Message::tool(
                            call.id.clone(),
                            format!("error: invalid JSON arguments: {error}"),
                        ));
                        continue;
                    }
                };
                let context = ToolContext {
                    capabilities: &self.config.capabilities,
                    approved: &self.config.approved_tools,
                    deadline: budget.deadline(),
                };
                let result = self.tools.call(&call.name, &arguments, &context);
                let (outcome, text) = match result {
                    Ok(value) => match value.to_compact_string_with_limit(MAX_TOOL_RESULT_BYTES) {
                        Some(text) => (AgentTraceOutcome::Ok, text),
                        None => (
                            AgentTraceOutcome::error(AI_E_RESPONSE_TOO_LARGE),
                            format!(
                                "error: tool result exceeds the {MAX_TOOL_RESULT_BYTES} byte limit"
                            ),
                        ),
                    },
                    Err(error) => (
                        AgentTraceOutcome::error(&error.code),
                        format!("error: {error}"),
                    ),
                };
                self.trace
                    .push(AgentTraceEvent::tool(step, &call.name, outcome));
                messages.push(Message::tool(call.id.clone(), text));
            }

            // Checkpoint only after every tool result for this step exists, so
            // a resumed run never repeats a completed batch. Do not overwrite a
            // resumable checkpoint once no further step can start.
            if budget.steps() < budget.max_steps() {
                let state = AgentState {
                    provider: self.provider.id().to_string(),
                    model: self.config.model.clone(),
                    messages: messages.clone(),
                    steps: budget.steps(),
                    tool_calls: budget.tool_calls(),
                    usage,
                    trace: self.trace.clone(),
                };
                if let Err(error) = checkpoint(&state) {
                    self.trace
                        .push(AgentTraceEvent::stopped(budget.steps(), &error.code));
                    return Err(error);
                }
            }
        }
    }

    fn check_cancel(&self) -> Result<(), AiError> {
        if self
            .cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return Err(AiError::new(AI_E_CANCELLED, "agent run cancelled"));
        }
        Ok(())
    }
}

fn add_usage(total: &mut Usage, usage: Usage) {
    total.prompt_tokens = total.prompt_tokens.saturating_add(usage.prompt_tokens);
    total.completion_tokens = total
        .completion_tokens
        .saturating_add(usage.completion_tokens);
    total.total_tokens = total.total_tokens.saturating_add(usage.total_tokens);
}

/// Effective provider timeout: the configured request timeout, clamped to the
/// remaining wall-clock budget. A zero or sub-millisecond remainder becomes
/// 1 ms so the provider still gets a valid positive timeout.
fn request_timeout_ms(configured: Option<Duration>, budget: &Budget) -> Option<u64> {
    let remaining = budget
        .deadline()
        .map(|deadline| deadline.saturating_duration_since(Instant::now()));
    let limit = match (configured, remaining) {
        (Some(configured), Some(remaining)) => Some(configured.min(remaining)),
        (Some(configured), None) => Some(configured),
        (None, Some(remaining)) => Some(remaining),
        (None, None) => None,
    }?;
    let millis = limit.as_millis().clamp(1, u128::from(u64::MAX));
    Some(millis as u64)
}

/// Validates a provider response before any tool is executed. Request
/// validation would catch these shapes on the next step, but the agent must not
/// execute a malformed batch first.
fn validate_provider_response(response: &ChatResponse) -> Result<(), AiError> {
    // A length or content_filter stop means the provider cut the response
    // short. Returning the visible text as a final answer would hide the
    // missing ending, and executing tool calls from that response could act on
    // a batch the model did not finish. Refuse before either path.
    if matches!(
        response.finish_reason,
        FinishReason::Length | FinishReason::ContentFilter
    ) {
        return Err(AiError::new(
            AI_E_PROVIDER,
            format!(
                "provider stopped with finish_reason `{}`; the response is incomplete",
                response.finish_reason.as_str()
            ),
        ));
    }
    if response.message.role != Role::Assistant {
        return Err(AiError::new(
            AI_E_PROVIDER,
            "provider returned a chat message that is not from the assistant role",
        ));
    }
    let calls = &response.message.tool_calls;
    if calls.is_empty() {
        if response.finish_reason == FinishReason::ToolCalls {
            return Err(AiError::new(
                AI_E_PROVIDER,
                "provider finished with `tool_calls` but returned no tool calls",
            ));
        }
        return Ok(());
    }
    if calls.len() > MAX_TOOL_CALLS_PER_RESPONSE {
        return Err(AiError::new(
            AI_E_PROVIDER,
            format!(
                "provider returned {} tool calls in one response; the limit is {MAX_TOOL_CALLS_PER_RESPONSE}",
                calls.len()
            ),
        ));
    }
    let mut ids: Vec<&str> = Vec::with_capacity(calls.len());
    for (index, call) in calls.iter().enumerate() {
        if call.id.trim().is_empty() {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} has an empty id"),
            ));
        }
        if call.id.len() > MAX_TOOL_CALL_ID_BYTES {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} id exceeds {MAX_TOOL_CALL_ID_BYTES} bytes"),
            ));
        }
        if call.name.trim().is_empty() {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} has an empty name"),
            ));
        }
        if call.name.len() > MAX_TOOL_CALL_NAME_BYTES {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} name exceeds {MAX_TOOL_CALL_NAME_BYTES} bytes"),
            ));
        }
        if call.arguments.len() > MAX_TOOL_CALL_ARGUMENT_BYTES {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!(
                    "provider tool call {index} arguments exceed {MAX_TOOL_CALL_ARGUMENT_BYTES} bytes"
                ),
            ));
        }
        if ids.contains(&call.id.as_str()) {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} repeats an earlier id"),
            ));
        }
        ids.push(call.id.as_str());
    }
    Ok(())
}

/// Convenience constructor for a provider response that requests one tool call.
pub fn tool_call_response(model: &str, id: &str, name: &str, arguments: &str) -> ChatResponse {
    ChatResponse {
        id: None,
        model: model.into(),
        message: Message {
            role: super::provider::Role::Assistant,
            content: Vec::new(),
            name: None,
            tool_call_id: None,
            tool_calls: vec![super::provider::ToolCall {
                id: id.into(),
                name: name.into(),
                arguments: arguments.into(),
            }],
        },
        finish_reason: super::provider::FinishReason::ToolCalls,
        usage: Usage::new(5, 5),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::mock::MockProvider;
    use crate::ai::provider::{
        AI_E_CANCELLED, AI_E_CAPABILITY, AI_E_JSON, AI_E_LOOP, AI_E_PROVIDER,
        AI_E_RESPONSE_TOO_LARGE, AI_E_STEPS, FinishReason, ProviderCapabilities, Role, ToolCall,
        ToolSpec,
    };
    use crate::ai::stream::ToolCallDelta;
    use crate::ai::tools::{Capability, Tool, ToolError, ToolPolicy, WordCountTool};
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    fn config() -> AgentConfig {
        AgentConfig {
            model: "mock".into(),
            max_steps: 4,
            ..AgentConfig::default()
        }
    }

    struct TimeoutCapturingProvider {
        seen: Arc<Mutex<Vec<Option<u64>>>>,
        response: ChatResponse,
    }

    impl Provider for TimeoutCapturingProvider {
        fn id(&self) -> &str {
            "mock"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::mock()
        }

        fn chat(
            &self,
            request: &ChatRequest,
            _budget: &mut Budget,
        ) -> Result<ChatResponse, AiError> {
            self.seen.lock().unwrap().push(request.timeout_ms);
            Ok(self.response.clone())
        }
    }

    #[test]
    fn clamps_request_timeouts_to_the_remaining_wall_clock() {
        let budget = Budget::new(None, 1, 0, None);
        assert_eq!(request_timeout_ms(None, &budget), None);
        assert_eq!(
            request_timeout_ms(Some(Duration::from_secs(5)), &budget),
            Some(5_000)
        );

        let budget = Budget::new(None, 1, 0, Some(Duration::from_secs(30)));
        for configured in [None, Some(Duration::from_secs(60))] {
            let timeout = request_timeout_ms(configured, &budget).unwrap();
            assert!(
                (29_000..=30_000).contains(&timeout),
                "configured {configured:?} produced {timeout}"
            );
        }

        let expired = Budget::new(None, 1, 0, Some(Duration::ZERO));
        assert_eq!(
            request_timeout_ms(Some(Duration::from_secs(1)), &expired),
            Some(1)
        );
    }

    #[test]
    fn sends_the_effective_request_timeout_to_the_provider() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = TimeoutCapturingProvider {
            seen: seen.clone(),
            response: ChatResponse::text("mock", "done"),
        };
        let mut agent_config = config();
        agent_config.max_wall_time = Some(Duration::from_secs(30));
        agent_config.request_timeout = Some(Duration::from_secs(2));
        let mut agent = Agent::new(Box::new(provider), ToolRegistry::new(), agent_config);
        agent.run("hi").unwrap();
        assert_eq!(seen.lock().unwrap().as_slice(), &[Some(2_000)]);

        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = TimeoutCapturingProvider {
            seen: seen.clone(),
            response: ChatResponse::text("mock", "done"),
        };
        let mut agent_config = config();
        agent_config.max_wall_time = Some(Duration::from_secs(30));
        let mut agent = Agent::new(Box::new(provider), ToolRegistry::new(), agent_config);
        agent.run("hi").unwrap();
        let timeout = seen.lock().unwrap()[0].unwrap();
        assert!((29_000..=30_000).contains(&timeout), "timeout: {timeout}");
    }

    struct HugeTool;

    impl Tool for HugeTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "huge".into(),
                description: "returns an oversized result".into(),
                parameters: Json::object([("type", Json::from("object"))]),
            }
        }

        fn required_capabilities(&self) -> Vec<Capability> {
            Vec::new()
        }

        fn call(&self, _arguments: &Json, _context: &ToolContext<'_>) -> Result<Json, ToolError> {
            Ok(Json::from("x".repeat(MAX_TOOL_RESULT_BYTES + 1)))
        }
    }

    #[test]
    fn executes_a_tool_and_returns_the_final_answer() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "word_count",
                    r#"{"text":"one two"}"#,
                )),
                Ok(ChatResponse::text("mock", "done")),
            ],
        );
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(2))
            .unwrap();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let result = agent.run("count the words").unwrap();
        assert_eq!(result.text, "done");
        assert_eq!(result.steps, 2);
        assert_eq!(result.tool_calls, 1);
        assert_eq!(agent.tools().calls("word_count"), 1);
    }

    #[test]
    fn refuses_incomplete_answers_and_truncated_tool_batches() {
        for reason in [FinishReason::Length, FinishReason::ContentFilter] {
            let provider = MockProvider::new(
                "mock",
                vec![Ok(ChatResponse {
                    finish_reason: reason.clone(),
                    ..ChatResponse::text("mock", "visible prefix")
                })],
            );
            let mut tools = ToolRegistry::new();
            tools
                .register(Box::new(WordCountTool), ToolPolicy::auto(2))
                .unwrap();
            let mut agent = Agent::new(Box::new(provider), tools, config());
            let error = agent.run("question").unwrap_err();
            assert_eq!(error.code, AI_E_PROVIDER);
            assert!(error.message.contains(reason.as_str()));
        }

        // A tool batch from a truncated response must not execute.
        let mut truncated = tool_call_response("mock", "1", "word_count", r#"{"text":"a b"}"#);
        truncated.finish_reason = FinishReason::Length;
        let provider = MockProvider::new("mock", vec![Ok(truncated)]);
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(2))
            .unwrap();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let error = agent.run("count the words").unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert_eq!(agent.tools().calls("word_count"), 0);
    }

    fn response_with_calls(calls: Vec<ToolCall>) -> ChatResponse {
        ChatResponse {
            id: None,
            model: "mock".into(),
            message: Message {
                role: Role::Assistant,
                content: Vec::new(),
                name: None,
                tool_call_id: None,
                tool_calls: calls,
            },
            finish_reason: FinishReason::ToolCalls,
            usage: Usage::default(),
        }
    }

    #[test]
    fn rejects_duplicate_or_empty_tool_call_identities_before_execution() {
        let cases = [
            vec![
                ToolCall {
                    id: "same".into(),
                    name: "word_count".into(),
                    arguments: r#"{"text":"a"}"#.into(),
                },
                ToolCall {
                    id: "same".into(),
                    name: "word_count".into(),
                    arguments: r#"{"text":"b"}"#.into(),
                },
            ],
            vec![ToolCall {
                id: " ".into(),
                name: "word_count".into(),
                arguments: "{}".into(),
            }],
            vec![ToolCall {
                id: "1".into(),
                name: " ".into(),
                arguments: "{}".into(),
            }],
        ];
        for calls in cases {
            let provider = MockProvider::new(
                "mock",
                vec![
                    Ok(response_with_calls(calls)),
                    Ok(ChatResponse::text("mock", "done")),
                ],
            );
            let mut tools = ToolRegistry::new();
            tools
                .register(Box::new(WordCountTool), ToolPolicy::auto(4))
                .unwrap();
            let mut agent = Agent::new(Box::new(provider), tools, config());
            let error = agent.run("bad calls").unwrap_err();
            assert_eq!(error.code, AI_E_PROVIDER);
            assert_eq!(agent.tools().calls("word_count"), 0);
        }
    }

    #[test]
    fn stops_consecutive_identical_tool_batches() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "word_count",
                    r#"{"text":"a b"}"#,
                )),
                Ok(tool_call_response(
                    "mock",
                    "2",
                    "word_count",
                    r#"{"text":"a b"}"#,
                )),
                Ok(tool_call_response(
                    "mock",
                    "3",
                    "word_count",
                    r#"{"text":"a b"}"#,
                )),
                Ok(ChatResponse::text("mock", "done")),
            ],
        );
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(8))
            .unwrap();
        let mut config = config();
        config.max_steps = 8;
        config.max_repeated_tool_batches = 2;
        let mut agent = Agent::new(Box::new(provider), tools, config);
        let error = agent.run("loop").unwrap_err();
        assert_eq!(error.code, AI_E_LOOP);
        assert_eq!(agent.tools().calls("word_count"), 2);
        assert!(agent.last_trace().iter().any(|event| matches!(
            &event.kind,
            AgentTraceKind::Stopped { code } if code == AI_E_LOOP
        )));
    }

    #[test]
    fn stops_alternating_tool_batches() {
        // Alternating batches A, B, A, B evade a comparison against only the
        // immediately previous batch. The recent-batch window must catch the
        // third occurrence of A.
        let mut scripted = Vec::new();
        for (id, text) in [("1", "a"), ("2", "b"), ("3", "a"), ("4", "b"), ("5", "a")] {
            scripted.push(Ok(tool_call_response(
                "mock",
                id,
                "word_count",
                &format!(r#"{{"text":"{text}"}}"#),
            )));
        }
        scripted.push(Ok(ChatResponse::text("mock", "done")));
        let provider = MockProvider::new("mock", scripted);
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(8))
            .unwrap();
        let mut config = config();
        config.max_steps = 8;
        config.max_repeated_tool_batches = 2;
        let mut agent = Agent::new(Box::new(provider), tools, config);
        let error = agent.run("cycle").unwrap_err();
        assert_eq!(error.code, AI_E_LOOP);
        assert_eq!(agent.tools().calls("word_count"), 4);
    }

    #[test]
    fn allows_alternating_batches_below_the_limit() {
        let mut scripted = Vec::new();
        for (id, text) in [("1", "a"), ("2", "b"), ("3", "a"), ("4", "b")] {
            scripted.push(Ok(tool_call_response(
                "mock",
                id,
                "word_count",
                &format!(r#"{{"text":"{text}"}}"#),
            )));
        }
        scripted.push(Ok(ChatResponse::text("mock", "done")));
        let provider = MockProvider::new("mock", scripted);
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(8))
            .unwrap();
        let mut config = config();
        config.max_steps = 8;
        config.max_repeated_tool_batches = 2;
        let mut agent = Agent::new(Box::new(provider), tools, config);
        let result = agent.run("alternate").unwrap();
        assert_eq!(result.text, "done");
        assert_eq!(agent.tools().calls("word_count"), 4);
    }

    #[test]
    fn loop_detection_can_be_disabled() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "word_count",
                    r#"{"text":"a"}"#,
                )),
                Ok(tool_call_response(
                    "mock",
                    "2",
                    "word_count",
                    r#"{"text":"a"}"#,
                )),
                Ok(ChatResponse::text("mock", "done")),
            ],
        );
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(8))
            .unwrap();
        let mut config = config();
        config.max_repeated_tool_batches = 0;
        let mut agent = Agent::new(Box::new(provider), tools, config);
        assert_eq!(agent.run("repeat").unwrap().text, "done");
        assert_eq!(agent.tools().calls("word_count"), 2);
    }

    #[test]
    fn bounds_tool_results_and_reports_the_error_in_the_trace() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response("mock", "1", "huge", "{}")),
                Ok(ChatResponse::text("mock", "done")),
            ],
        );
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(HugeTool), ToolPolicy::auto(1))
            .unwrap();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let result = agent.run("huge").unwrap();
        assert_eq!(result.text, "done");
        assert!(result.trace.iter().any(|event| matches!(
            &event.kind,
            AgentTraceKind::Tool {
                name,
                outcome: AgentTraceOutcome::Error { code }
            } if name == "huge" && code == AI_E_RESPONSE_TOO_LARGE
        )));
    }

    #[test]
    fn denied_tools_do_not_execute_and_the_agent_can_recover() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "read_text_file",
                    r#"{"path":"/etc/passwd"}"#,
                )),
                Ok(ChatResponse::text("mock", "recovered")),
            ],
        );
        let tools = ToolRegistry::new();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let result = agent.run("read a file").unwrap();
        assert_eq!(result.text, "recovered");
        assert_eq!(result.tool_calls, 1);
    }

    #[test]
    fn enforces_the_step_limit() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "word_count",
                    r#"{"text":"a"}"#,
                )),
                Ok(tool_call_response(
                    "mock",
                    "2",
                    "word_count",
                    r#"{"text":"b"}"#,
                )),
            ],
        );
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(4))
            .unwrap();
        let mut config = config();
        config.max_steps = 1;
        let mut agent = Agent::new(Box::new(provider), tools, config);
        assert_eq!(agent.run("loop").unwrap_err().code, AI_E_STEPS);
    }

    #[test]
    fn honours_the_cancellation_flag() {
        let provider = MockProvider::from_texts("mock", &["never"]);
        let tools = ToolRegistry::new();
        let flag = Arc::new(AtomicBool::new(true));
        let mut agent = Agent::new(Box::new(provider), tools, config()).with_cancel_flag(flag);
        assert_eq!(agent.run("stop").unwrap_err().code, AI_E_CANCELLED);
    }

    struct StreamingStep {
        events: Vec<StreamEvent>,
        response: Result<ChatResponse, AiError>,
    }

    struct StreamingProvider {
        steps: RefCell<VecDeque<StreamingStep>>,
        calls: Cell<u32>,
    }

    impl StreamingProvider {
        fn new(steps: Vec<StreamingStep>) -> Self {
            Self {
                steps: RefCell::new(steps.into()),
                calls: Cell::new(0),
            }
        }
    }

    impl Provider for StreamingProvider {
        fn id(&self) -> &str {
            "streaming-stub"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::mock()
        }

        fn chat(
            &self,
            _request: &ChatRequest,
            _budget: &mut Budget,
        ) -> Result<ChatResponse, AiError> {
            Err(AiError::new(AI_E_PROVIDER, "buffered chat is not scripted"))
        }

        fn chat_stream_events_cancellable(
            &self,
            _request: &ChatRequest,
            _budget: &mut Budget,
            cancel: &CancellationToken,
            on_event: &mut dyn FnMut(StreamEvent),
        ) -> Result<ChatResponse, AiError> {
            self.calls.set(self.calls.get() + 1);
            let step = self
                .steps
                .borrow_mut()
                .pop_front()
                .expect("scripted stream step");
            for event in step.events {
                if cancel.is_cancelled() {
                    return Err(AiError::new(AI_E_CANCELLED, "stream cancelled by caller"));
                }
                on_event(event);
            }
            if cancel.is_cancelled() {
                return Err(AiError::new(AI_E_CANCELLED, "stream cancelled by caller"));
            }
            step.response
        }
    }

    fn streaming_tool_step() -> StreamingStep {
        StreamingStep {
            events: vec![
                StreamEvent::TextDelta("counting ".into()),
                StreamEvent::ToolCallDelta(ToolCallDelta {
                    index: 0,
                    id: Some("1".into()),
                    name: Some("word_count".into()),
                    arguments: r#"{"text":"one two"}"#.into(),
                }),
            ],
            response: Ok(tool_call_response(
                "stub",
                "1",
                "word_count",
                r#"{"text":"one two"}"#,
            )),
        }
    }

    #[test]
    fn streams_events_and_executes_assembled_tool_calls_once() {
        let provider = StreamingProvider::new(vec![
            streaming_tool_step(),
            StreamingStep {
                events: vec![StreamEvent::TextDelta("done".into())],
                response: Ok(ChatResponse::text("stub", "done")),
            },
        ]);
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(2))
            .unwrap();
        let mut config = config();
        config.stream = true;
        let mut agent = Agent::new(Box::new(provider), tools, config);
        let mut events = Vec::new();
        let result = agent
            .run_with_events("count the words", &mut |event| events.push(event))
            .unwrap();
        assert_eq!(result.text, "done");
        assert_eq!(result.steps, 2);
        assert_eq!(result.tool_calls, 1);
        assert_eq!(agent.tools().calls("word_count"), 1);
        assert_eq!(
            events,
            vec![
                StreamEvent::TextDelta("counting ".into()),
                StreamEvent::ToolCallDelta(ToolCallDelta {
                    index: 0,
                    id: Some("1".into()),
                    name: Some("word_count".into()),
                    arguments: r#"{"text":"one two"}"#.into(),
                }),
                StreamEvent::TextDelta("done".into()),
            ]
        );
    }

    #[test]
    fn cancellation_during_a_stream_prevents_tool_execution() {
        let provider = StreamingProvider::new(vec![streaming_tool_step()]);
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(2))
            .unwrap();
        let mut config = config();
        config.stream = true;
        let flag = Arc::new(AtomicBool::new(false));
        let mut agent =
            Agent::new(Box::new(provider), tools, config).with_cancel_flag(flag.clone());
        let mut events = Vec::new();
        let error = agent
            .run_with_events("count the words", &mut |event| {
                events.push(event);
                flag.store(true, Ordering::Relaxed);
            })
            .unwrap_err();
        assert_eq!(error.code, AI_E_CANCELLED);
        assert_eq!(events.len(), 1);
        assert_eq!(agent.tools().calls("word_count"), 0);
        assert_eq!(
            agent.last_trace().last().map(|event| &event.kind),
            Some(&AgentTraceKind::Stopped {
                code: AI_E_CANCELLED.into()
            })
        );
    }

    #[test]
    fn reports_capability_errors_as_tool_messages() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response("mock", "1", "missing_tool", "{}")),
                Ok(ChatResponse::text("mock", "ok")),
            ],
        );
        let tools = ToolRegistry::new();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let result = agent.run("call a missing tool").unwrap();
        assert_eq!(result.text, "ok");
        assert_eq!(result.tool_calls, 1);
        assert_eq!(AI_E_CAPABILITY, "AI_E_CAPABILITY");
    }

    #[test]
    fn records_a_metadata_only_trace() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "word_count",
                    r#"{"text":"one two"}"#,
                )),
                Ok(ChatResponse::text("mock", "done")),
            ],
        );
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(2))
            .unwrap();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let result = agent.run("count the words").unwrap();
        assert_eq!(
            result.trace,
            vec![
                AgentTraceEvent {
                    step: 1,
                    kind: AgentTraceKind::Provider {
                        tool_calls: 1,
                        finish_reason: FinishReason::ToolCalls,
                    },
                },
                AgentTraceEvent {
                    step: 1,
                    kind: AgentTraceKind::Tool {
                        name: "word_count".into(),
                        outcome: AgentTraceOutcome::Ok,
                    },
                },
                AgentTraceEvent {
                    step: 2,
                    kind: AgentTraceKind::Provider {
                        tool_calls: 0,
                        finish_reason: FinishReason::Stop,
                    },
                },
            ]
        );
        assert_eq!(agent.last_trace(), result.trace.as_slice());
    }

    #[test]
    fn traces_denied_tools_by_error_code() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "read_text_file",
                    r#"{"path":"/etc/passwd"}"#,
                )),
                Ok(ChatResponse::text("mock", "recovered")),
            ],
        );
        let tools = ToolRegistry::new();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let result = agent.run("read a file").unwrap();
        assert_eq!(
            result.trace[1],
            AgentTraceEvent {
                step: 1,
                kind: AgentTraceKind::Tool {
                    name: "read_text_file".into(),
                    outcome: AgentTraceOutcome::Error {
                        code: AI_E_CAPABILITY.into(),
                    },
                },
            }
        );
    }

    #[test]
    fn traces_invalid_tool_arguments_without_copying_them() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "word_count",
                    "secret-not-json",
                )),
                Ok(ChatResponse::text("mock", "ok")),
            ],
        );
        let tools = ToolRegistry::new();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let result = agent.run("bad arguments").unwrap();
        assert_eq!(
            result.trace[1],
            AgentTraceEvent {
                step: 1,
                kind: AgentTraceKind::Tool {
                    name: "word_count".into(),
                    outcome: AgentTraceOutcome::Error {
                        code: AI_E_JSON.into(),
                    },
                },
            }
        );
        assert!(!format!("{:?}", result.trace).contains("secret-not-json"));
    }

    #[test]
    fn traces_the_terminal_limit_error() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "word_count",
                    r#"{"text":"a"}"#,
                )),
                Ok(tool_call_response(
                    "mock",
                    "2",
                    "word_count",
                    r#"{"text":"b"}"#,
                )),
            ],
        );
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(4))
            .unwrap();
        let mut config = config();
        config.max_steps = 1;
        let mut agent = Agent::new(Box::new(provider), tools, config);
        assert_eq!(agent.run("loop").unwrap_err().code, AI_E_STEPS);
        assert_eq!(
            agent.last_trace().last(),
            Some(&AgentTraceEvent {
                step: 1,
                kind: AgentTraceKind::Stopped {
                    code: AI_E_STEPS.into(),
                },
            })
        );
    }

    #[test]
    fn traces_initial_cancellation() {
        let provider = MockProvider::from_texts("mock", &["never"]);
        let tools = ToolRegistry::new();
        let flag = Arc::new(AtomicBool::new(true));
        let mut agent = Agent::new(Box::new(provider), tools, config()).with_cancel_flag(flag);
        assert_eq!(agent.run("stop").unwrap_err().code, AI_E_CANCELLED);
        assert_eq!(
            agent.last_trace(),
            &[AgentTraceEvent {
                step: 0,
                kind: AgentTraceKind::Stopped {
                    code: AI_E_CANCELLED.into(),
                },
            }]
        );
    }

    #[test]
    fn bounds_model_controlled_trace_labels() {
        let long_name = "é".repeat(300);
        let long_reason = "r".repeat(300);
        let response = ChatResponse {
            id: None,
            model: "mock".into(),
            message: Message {
                role: Role::Assistant,
                content: Vec::new(),
                name: None,
                tool_call_id: None,
                tool_calls: vec![ToolCall {
                    id: "1".into(),
                    name: long_name.clone(),
                    arguments: "{}".into(),
                }],
            },
            finish_reason: FinishReason::Other(long_reason),
            usage: Usage::default(),
        };
        let provider = MockProvider::new(
            "mock",
            vec![Ok(response), Ok(ChatResponse::text("mock", "done"))],
        );
        let tools = ToolRegistry::new();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let error = agent.run("bounded trace").unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert!(error.message.contains("name exceeds"));

        match &agent.last_trace()[0].kind {
            AgentTraceKind::Provider {
                finish_reason: FinishReason::Other(value),
                ..
            } => {
                assert_eq!(value.chars().count(), TRACE_LABEL_MAX_CHARS + 1);
                assert!(value.ends_with('…'));
            }
            other => panic!("unexpected provider trace: {other:?}"),
        }
        let trace = format!("{:?}", agent.last_trace());
        assert!(!trace.contains(&long_name));
        assert!(!trace.contains(&"r".repeat(200)));
    }

    fn temp_state_dir(label: &str) -> std::path::PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "vantyx-agent-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn sample_state() -> AgentState {
        let config = AgentConfig::default();
        AgentState {
            provider: "mock".into(),
            model: config.model.clone(),
            messages: vec![
                Message::system(config.system_prompt.clone()),
                Message::user("count the words"),
                Message {
                    role: Role::Assistant,
                    content: Vec::new(),
                    name: None,
                    tool_call_id: None,
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "word_count".into(),
                        arguments: r#"{"text":"one two"}"#.into(),
                    }],
                },
                Message::tool("1", r#"{"words":2}"#),
            ],
            steps: 1,
            tool_calls: 1,
            usage: Usage::new(5, 5),
            trace: vec![
                AgentTraceEvent {
                    step: 1,
                    kind: AgentTraceKind::Provider {
                        tool_calls: 1,
                        finish_reason: FinishReason::ToolCalls,
                    },
                },
                AgentTraceEvent {
                    step: 1,
                    kind: AgentTraceKind::Tool {
                        name: "word_count".into(),
                        outcome: AgentTraceOutcome::Ok,
                    },
                },
            ],
        }
    }

    struct InspectingProvider {
        seen: Arc<Mutex<Vec<Vec<Message>>>>,
        response: Result<ChatResponse, AiError>,
    }

    impl Provider for InspectingProvider {
        fn id(&self) -> &str {
            "mock"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::mock()
        }

        fn chat(
            &self,
            request: &ChatRequest,
            _budget: &mut Budget,
        ) -> Result<ChatResponse, AiError> {
            self.seen.lock().unwrap().push(request.messages.clone());
            self.response.clone()
        }
    }

    #[test]
    fn checkpoint_round_trips_and_resumes_without_repeating_tools() {
        let directory = temp_state_dir("resume");
        let path = directory.join("state.json");
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "word_count",
                    r#"{"text":"one two"}"#,
                )),
                Ok(ChatResponse::text("mock", "not reached")),
            ],
        );
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(2))
            .unwrap();
        let mut agent = Agent::new(Box::new(provider), tools, config());
        let mut checkpoints = 0;
        let error = agent
            .run_with_checkpoint("count the words", &mut |state| {
                checkpoints += 1;
                state.save(&path).unwrap();
                Err(AiError::new("TEST_STOP", "stop after checkpoint"))
            })
            .unwrap_err();
        assert_eq!(error.code, "TEST_STOP");
        assert_eq!(checkpoints, 1);
        assert_eq!(agent.tools().calls("word_count"), 1);

        let state = AgentState::load(&path).unwrap();
        assert_eq!(state.steps, 1);
        assert_eq!(state.tool_calls, 1);
        assert_eq!(state.messages.len(), 4);
        assert_eq!(state.messages.last().unwrap().role, Role::Tool);
        assert!(matches!(
            state.trace.last().map(|event| &event.kind),
            Some(AgentTraceKind::Tool { .. })
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let tool_result = state.messages.last().unwrap().text_content();

        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = InspectingProvider {
            seen: seen.clone(),
            response: Ok(ChatResponse::text("mock", "done")),
        };
        let mut agent = Agent::new(Box::new(provider), ToolRegistry::new(), config());
        let result = agent.resume(state, &mut |_| Ok(())).unwrap();
        assert_eq!(result.text, "done");
        assert_eq!(result.steps, 2);
        assert_eq!(result.tool_calls, 1);
        assert!(result.usage.total_tokens > 0);
        assert_eq!(result.trace.len(), 3);

        let requests = seen.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].len(), 4);
        assert_eq!(requests[0].last().unwrap().role, Role::Tool);
        assert_eq!(requests[0].last().unwrap().text_content(), tool_result);
        assert_eq!(
            requests[0]
                .iter()
                .filter(|message| message.role == Role::Assistant)
                .count(),
            1
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn resume_rejects_provider_model_and_prompt_mismatches() {
        let state = sample_state();

        let provider = MockProvider::from_texts("mock", &["done"]);
        let mut mismatched_config = config();
        mismatched_config.model = "other".into();
        let mut agent = Agent::new(Box::new(provider), ToolRegistry::new(), mismatched_config);
        let error = agent.resume(state.clone(), &mut |_| Ok(())).unwrap_err();
        assert_eq!(error.code, AI_E_INVALID_REQUEST);
        assert!(error.message.contains("model `mock`"));

        let provider = MockProvider::from_texts("mock", &["done"]);
        let mut agent = Agent::new(Box::new(provider), ToolRegistry::new(), config());
        let mut wrong_provider = state.clone();
        wrong_provider.provider = "other".into();
        let error = agent.resume(wrong_provider, &mut |_| Ok(())).unwrap_err();
        assert_eq!(error.code, AI_E_INVALID_REQUEST);
        assert!(error.message.contains("provider `other`"));

        let provider = MockProvider::from_texts("mock", &["done"]);
        let mut wrong_prompt = config();
        wrong_prompt.system_prompt = "a different prompt".into();
        let mut agent = Agent::new(Box::new(provider), ToolRegistry::new(), wrong_prompt);
        let error = agent.resume(state, &mut |_| Ok(())).unwrap_err();
        assert_eq!(error.code, AI_E_INVALID_REQUEST);
        assert!(error.message.contains("system prompt"));
    }

    #[test]
    fn state_validation_rejects_incomplete_or_stopped_checkpoints() {
        let state = sample_state();
        let round_trip = AgentState::from_json(&state.to_json()).unwrap();
        assert_eq!(round_trip, state);

        let mut missing_result = state.clone();
        missing_result.messages.pop();
        assert_eq!(
            missing_result.validate().unwrap_err().code,
            AI_E_INVALID_REQUEST
        );

        let mut no_tool_calls = state.clone();
        no_tool_calls.messages[2].tool_calls.clear();
        assert!(no_tool_calls.validate().is_err());

        let mut user_with_calls = state.clone();
        user_with_calls.messages[1].tool_calls = state.messages[2].tool_calls.clone();
        assert!(user_with_calls.validate().is_err());

        let mut assistant_with_result_id = state.clone();
        assistant_with_result_id.messages[2].tool_call_id = Some("1".into());
        assert!(assistant_with_result_id.validate().is_err());

        let mut duplicate_calls = state.clone();
        duplicate_calls.messages[2]
            .tool_calls
            .push(state.messages[2].tool_calls[0].clone());
        duplicate_calls.messages.push(state.messages[3].clone());
        assert!(duplicate_calls.validate().is_err());

        let mut stopped_trace = state.clone();
        stopped_trace.trace.push(AgentTraceEvent {
            step: 1,
            kind: AgentTraceKind::Stopped {
                code: AI_E_STEPS.into(),
            },
        });
        assert!(stopped_trace.validate().is_err());

        let mut inconsistent_usage = state.clone();
        inconsistent_usage.usage.total_tokens =
            inconsistent_usage.usage.prompt_tokens + inconsistent_usage.usage.completion_tokens - 1;
        let error = inconsistent_usage.validate().unwrap_err();
        assert_eq!(error.code, AI_E_INVALID_REQUEST);
        assert!(error.message.contains("total_tokens"));

        let mut wrong_version = state.to_json();
        if let Json::Object(entries) = &mut wrong_version {
            for (key, value) in entries.iter_mut() {
                if key == "version" {
                    *value = Json::from(2u64);
                }
            }
        }
        assert_eq!(
            AgentState::from_json(&wrong_version).unwrap_err().code,
            AI_E_INVALID_REQUEST
        );
    }

    #[test]
    fn state_loader_rejects_oversized_files() {
        let directory = temp_state_dir("oversized");
        let path = directory.join("state.json");
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_AGENT_STATE_BYTES as u64 + 1).unwrap();
        drop(file);
        let error = AgentState::load(&path).unwrap_err();
        assert_eq!(error.code, AI_E_INVALID_REQUEST);
        assert!(error.message.contains("limit"));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn resume_enforces_seeded_step_budget() {
        let mut state = sample_state();
        state.steps = config().max_steps;
        let provider = MockProvider::from_texts("mock", &["never"]);
        let mut agent = Agent::new(Box::new(provider), ToolRegistry::new(), config());
        let error = agent.resume(state, &mut |_| Ok(())).unwrap_err();
        assert_eq!(error.code, AI_E_STEPS);
        assert_eq!(
            agent.last_trace().last().map(|event| &event.kind),
            Some(&AgentTraceKind::Stopped {
                code: AI_E_STEPS.into()
            })
        );
    }

    #[test]
    fn does_not_overwrite_the_checkpoint_at_the_step_limit() {
        let provider = MockProvider::new(
            "mock",
            vec![
                Ok(tool_call_response(
                    "mock",
                    "1",
                    "word_count",
                    r#"{"text":"a"}"#,
                )),
                Ok(tool_call_response(
                    "mock",
                    "2",
                    "word_count",
                    r#"{"text":"b"}"#,
                )),
            ],
        );
        let mut tools = ToolRegistry::new();
        tools
            .register(Box::new(WordCountTool), ToolPolicy::auto(4))
            .unwrap();
        let mut config = config();
        config.max_steps = 1;
        let mut agent = Agent::new(Box::new(provider), tools, config);
        let mut checkpoints = 0;
        let error = agent
            .run_with_checkpoint("loop", &mut |_| {
                checkpoints += 1;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.code, AI_E_STEPS);
        assert_eq!(checkpoints, 0);
    }
}
