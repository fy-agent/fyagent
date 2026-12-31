//! OpenAI Chat Completions SSE → OpenAI Responses SSE conversion.

use super::codex_responses_sse as sse;
use super::{
    codex_chat_common::extract_reasoning_field_text,
    codex_compaction,
    inline_think::InlineThinkSplitter,
    transform_codex_chat::{
        chat_usage_to_responses_usage, custom_tool_input_from_chat_arguments,
        response_id_from_chat_id, response_status_from_finish_reason,
        response_tool_call_item_from_chat_name, response_tool_call_item_id_from_chat_name,
        CodexToolContext,
    },
};
use crate::proxy::json_canonical::canonicalize_tool_arguments_str;
use crate::proxy::sse::{strip_sse_field, SseBuffer};
use bytes::Bytes;
use futures::stream::{Stream, StreamExt};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
struct TextItemState {
    output_index: Option<u32>,
    item_id: String,
    text: String,
    added: bool,
    done: bool,
}

#[derive(Debug, Default)]
struct ReasoningItemState {
    output_index: Option<u32>,
    item_id: String,
    text: String,
    added: bool,
    done: bool,
}

#[derive(Debug, Default)]
struct ToolCallState {
    output_index: Option<u32>,
    item_id: String,
    call_id: String,
    name: String,
    arguments: String,
    reasoning_content: String,
    added: bool,
    done: bool,
}

#[derive(Debug)]
struct ChatToResponsesState {
    response_started: bool,
    completed: bool,
    response_id: String,
    model: String,
    created_at: u64,
    next_output_index: u32,
    text: TextItemState,
    reasoning: ReasoningItemState,
    inline_think: InlineThinkSplitter,
    tools: BTreeMap<usize, ToolCallState>,
    next_tool_index_to_add: usize,
    output_items: Vec<(u32, Value)>,
    merged_chat_usage: Option<serde_json::Map<String, Value>>,
    latest_usage: Option<Value>,
    finish_reason: Option<String>,
    tool_context: CodexToolContext,
    /// 本回合因缺少合法函数名而被丢弃的工具调用数（见 `finalize_tools`）。
    dropped_tool_calls: usize,
}

impl Default for ChatToResponsesState {
    fn default() -> Self {
        Self {
            response_started: false,
            completed: false,
            response_id: "resp_fyagent".to_string(),
            model: String::new(),
            created_at: 0,
            next_output_index: 0,
            text: TextItemState::default(),
            reasoning: ReasoningItemState::default(),
            inline_think: InlineThinkSplitter::default(),
            tools: BTreeMap::new(),
            next_tool_index_to_add: 0,
            output_items: Vec::new(),
            merged_chat_usage: None,
            latest_usage: None,
            finish_reason: None,
            tool_context: CodexToolContext::default(),
            dropped_tool_calls: 0,
        }
    }
}

impl ChatToResponsesState {
    fn with_tool_context(tool_context: CodexToolContext) -> Self {
        Self {
            tool_context,
            ..Self::default()
        }
    }

    fn handle_chat_chunk(&mut self, chunk: &Value) -> Vec<Bytes> {
        let mut events = Vec::new();

        if let Some(id) = chunk.get("id").and_then(|v| v.as_str()) {
            self.response_id = response_id_from_chat_id(Some(id));
        }
        if let Some(model) = chunk.get("model").and_then(|v| v.as_str()) {
            if !model.is_empty() {
                self.model = model.to_string();
            }
        }
        if let Some(created) = chunk.get("created").and_then(|v| v.as_u64()) {
            self.created_at = created;
        }

        events.extend(self.ensure_response_started());

        if let Some(usage) = chunk.get("usage").filter(|v| v.is_object()) {
            let merged = self
                .merged_chat_usage
                .get_or_insert_with(serde_json::Map::new);
            merge_chat_usage_value(merged, usage);
            if !merged.is_empty() {
                self.latest_usage = Some(chat_usage_to_responses_usage(Some(&Value::Object(
                    merged.clone(),
                ))));
            }
        }

        let Some(choice) = chunk
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|choices| choices.first())
        else {
            return events;
        };

