//! Conservative token estimates.
//!
//! This is **not** a model tokenizer. It is a labelled estimate for budgets and
//! context guards. Exact counts require the model's tokenizer files and a
//! dependency decision (ADR-0015).

use super::json::Json;
use super::provider::{
    AI_E_INVALID_REQUEST, AiError, ChatRequest, EmbeddingRequest, Message, ResponseFormat,
};

/// Approximate tokens for a string.
///
/// ASCII text averages roughly four characters per token. Non-ASCII text
/// (CJK, emoji, combining sequences) tokenizes far less efficiently: one
/// character can consume several model tokens, so counting four characters
/// per token would undercount it by an order of magnitude. Every non-ASCII
/// character therefore counts as two tokens. The estimate deliberately
/// overcounts rather than undercounts because it guards budgets and declared
/// context windows.
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let mut ascii = 0usize;
    let mut non_ascii = 0usize;
    for character in text.chars() {
        if character.is_ascii() {
            ascii = ascii.saturating_add(1);
        } else {
            non_ascii = non_ascii.saturating_add(1);
        }
    }
    ascii
        .div_ceil(4)
        .saturating_add(non_ascii.saturating_mul(2))
        .saturating_add(1)
}

fn estimate_json_tokens(value: &Json) -> usize {
    estimate_tokens(&value.to_compact_string())
}

pub fn estimate_message_tokens(message: &Message) -> usize {
    let content: usize = message
        .content
        .iter()
        .map(|part| match part {
            super::provider::ContentPart::Text(text) => estimate_tokens(text),
            _ => 256,
        })
        .sum();
    let calls: usize = message
        .tool_calls
        .iter()
        .map(|call| {
            estimate_tokens(&call.id)
                .saturating_add(estimate_tokens(&call.name))
                .saturating_add(estimate_tokens(&call.arguments))
        })
        .sum();
    let name = message.name.as_deref().map_or(0, estimate_tokens);
    let tool_call_id = message.tool_call_id.as_deref().map_or(0, estimate_tokens);
    4_usize
        .saturating_add(content)
        .saturating_add(calls)
        .saturating_add(name)
        .saturating_add(tool_call_id)
}

pub fn estimate_request_tokens(request: &ChatRequest) -> usize {
    let messages: usize = request
        .messages
        .iter()
        .map(estimate_message_tokens)
        .fold(0, usize::saturating_add);
    let tools: usize = request
        .tools
        .iter()
        .map(|tool| {
            estimate_tokens(&tool.name)
                .saturating_add(estimate_tokens(&tool.description))
                .saturating_add(estimate_json_tokens(&tool.parameters))
        })
        .fold(0, usize::saturating_add);
    let response_format = match &request.response_format {
        Some(ResponseFormat::JsonSchema { name, schema }) => {
            estimate_tokens(name).saturating_add(estimate_json_tokens(schema))
        }
        Some(ResponseFormat::Text | ResponseFormat::JsonObject) | None => 0,
    };
    let stop: usize = request
        .stop
        .iter()
        .map(|sequence| estimate_tokens(sequence))
        .fold(0, usize::saturating_add);
    messages
        .saturating_add(tools)
        .saturating_add(response_format)
        .saturating_add(stop)
}

/// Conservative estimate for one embedding request. Provider-reported usage
/// replaces this value when the response includes it.
pub fn estimate_embedding_tokens(request: &EmbeddingRequest) -> usize {
    request.input.iter().map(|text| estimate_tokens(text)).sum()
}

