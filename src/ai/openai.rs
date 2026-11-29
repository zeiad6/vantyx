//! OpenAI-compatible chat and model-list adapter.
//!
//! The adapter speaks the `/v1/chat/completions` and `/v1/models` shapes used
//! by OpenAI, Ollama, llama.cpp, LM Studio, mistral.rs, and compatible cloud
//! gateways. It maps unsupported parameters to explicit errors rather than
//! dropping them.

use super::budget::Budget;
use super::embedding::Vector;
use super::http::{HttpResponse, StreamHandlers, Transport};
use super::json::{self, Json};
use super::provider::{
    AI_E_AUTH, AI_E_CANCELLED, AI_E_CONFIG, AI_E_JSON, AI_E_PROVIDER, AI_E_RATE_LIMIT, AiError,
    ChatRequest, ChatResponse, ContentPart, EmbeddingRequest, EmbeddingResponse, EmbeddingUsage,
    FinishReason, Message, Provider, ProviderCapabilities, ResponseFormat, Role, ToolCall, Usage,
};
use super::redact;
use super::retry::retry_after_from_header;
use super::sse::{SseEvent, SseParser};
use super::stream::{
    CancellationToken, MAX_TOOL_CALL_ARGUMENT_BYTES, MAX_TOOL_CALL_ARGUMENTS_TOTAL_BYTES,
    MAX_TOOL_CALL_ID_BYTES, MAX_TOOL_CALL_NAME_BYTES, MAX_TOOL_CALLS_PER_RESPONSE, StreamEvent,
    ToolCallAssembler, ToolCallDelta,
};
use super::tokens::{
    check_context_limit, estimate_embedding_tokens, estimate_request_tokens, estimate_tokens,
};
use std::cell::Cell;
use std::time::Duration;

pub struct OpenAiProvider {
    id: String,
    base_url: String,
    api_key: Option<String>,
    transport: Box<dyn Transport>,
    capabilities: ProviderCapabilities,
}

impl OpenAiProvider {
    pub fn new(
        base_url: impl Into<String>,
        api_key: Option<String>,
        transport: Box<dyn Transport>,
    ) -> Self {
        Self {
            id: "openai".into(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            transport,
            capabilities: ProviderCapabilities::openai_compatible(),
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    pub fn with_capabilities(mut self, capabilities: ProviderCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn models(&self) -> Result<Vec<String>, AiError> {
        let response =
            self.transport
                .execute("GET", &models_url(&self.base_url), &self.headers(), None)?;
        if !(200..300).contains(&response.status) {
            return Err(self.status_error(&response));
        }
        let value = json::parse(&response.body).map_err(|error| {
            AiError::new(
                AI_E_JSON,
                format!("provider returned invalid JSON: {error}"),
            )
        })?;
        let data = value.get("data").and_then(Json::as_array).ok_or_else(|| {
            AiError::new(
                AI_E_PROVIDER,
                "provider model list is missing the `data` array",
            )
        })?;
        let mut models = Vec::new();
        for item in data {
            if let Some(id) = item.get("id").and_then(Json::as_str) {
                models.push(id.to_string());
            }
        }
        if models.is_empty() {
            return Err(AiError::new(
                AI_E_PROVIDER,
                "provider returned no models; pull or configure a model first",
            ));
        }
        Ok(models)
    }

    fn headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        if let Some(api_key) = &self.api_key {
            headers.push(("Authorization".to_string(), format!("Bearer {api_key}")));
        }
        headers
    }

    fn secrets(&self) -> Vec<&str> {
        self.api_key
            .as_deref()
            .filter(|key| !key.is_empty())
            .into_iter()
            .collect()
    }

    fn status_error(&self, response: &HttpResponse) -> AiError {
        self.status_error_body_with_retry_after(
            response.status,
            &response.body,
            retry_after_from_header(response.header("retry-after")),
        )
    }

    fn status_error_body_with_retry_after(
        &self,
        status: u16,
        body: &str,
        retry_after: Option<Duration>,
    ) -> AiError {
        let detail = redact::sanitize(&provider_detail(body), &self.secrets(), 512);
        let suffix = if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        };
        let error = match status {
            401 | 403 => AiError::new(
                AI_E_AUTH,
                format!("provider authentication failed (HTTP {status}){suffix}"),
            ),
            429 => AiError::retryable(
                AI_E_RATE_LIMIT,
                format!("provider rate limit reached (HTTP 429){suffix}"),
            ),
            404 => AiError::new(
                AI_E_CONFIG,
                format!(
                    "provider endpoint or model was not found (HTTP 404){suffix}; check the endpoint and model name"
                ),
            ),
            500..=599 => AiError::retryable(
                AI_E_PROVIDER,
                format!("provider failed with HTTP {status}{suffix}"),
            ),
            status => AiError::new(
                AI_E_PROVIDER,
                format!("provider returned HTTP {status}{suffix}"),
            ),
        };
        if error.retryable {
            error.with_retry_after(retry_after)
        } else {
            error
        }
    }

    fn check_capabilities(&self, request: &ChatRequest) -> Result<(), AiError> {
        if !request.tools.is_empty() && !self.capabilities.tools {
            return Err(AiError::unsupported("tools", &self.id));
        }
        match &request.response_format {
            Some(ResponseFormat::JsonObject) if !self.capabilities.json_object => {
                return Err(AiError::unsupported(
                    "response_format=json_object",
                    &self.id,
                ));
            }
            Some(ResponseFormat::JsonSchema { .. }) if !self.capabilities.json_schema => {
                return Err(AiError::unsupported(
                    "response_format=json_schema",
                    &self.id,
                ));
            }
            _ => {}
        }
        if request.seed.is_some() && !self.capabilities.seed {
            return Err(AiError::unsupported("seed", &self.id));
        }
        for message in &request.messages {
            for part in &message.content {
                match part {
                    ContentPart::Text(_) => {}
                    ContentPart::ImageUrl { .. } if !self.capabilities.vision => {
                        return Err(AiError::unsupported("image content", &self.id));
                    }
                    ContentPart::AudioUrl { .. } if !self.capabilities.audio_input => {
                        return Err(AiError::unsupported("audio content", &self.id));
                    }
                    ContentPart::VideoUrl { .. } => {
                        return Err(AiError::unsupported("video content", &self.id));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

/// Provider-reported usage with each field kept optional.
///
/// Omitting `prompt_tokens` or `completion_tokens` is not the same as
/// reporting zero: the final usage fills missing fields from the local
/// estimate and then raises `total_tokens` to cover their sum.
#[derive(Clone, Copy, Debug, Default)]
struct ReportedUsage {
    prompt: Option<u64>,
    completion: Option<u64>,
    total: Option<u64>,
}

struct ChatStreamState<'a> {
    model: String,
    id: Option<String>,
    text: String,
    finish_reason: FinishReason,
    saw_finish_reason: bool,
    usage: Option<ReportedUsage>,
    done: bool,
    tool_calls: ToolCallAssembler,
    on_event: &'a mut dyn FnMut(StreamEvent),
    secrets: &'a [&'a str],
}

impl<'a> ChatStreamState<'a> {
    fn new(model: &str, on_event: &'a mut dyn FnMut(StreamEvent), secrets: &'a [&'a str]) -> Self {
        Self {
            model: model.to_string(),
            id: None,
            text: String::new(),
            finish_reason: FinishReason::Stop,
            saw_finish_reason: false,
            usage: None,
            done: false,
            tool_calls: ToolCallAssembler::new(),
            on_event,
            secrets,
        }
    }

    fn handle(&mut self, event: SseEvent) -> Result<(), AiError> {
        if self.done {
            return Ok(());
        }
        let data = event.data.trim();
        if data.is_empty() {
            return Ok(());
        }
        if data == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let value = json::parse(data).map_err(|error| {
            AiError::new(
                AI_E_JSON,
                format!("provider stream frame is invalid JSON: {error}"),
            )
        })?;
        if let Some(error) = value.get("error") {
            let detail = redact::sanitize(
                &provider_detail(&error.to_compact_string()),
                self.secrets,
                512,
            );
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider error: {detail}"),
            ));
        }
        if let Some(id) = value.get("id").and_then(Json::as_str) {
            self.id = Some(id.to_string());
        }
        if let Some(model) = value.get("model").and_then(Json::as_str) {
            self.model = model.to_string();
        }
        if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
            let reported_prompt = usage.get("prompt_tokens").and_then(Json::as_u64);
            let reported_completion = usage.get("completion_tokens").and_then(Json::as_u64);
            let reported_total = usage.get("total_tokens").and_then(Json::as_u64);
            check_reported_usage(reported_prompt, reported_completion, reported_total)?;
            self.usage = Some(ReportedUsage {
                prompt: reported_prompt,
                completion: reported_completion,
                total: reported_total,
            });
        }
        let Some(choice) = value
            .get("choices")
            .and_then(Json::as_array)
            .and_then(|choices| choices.first())
        else {
            return Ok(());
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Json::as_str) {
            self.saw_finish_reason = true;
            self.finish_reason = FinishReason::from_wire(Some(reason));
        }
        let Some(delta) = choice.get("delta") else {
            return Ok(());
        };
        if let Some(calls) = delta.get("tool_calls").and_then(Json::as_array) {
            for call in calls {
                let delta = parse_streamed_tool_call(call)?;
                self.tool_calls.push(delta.clone())?;
                (self.on_event)(StreamEvent::ToolCallDelta(delta));
            }
        }
        let content = parse_content(delta.get("content"));
        if !content.is_empty() {
            self.text.push_str(&content);
            (self.on_event)(StreamEvent::TextDelta(content));
        }
        Ok(())
    }
}

fn cancelled_error() -> AiError {
    AiError::new(AI_E_CANCELLED, "stream cancelled by caller")
}

fn parse_streamed_tool_call(call: &Json) -> Result<ToolCallDelta, AiError> {
    let index = call
        .get("index")
        .and_then(Json::as_u64)
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| {
            AiError::new(
                AI_E_PROVIDER,
                "streamed tool call frame is missing a valid index",
            )
        })?;
    let id = call
        .get("id")
        .and_then(Json::as_str)
        .filter(|id| !id.is_empty())
        .map(ToString::to_string);
    let function = call.get("function");
    let name = function
        .and_then(|function| function.get("name"))
        .and_then(Json::as_str)
        .filter(|name| !name.is_empty())
        .map(ToString::to_string);
    let arguments = function
        .and_then(|function| function.get("arguments"))
        .map_or_else(String::new, |arguments| {
            arguments
                .as_str()
                .map_or_else(|| arguments.to_compact_string(), ToString::to_string)
        });
    Ok(ToolCallDelta {
        index,
        id,
        name,
        arguments,
    })
}

impl Provider for OpenAiProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities
    }

    fn models(&self) -> Result<Vec<String>, AiError> {
        OpenAiProvider::models(self)
    }

    fn chat(&self, request: &ChatRequest, budget: &mut Budget) -> Result<ChatResponse, AiError> {
        request.validate()?;
        self.check_capabilities(request)?;
        check_context_limit(request, self.capabilities.max_context_tokens)?;
        let prompt_estimate = estimate_request_tokens(request) as u64;
        budget.check_tokens(prompt_estimate)?;

        let body = build_request_json(request, false).to_compact_string();
        let timeout = request.timeout_ms.map(Duration::from_millis);
        let response = self.transport.execute_with_timeout(
            "POST",
            &chat_url(&self.base_url),
            &self.headers(),
            Some(&body),
            timeout,
        )?;
        if !(200..300).contains(&response.status) {
            return Err(self.status_error(&response));
        }
        let value = json::parse(&response.body).map_err(|error| {
            AiError::new(
                AI_E_JSON,
                format!("provider returned invalid JSON: {error}"),
            )
        })?;
        if let Some(error) = value.get("error") {
            let detail = redact::sanitize(
                &provider_detail(&error.to_compact_string()),
                &self.secrets(),
                512,
            );
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider error: {detail}"),
            ));
        }
        let choice = value
            .get("choices")
            .and_then(Json::as_array)
            .and_then(|choices| choices.first())
            .ok_or_else(|| AiError::new(AI_E_PROVIDER, "provider response is missing `choices`"))?;
        let message = choice
            .get("message")
            .ok_or_else(|| AiError::new(AI_E_PROVIDER, "provider response is missing `message`"))?;
        let text = parse_content(message.get("content"));
        let finish_reason =
            FinishReason::from_wire(choice.get("finish_reason").and_then(Json::as_str));
        let tool_calls = parse_tool_calls(message.get("tool_calls"), &finish_reason)?;
        let reported = value.get("usage").filter(|usage| !usage.is_null());
        let reported_prompt = reported
            .and_then(|usage| usage.get("prompt_tokens"))
            .and_then(Json::as_u64);
        let reported_completion = reported
            .and_then(|usage| usage.get("completion_tokens"))
            .and_then(Json::as_u64);
        let reported_total = reported
            .and_then(|usage| usage.get("total_tokens"))
            .and_then(Json::as_u64);
        check_reported_usage(reported_prompt, reported_completion, reported_total)?;
        let prompt_tokens = reported_prompt.unwrap_or(prompt_estimate);
        let completion_tokens = reported_completion.unwrap_or_else(|| {
            // A tool call's arguments are output tokens too. The streaming
            // path already counts them; the buffered fallback must match so a
            // provider that omits usage cannot understate the budget.
            let argument_tokens: usize = tool_calls
                .iter()
                .map(|call| estimate_tokens(&call.arguments))
                .sum();
            u64::try_from(estimate_tokens(&text).saturating_add(argument_tokens))
                .unwrap_or(u64::MAX)
        });
        // A provider may report only `total_tokens` while omitting the
        // component counts. The components are then estimated, and the
        // reported total can be smaller than their sum. Keep the usage
        // invariant `total >= prompt + completion` so a checkpoint does not
        // reject a response the provider produced.
        let total_tokens = prompt_tokens
            .saturating_add(completion_tokens)
            .max(reported_total.unwrap_or(0));
        budget.record_tokens(total_tokens)?;

