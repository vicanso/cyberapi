//! Incremental AI LLM streaming aggregator over SSE (`crate::sse::Event`).
//!
//! Recognizes OpenAI Chat Completions (and compatible providers like DeepSeek,
//! Qwen, OpenRouter, vLLM), OpenAI Responses API, Anthropic Messages API,
//! Google Gemini SSE, and Ollama SSE without false positives on ordinary event
//! streams, WebSocket, or gRPC streams.

use crate::format;
use crate::sse::Event;
use serde_json::{Map, Value};

/// Token counts reported by an LLM stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

/// One streamed tool / function call assembled across deltas.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// Aggregated assistant output, thinking, tool calls, and metrics from an AI SSE stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiStreamSummary {
    pub detected: bool,
    pub provider: Option<&'static str>,
    pub model: Option<String>,
    pub finish_reason: Option<String>,
    pub reasoning: String,
    pub content: String,
    pub tool_calls: Vec<AiToolCall>,
    pub usage: AiUsage,
    pub chunks: usize,
    pub first_chunk_at_ms: Option<u64>,
    pub last_chunk_at_ms: Option<u64>,
}

impl AiStreamSummary {
    /// Time to first content/reasoning/tool chunk in milliseconds.
    pub fn ttft_ms(&self, head_wait_ms: Option<u64>) -> Option<u64> {
        self.first_chunk_at_ms
            .map(|first| head_wait_ms.unwrap_or(0).saturating_add(first))
    }

    /// Output generation rate as `(rate, is_tokens_per_sec)`.
    ///
    /// Returns `Some((tok_s, true))` when output token count is reported,
    /// `Some((chunks_s, false))` when only multiple chunks are available, or `None`
    /// when the duration is too short (`< 10 ms`) to compute a meaningful rate.
    pub fn rate(&self) -> Option<(f64, bool)> {
        let span_ms = match (self.first_chunk_at_ms, self.last_chunk_at_ms) {
            (Some(first), Some(last)) if last > first => last - first,
            (_, Some(last)) if last > 0 => last,
            _ => return None,
        };
        if span_ms < 10 {
            return None;
        }
        let secs = span_ms as f64 / 1000.0;
        if let Some(out) = self.usage.output_tokens.filter(|&out| out > 0) {
            return Some((out as f64 / secs, true));
        }
        if self.chunks > 1 {
            return Some((self.chunks as f64 / secs, false));
        }
        None
    }

    /// Primary assistant text suitable for one-click copying.
    pub fn full_text(&self) -> String {
        if !self.content.is_empty() {
            return self.content.clone();
        }
        if !self.reasoning.is_empty() {
            return self.reasoning.clone();
        }
        if !self.tool_calls.is_empty() {
            return self
                .tool_calls
                .iter()
                .map(|tc| format!("{}({})", tc.name, tc.arguments))
                .collect::<Vec<_>>()
                .join("\n");
        }
        String::new()
    }
}

/// Incremental aggregator that parses newly arrived SSE events in O(1) per chunk.
#[derive(Clone, Debug, Default)]
pub struct AiStreamAggregator {
    processed: usize,
    summary: AiStreamSummary,
    openai_tool_slots: Vec<(usize, usize)>,
}