/// Checks the estimate against a declared context window. This is a guard, not
/// a hard model limit.
pub fn check_context_limit(
    request: &ChatRequest,
    max_context_tokens: Option<usize>,
) -> Result<(), AiError> {
    let Some(limit) = max_context_tokens else {
        return Ok(());
    };
    let estimate = estimate_request_tokens(request);
    if estimate > limit {
        return Err(AiError::new(
            AI_E_INVALID_REQUEST,
            format!(
                "estimated request size {estimate} exceeds the declared context window {limit}; \
                 shorten the prompt or choose a larger model"
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::provider::{ChatRequest, Message, ResponseFormat, ToolCall, ToolSpec};

    fn tool_with_parameters(description: &str) -> ToolSpec {
        ToolSpec {
            name: "lookup".into(),
            description: "look something up".into(),
            parameters: Json::object([("description", Json::from(description))]),
        }
    }

    #[test]
    fn estimates_empty_and_nonempty() {
        assert_eq!(estimate_tokens(""), 0);
        assert!(estimate_tokens("hello") >= 2);
        assert!(estimate_tokens("hello world") >= estimate_tokens("hello"));
    }

    #[test]
    fn counts_non_ascii_text_conservatively() {
        // Four CJK characters are several model tokens, not one.
        assert!(estimate_tokens("你好世界") >= 8);
        assert!(estimate_tokens("😀😀😀😀") >= 8);
        assert!(estimate_tokens("café") > estimate_tokens("cafe"));
        assert!(estimate_tokens("日本語のテキスト") > estimate_tokens("japanese"));
    }

    #[test]
    fn counts_message_metadata() {
        let plain = Message::user("hi");
        let mut named = plain.clone();
        named.name = Some("n".repeat(200));
        let mut tool_result = Message::tool("call-1", "ok");
        tool_result.tool_call_id = Some("t".repeat(200));

        assert!(estimate_message_tokens(&named) >= estimate_message_tokens(&plain) + 40);
        assert!(estimate_message_tokens(&tool_result) >= estimate_message_tokens(&plain) + 40);

        let mut assistant = Message::assistant("");
        assistant.tool_calls.push(ToolCall {
            id: "c".repeat(100),
            name: "lookup".into(),
            arguments: "{}".into(),
        });
        assert!(estimate_message_tokens(&assistant) >= 20);
    }

    #[test]
    fn counts_tool_schemas_and_response_formats() {
        let mut request = ChatRequest::new("m", vec![Message::user("hi")]);
        let base = estimate_request_tokens(&request);

        request.tools.push(tool_with_parameters(&"x".repeat(4_000)));
        let with_tool = estimate_request_tokens(&request);
        assert!(
            with_tool >= base + 1_000,
            "tool schema must be counted: {base} -> {with_tool}"
        );

        request.response_format = Some(ResponseFormat::JsonSchema {
            name: "answer".into(),
            schema: Json::object([("description", Json::from("y".repeat(4_000)))]),
        });
        let with_format = estimate_request_tokens(&request);
        assert!(
            with_format >= with_tool + 1_000,
            "response schema must be counted: {with_tool} -> {with_format}"
        );

        request.stop = vec!["z".repeat(400)];
        assert!(estimate_request_tokens(&request) >= with_format + 100);
    }

    #[test]
    fn estimates_requests_with_overhead() {
        let request = ChatRequest::new("m", vec![Message::system("rules"), Message::user("hi")]);
        let estimate = estimate_request_tokens(&request);
        assert!(estimate >= 8);
    }

    #[test]
    fn rejects_oversized_requests() {
        let request = ChatRequest::new("m", vec![Message::user("x".repeat(1000))]);
        assert_eq!(
            check_context_limit(&request, Some(10)).unwrap_err().code,
            AI_E_INVALID_REQUEST
        );
        assert!(check_context_limit(&request, None).is_ok());
    }

    #[test]
    fn context_limit_accounts_for_tool_schemas() {
        let mut request = ChatRequest::new("m", vec![Message::user("hi")]);
        request.tools.push(tool_with_parameters(&"x".repeat(4_000)));
        // The visible prompt is tiny, but the serialized tool schema is not.
        assert_eq!(
            check_context_limit(&request, Some(100)).unwrap_err().code,
            AI_E_INVALID_REQUEST
        );
        assert!(check_context_limit(&request, Some(10_000)).is_ok());
    }
}