        if let Some(delta) = choice.get("delta") {
            if let Some(reasoning) = chat_delta_reasoning_text(delta) {
                events.extend(self.push_reasoning_delta(&reasoning));
                self.append_reasoning_to_active_tools(&reasoning);
            }

            if let Some(content) = delta.get("content").and_then(|v| v.as_str()) {
                if !content.is_empty() {
                    events.extend(self.push_content_delta(content));
                }
            }

            if let Some(tool_calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                events.extend(self.flush_inline_think_at_boundary());
                let reasoning_for_tool_call = self.current_reasoning_text();
                events.extend(self.finalize_reasoning());
                for tool_call in tool_calls {
                    events.extend(
                        self.push_tool_call_delta(tool_call, reasoning_for_tool_call.as_deref()),
                    );
                }
            }
        }

        if let Some(finish_reason) = choice.get("finish_reason").and_then(|v| v.as_str()) {
            self.finish_reason = Some(finish_reason.to_string());
        }

        events
    }

    fn push_content_delta(&mut self, delta: &str) -> Vec<Bytes> {
        let parts = self.inline_think.push(delta);
        self.emit_inline_think_parts(parts)
    }

    fn flush_inline_think_at_boundary(&mut self) -> Vec<Bytes> {
        let parts = self.inline_think.flush();
        self.emit_inline_think_parts(parts)
    }

    /// 思考片段逐个追加到同一个 reasoning item；只有正文开始时才收尾，
    /// 否则第二个片段到达时 item 已经 done。
    fn emit_inline_think_parts(
        &mut self,
        (thinking, text): (Option<String>, Option<String>),
    ) -> Vec<Bytes> {
        let mut events = Vec::new();
        if let Some(thinking) = thinking {
            events.extend(self.push_reasoning_delta(&thinking));
        }
        if let Some(text) = text {
            events.extend(self.finalize_reasoning());
            events.extend(self.push_text_delta(&text));
        }
        events
    }

    fn ensure_response_started(&mut self) -> Vec<Bytes> {
        if self.response_started {
            return Vec::new();
        }

        self.response_started = true;
        let response = self.base_response("in_progress", Vec::new());

        vec![
            sse::response_created(&response),
            sse::response_in_progress(&response),
        ]
    }

    fn push_reasoning_delta(&mut self, delta: &str) -> Vec<Bytes> {
        let mut events = Vec::new();

        if !self.reasoning.added {
            let output_index = self.next_output_index();
            let item_id = format!("rs_{}", self.response_id);
            self.reasoning.output_index = Some(output_index);
            self.reasoning.item_id = item_id.clone();
            self.reasoning.added = true;

            events.push(sse::reasoning_item_added(output_index, &item_id));
            events.push(sse::reasoning_summary_part_added(output_index, &item_id));
        }

        self.reasoning.text.push_str(delta);
        let output_index = self.reasoning.output_index.unwrap_or(0);
        events.push(sse::reasoning_summary_text_delta(
            output_index,
            &self.reasoning.item_id,
            delta,
        ));

        events
    }

    fn push_text_delta(&mut self, delta: &str) -> Vec<Bytes> {
        let mut events = Vec::new();

        if !self.text.added {
            let output_index = self.next_output_index();
            let item_id = format!("{}_msg", self.response_id);
            self.text.output_index = Some(output_index);
            self.text.item_id = item_id.clone();
            self.text.added = true;

            events.push(sse::message_item_added(output_index, &item_id));
            events.push(sse::message_content_part_added(output_index, &item_id));
        }

        self.text.text.push_str(delta);
        let output_index = self.text.output_index.unwrap_or(0);
        events.push(sse::output_text_delta(
            output_index,
            &self.text.item_id,
            delta,
        ));

        events
    }

    fn current_reasoning_text(&self) -> Option<String> {
        (!self.reasoning.text.trim().is_empty()).then(|| self.reasoning.text.trim().to_string())
    }

    /// 上游未下发 `index` 时的 key 解析。
    ///
    /// `index` 在 OpenAI Chat Completions 协议里是必填字段，但部分第三方网关会省略。
    /// 缺了它就无法从帧结构上区分「同一调用的 arguments 续帧」和「一个新调用」，
    /// 所以这里只在**能确证是新调用**时才分配新 key：delta 带非空 `id`，且该 id 与
    /// 所有已知调用都不同。其余情况一律归入最后一个已知 key（空 map 时为 0），保持
    /// 既有行为——宁可两个并行调用坍缩成一个，也不能把一个调用的续帧炸成多个 item。
    fn resolve_tool_key_without_index(&self, tool_call: &Value) -> usize {
        let last_key = self.tools.keys().next_back().copied();

        let Some(id) = tool_call
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|id| !id.is_empty())
        else {
            return last_key.unwrap_or(0);
        };

        if let Some((key, _)) = self.tools.iter().find(|(_, state)| state.call_id == id) {
            return *key;
        }

        // 上游可以先发一个显式 `index: usize::MAX` 再发无 index 的新 id。这段代码
        // 存在的理由就是应付畸形上游，所以不能用裸 `+1`（debug 下 panic、release 下
        // 回绕到 0 覆盖已有调用）。溢出时退回并入最后一个已知调用，与本函数
        // "宁可坍缩也不炸开" 的取向一致。
        match last_key {
            Some(key) => key.checked_add(1).unwrap_or(key),
            None => 0,
        }
    }

    fn push_tool_call_delta(&mut self, tool_call: &Value, reasoning: Option<&str>) -> Vec<Bytes> {
        let chat_index = match tool_call.get("index").and_then(|v| v.as_u64()) {
            Some(index) => index as usize,
            None => self.resolve_tool_key_without_index(tool_call),
        };
        let id_delta = tool_call
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let function = tool_call.get("function").unwrap_or(&Value::Null);
        let name_delta = function
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let args_delta = function
            .get("arguments")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let mut output_index = None;
        let mut item_id = String::new();
        let current_name: String;

        {
            let state = self.tools.entry(chat_index).or_default();
            if let Some(ref id) = id_delta {
                if !id.is_empty() {
                    state.call_id.clone_from(id);
                }
            }
            if let Some(ref name) = name_delta {
                if !name.is_empty() {
                    state.name.clone_from(name);
                }
            }
            if !args_delta.is_empty() {
                state.arguments.push_str(&args_delta);
            }
            if state.reasoning_content.is_empty() {
                if let Some(reasoning) = reasoning.map(str::trim).filter(|value| !value.is_empty())
                {
                    state.reasoning_content = reasoning.to_string();
                }
            }

            if state.added {
                output_index = state.output_index;
                item_id = state.item_id.clone();
            }
            current_name = state.name.clone();
        }

        let is_custom_tool = self.tool_context.is_custom_tool_chat_name(&current_name);
        let mut events = Vec::new();

        if !args_delta.is_empty() && !is_custom_tool {
            if let Some(output_index) = output_index {
                events.push(sse::function_call_arguments_delta(
                    output_index,
                    &item_id,
                    &args_delta,
                ));
            }
        }

        events.extend(self.flush_ready_tool_calls());

        events
    }

    fn flush_ready_tool_calls(&mut self) -> Vec<Bytes> {
        // Release consecutive Chat indexes so late identity fragments cannot reorder calls.
        let mut events = Vec::new();
        loop {
            let key = self.next_tool_index_to_add;
            let Some(state) = self.tools.get(&key) else {
                break;
            };
            if state.added || state.done {
                self.next_tool_index_to_add += 1;
                continue;
            }
            if state.call_id.is_empty() || state.name.is_empty() {
                break;
            }

            let assigned = self.next_output_index();
            let Some(state) = self.tools.get_mut(&key) else {
                continue;
            };
            state.added = true;
            state.output_index = Some(assigned);
            state.item_id = response_tool_call_item_id_from_chat_name(
                &state.call_id,
                &state.name,
                &self.tool_context,
            );

            let item = response_tool_call_item_from_chat_name(
                &state.item_id,
                "in_progress",
                &state.call_id,
                &state.name,
                "",
                Some(&state.reasoning_content),
                &self.tool_context,
            );

            events.push(sse::output_item_added(assigned, &item));

            if !state.arguments.is_empty()
                && !self.tool_context.is_custom_tool_chat_name(&state.name)
            {
                events.push(sse::function_call_arguments_delta(
                    assigned,
                    &state.item_id,
                    &state.arguments,
                ));
            }
            self.next_tool_index_to_add += 1;
        }

        events
    }

    fn append_reasoning_to_active_tools(&mut self, delta: &str) {
        if delta.trim().is_empty() {
            return;
        }

        for state in self.tools.values_mut().filter(|state| !state.done) {
            if state.reasoning_content.is_empty() {
                state.reasoning_content = delta.trim_start().to_string();
            } else {
                state.reasoning_content.push_str(delta);
            }
        }
    }

    fn has_substantive_output(&self) -> bool {
        !self.text.text.trim().is_empty()
            || !self.reasoning.text.trim().is_empty()
            || self.inline_think.has_pending_content()
            || !self.output_items.is_empty()
            || self.tools.values().any(|state| {
                state.added
                    || !state.call_id.trim().is_empty()
                    || !state.name.trim().is_empty()
                    || !state.arguments.trim().is_empty()
                    || !state.reasoning_content.trim().is_empty()
            })
    }

    /// 本回合最终产出里是否至少有一个可被 Codex 识别的工具调用 item。
    fn has_emitted_tool_call(&self) -> bool {
        self.output_items.iter().any(|(_, item)| {
            matches!(
                item.get("type").and_then(|v| v.as_str()),
                Some("function_call" | "custom_tool_call" | "tool_search_call")
            )
        })
    }

    fn finalize(&mut self) -> Vec<Bytes> {
        if self.completed {
            return Vec::new();
        }

        let mut events = self.ensure_response_started();
        events.extend(self.flush_inline_think_at_boundary());
        events.extend(self.finalize_reasoning());
        events.extend(self.finalize_text());
        events.extend(self.finalize_tools());

        if self.tool_context.is_compaction_request() {
            return self.finish_compaction(events);
        }

        let status = response_status_from_finish_reason(self.finish_reason.as_deref());

        // 丢弃过工具调用、且最终一个工具调用都没剩下时，Codex 会收到一个
        // "status=completed 但 output 里没有任何工具调用" 的回合，agent loop 必然
        // 静默收尾——这正是 #4341「答一句就停、零报错」的形态。此时如实报错，
        // 而不是谎报成功。只要还剩下任何一个合法工具调用，Codex 本来就会继续，
        // 判据不成立，行为保持不变。
        //
        // 🔴 只对本应 `completed` 的回合生效：`finish_reason=length`（含流提前断开后
        // 合成的 length）有自己正当的终止解释，工具调用没拿到 name 是截断的后果而非
        // 上游发了畸形数据——报成 tool_call_dropped 会给出错误的归因，而本修复的全部
        // 意义就在于诊断信息的准确性。
        if status == "completed" && self.dropped_tool_calls > 0 && !self.has_emitted_tool_call() {
            let dropped = self.dropped_tool_calls;
            let message = format!(
                "Upstream returned {dropped} tool call(s) without a function name, \
                 leaving no usable tool call in this turn"
            );
            events.push(self.failed_event(message, Some("upstream_tool_call_dropped".to_string())));
            return events;
        }

        let mut response = self.base_response(status, self.completed_output_items());
        if status == "incomplete" {
            response["incomplete_details"] = json!({ "reason": "max_output_tokens" });
        }

        events.push(sse::response_completed(&response));
        self.completed = true;
        events
    }

    /// Codex 远程压缩回合：在 completed 之前交回唯一一个 compaction 条目（见
    /// `codex_compaction`）。截断、内容过滤等非正常结束或没有摘要正文时报可重试的错误，
    /// 不能让 Codex 装上半截或空的摘要。
    fn finish_compaction(&mut self, mut events: Vec<Bytes>) -> Vec<Bytes> {
        if let Some(reason) =
            codex_compaction::compaction_incomplete_reason(self.finish_reason.as_deref())
        {
            let mut response = self.base_response("incomplete", self.completed_output_items());
            response["incomplete_details"] = json!({ "reason": reason });
            events.push(sse::response_incomplete(&response));
            self.completed = true;
            return events;
        }
        let summary = codex_compaction::summary_from_output_items(&self.completed_output_items());
        if summary.is_empty() {
            events.push(self.failed_event(
                "Upstream returned no summary text for the compaction turn".to_string(),
                Some("compaction_summary_empty".to_string()),
            ));
            return events;
        }
        let item = codex_compaction::compaction_output_item(&summary);
        let output_index = self.next_output_index();
        events.push(sse::output_item_done(output_index, &item));
        self.output_items.push((output_index, item));
        let response = self.base_response("completed", self.completed_output_items());
        events.push(sse::response_completed(&response));
        self.completed = true;
        events
    }

    fn finalize_reasoning(&mut self) -> Vec<Bytes> {
        if !self.reasoning.added || self.reasoning.done {
            return Vec::new();
        }

        let output_index = self.reasoning.output_index.unwrap_or(0);
        let item_id = self.reasoning.item_id.clone();
        let text = self.reasoning.text.clone();
        let (events, item) = sse::reasoning_close(output_index, &item_id, &text);
        self.output_items.push((output_index, item));
        self.reasoning.done = true;
        events
    }

    fn finalize_text(&mut self) -> Vec<Bytes> {
        if !self.text.added || self.text.done {
            return Vec::new();
        }

        let output_index = self.text.output_index.unwrap_or(0);
        let item_id = self.text.item_id.clone();
        let text = self.text.text.clone();
        let (events, item) = sse::message_close(output_index, &item_id, &text);
        self.output_items.push((output_index, item));
        self.text.done = true;
        events
    }

    fn finalize_tools(&mut self) -> Vec<Bytes> {
        let mut events = Vec::new();
        let keys: Vec<usize> = self.tools.keys().copied().collect();

        for key in keys {
            let mut add_event: Option<Bytes> = None;
            if self.tools.get(&key).map(|state| state.done).unwrap_or(true) {
                continue;
            }

            // Skip tool calls with missing names (defensive: some models generate
            // tool call deltas without providing a valid function name)
            // 纯空白名同样对应不到任何已发布工具，必须与空名同等对待——否则它会
            // 伪装成"本回合还有工具调用"，绕过下面 finalize 里的失败判据。
            let has_bad_name = self
                .tools
                .get(&key)
                .map(|state| state.name.trim().is_empty())
                .unwrap_or(true);
            if has_bad_name {
                let (call_id_empty, args_bytes) = self
                    .tools
                    .get(&key)
                    .map(|state| (state.call_id.is_empty(), state.arguments.len()))
                    .unwrap_or((true, 0));
                if let Some(state) = self.tools.get_mut(&key) {
                    state.done = true;
                }
                self.dropped_tool_calls += 1;
                // 只记结构信息：arguments 内容可能包含用户代码，且前端日志出口是
                // allowlist 脱敏，新字段不进白名单就不会被处理，因此只输出字节数。
                log::warn!("[Codex] dropped streaming tool call: chat_index={} call_id_empty={} args_bytes={} finish_reason_present={} tools_total={}", key, call_id_empty, args_bytes, self.finish_reason.is_some(), self.tools.len());
                continue;
            }

            if self
                .tools
                .get(&key)
                .map(|state| !state.added && !state.done)
                .unwrap_or(false)
            {
                let assigned = self.next_output_index();
                let Some(state) = self.tools.get_mut(&key) else {
                    continue;
                };
                state.added = true;
                if state.call_id.is_empty() {
                    state.call_id = format!("call_{key}");
                }
                state.output_index = Some(assigned);
                state.item_id = response_tool_call_item_id_from_chat_name(
                    &state.call_id,
                    &state.name,
                    &self.tool_context,
                );
                let item = response_tool_call_item_from_chat_name(
                    &state.item_id,
                    "in_progress",
                    &state.call_id,
                    &state.name,
                    "",
                    Some(&state.reasoning_content),
                    &self.tool_context,
                );
                add_event = Some(sse::output_item_added(assigned, &item));
            }

            if let Some(event) = add_event {
                events.push(event);
            }

            let Some(state) = self.tools.get_mut(&key) else {
                continue;
            };
            let output_index = state.output_index.unwrap_or(0);
            let arguments = canonicalize_tool_arguments_str(&state.arguments);
            let is_custom_tool = self.tool_context.is_custom_tool_chat_name(&state.name);
            let item = response_tool_call_item_from_chat_name(
                &state.item_id,
                "completed",
                &state.call_id,
                &state.name,
                &arguments,
                Some(&state.reasoning_content),
                &self.tool_context,
            );
            state.done = true;
            self.output_items.push((output_index, item.clone()));

            if is_custom_tool {
                let input = custom_tool_input_from_chat_arguments(&arguments);
                if !input.is_empty() {
                    events.push(sse::custom_tool_call_input_delta(
                        output_index,
                        &state.item_id,
                        &input,
                    ));
                }
                events.push(sse::custom_tool_call_input_done(
                    output_index,
                    &state.item_id,
                    &input,
                ));
            } else {
                events.push(sse::function_call_arguments_done(
                    output_index,
                    &state.item_id,
                    &arguments,
                ));
            }
            events.push(sse::output_item_done(output_index, &item));
        }

        events
    }

    fn completed_output_items(&self) -> Vec<Value> {
        let mut output_items = self.output_items.clone();
        output_items.sort_by_key(|(output_index, _)| *output_index);
        output_items
            .into_iter()
            .map(|(_, item)| item)
            .collect::<Vec<_>>()
    }

    fn base_response(&self, status: &str, output: Vec<Value>) -> Value {
        json!({
            "id": self.response_id,
            "object": "response",
            "created_at": self.created_at,
            "status": status,
            "model": self.model,
            "output": output,
            "usage": self
                .latest_usage
                .clone()
                .unwrap_or_else(|| chat_usage_to_responses_usage(None))
        })
    }

    fn next_output_index(&mut self) -> u32 {
        let index = self.next_output_index;
        self.next_output_index += 1;
        index
    }

    fn failed_event(&mut self, message: String, error_type: Option<String>) -> Bytes {
        self.completed = true;
        let mut error = json!({ "message": message });
        if let Some(error_type) = error_type.filter(|value| !value.is_empty()) {
            error["type"] = json!(error_type);
        }

        let mut response = self.base_response("failed", self.completed_output_items());
        response["error"] = error;

        sse::response_failed(&response)
    }
}