        Ok(ChatResponse {
            id: value
                .get("id")
                .and_then(Json::as_str)
                .map(ToString::to_string),
            model: value
                .get("model")
                .and_then(Json::as_str)
                .unwrap_or(&request.model)
                .to_string(),
            message: Message {
                role: Role::Assistant,
                content: if text.is_empty() {
                    Vec::new()
                } else {
                    vec![ContentPart::text(text)]
                },
                name: None,
                tool_call_id: None,
                tool_calls,
            },
            finish_reason,
            usage: Usage {
                prompt_tokens,
                completion_tokens,
                total_tokens,
            },
        })
    }

    fn chat_stream(
        &self,
        request: &ChatRequest,
        budget: &mut Budget,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<ChatResponse, AiError> {
        let mut on_event = |event: StreamEvent| {
            if let StreamEvent::TextDelta(text) = event {
                on_delta(&text);
            }
        };
        self.chat_stream_events(request, budget, &mut on_event)
    }

    fn chat_stream_events(
        &self,
        request: &ChatRequest,
        budget: &mut Budget,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<ChatResponse, AiError> {
        self.chat_stream_events_cancellable(request, budget, &CancellationToken::new(), on_event)
    }

    fn chat_stream_events_cancellable(
        &self,
        request: &ChatRequest,
        budget: &mut Budget,
        cancel: &CancellationToken,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<ChatResponse, AiError> {
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        request.validate()?;
        self.check_capabilities(request)?;
        if !self.capabilities.streaming {
            return Err(AiError::unsupported("streaming", &self.id));
        }
        check_context_limit(request, self.capabilities.max_context_tokens)?;
        let prompt_estimate = estimate_request_tokens(request) as u64;
        budget.check_tokens(prompt_estimate)?;

        let body = build_request_json(request, true).to_compact_string();
        let timeout = request.timeout_ms.map(Duration::from_millis);
        let mut headers = self.headers();
        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("accept"));
        headers.push(("Accept".into(), "text/event-stream".into()));

        let status = Cell::new(0_u16);
        let failed = Cell::new(false);
        let retry_after = Cell::new(None);
        let mut error_body = String::new();
        let mut parser = SseParser::default();
        let secrets = self.secrets();
        let mut state = ChatStreamState::new(&request.model, on_event, &secrets);
        let mut on_start = |response_status: u16, headers: &[(String, String)]| {
            if cancel.is_cancelled() {
                return Err(cancelled_error());
            }
            status.set(response_status);
            failed.set(!(200..300).contains(&response_status));
            retry_after.set(
                headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
                    .and_then(|(_, value)| retry_after_from_header(Some(value))),
            );
            Ok(())
        };
        let mut on_chunk = |chunk: &[u8]| {
            if cancel.is_cancelled() {
                return Err(cancelled_error());
            }
            if failed.get() {
                if error_body.len() < 64 * 1024 {
                    let remaining = 64 * 1024 - error_body.len();
                    let take = remaining.min(chunk.len());
                    error_body.push_str(&String::from_utf8_lossy(&chunk[..take]));
                }
                return Ok(());
            }
            let events = parser.push_bytes(chunk).map_err(|error| {
                AiError::new(
                    AI_E_PROVIDER,
                    format!("provider event stream is invalid: {error}"),
                )
            })?;
            for event in events {
                if cancel.is_cancelled() {
                    return Err(cancelled_error());
                }
                state.handle(event)?;
            }
            Ok(())
        };
        let mut handlers = StreamHandlers {
            on_start: &mut on_start,
            on_chunk: &mut on_chunk,
        };
        self.transport.stream(
            "POST",
            &chat_url(&self.base_url),
            &headers,
            Some(&body),
            timeout,
            &mut handlers,
        )?;
        if failed.get() {
            return Err(self.status_error_body_with_retry_after(
                status.get(),
                &error_body,
                retry_after.get(),
            ));
        }
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        let events = parser.finish().map_err(|error| {
            AiError::new(
                AI_E_PROVIDER,
                format!("provider event stream is invalid: {error}"),
            )
        })?;
        for event in events {
            if cancel.is_cancelled() {
                return Err(cancelled_error());
            }
            state.handle(event)?;
        }
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        // A stream that stops after a complete SSE frame but before either a
        // finish reason or `[DONE]` is truncated. Accepting it would return a
        // partial answer as if it were complete.
        if !state.done && !state.saw_finish_reason {
            return Err(AiError::new(
                AI_E_PROVIDER,
                "provider event stream ended before a finish reason or `[DONE]`",
            ));
        }
        if state.finish_reason == FinishReason::ToolCalls && state.tool_calls.call_count() == 0 {
            return Err(AiError::new(
                AI_E_PROVIDER,
                "provider finished with `tool_calls` but returned no tool calls",
            ));
        }
        let tool_calls = state.tool_calls.finish()?;
        let text = state.text;
        let reported = state.usage;
        let prompt_tokens = reported
            .and_then(|usage| usage.prompt)
            .unwrap_or(prompt_estimate);
        let completion_estimate = estimate_tokens(&text)
            + tool_calls
                .iter()
                .map(|call| estimate_tokens(&call.arguments))
                .sum::<usize>();
        let completion_tokens = reported
            .and_then(|usage| usage.completion)
            .unwrap_or_else(|| u64::try_from(completion_estimate).unwrap_or(u64::MAX));
        // Missing component fields are estimated, so the reported total may be
        // smaller than their sum. Keep `total >= prompt + completion`.
        let total_tokens = prompt_tokens
            .saturating_add(completion_tokens)
            .max(reported.and_then(|usage| usage.total).unwrap_or(0));
        budget.record_tokens(total_tokens)?;
        Ok(ChatResponse {
            id: state.id,
            model: state.model,
            message: Message {
                role: Role::Assistant,
                content: if text.is_empty() {
                    Vec::new()
                } else {
                    vec![ContentPart::text(text)]
                },
                name: None,
                tool_call_id: None,
                tool_calls,
            },
            finish_reason: state.finish_reason,
            usage: Usage {
                prompt_tokens,
                completion_tokens,
                total_tokens,
            },
        })
    }

    fn embed(
        &self,
        request: &EmbeddingRequest,
        budget: &mut Budget,
    ) -> Result<EmbeddingResponse, AiError> {
        request.validate()?;
        if !self.capabilities.embeddings {
            return Err(AiError::unsupported("embeddings", &self.id));
        }
        let estimate = u64::try_from(estimate_embedding_tokens(request)).unwrap_or(u64::MAX);
        budget.check_tokens(estimate)?;

        let body = build_embedding_request_json(request).to_compact_string();
        let timeout = request.timeout_ms.map(Duration::from_millis);
        let response = self.transport.execute_with_timeout(
            "POST",
            &embeddings_url(&self.base_url),
            &self.headers(),
            Some(&body),
            timeout,
        )?;
        if !(200..300).contains(&response.status) {
            return Err(self.status_error(&response));
        }
        let value = json::parse(&response.body).map_err(|error| {
            AiError::new(
                AI_E_JSON,
                format!("provider returned invalid JSON: {error}"),
            )
        })?;
        if let Some(error) = value.get("error") {
            let detail = redact::sanitize(
                &provider_detail(&error.to_compact_string()),
                &self.secrets(),
                512,
            );
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider error: {detail}"),
            ));
        }
        let data = value.get("data").and_then(Json::as_array).ok_or_else(|| {
            AiError::new(
                AI_E_PROVIDER,
                "provider embedding response is missing the `data` array",
            )
        })?;

        let mut indexed = Vec::with_capacity(data.len());
        for (position, item) in data.iter().enumerate() {
            let index = match item.get("index") {
                Some(value) => value.as_u64().ok_or_else(|| {
                    AiError::new(
                        AI_E_PROVIDER,
                        "provider embedding `index` must be a non-negative integer",
                    )
                })?,
                None => position as u64,
            };
            let index = usize::try_from(index).map_err(|_| {
                AiError::new(AI_E_PROVIDER, "provider embedding `index` is out of range")
            })?;
            indexed.push((index, item));
        }
        indexed.sort_by_key(|(index, _)| *index);
        let mut seen = vec![false; request.input.len()];
        for (index, _) in &indexed {
            if *index >= seen.len() || seen[*index] {
                return Err(AiError::new(
                    AI_E_PROVIDER,
                    "provider embedding indexes are duplicate or out of range",
                ));
            }
            seen[*index] = true;
        }
        if indexed.len() != request.input.len() {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!(
                    "provider returned {} embeddings for {} inputs",
                    indexed.len(),
                    request.input.len()
                ),
            ));
        }

        let mut vectors = Vec::with_capacity(indexed.len());
        for (_, item) in indexed {
            let embedding = item
                .get("embedding")
                .and_then(Json::as_array)
                .ok_or_else(|| {
                    AiError::new(
                        AI_E_PROVIDER,
                        "provider embedding item is missing the `embedding` array",
                    )
                })?;
            let mut values = Vec::with_capacity(embedding.len());
            for value in embedding {
                let number = value.as_f64().ok_or_else(|| {
                    AiError::new(
                        AI_E_PROVIDER,
                        "provider embedding values must be finite numbers",
                    )
                })?;
                values.push(number as f32);
            }
            vectors.push(Vector::new(values)?);
        }
        let dimensions = vectors.first().map_or(0, Vector::len);
        if vectors.iter().any(|vector| vector.len() != dimensions) {
            return Err(AiError::new(
                AI_E_PROVIDER,
                "provider returned embeddings with inconsistent dimensions",
            ));
        }
        if let Some(expected) = request.dimensions
            && dimensions != expected
        {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!(
                    "provider returned {dimensions}-dimensional embeddings, but {expected} were requested"
                ),
            ));
        }

        let reported_prompt = value
            .get("usage")
            .and_then(|usage| usage.get("prompt_tokens"))
            .and_then(Json::as_u64);
        let reported_total = value
            .get("usage")
            .and_then(|usage| usage.get("total_tokens"))
            .and_then(Json::as_u64);
        check_embedding_usage(reported_prompt, reported_total)?;
        let prompt_tokens = reported_prompt.unwrap_or(estimate);
        let total_tokens = reported_total.unwrap_or(prompt_tokens);
        let usage = EmbeddingUsage {
            prompt_tokens,
            total_tokens,
        };
        budget.record_tokens(usage.total_tokens)?;

        Ok(EmbeddingResponse {
            model: value
                .get("model")
                .and_then(Json::as_str)
                .unwrap_or(&request.model)
                .to_string(),
            vectors,
            usage,
        })
    }
}