impl AiStreamAggregator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn summary(&self) -> &AiStreamSummary {
        &self.summary
    }

    /// Feeds one newly arrived SSE event.
    pub fn push(&mut self, event: &Event) {
        let trimmed = event.data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return;
        }
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) else {
            return;
        };

        let event_type = obj
            .get("type")
            .and_then(Value::as_str)
            .or_else(|| (!event.event.is_empty()).then_some(event.event.as_str()));

        let grew = if let Some(kind) = event_type.filter(|kind| kind.starts_with("response.")) {
            self.push_openai_responses(&obj, kind)
        } else if is_anthropic_event(&obj, event_type, self.summary.provider) {
            self.push_anthropic(&obj, event_type.unwrap_or_default())
        } else if is_openai_chat_chunk(&obj, &self.summary) {
            self.push_openai_chat(&obj)
        } else if is_gemini_chunk(&obj, &self.summary) {
            self.push_gemini(&obj)
        } else if is_ollama_chunk(&obj) {
            self.push_ollama(&obj)
        } else {
            false
        };

        if grew {
            self.summary.chunks += 1;
            if self.summary.first_chunk_at_ms.is_none() {
                self.summary.first_chunk_at_ms = event.at;
            }
            if event.at.is_some() {
                self.summary.last_chunk_at_ms = event.at;
            }
        }
    }

    /// Incrementally advances over `events`, resetting if `events` shrank.
    pub fn extend(&mut self, events: &[Event]) {
        if events.len() < self.processed {
            *self = Self::default();
        }
        for event in &events[self.processed..] {
            self.push(event);
        }
        self.processed = events.len();
    }

    /// Parses a complete slice of SSE events in one pass.
    pub fn parse(events: &[Event]) -> AiStreamSummary {
        let mut agg = Self::new();
        agg.extend(events);
        agg.summary
    }

    fn push_openai_chat(&mut self, obj: &Map<String, Value>) -> bool {
        self.summary.detected = true;
        self.summary.provider.get_or_insert("OpenAI");
        set_non_empty(&mut self.summary.model, obj.get("model"));

        let mut grew = false;
        if let Some(choice) = obj.get("choices").and_then(Value::as_array).and_then(|c| c.first()) {
            if let Some(delta) = choice.get("delta").and_then(Value::as_object) {
                grew |= append_str(&mut self.summary.content, delta.get("content"));
                let reasoning = delta.get("reasoning_content").or_else(|| delta.get("reasoning"));
                grew |= append_str(&mut self.summary.reasoning, reasoning);
                if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                    for tc in calls {
                        grew |= self.merge_openai_tool_call(tc);
                    }
                }
            }
            set_non_empty(&mut self.summary.finish_reason, choice.get("finish_reason"));
        }

        if let Some(usage) = obj.get("usage").and_then(Value::as_object) {
            apply_openai_usage(&mut self.summary.usage, usage);
        }
        grew
    }

    fn merge_openai_tool_call(&mut self, tc: &Value) -> bool {
        let index = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        let slot_idx = match self.openai_tool_slots.iter().find(|(i, _)| *i == index) {
            Some(&(_, slot)) => slot,
            None => {
                let slot = self.summary.tool_calls.len();
                self.summary.tool_calls.push(AiToolCall::default());
                self.openai_tool_slots.push((index, slot));
                slot
            }
        };
        let slot = &mut self.summary.tool_calls[slot_idx];
        let mut grew = false;
        if let Some(id) = non_empty_str(tc.get("id"))
            && slot.id.is_empty()
        {
            slot.id = id.to_string();
        }
        if let Some(func) = tc.get("function").and_then(Value::as_object) {
            grew |= append_str(&mut slot.name, func.get("name"));
            grew |= append_str(&mut slot.arguments, func.get("arguments"));
        }
        grew
    }

    fn push_openai_responses(&mut self, obj: &Map<String, Value>, kind: &str) -> bool {
        let mut grew = false;
        match kind {
            "response.output_text.delta" => {
                if let Some(delta) = obj.get("delta").and_then(Value::as_str) {
                    self.mark_openai();
                    grew |= push_non_empty(&mut self.summary.content, delta);
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = obj.get("delta").and_then(Value::as_str) {
                    self.mark_openai();
                    grew |= push_non_empty(&mut self.summary.reasoning, delta);
                }
            }
            "response.output_item.added" => {
                if let Some(item) = obj.get("item").and_then(Value::as_object)
                    && item.get("type").and_then(Value::as_str).is_some()
                {
                    self.mark_openai();
                    if item.get("type").and_then(Value::as_str) == Some("function_call") {
                        let id = non_empty_str(item.get("call_id"))
                            .or_else(|| non_empty_str(item.get("id")))
                            .unwrap_or_default()
                            .to_string();
                        let name = non_empty_str(item.get("name")).unwrap_or_default().to_string();
                        grew |= !name.is_empty();
                        self.summary.tool_calls.push(AiToolCall {
                            id,
                            name,
                            arguments: String::new(),
                        });
                    }
                }
            }
            "response.function_call_arguments.delta" => {
                if let Some(delta) = obj.get("delta").and_then(Value::as_str) {
                    self.mark_openai();
                    if let Some(last) = self.summary.tool_calls.last_mut() {
                        grew |= push_non_empty(&mut last.arguments, delta);
                    }
                }
            }
            "response.created"
            | "response.in_progress"
            | "response.completed"
            | "response.incomplete"
            | "response.failed" => {
                if let Some(resp) = obj.get("response").and_then(Value::as_object) {
                    self.mark_openai();
                    set_non_empty(&mut self.summary.model, resp.get("model"));
                    if matches!(kind, "response.completed" | "response.incomplete" | "response.failed") {
                        set_non_empty(&mut self.summary.finish_reason, resp.get("status"));
                    }
                    if let Some(usage) = resp.get("usage").and_then(Value::as_object) {
                        apply_openai_usage(&mut self.summary.usage, usage);
                    }
                }
            }
            _ => {}
        }
        grew
    }

    fn push_anthropic(&mut self, obj: &Map<String, Value>, kind: &str) -> bool {
        self.summary.detected = true;
        self.summary.provider.get_or_insert("Anthropic");
        let mut grew = false;
        match kind {
            "message_start" => {
                if let Some(msg) = obj.get("message").and_then(Value::as_object) {
                    set_non_empty(&mut self.summary.model, msg.get("model"));
                    if let Some(usage) = msg.get("usage").and_then(Value::as_object) {
                        apply_anthropic_usage(&mut self.summary.usage, usage);
                    }
                }
            }
            "content_block_start" => {
                if let Some(block) = obj.get("content_block").and_then(Value::as_object)
                    && block.get("type").and_then(Value::as_str) == Some("tool_use")
                {
                    let id = non_empty_str(block.get("id")).unwrap_or_default().to_string();
                    let name = non_empty_str(block.get("name")).unwrap_or_default().to_string();
                    grew |= !name.is_empty();
                    self.summary.tool_calls.push(AiToolCall {
                        id,
                        name,
                        arguments: String::new(),
                    });
                }
            }
            "content_block_delta" => {
                if let Some(delta) = obj.get("delta").and_then(Value::as_object) {
                    match delta.get("type").and_then(Value::as_str) {
                        Some("text_delta") => grew |= append_str(&mut self.summary.content, delta.get("text")),
                        Some("thinking_delta") => {
                            grew |= append_str(&mut self.summary.reasoning, delta.get("thinking"));
                        }
                        Some("input_json_delta") => {
                            if let Some(last) = self.summary.tool_calls.last_mut() {
                                grew |= append_str(&mut last.arguments, delta.get("partial_json"));
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                if let Some(delta) = obj.get("delta").and_then(Value::as_object) {
                    set_non_empty(&mut self.summary.finish_reason, delta.get("stop_reason"));
                }
                if let Some(usage) = obj.get("usage").and_then(Value::as_object) {
                    apply_anthropic_usage(&mut self.summary.usage, usage);
                }
            }
            _ => {}
        }
        grew
    }

    fn push_gemini(&mut self, obj: &Map<String, Value>) -> bool {
        self.summary.detected = true;
        self.summary.provider.get_or_insert("Gemini");
        set_non_empty(&mut self.summary.model, obj.get("modelVersion"));

        let mut grew = false;
        if let Some(cand) = obj
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|cands| cands.first())
        {
            if let Some(parts) = cand
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(Value::as_array)
            {
                for part in parts {
                    let is_thought = part.get("thought").and_then(Value::as_bool) == Some(true);
                    if is_thought {
                        grew |= append_str(&mut self.summary.reasoning, part.get("text"));
                    } else {
                        grew |= append_str(&mut self.summary.content, part.get("text"));
                    }
                    if let Some(call) = part.get("functionCall").and_then(Value::as_object) {
                        let name = non_empty_str(call.get("name")).unwrap_or_default().to_string();
                        let arguments = match call.get("args") {
                            Some(args @ (Value::Object(_) | Value::Array(_))) => format::json(args),
                            Some(args) => args.to_string(),
                            None => "{}".to_string(),
                        };
                        grew = true;
                        self.summary.tool_calls.push(AiToolCall {
                            id: String::new(),
                            name,
                            arguments,
                        });
                    }
                }
            }
            set_non_empty(&mut self.summary.finish_reason, cand.get("finishReason"));
        }

        if let Some(meta) = obj.get("usageMetadata").and_then(Value::as_object) {
            set_u64(&mut self.summary.usage.input_tokens, meta.get("promptTokenCount"));
            set_u64(&mut self.summary.usage.output_tokens, meta.get("candidatesTokenCount"));
            set_u64(&mut self.summary.usage.reasoning_tokens, meta.get("thoughtsTokenCount"));
            set_u64(&mut self.summary.usage.total_tokens, meta.get("totalTokenCount"));
        }
        grew
    }

    fn push_ollama(&mut self, obj: &Map<String, Value>) -> bool {
        self.summary.detected = true;
        self.summary.provider.get_or_insert("Ollama");
        set_non_empty(&mut self.summary.model, obj.get("model"));

        let mut grew = false;
        if let Some(msg) = obj.get("message").and_then(Value::as_object) {
            grew |= append_str(&mut self.summary.content, msg.get("content"));
            grew |= append_str(&mut self.summary.reasoning, msg.get("thinking"));
        } else {
            grew |= append_str(&mut self.summary.content, obj.get("response"));
        }

        set_non_empty(&mut self.summary.finish_reason, obj.get("done_reason"));
        set_u64(&mut self.summary.usage.input_tokens, obj.get("prompt_eval_count"));
        set_u64(&mut self.summary.usage.output_tokens, obj.get("eval_count"));
        if let (Some(input), Some(output)) = (self.summary.usage.input_tokens, self.summary.usage.output_tokens) {
            self.summary.usage.total_tokens = Some(input.saturating_add(output));
        }
        grew
    }

    fn mark_openai(&mut self) {
        self.summary.detected = true;
        self.summary.provider.get_or_insert("OpenAI");
    }
}

fn is_openai_chat_chunk(obj: &Map<String, Value>, summary: &AiStreamSummary) -> bool {
    let has_delta_choice = obj.get("choices").and_then(Value::as_array).is_some_and(|choices| {
        choices
            .iter()
            .any(|c| c.get("delta").and_then(Value::as_object).is_some())
    });
    let is_chunk_object = obj.get("object").and_then(Value::as_str) == Some("chat.completion.chunk");
    let trailing_usage =
        summary.detected && summary.provider == Some("OpenAI") && obj.get("usage").and_then(Value::as_object).is_some();
    has_delta_choice || is_chunk_object || trailing_usage
}

fn is_anthropic_event(obj: &Map<String, Value>, kind: Option<&str>, provider: Option<&'static str>) -> bool {
    match kind {
        Some("message_start") => obj.get("message").and_then(Value::as_object).is_some(),
        Some("content_block_start") => obj.get("content_block").and_then(Value::as_object).is_some(),
        Some("content_block_delta" | "message_delta") => obj.get("delta").and_then(Value::as_object).is_some(),
        Some("message_stop") => provider == Some("Anthropic"),
        _ => false,
    }
}

fn is_gemini_chunk(obj: &Map<String, Value>, summary: &AiStreamSummary) -> bool {
    let has_candidate_parts = obj.get("candidates").and_then(Value::as_array).is_some_and(|cands| {
        cands.iter().any(|c| {
            c.get("content")
                .and_then(|ct| ct.get("parts"))
                .and_then(Value::as_array)
                .is_some()
        })
    });
    let trailing = summary.detected
        && summary.provider == Some("Gemini")
        && (obj.get("usageMetadata").is_some() || obj.get("candidates").is_some());
    has_candidate_parts || trailing
}

fn is_ollama_chunk(obj: &Map<String, Value>) -> bool {
    obj.get("model").and_then(Value::as_str).is_some()
        && obj.get("done").and_then(Value::as_bool).is_some()
        && (obj.get("message").and_then(Value::as_object).is_some()
            || obj.get("response").and_then(Value::as_str).is_some())
}

fn apply_openai_usage(dst: &mut AiUsage, usage: &Map<String, Value>) {
    set_u64(
        &mut dst.input_tokens,
        usage.get("prompt_tokens").or_else(|| usage.get("input_tokens")),
    );
    set_u64(
        &mut dst.output_tokens,
        usage.get("completion_tokens").or_else(|| usage.get("output_tokens")),
    );
    set_u64(&mut dst.total_tokens, usage.get("total_tokens"));
    let reasoning = usage
        .get("completion_tokens_details")
        .or_else(|| usage.get("output_tokens_details"))
        .and_then(|d| d.get("reasoning_tokens"));
    set_u64(&mut dst.reasoning_tokens, reasoning);
}

fn apply_anthropic_usage(dst: &mut AiUsage, usage: &Map<String, Value>) {
    set_u64(&mut dst.input_tokens, usage.get("input_tokens"));
    set_u64(&mut dst.output_tokens, usage.get("output_tokens"));
    if let (Some(input), Some(output)) = (dst.input_tokens, dst.output_tokens) {
        dst.total_tokens = Some(input.saturating_add(output));
    }
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn set_non_empty(slot: &mut Option<String>, value: Option<&Value>) {
    if let Some(s) = non_empty_str(value) {
        *slot = Some(s.to_string());
    }
}

fn set_u64(slot: &mut Option<u64>, value: Option<&Value>) {
    if let Some(n) = value.and_then(Value::as_u64) {
        *slot = Some(n);
    }
}

fn push_non_empty(dst: &mut String, piece: &str) -> bool {
    if piece.is_empty() {
        return false;
    }
    dst.push_str(piece);
    true
}

fn append_str(dst: &mut String, value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|s| push_non_empty(dst, s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn ev(event: &str, data: &str, at: Option<u64>) -> Event {
        Event {
            event: event.to_string(),
            data: data.to_string(),
            at,
            ..Default::default()
        }
    }

    #[test]
    fn openai_chat_reasoning_tool_calls_usage_and_metrics() {
        let events = vec![
            ev(
                "",
                r#"{"id":"1","object":"chat.completion.chunk","model":"deepseek-reasoner","choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"Step 1. "}}]}"#,
                Some(120),
            ),
            ev(
                "",
                r#"{"id":"1","object":"chat.completion.chunk","model":"deepseek-reasoner","choices":[{"index":0,"delta":{"reasoning_content":"Step 2."}}]}"#,
                Some(220),
            ),
            ev(
                "",
                r#"{"id":"1","object":"chat.completion.chunk","model":"deepseek-reasoner","choices":[{"index":0,"delta":{"content":"Hello "}}]}"#,
                Some(320),
            ),
            ev(
                "",
                r#"{"id":"1","object":"chat.completion.chunk","model":"deepseek-reasoner","choices":[{"index":0,"delta":{"content":"world!"}}]}"#,
                Some(420),
            ),
            ev(
                "",
                r#"{"id":"1","object":"chat.completion.chunk","model":"deepseek-reasoner","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_a","function":{"name":"get_weather","arguments":"{\"city\":"}},{"index":1,"id":"call_b","function":{"name":"get_time","arguments":"{\"tz\":"}}]}}]}"#,
                Some(520),
            ),
            ev(
                "",
                r#"{"id":"1","object":"chat.completion.chunk","model":"deepseek-reasoner","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"HZ\"}"}},{"index":1,"function":{"arguments":"\"UTC\"}"}}]},"finish_reason":"tool_calls"}]}"#,
                Some(1120),
            ),
            ev(
                "",
                r#"{"id":"1","object":"chat.completion.chunk","model":"deepseek-reasoner","choices":[],"usage":{"prompt_tokens":15,"completion_tokens":40,"total_tokens":55,"completion_tokens_details":{"reasoning_tokens":12}}}"#,
                Some(1140),
            ),
            ev("", "[DONE]", Some(1150)),
        ];

        let summary = AiStreamAggregator::parse(&events);
        assert!(summary.detected);
        assert_eq!(summary.provider, Some("OpenAI"));
        assert_eq!(summary.model.as_deref(), Some("deepseek-reasoner"));
        assert_eq!(summary.reasoning, "Step 1. Step 2.");
        assert_eq!(summary.content, "Hello world!");
        assert_eq!(summary.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(
            summary.tool_calls,
            vec![
                AiToolCall {
                    id: "call_a".into(),
                    name: "get_weather".into(),
                    arguments: r#"{"city":"HZ"}"#.into(),
                },
                AiToolCall {
                    id: "call_b".into(),
                    name: "get_time".into(),
                    arguments: r#"{"tz":"UTC"}"#.into(),
                },
            ]
        );
        assert_eq!(
            summary.usage,
            AiUsage {
                input_tokens: Some(15),
                output_tokens: Some(40),
                reasoning_tokens: Some(12),
                total_tokens: Some(55),
            }
        );
        assert_eq!(summary.chunks, 6);
        assert_eq!(summary.ttft_ms(Some(80)), Some(200));
        assert_eq!(summary.rate(), Some((40.0, true)));
        assert_eq!(summary.full_text(), "Hello world!");
    }

    #[test]
    fn openai_responses_api_parses_reasoning_text_and_usage() {
        let events = vec![
            ev(
                "response.created",
                r#"{"type":"response.created","response":{"model":"gpt-5.2","status":"in_progress"}}"#,
                Some(50),
            ),
            ev(
                "response.reasoning_summary_text.delta",
                r#"{"type":"response.reasoning_summary_text.delta","delta":"Thinking..."}"#,
                Some(100),
            ),
            ev(
                "response.output_text.delta",
                r#"{"type":"response.output_text.delta","delta":"Answer "}"#,
                Some(200),
            ),
            ev(
                "response.output_item.added",
                r#"{"type":"response.output_item.added","item":{"type":"function_call","call_id":"fc_1","name":"lookup"}}"#,
                Some(250),
            ),
            ev(
                "response.function_call_arguments.delta",
                r#"{"type":"response.function_call_arguments.delta","delta":"{\"id\":1}"}"#,
                Some(300),
            ),
            ev(
                "response.completed",
                r#"{"type":"response.completed","response":{"model":"gpt-5.2","status":"completed","usage":{"input_tokens":10,"output_tokens":20,"total_tokens":30,"output_tokens_details":{"reasoning_tokens":5}}}}"#,
                Some(350),
            ),
        ];

        let summary = AiStreamAggregator::parse(&events);
        assert!(summary.detected);
        assert_eq!(summary.provider, Some("OpenAI"));
        assert_eq!(summary.model.as_deref(), Some("gpt-5.2"));
        assert_eq!(summary.reasoning, "Thinking...");
        assert_eq!(summary.content, "Answer ");
        assert_eq!(summary.finish_reason.as_deref(), Some("completed"));
        assert_eq!(
            summary.tool_calls,
            vec![AiToolCall {
                id: "fc_1".into(),
                name: "lookup".into(),
                arguments: r#"{"id":1}"#.into(),
            }]
        );
        assert_eq!(summary.usage.reasoning_tokens, Some(5));
        assert_eq!(summary.usage.total_tokens, Some(30));
    }

    #[test]
    fn anthropic_messages_parses_thinking_text_tool_use_and_usage() {
        let events = vec![
            ev(
                "message_start",
                r#"{"type":"message_start","message":{"model":"claude-sonnet-4-5","usage":{"input_tokens":100}}}"#,
                Some(40),
            ),
            ev(
                "content_block_delta",
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Plan: "}}"#,
                Some(80),
            ),
            ev(
                "content_block_delta",
                r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Done."}}"#,
                Some(120),
            ),
            ev(
                "content_block_start",
                r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"search"}}"#,
                Some(140),
            ),
            ev(
                "content_block_delta",
                r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"q\":\"rust\"}"}}"#,
                Some(180),
            ),
            ev(
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":25}}"#,
                Some(200),
            ),
            ev("message_stop", r#"{"type":"message_stop"}"#, Some(210)),
        ];

        let summary = AiStreamAggregator::parse(&events);
        assert!(summary.detected);
        assert_eq!(summary.provider, Some("Anthropic"));
        assert_eq!(summary.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(summary.reasoning, "Plan: ");
        assert_eq!(summary.content, "Done.");
        assert_eq!(summary.finish_reason.as_deref(), Some("tool_use"));
        assert_eq!(
            summary.tool_calls,
            vec![AiToolCall {
                id: "toolu_1".into(),
                name: "search".into(),
                arguments: r#"{"q":"rust"}"#.into(),
            }]
        );
        assert_eq!(summary.usage.input_tokens, Some(100));
        assert_eq!(summary.usage.output_tokens, Some(25));
        assert_eq!(summary.usage.total_tokens, Some(125));
    }

    #[test]
    fn gemini_sse_parses_thoughts_text_function_call_and_usage() {
        let events = [
            ev(
                "",
                r#"{"candidates":[{"content":{"parts":[{"thought":true,"text":"Check input"}]}}],"modelVersion":"gemini-2.5-pro"}"#,
                Some(90),
            ),
            ev(
                "",
                r#"{"candidates":[{"content":{"parts":[{"text":"Hi there"},{"functionCall":{"name":"calc","args":{"x":2}}}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":8,"candidatesTokenCount":14,"thoughtsTokenCount":6,"totalTokenCount":28}}"#,
                Some(190),
            ),
        ];

        let summary = AiStreamAggregator::parse(&events);
        assert!(summary.detected);
        assert_eq!(summary.provider, Some("Gemini"));
        assert_eq!(summary.model.as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(summary.reasoning, "Check input");
        assert_eq!(summary.content, "Hi there");
        assert_eq!(summary.finish_reason.as_deref(), Some("STOP"));
        assert_eq!(summary.tool_calls.len(), 1);
        assert_eq!(summary.tool_calls[0].name, "calc");
        assert!(summary.tool_calls[0].arguments.contains("\"x\": 2"));
        assert_eq!(summary.usage.reasoning_tokens, Some(6));
        assert_eq!(summary.usage.total_tokens, Some(28));
    }

    #[test]
    fn ollama_sse_parses_thinking_content_and_counts() {
        let events = vec![
            ev(
                "",
                r#"{"model":"qwen3:8b","message":{"role":"assistant","content":"","thinking":"hm"},"done":false}"#,
                Some(30),
            ),
            ev(
                "",
                r#"{"model":"qwen3:8b","message":{"role":"assistant","content":"ok"},"done":true,"done_reason":"stop","prompt_eval_count":12,"eval_count":3}"#,
                Some(130),
            ),
        ];

        let summary = AiStreamAggregator::parse(&events);
        assert!(summary.detected);
        assert_eq!(summary.provider, Some("Ollama"));
        assert_eq!(summary.model.as_deref(), Some("qwen3:8b"));
        assert_eq!(summary.reasoning, "hm");
        assert_eq!(summary.content, "ok");
        assert_eq!(summary.finish_reason.as_deref(), Some("stop"));
        assert_eq!(summary.usage.input_tokens, Some(12));
        assert_eq!(summary.usage.output_tokens, Some(3));
        assert_eq!(summary.usage.total_tokens, Some(15));
    }

    #[test]
    fn non_llm_streams_are_not_detected() {
        let events = vec![
            ev("tick", r#"{"step": 1, "status": "streaming"}"#, Some(10)),
            ev("message", "plain text payload", Some(20)),
            ev("next", r#"{"data": {"order": {"id": "1"}}}"#, Some(30)),
            ev("", r#"{"type": "message_start", "count": 1}"#, Some(40)),
        ];

        let summary = AiStreamAggregator::parse(&events);
        assert!(!summary.detected);
        assert_eq!(summary.provider, None);
        assert_eq!(summary.chunks, 0);
    }

    #[test]
    fn incremental_extend_matches_one_shot_and_resets_when_shrunk() {
        let events = vec![
            ev(
                "",
                r#"{"object":"chat.completion.chunk","model":"gpt-4o","choices":[{"delta":{"content":"one "}}]}"#,
                Some(100),
            ),
            ev(
                "",
                r#"{"object":"chat.completion.chunk","model":"gpt-4o","choices":[{"delta":{"content":"two"}}]}"#,
                Some(300),
            ),
            ev(
                "",
                r#"{"object":"chat.completion.chunk","model":"gpt-4o","choices":[{"delta":{},"finish_reason":"stop"}]}"#,
                Some(350),
            ),
        ];

        let mut agg = AiStreamAggregator::new();
        agg.extend(&events[..1]);
        assert_eq!(agg.summary().content, "one ");
        assert_eq!(agg.summary().chunks, 1);

        agg.extend(&events[..2]);
        assert_eq!(agg.summary().content, "one two");
        assert_eq!(agg.summary().rate(), Some((10.0, false)));

        agg.extend(&events);
        assert_eq!(agg.summary(), &AiStreamAggregator::parse(&events));

        // Shrinking resets cleanly for a new stream.
        agg.extend(&events[..1]);
        assert_eq!(agg.summary().content, "one ");
        assert_eq!(agg.summary().chunks, 1);
    }
}