fn chat_delta_reasoning_text(delta: &Value) -> Option<String> {
    extract_reasoning_field_text(delta)
}

fn merge_chat_usage_value(target: &mut serde_json::Map<String, Value>, incoming: &Value) {
    let Some(incoming_obj) = incoming.as_object() else {
        return;
    };
    let incoming_has_input = incoming_obj
        .get("prompt_tokens")
        .or_else(|| incoming_obj.get("input_tokens"))
        .and_then(Value::as_u64)
        .is_some();
    let incoming_has_output = incoming_obj
        .get("completion_tokens")
        .or_else(|| incoming_obj.get("output_tokens"))
        .and_then(Value::as_u64)
        .is_some();
    let incoming_has_total = incoming_obj
        .get("total_tokens")
        .and_then(Value::as_u64)
        .is_some();
    if (incoming_has_input || incoming_has_output) && !incoming_has_total {
        target.remove("total_tokens");
    }
    if incoming_obj
        .get("prompt_tokens")
        .is_some_and(|v| !v.is_null())
    {
        target.remove("input_tokens");
    } else if incoming_obj
        .get("input_tokens")
        .is_some_and(|v| !v.is_null())
    {
        target.remove("prompt_tokens");
    }
    if incoming_obj
        .get("completion_tokens")
        .is_some_and(|v| !v.is_null())
    {
        target.remove("output_tokens");
    } else if incoming_obj
        .get("output_tokens")
        .is_some_and(|v| !v.is_null())
    {
        target.remove("completion_tokens");
    }
    for (key, value) in incoming_obj {
        if value.is_null() {
            continue;
        }
        if let Some(incoming_nested) = value.as_object() {
            let entry = target
                .entry(key.clone())
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(serde_json::Map::new());
            }
            if let Some(target_nested) = entry.as_object_mut() {
                for (nested_k, nested_v) in incoming_nested {
                    if !nested_v.is_null() {
                        target_nested.insert(nested_k.clone(), nested_v.clone());
                    }
                }
            }
        } else {
            target.insert(key.clone(), value.clone());
        }
    }
}