fn chat_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

fn models_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/models") {
        base.to_string()
    } else if base.ends_with("/chat/completions") {
        format!("{}/models", base.trim_end_matches("/chat/completions"))
    } else if base.ends_with("/v1") {
        format!("{base}/models")
    } else {
        format!("{base}/v1/models")
    }
}

fn embeddings_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/embeddings") {
        base.to_string()
    } else if base.ends_with("/chat/completions") {
        format!("{}/embeddings", base.trim_end_matches("/chat/completions"))
    } else if base.ends_with("/v1") {
        format!("{base}/embeddings")
    } else {
        format!("{base}/v1/embeddings")
    }
}

fn build_embedding_request_json(request: &EmbeddingRequest) -> Json {
    let mut entries: Vec<(&str, Json)> = vec![
        ("model", Json::from(request.model.clone())),
        (
            "input",
            Json::Array(
                request
                    .input
                    .iter()
                    .map(|text| Json::from(text.clone()))
                    .collect(),
            ),
        ),
    ];
    if let Some(dimensions) = request.dimensions {
        entries.push(("dimensions", Json::from(dimensions as u64)));
    }
    Json::object(entries)
}

fn build_request_json(request: &ChatRequest, stream: bool) -> Json {
    let mut entries: Vec<(&str, Json)> = Vec::new();
    entries.push(("model", Json::from(request.model.clone())));
    entries.push((
        "messages",
        Json::Array(request.messages.iter().map(message_json).collect()),
    ));
    if let Some(temperature) = request.temperature {
        entries.push(("temperature", Json::from(temperature)));
    }
    if let Some(top_p) = request.top_p {
        entries.push(("top_p", Json::from(top_p)));
    }
    if let Some(max_tokens) = request.max_tokens {
        entries.push(("max_tokens", Json::from(u64::from(max_tokens))));
    }
    if !request.stop.is_empty() {
        entries.push((
            "stop",
            Json::Array(
                request
                    .stop
                    .iter()
                    .map(|stop| Json::from(stop.clone()))
                    .collect(),
            ),
        ));
    }
    if let Some(seed) = request.seed {
        entries.push(("seed", Json::from(seed)));
    }
    if !request.tools.is_empty() {
        entries.push((
            "tools",
            Json::Array(
                request
                    .tools
                    .iter()
                    .map(|tool| {
                        Json::object([
                            ("type", Json::from("function")),
                            (
                                "function",
                                Json::object([
                                    ("name", Json::from(tool.name.clone())),
                                    ("description", Json::from(tool.description.clone())),
                                    ("parameters", tool.parameters.clone()),
                                ]),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ));
    }
    if let Some(response_format) = &request.response_format {
        let value = match response_format {
            ResponseFormat::Text => None,
            ResponseFormat::JsonObject => Some(Json::object([("type", Json::from("json_object"))])),
            ResponseFormat::JsonSchema { name, schema } => Some(Json::object([
                ("type", Json::from("json_schema")),
                (
                    "json_schema",
                    Json::object([
                        ("name", Json::from(name.clone())),
                        ("schema", schema.clone()),
                    ]),
                ),
            ])),
        };
        if let Some(value) = value {
            entries.push(("response_format", value));
        }
    }
    if stream {
        entries.push(("stream", Json::Bool(true)));
        entries.push((
            "stream_options",
            Json::object([("include_usage", Json::Bool(true))]),
        ));
    }
    Json::object(entries)
}

fn message_json(message: &Message) -> Json {
    let mut entries: Vec<(&str, Json)> = vec![("role", Json::from(message.role.as_str()))];
    let has_non_text = message
        .content
        .iter()
        .any(|part| !matches!(part, ContentPart::Text(_)));
    if has_non_text {
        entries.push((
            "content",
            Json::Array(message.content.iter().map(content_part_json).collect()),
        ));
    } else {
        let text = message
            .content
            .iter()
            .filter_map(ContentPart::text_value)
            .collect::<Vec<_>>()
            .join("\n");
        if text.is_empty() && !message.tool_calls.is_empty() {
            entries.push(("content", Json::Null));
        } else {
            entries.push(("content", Json::from(text)));
        }
    }
    if let Some(name) = &message.name {
        entries.push(("name", Json::from(name.clone())));
    }
    if let Some(tool_call_id) = &message.tool_call_id {
        entries.push(("tool_call_id", Json::from(tool_call_id.clone())));
    }
    if !message.tool_calls.is_empty() {
        entries.push((
            "tool_calls",
            Json::Array(
                message
                    .tool_calls
                    .iter()
                    .map(|call| {
                        Json::object([
                            ("id", Json::from(call.id.clone())),
                            ("type", Json::from("function")),
                            (
                                "function",
                                Json::object([
                                    ("name", Json::from(call.name.clone())),
                                    ("arguments", Json::from(call.arguments.clone())),
                                ]),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ));
    }
    Json::object(entries)
}

fn content_part_json(part: &ContentPart) -> Json {
    match part {
        ContentPart::Text(text) => Json::object([
            ("type", Json::from("text")),
            ("text", Json::from(text.clone())),
        ]),
        ContentPart::ImageUrl { url, detail } => {
            let mut image = vec![("url", Json::from(url.clone()))];
            if let Some(detail) = detail {
                image.push(("detail", Json::from(detail.clone())));
            }
            Json::object([
                ("type", Json::from("image_url")),
                ("image_url", Json::object(image)),
            ])
        }
        ContentPart::AudioUrl { url } => Json::object([
            ("type", Json::from("input_audio")),
            (
                "input_audio",
                Json::object([("url", Json::from(url.clone()))]),
            ),
        ]),
        ContentPart::VideoUrl { url } => Json::object([
            ("type", Json::from("video_url")),
            (
                "video_url",
                Json::object([("url", Json::from(url.clone()))]),
            ),
        ]),
    }
}

fn parse_content(value: Option<&Json>) -> String {
    match value {
        Some(Json::String(text)) => text.clone(),
        Some(Json::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Json::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

/// Rejects provider-reported usage that is internally inconsistent. Only
/// fields the provider actually reported are compared, so an omitted field
/// falls back to a local estimate without producing a false mismatch.
fn check_reported_usage(
    prompt: Option<u64>,
    completion: Option<u64>,
    total: Option<u64>,
) -> Result<(), AiError> {
    let Some(total) = total else {
        return Ok(());
    };
    if let Some(prompt) = prompt
        && total < prompt
    {
        return Err(inconsistent_usage(total, Some(prompt), completion));
    }
    if let Some(completion) = completion
        && total < completion
    {
        return Err(inconsistent_usage(total, prompt, Some(completion)));
    }
    if let (Some(prompt), Some(completion)) = (prompt, completion)
        && total < prompt.saturating_add(completion)
    {
        return Err(inconsistent_usage(total, Some(prompt), Some(completion)));
    }
    Ok(())
}

fn inconsistent_usage(total: u64, prompt: Option<u64>, completion: Option<u64>) -> AiError {
    let mut reported = Vec::new();
    if let Some(prompt) = prompt {
        reported.push(format!("prompt_tokens {prompt}"));
    }
    if let Some(completion) = completion {
        reported.push(format!("completion_tokens {completion}"));
    }
    AiError::new(
        AI_E_PROVIDER,
        format!(
            "provider usage is inconsistent: total_tokens {total} is less than {}",
            reported.join(" plus ")
        ),
    )
}

fn check_embedding_usage(prompt: Option<u64>, total: Option<u64>) -> Result<(), AiError> {
    if let (Some(prompt), Some(total)) = (prompt, total)
        && total < prompt
    {
        return Err(AiError::new(
            AI_E_PROVIDER,
            format!(
                "provider usage is inconsistent: total_tokens {total} is less than prompt_tokens {prompt}"
            ),
        ));
    }
    Ok(())
}

/// Parses non-streamed tool calls. Malformed calls are a provider protocol
/// error, never silently dropped: dropping one can execute an incomplete
/// batch, and synthesizing ids can collide with real provider ids.
fn parse_tool_calls(
    value: Option<&Json>,
    finish_reason: &FinishReason,
) -> Result<Vec<ToolCall>, AiError> {
    let calls: &[Json] = match value {
        None | Some(Json::Null) => &[],
        Some(value) => value
            .as_array()
            .ok_or_else(|| AiError::new(AI_E_PROVIDER, "provider `tool_calls` must be an array"))?,
    };
    if calls.len() > MAX_TOOL_CALLS_PER_RESPONSE {
        return Err(AiError::new(
            AI_E_PROVIDER,
            format!(
                "provider returned {} tool calls; the limit is {MAX_TOOL_CALLS_PER_RESPONSE}",
                calls.len()
            ),
        ));
    }
    let mut parsed = Vec::with_capacity(calls.len());
    let mut ids: Vec<&str> = Vec::with_capacity(calls.len());
    let mut total_arguments = 0usize;
    for (index, call) in calls.iter().enumerate() {
        if call.as_object().is_none() {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} must be an object"),
            ));
        }
        let function = call.get("function").ok_or_else(|| {
            AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} is missing `function`"),
            )
        })?;
        if function.as_object().is_none() {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} `function` must be an object"),
            ));
        }
        let name = function
            .get("name")
            .and_then(Json::as_str)
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| {
                AiError::new(
                    AI_E_PROVIDER,
                    format!("provider tool call {index} is missing a non-empty name"),
                )
            })?;
        if name.len() > MAX_TOOL_CALL_NAME_BYTES {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} name exceeds {MAX_TOOL_CALL_NAME_BYTES} bytes"),
            ));
        }
        let id = call
            .get("id")
            .and_then(Json::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| {
                AiError::new(
                    AI_E_PROVIDER,
                    format!("provider tool call {index} is missing a non-empty id"),
                )
            })?;
        if id.len() > MAX_TOOL_CALL_ID_BYTES {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} id exceeds {MAX_TOOL_CALL_ID_BYTES} bytes"),
            ));
        }
        if ids.contains(&id) {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} repeats an earlier id"),
            ));
        }
        ids.push(id);
        let arguments = match function.get("arguments") {
            None | Some(Json::Null) => "{}".to_string(),
            Some(Json::String(text)) if text.trim().is_empty() => "{}".to_string(),
            Some(Json::String(text)) => text.clone(),
            Some(other) => other.to_compact_string(),
        };
        if arguments.len() > MAX_TOOL_CALL_ARGUMENT_BYTES {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!(
                    "provider tool call {index} arguments exceed {MAX_TOOL_CALL_ARGUMENT_BYTES} bytes"
                ),
            ));
        }
        total_arguments = total_arguments.saturating_add(arguments.len());
        if total_arguments > MAX_TOOL_CALL_ARGUMENTS_TOTAL_BYTES {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!(
                    "provider tool-call arguments exceed the {MAX_TOOL_CALL_ARGUMENTS_TOTAL_BYTES} byte total limit"
                ),
            ));
        }
        json::parse(&arguments).map_err(|error| {
            AiError::new(
                AI_E_PROVIDER,
                format!("provider tool call {index} has invalid JSON arguments: {error}"),
            )
        })?;
        parsed.push(ToolCall {
            id: id.to_string(),
            name: name.to_string(),
            arguments,
        });
    }
    if parsed.is_empty() && *finish_reason == FinishReason::ToolCalls {
        return Err(AiError::new(
            AI_E_PROVIDER,
            "provider finished with `tool_calls` but returned no tool calls",
        ));
    }
    Ok(parsed)
}