/// Create a stream that converts Chat Completions SSE chunks into Responses SSE events.
#[allow(dead_code)]
pub fn create_responses_sse_stream_from_chat<E: std::error::Error + Send + 'static>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    create_responses_sse_stream_from_chat_with_context(stream, CodexToolContext::default())
}

/// Create a stream that converts Chat Completions SSE chunks into Responses SSE
/// events while restoring Codex tool namespace/custom/tool_search metadata.
pub fn create_responses_sse_stream_from_chat_with_context<E: std::error::Error + Send + 'static>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    tool_context: CodexToolContext,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    create_responses_sse_stream_with_usage_observer(stream, tool_context, |_| {})
}

pub(crate) fn create_responses_sse_stream_with_usage_observer<
    E: std::error::Error + Send + 'static,
>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    tool_context: CodexToolContext,
    mut observe_usage: impl FnMut(&Value) + Send + 'static,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let mut buffer = SseBuffer::default();
        let mut state = ChatToResponsesState::with_tool_context(tool_context);
        let mut stream_failed = false;

        tokio::pin!(stream);

        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => {
                    for block_result in buffer.blocks(&bytes) {
                        let block = match block_result {
                            Ok(block) => block,
                            Err(error) => {
                                yield Err(error);
                                return;
                            }
                        };
                        if block.trim().is_empty() {
                            continue;
                        }

                        let mut event_name: Option<String> = None;
                        let mut data_parts: Vec<String> = Vec::new();
                        for line in block.lines() {
                            if let Some(event) = strip_sse_field(line, "event") {
                                event_name = Some(event.trim().to_string());
                            }
                            if let Some(data) = strip_sse_field(line, "data") {
                                data_parts.push(data.to_string());
                            }
                        }

                        if data_parts.is_empty() {
                            continue;
                        }

                        let data = data_parts.join("\n");
                        if data.trim() == "[DONE]" {
                            for event in state.finalize() {
                                yield Ok(event);
                            }
                            continue;
                        }

                        let chunk: Value = match serde_json::from_str(&data) {
                            Ok(value) => value,
                            Err(_) => continue,
                        };

                        if event_name.as_deref() == Some("error") || chunk.get("error").is_some() {
                            let (message, error_type) = extract_chat_sse_error(&chunk);
                            yield Ok(state.failed_event(message, error_type));
                            stream_failed = true;
                            break;
                        }

                        if chunk.get("usage").is_some_and(Value::is_object) {
                            observe_usage(&chunk);
                        }
                        for event in state.handle_chat_chunk(&chunk) {
                            yield Ok(event);
                        }
                    }

                    if stream_failed {
                        break;
                    }
                }
                Err(e) => {
                    yield Ok(state.failed_event(
                        format!("Stream error: {e}"),
                        Some("stream_error".to_string()),
                    ));
                    stream_failed = true;
                    break;
                }
            }
        }

        if !stream_failed {
            if state.completed || state.finish_reason.is_some() {
                for event in state.finalize() {
                    yield Ok(event);
                }
            } else if state.has_substantive_output() {
                state.finish_reason = Some("length".to_string());
                for event in state.finalize() {
                    yield Ok(event);
                }
            } else {
                yield Ok(state.failed_event(
                    "Upstream Chat Completions stream ended before sending finish_reason".to_string(),
                    Some("stream_truncated".to_string()),
                ));
            }
        }
    }
}

fn extract_chat_sse_error(value: &Value) -> (String, Option<String>) {
    let error = value.get("error").unwrap_or(value);
    let message = error
        .as_str()
        .map(ToString::to_string)
        .or_else(|| {
            error
                .get("message")
                .or_else(|| error.get("detail"))
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| error.to_string());
    let error_type = error
        .get("type")
        .or_else(|| error.get("code"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    (message, error_type)
}

#[cfg(test)]
mod tests;