fn provider_detail(body: &str) -> String {
    if let Ok(value) = json::parse(body) {
        if let Some(error) = value.get("error") {
            if let Some(message) = error.get("message").and_then(Json::as_str) {
                return message.to_string();
            }
            if let Some(message) = error.as_str() {
                return message.to_string();
            }
        }
        if let Some(message) = value.get("message").and_then(Json::as_str) {
            return message.to_string();
        }
    }
    body.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::http::HttpResponse;
    use crate::ai::provider::{AI_E_BUDGET, AI_E_CANCELLED, AI_E_UNSUPPORTED, ToolSpec};
    use std::cell::RefCell;
    use std::rc::Rc;

    type Captured = (
        String,
        String,
        Vec<(String, String)>,
        Option<String>,
        Option<Duration>,
    );
    type Capture = Rc<RefCell<Vec<Captured>>>;

    struct StubTransport {
        status: u16,
        body: String,
        captured: Capture,
    }

    impl StubTransport {
        fn new(status: u16, body: impl Into<String>) -> (Self, Capture) {
            let captured = Rc::new(RefCell::new(Vec::new()));
            (
                Self {
                    status,
                    body: body.into(),
                    captured: Rc::clone(&captured),
                },
                captured,
            )
        }
    }

    impl Transport for StubTransport {
        fn execute(
            &self,
            method: &str,
            url: &str,
            headers: &[(String, String)],
            body: Option<&str>,
        ) -> Result<HttpResponse, AiError> {
            self.captured.borrow_mut().push((
                method.to_string(),
                url.to_string(),
                headers.to_vec(),
                body.map(ToString::to_string),
                None,
            ));
            Ok(HttpResponse {
                status: self.status,
                headers: Vec::new(),
                body: self.body.clone(),
            })
        }

        fn execute_with_timeout(
            &self,
            method: &str,
            url: &str,
            headers: &[(String, String)],
            body: Option<&str>,
            timeout: Option<Duration>,
        ) -> Result<HttpResponse, AiError> {
            self.captured.borrow_mut().push((
                method.to_string(),
                url.to_string(),
                headers.to_vec(),
                body.map(ToString::to_string),
                timeout,
            ));
            Ok(HttpResponse {
                status: self.status,
                headers: Vec::new(),
                body: self.body.clone(),
            })
        }
    }

    struct StreamStubTransport {
        status: u16,
        chunks: Vec<Vec<u8>>,
        captured: Capture,
    }

    impl StreamStubTransport {
        fn new(status: u16, chunks: Vec<Vec<u8>>) -> (Self, Capture) {
            let captured = Rc::new(RefCell::new(Vec::new()));
            (
                Self {
                    status,
                    chunks,
                    captured: Rc::clone(&captured),
                },
                captured,
            )
        }
    }

    impl Transport for StreamStubTransport {
        fn execute(
            &self,
            _method: &str,
            _url: &str,
            _headers: &[(String, String)],
            _body: Option<&str>,
        ) -> Result<HttpResponse, AiError> {
            Ok(HttpResponse {
                status: self.status,
                headers: Vec::new(),
                body: String::new(),
            })
        }

        fn stream(
            &self,
            method: &str,
            url: &str,
            headers: &[(String, String)],
            body: Option<&str>,
            timeout: Option<Duration>,
            handlers: &mut StreamHandlers<'_>,
        ) -> Result<(), AiError> {
            self.captured.borrow_mut().push((
                method.to_string(),
                url.to_string(),
                headers.to_vec(),
                body.map(ToString::to_string),
                timeout,
            ));
            (handlers.on_start)(self.status, &[])?;
            for chunk in &self.chunks {
                (handlers.on_chunk)(chunk)?;
            }
            Ok(())
        }
    }

    fn stream_provider(status: u16, chunks: Vec<Vec<u8>>) -> (OpenAiProvider, Capture) {
        let (transport, capture) = StreamStubTransport::new(status, chunks);
        (
            OpenAiProvider::new(
                "http://127.0.0.1:11434/v1",
                Some("sk-secret".into()),
                Box::new(transport),
            ),
            capture,
        )
    }

    fn sse(data: &str) -> Vec<u8> {
        format!("data: {data}\n\n").into_bytes()
    }

    fn response_body() -> String {
        r#"{"id":"chat-1","model":"test-model","choices":[{"message":{"role":"assistant","content":"hello"},"finish_reason":"stop"}],"usage":{"prompt_tokens":7,"completion_tokens":3,"total_tokens":10}}"#.to_string()
    }

    fn provider_with_capture(status: u16, body: String) -> (OpenAiProvider, Capture) {
        let (transport, capture) = StubTransport::new(status, body);
        (
            OpenAiProvider::new(
                "http://127.0.0.1:11434/v1",
                Some("sk-secret".into()),
                Box::new(transport),
            ),
            capture,
        )
    }

    fn make_provider(status: u16, body: String) -> OpenAiProvider {
        provider_with_capture(status, body).0
    }

    #[test]
    fn sends_and_parses_an_openai_chat_request() {
        let (provider, capture) = provider_with_capture(200, response_body());
        let mut budget = Budget::default();
        let mut request = ChatRequest::new(
            "test-model",
            vec![Message::system("be brief"), Message::user("hi")],
        );
        request.temperature = Some(0.2);
        request.max_tokens = Some(64);
        request.timeout_ms = Some(1500);
        let response = provider.chat(&request, &mut budget).unwrap();
        assert_eq!(response.message.text_content(), "hello");
        assert_eq!(response.usage.total_tokens, 10);
        assert_eq!(budget.used_tokens(), 10);

        let captured = capture.borrow();
        assert_eq!(captured[0].0, "POST");
        assert_eq!(captured[0].1, "http://127.0.0.1:11434/v1/chat/completions");
        assert_eq!(captured[0].4, Some(Duration::from_millis(1500)));
        assert!(
            captured[0]
                .2
                .iter()
                .any(|(name, value)| { name == "Authorization" && value == "Bearer sk-secret" })
        );
        let body = json::parse(captured[0].3.as_deref().unwrap()).unwrap();
        assert_eq!(body.get("model").unwrap().as_str(), Some("test-model"));
        assert_eq!(body.get("temperature").unwrap().as_f64(), Some(0.2));
        assert_eq!(body.get("max_tokens").unwrap().as_u64(), Some(64));
        assert!(body.get("timeout_ms").is_none());
        assert!(body.get("stream").is_none());
    }

    #[test]
    fn streams_text_deltas_and_usage() {
        let (provider, capture) = stream_provider(
            200,
            vec![
                sse(
                    r#"{"id":"chat-9","model":"test-model","choices":[{"delta":{"role":"assistant","content":"hel"},"finish_reason":null}]}"#,
                ),
                sse(r#"{"choices":[{"delta":{"content":"lo"},"finish_reason":null}]}"#),
                sse(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#),
                sse(
                    r#"{"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":2,"total_tokens":9}}"#,
                ),
                sse("[DONE]"),
            ],
        );
        let mut budget = Budget::default();
        let mut request = ChatRequest::new("test-model", vec![Message::user("hi")]);
        request.timeout_ms = Some(1500);
        let mut deltas = Vec::new();
        let response = provider
            .chat_stream(&request, &mut budget, &mut |delta| {
                deltas.push(delta.to_string());
            })
            .unwrap();
        assert_eq!(deltas, vec!["hel", "lo"]);
        assert_eq!(response.message.text_content(), "hello");
        assert_eq!(response.id.as_deref(), Some("chat-9"));
        assert_eq!(response.model, "test-model");
        assert_eq!(response.finish_reason, FinishReason::Stop);
        assert_eq!(response.usage.total_tokens, 9);
        assert_eq!(budget.used_tokens(), 9);

        let captured = capture.borrow();
        assert_eq!(captured[0].0, "POST");
        assert_eq!(captured[0].1, "http://127.0.0.1:11434/v1/chat/completions");
        assert_eq!(captured[0].4, Some(Duration::from_millis(1500)));
        assert!(
            captured[0]
                .2
                .iter()
                .any(|(name, value)| name == "Accept" && value == "text/event-stream")
        );
        let body = json::parse(captured[0].3.as_deref().unwrap()).unwrap();
        assert_eq!(body.get("stream").unwrap().as_bool(), Some(true));
        assert_eq!(
            body.get("stream_options")
                .unwrap()
                .get("include_usage")
                .unwrap()
                .as_bool(),
            Some(true)
        );
    }

    #[test]
    fn stream_preserves_utf8_split_across_chunks() {
        let encoded = format!(
            "data: {}\n\n",
            r#"{"choices":[{"delta":{"content":"hé😀"},"finish_reason":"stop"}]}"#
        )
        .into_bytes();
        let split = encoded
            .iter()
            .position(|byte| *byte == 0xC3)
            .expect("é start byte")
            + 1;
        let (provider, _) = stream_provider(
            200,
            vec![encoded[..split].to_vec(), encoded[split..].to_vec()],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let mut deltas = Vec::new();
        let response = provider
            .chat_stream(&request, &mut budget, &mut |delta| {
                deltas.push(delta.to_string());
            })
            .unwrap();
        assert_eq!(deltas, vec!["hé😀"]);
        assert_eq!(response.message.text_content(), "hé😀");
    }

    #[test]
    fn stream_ignores_frames_after_done() {
        let (provider, _) = stream_provider(
            200,
            vec![
                sse(r#"{"choices":[{"delta":{"content":"A"},"finish_reason":null}]}"#),
                sse("[DONE]"),
                sse(r#"{"choices":[{"delta":{"content":"B"},"finish_reason":null}]}"#),
            ],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let mut deltas = Vec::new();
        let response = provider
            .chat_stream(&request, &mut budget, &mut |delta| {
                deltas.push(delta.to_string());
            })
            .unwrap();
        assert_eq!(deltas, vec!["A"]);
        assert_eq!(response.message.text_content(), "A");
    }

    #[test]
    fn stream_rejects_an_abruptly_ended_response() {
        let (provider, _) = stream_provider(
            200,
            vec![sse(
                r#"{"choices":[{"delta":{"content":"partial"},"finish_reason":null}]}"#,
            )],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let error = provider
            .chat_stream(&request, &mut budget, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert!(error.message.contains("finish reason"), "{}", error.message);
    }

    #[test]
    fn stream_accepts_a_finish_reason_without_done() {
        let (provider, _) = stream_provider(
            200,
            vec![sse(
                r#"{"choices":[{"delta":{"content":"complete"},"finish_reason":"stop"}]}"#,
            )],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let response = provider
            .chat_stream(&request, &mut budget, &mut |_| {})
            .unwrap();
        assert_eq!(response.message.text_content(), "complete");
        assert_eq!(response.finish_reason, FinishReason::Stop);
    }

    #[test]
    fn stream_rejects_a_tool_calls_finish_without_calls() {
        let (provider, _) = stream_provider(
            200,
            vec![
                sse(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
                sse("[DONE]"),
            ],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let error = provider
            .chat_stream(&request, &mut budget, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert!(error.message.contains("tool_calls"), "{}", error.message);
    }

    #[test]
    fn stream_redacts_error_frames() {
        let (provider, _) = stream_provider(
            200,
            vec![sse(r#"{"error":{"message":"bad key sk-secret"}}"#)],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let error = provider
            .chat_stream(&request, &mut budget, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert!(error.message.contains("[REDACTED]"));
        assert!(!error.message.contains("sk-secret"));
    }

    #[test]
    fn stream_maps_http_errors() {
        let (provider, _) =
            stream_provider(429, vec![br#"{"error":{"message":"slow down"}}"#.to_vec()]);
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let error = provider
            .chat_stream(&request, &mut budget, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.code, AI_E_RATE_LIMIT);
        assert!(error.retryable);
    }

    #[test]
    fn streams_and_assembles_tool_call_arguments() {
        let (provider, _) = stream_provider(
            200,
            vec![
                sse(
                    r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"word_count","arguments":""}}]},"finish_reason":null}]}"#,
                ),
                sse(
                    r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"text\":"}}]},"finish_reason":null}]}"#,
                ),
                sse(
                    r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"a b c\"}"}}]},"finish_reason":null}]}"#,
                ),
                sse(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
                sse("[DONE]"),
            ],
        );
        let mut budget = Budget::default();
        let mut request = ChatRequest::new("m", vec![Message::user("hi")]);
        request.tools.push(ToolSpec {
            name: "word_count".into(),
            description: "count words".into(),
            parameters: Json::object([("type", Json::from("object"))]),
        });
        let mut events = Vec::new();
        let response = provider
            .chat_stream_events(&request, &mut budget, &mut |event| events.push(event))
            .unwrap();
        assert_eq!(
            response.message.tool_calls,
            vec![ToolCall {
                id: "call-1".into(),
                name: "word_count".into(),
                arguments: r#"{"text":"a b c"}"#.into(),
            }]
        );
        assert_eq!(response.finish_reason, FinishReason::ToolCalls);
        assert!(response.message.content.is_empty());
        assert_eq!(events.len(), 3);
        assert!(
            events
                .iter()
                .all(|event| matches!(event, StreamEvent::ToolCallDelta(_)))
        );
        assert_eq!(budget.used_tokens(), response.usage.total_tokens);
    }

    #[test]
    fn streamed_tool_calls_with_no_argument_fragments_use_an_empty_object() {
        let (provider, _) = stream_provider(
            200,
            vec![
                sse(
                    r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"no_args","arguments":""}}]},"finish_reason":null}]}"#,
                ),
                sse(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
                sse("[DONE]"),
            ],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let response = provider
            .chat_stream_events(&request, &mut budget, &mut |_| {})
            .unwrap();
        assert_eq!(response.message.tool_calls.len(), 1);
        assert_eq!(response.message.tool_calls[0].arguments, "{}");
    }

    #[test]
    fn chat_stream_forwards_only_text_deltas_for_tool_calls() {
        let (provider, _) = stream_provider(
            200,
            vec![
                sse(r#"{"choices":[{"delta":{"content":"checking "},"finish_reason":null}]}"#),
                sse(
                    r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"word_count","arguments":"{}"}}]},"finish_reason":null}]}"#,
                ),
                sse(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
                sse("[DONE]"),
            ],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let mut deltas = Vec::new();
        let response = provider
            .chat_stream(&request, &mut budget, &mut |delta| {
                deltas.push(delta.to_string());
            })
            .unwrap();
        assert_eq!(deltas, vec!["checking "]);
        assert_eq!(response.message.text_content(), "checking ");
        assert_eq!(response.message.tool_calls.len(), 1);
    }

    #[test]
    fn stream_rejects_incomplete_tool_calls() {
        let (provider, _) = stream_provider(
            200,
            vec![
                sse(
                    r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"word_count","arguments":"{}"}}]},"finish_reason":null}]}"#,
                ),
                sse("[DONE]"),
            ],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let error = provider
            .chat_stream_events(&request, &mut budget, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert!(error.message.contains("missing an id"));

        let (provider, _) = stream_provider(
            200,
            vec![
                sse(
                    r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"word_count","arguments":"{\"text\":"}}]},"finish_reason":null}]}"#,
                ),
                sse("[DONE]"),
            ],
        );
        let error = provider
            .chat_stream_events(&request, &mut budget, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert!(error.message.contains("invalid JSON"));
    }

    #[test]
    fn cancelled_streams_stop_before_transport_or_between_events() {
        let (provider, capture) = stream_provider(200, Vec::new());
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let token = CancellationToken::new();
        token.cancel();
        let error = provider
            .chat_stream_events_cancellable(&request, &mut budget, &token, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.code, AI_E_CANCELLED);
        assert!(capture.borrow().is_empty());

        let (provider, _) = stream_provider(
            200,
            vec![
                sse(r#"{"choices":[{"delta":{"content":"first"},"finish_reason":null}]}"#),
                sse(r#"{"choices":[{"delta":{"content":"second"},"finish_reason":"stop"}]}"#),
                sse("[DONE]"),
            ],
        );
        let token = CancellationToken::new();
        let mut events = Vec::new();
        let error = provider
            .chat_stream_events_cancellable(&request, &mut budget, &token, &mut |event| {
                events.push(event);
                token.cancel();
            })
            .unwrap_err();
        assert_eq!(error.code, AI_E_CANCELLED);
        assert_eq!(events, vec![StreamEvent::TextDelta("first".into())]);
    }

    #[test]
    fn chat_estimates_tool_argument_tokens_when_usage_is_omitted() {
        let body = r#"{"model":"m","choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call-1","type":"function","function":{"name":"word_count","arguments":"{\"text\":\"one two three\"}"}}]},"finish_reason":"tool_calls"}]}"#;
        let provider = make_provider(200, body.to_string());
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("count")]);
        let response = provider.chat(&request, &mut budget).unwrap();
        assert!(response.usage.completion_tokens > 0);
        assert_eq!(
            response.usage.completion_tokens,
            estimate_tokens(r#"{"text":"one two three"}"#) as u64
        );
        assert_eq!(budget.used_tokens(), response.usage.total_tokens);
    }

    #[test]
    fn stream_estimates_usage_when_the_provider_omits_it() {
        let (provider, _) = stream_provider(
            200,
            vec![sse(
                r#"{"choices":[{"delta":{"content":"hello"},"finish_reason":"stop"}]}"#,
            )],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let response = provider
            .chat_stream(&request, &mut budget, &mut |_| {})
            .unwrap();
        assert!(response.usage.prompt_tokens > 0);
        assert!(response.usage.completion_tokens > 0);
        assert_eq!(
            response.usage.total_tokens,
            response.usage.prompt_tokens + response.usage.completion_tokens
        );
        assert_eq!(budget.used_tokens(), response.usage.total_tokens);
    }

    #[test]
    fn chat_raises_a_reported_total_that_cannot_cover_estimated_components() {
        let body = r#"{"model":"m","choices":[{"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}],"usage":{"total_tokens":1}}"#;
        let provider = make_provider(200, body.to_string());
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let response = provider.chat(&request, &mut budget).unwrap();
        assert!(response.usage.prompt_tokens > 0);
        assert!(response.usage.completion_tokens > 0);
        assert!(
            response.usage.total_tokens
                >= response.usage.prompt_tokens + response.usage.completion_tokens
        );
        assert!(response.usage.total_tokens > 1);
        assert_eq!(budget.used_tokens(), response.usage.total_tokens);
    }

    #[test]
    fn stream_fills_omitted_usage_components_and_covers_their_sum() {
        let (provider, _) = stream_provider(
            200,
            vec![
                sse(r#"{"choices":[{"delta":{"content":"hello"},"finish_reason":"stop"}]}"#),
                sse(r#"{"choices":[],"usage":{"total_tokens":1}}"#),
                sse("[DONE]"),
            ],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let response = provider
            .chat_stream(&request, &mut budget, &mut |_| {})
            .unwrap();
        assert!(response.usage.prompt_tokens > 0);
        assert!(response.usage.completion_tokens > 0);
        assert!(
            response.usage.total_tokens
                >= response.usage.prompt_tokens + response.usage.completion_tokens
        );
        assert!(response.usage.total_tokens > 1);
        assert_eq!(budget.used_tokens(), response.usage.total_tokens);
    }

    #[test]
    fn parses_tool_calls() {
        let body = r#"{"model":"m","choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call-9","type":"function","function":{"name":"word_count","arguments":"{\"text\":\"a b\"}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":4,"completion_tokens":2,"total_tokens":6}}"#;
        let provider = make_provider(200, body.to_string());
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("count")]);
        let response = provider.chat(&request, &mut budget).unwrap();
        assert_eq!(response.message.tool_calls.len(), 1);
        assert_eq!(response.message.tool_calls[0].name, "word_count");
        assert_eq!(
            response.message.tool_calls[0].arguments,
            r#"{"text":"a b"}"#
        );
        assert_eq!(response.finish_reason, FinishReason::ToolCalls);
    }

    fn tool_call_response_body(tool_calls: &str, finish_reason: &str, usage: &str) -> String {
        format!(
            r#"{{"model":"m","choices":[{{"message":{{"role":"assistant","content":null,"tool_calls":{tool_calls}}},"finish_reason":"{finish_reason}"}}],"usage":{usage}}}"#
        )
    }

    fn chat_with_tool_calls(
        tool_calls: &str,
        finish_reason: &str,
    ) -> Result<ChatResponse, AiError> {
        let provider = make_provider(
            200,
            tool_call_response_body(
                tool_calls,
                finish_reason,
                r#"{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}"#,
            ),
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("count")]);
        provider.chat(&request, &mut budget)
    }

    #[test]
    fn rejects_malformed_tool_calls_instead_of_dropping_them() {
        let cases = [
            r#"[{"type":"function","function":{"name":"word_count","arguments":"{}"}}]"#,
            r#"[{"id":"","function":{"name":"word_count","arguments":"{}"}}]"#,
            r#"[{"id":"call-1","function":{"arguments":"{}"}}]"#,
            r#"[{"id":"call-1","function":{"name":"","arguments":"{}"}}]"#,
            r#"[{"id":"call-1","function":{"name":"a","arguments":"{}"}},{"id":"call-1","function":{"name":"b","arguments":"{}"}}]"#,
            r#"[{"id":"call-1","function":{"name":"a","arguments":"{\"text\":"}}]"#,
            r#"{}"#,
        ];
        for calls in cases {
            let error = chat_with_tool_calls(calls, "tool_calls").unwrap_err();
            assert_eq!(error.code, AI_E_PROVIDER, "case: {calls}");
        }
    }

    #[test]
    fn rejects_finish_reason_without_tool_calls_and_oversized_batches() {
        let error = chat_with_tool_calls("[]", "tool_calls").unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert!(error.message.contains("returned no tool calls"));

        let calls = (0..=MAX_TOOL_CALLS_PER_RESPONSE)
            .map(|index| {
                format!(
                    r#"{{"id":"call-{index}","function":{{"name":"tool","arguments":"{{}}"}}}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let error = chat_with_tool_calls(&format!("[{calls}]"), "tool_calls").unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert!(error.message.contains("the limit is"));
    }

    #[test]
    fn normalizes_omitted_tool_arguments_to_an_empty_object() {
        let response = chat_with_tool_calls(
            r#"[{"id":"call-1","function":{"name":"no_args"}},{"id":"call-2","function":{"name":"object_args","arguments":{"n":1}}}]"#,
            "tool_calls",
        )
        .unwrap();
        assert_eq!(response.message.tool_calls[0].arguments, "{}");
        assert_eq!(response.message.tool_calls[1].arguments, r#"{"n":1}"#);
    }

    #[test]
    fn rejects_inconsistent_provider_usage() {
        for usage in [
            r#"{"prompt_tokens":4,"completion_tokens":3,"total_tokens":5}"#,
            r#"{"prompt_tokens":5,"completion_tokens":3,"total_tokens":4}"#,
            r#"{"prompt_tokens":4,"completion_tokens":5,"total_tokens":4}"#,
        ] {
            let provider = make_provider(
                200,
                format!(
                    r#"{{"model":"m","choices":[{{"message":{{"role":"assistant","content":"hi"}},"finish_reason":"stop"}}],"usage":{usage}}}"#
                ),
            );
            let mut budget = Budget::default();
            let request = ChatRequest::new("m", vec![Message::user("hi")]);
            let error = provider.chat(&request, &mut budget).unwrap_err();
            assert_eq!(error.code, AI_E_PROVIDER, "usage: {usage}");
            assert_eq!(budget.used_tokens(), 0);
        }

        let provider = make_provider(
            200,
            r#"{"model":"m","choices":[{"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":4,"completion_tokens":3,"total_tokens":20}}"#
                .to_string(),
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let response = provider.chat(&request, &mut budget).unwrap();
        assert_eq!(response.usage.total_tokens, 20);
        assert_eq!(budget.used_tokens(), 20);
    }

    #[test]
    fn rejects_inconsistent_streamed_usage() {
        let (provider, _) = stream_provider(
            200,
            vec![
                sse(r#"{"choices":[{"delta":{"content":"hi"},"finish_reason":null}]}"#),
                sse(
                    r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":12}}"#,
                ),
                sse("[DONE]"),
            ],
        );
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let error = provider
            .chat_stream(&request, &mut budget, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert_eq!(budget.used_tokens(), 0);
    }

    #[test]
    fn rejects_inconsistent_embedding_usage() {
        let body = r#"{"model":"embed-demo","data":[{"index":0,"embedding":[1.0,0.0]}],"usage":{"prompt_tokens":10,"total_tokens":5}}"#;
        let provider = make_provider(200, body.to_string());
        let mut budget = Budget::default();
        let request = EmbeddingRequest::new("embed-demo", vec!["hello".into()]);
        let error = provider.embed(&request, &mut budget).unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        assert_eq!(budget.used_tokens(), 0);
    }

    #[test]
    fn maps_http_errors_without_leaking_the_key() {
        let body = r#"{"error":{"message":"bad key sk-secret"}}"#;
        let provider = make_provider(401, body.to_string());
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        let error = provider.chat(&request, &mut budget).unwrap_err();
        assert_eq!(error.code, AI_E_AUTH);
        assert!(!error.message.contains("sk-secret"));
        assert!(error.message.contains("[REDACTED]"));

        let provider = make_provider(429, r#"{"error":{"message":"slow down"}}"#.to_string());
        let error = provider.chat(&request, &mut budget).unwrap_err();
        assert_eq!(error.code, AI_E_RATE_LIMIT);
        assert!(error.retryable);
    }

    #[test]
    fn attaches_retry_after_only_to_retryable_statuses() {
        let provider = make_provider(200, response_body());
        let delay = Some(Duration::from_secs(3));

        let error = provider.status_error_body_with_retry_after(429, "", delay);
        assert_eq!(error.code, AI_E_RATE_LIMIT);
        assert_eq!(error.retry_after, delay);

        let error = provider.status_error_body_with_retry_after(503, "", delay);
        assert_eq!(error.code, AI_E_PROVIDER);
        assert_eq!(error.retry_after, delay);

        let error = provider.status_error_body_with_retry_after(401, "", delay);
        assert_eq!(error.code, AI_E_AUTH);
        assert_eq!(error.retry_after, None);
    }

    #[test]
    fn rejects_unsupported_parameters_instead_of_dropping_them() {
        let mut capabilities = ProviderCapabilities::openai_compatible();
        capabilities.tools = false;
        capabilities.seed = false;
        let provider = make_provider(200, response_body()).with_capabilities(capabilities);
        let mut budget = Budget::default();
        let mut request = ChatRequest::new("m", vec![Message::user("hi")]);
        request.tools = vec![ToolSpec {
            name: "lookup".into(),
            description: "lookup".into(),
            parameters: Json::object([] as [(&str, Json); 0]),
        }];
        assert_eq!(
            provider.chat(&request, &mut budget).unwrap_err().code,
            AI_E_UNSUPPORTED
        );
        request.tools.clear();
        request.seed = Some(1);
        assert_eq!(
            provider.chat(&request, &mut budget).unwrap_err().code,
            AI_E_UNSUPPORTED
        );
    }

    #[test]
    fn rejects_media_parts_without_capability() {
        let mut capabilities = ProviderCapabilities::openai_compatible();
        capabilities.vision = false;
        let provider = make_provider(200, response_body()).with_capabilities(capabilities);
        let mut budget = Budget::default();
        let mut request = ChatRequest::new(
            "m",
            vec![Message {
                role: Role::User,
                content: vec![ContentPart::ImageUrl {
                    url: "https://example.com/image.png".into(),
                    detail: None,
                }],
                name: None,
                tool_call_id: None,
                tool_calls: Vec::new(),
            }],
        );
        assert_eq!(
            provider.chat(&request, &mut budget).unwrap_err().code,
            AI_E_UNSUPPORTED
        );

        request.messages[0].content = vec![ContentPart::AudioUrl {
            url: "https://example.com/audio.wav".into(),
        }];
        assert_eq!(
            provider.chat(&request, &mut budget).unwrap_err().code,
            AI_E_UNSUPPORTED
        );

        request.messages[0].content = vec![ContentPart::VideoUrl {
            url: "https://example.com/video.mp4".into(),
        }];
        assert_eq!(
            provider.chat(&request, &mut budget).unwrap_err().code,
            AI_E_UNSUPPORTED
        );
    }

    #[test]
    fn enforces_the_token_budget_before_transport() {
        let provider = make_provider(200, response_body());
        let mut budget = Budget::default().with_tokens(1);
        let request = ChatRequest::new("m", vec![Message::user("a long prompt")]);
        assert_eq!(
            provider.chat(&request, &mut budget).unwrap_err().code,
            AI_E_BUDGET
        );
    }

    #[test]
    fn rejects_malformed_responses() {
        let provider = make_provider(200, "not json".into());
        let mut budget = Budget::default();
        let request = ChatRequest::new("m", vec![Message::user("hi")]);
        assert_eq!(
            provider.chat(&request, &mut budget).unwrap_err().code,
            AI_E_JSON
        );
    }

    #[test]
    fn lists_models() {
        let (provider, capture) =
            provider_with_capture(200, r#"{"data":[{"id":"a"},{"id":"b"}]}"#.to_string());
        let models = provider.models().unwrap();
        assert_eq!(models, vec!["a", "b"]);
        let captured = capture.borrow();
        assert_eq!(captured[0].0, "GET");
        assert_eq!(captured[0].1, "http://127.0.0.1:11434/v1/models");
    }

    fn embedding_body() -> String {
        r#"{"model":"embed-demo","data":[{"index":1,"embedding":[0.0,1.0]},{"index":0,"embedding":[1.0,0.0]}],"usage":{"prompt_tokens":4,"total_tokens":4}}"#.to_string()
    }

    #[test]
    fn sends_and_parses_an_embedding_batch() {
        let (provider, capture) = provider_with_capture(200, embedding_body());
        let mut budget = Budget::default();
        let mut request =
            EmbeddingRequest::new("embed-demo", vec!["alpha".to_string(), "beta".to_string()]);
        request.dimensions = Some(2);
        request.timeout_ms = Some(900);
        let response = provider.embed(&request, &mut budget).unwrap();
        assert_eq!(response.model, "embed-demo");
        assert_eq!(response.vectors[0].values(), &[1.0, 0.0]);
        assert_eq!(response.vectors[1].values(), &[0.0, 1.0]);
        assert_eq!(response.usage.prompt_tokens, 4);
        assert_eq!(response.usage.total_tokens, 4);
        assert_eq!(budget.used_tokens(), 4);

        let captured = capture.borrow();
        assert_eq!(captured[0].0, "POST");
        assert_eq!(captured[0].1, "http://127.0.0.1:11434/v1/embeddings");
        assert_eq!(captured[0].4, Some(Duration::from_millis(900)));
        assert!(
            captured[0]
                .2
                .iter()
                .any(|(name, value)| { name == "Authorization" && value == "Bearer sk-secret" })
        );
        let body = json::parse(captured[0].3.as_deref().unwrap()).unwrap();
        assert_eq!(body.get("model").unwrap().as_str(), Some("embed-demo"));
        assert_eq!(body.get("dimensions").unwrap().as_u64(), Some(2));
        let input = body.get("input").unwrap().as_array().unwrap();
        assert_eq!(input.len(), 2);
        assert_eq!(input[0].as_str(), Some("alpha"));
    }

    #[test]
    fn rejects_embeddings_when_the_capability_is_disabled() {
        let mut capabilities = ProviderCapabilities::openai_compatible();
        capabilities.embeddings = false;
        let provider = make_provider(200, embedding_body()).with_capabilities(capabilities);
        let mut budget = Budget::default();
        let request = EmbeddingRequest::single("embed-demo", "alpha");
        let error = provider.embed(&request, &mut budget).unwrap_err();
        assert_eq!(error.code, AI_E_UNSUPPORTED);
    }

    #[test]
    fn rejects_malformed_embedding_responses() {
        let duplicate =
            r#"{"model":"m","data":[{"index":0,"embedding":[1.0]},{"index":0,"embedding":[2.0]}]}"#;
        let provider = make_provider(200, duplicate.to_string());
        let mut budget = Budget::default();
        let request = EmbeddingRequest::new("m", vec!["a".into(), "b".into()]);
        assert_eq!(
            provider.embed(&request, &mut budget).unwrap_err().code,
            AI_E_PROVIDER
        );

        let short = r#"{"model":"m","data":[{"index":0,"embedding":[1.0]}]}"#;
        let provider = make_provider(200, short.to_string());
        assert_eq!(
            provider.embed(&request, &mut budget).unwrap_err().code,
            AI_E_PROVIDER
        );

        let wrong_dimensions =
            r#"{"model":"m","data":[{"index":0,"embedding":[1.0]},{"index":1,"embedding":[1.0]}]}"#;
        let provider = make_provider(200, wrong_dimensions.to_string());
        let mut sized = request.clone();
        sized.dimensions = Some(2);
        assert_eq!(
            provider.embed(&sized, &mut budget).unwrap_err().code,
            AI_E_PROVIDER
        );
    }

    #[test]
    fn maps_embedding_http_errors_without_leaking_the_key() {
        let provider = make_provider(
            401,
            r#"{"error":{"message":"bad key sk-secret"}}"#.to_string(),
        );
        let mut budget = Budget::default();
        let request = EmbeddingRequest::single("m", "alpha");
        let error = provider.embed(&request, &mut budget).unwrap_err();
        assert_eq!(error.code, AI_E_AUTH);
        assert!(!error.message.contains("sk-secret"));
        assert!(error.message.contains("[REDACTED]"));
    }

    #[test]
    fn embedding_budget_is_checked_before_transport() {
        let (provider, capture) = provider_with_capture(200, embedding_body());
        let mut budget = Budget::default().with_tokens(1);
        let request = EmbeddingRequest::single("m", "a long embedding input");
        assert_eq!(
            provider.embed(&request, &mut budget).unwrap_err().code,
            AI_E_BUDGET
        );
        assert!(capture.borrow().is_empty());
    }

    #[test]
    fn joins_endpoint_variants() {
        assert_eq!(
            chat_url("http://localhost:1234/v1"),
            "http://localhost:1234/v1/chat/completions"
        );
        assert_eq!(
            chat_url("http://localhost:1234"),
            "http://localhost:1234/v1/chat/completions"
        );
        assert_eq!(
            models_url("http://localhost:1234/v1/chat/completions"),
            "http://localhost:1234/v1/models"
        );
        assert_eq!(
            embeddings_url("http://localhost:1234/v1"),
            "http://localhost:1234/v1/embeddings"
        );
        assert_eq!(
            embeddings_url("http://localhost:1234/v1/chat/completions"),
            "http://localhost:1234/v1/embeddings"
        );
    }
}
