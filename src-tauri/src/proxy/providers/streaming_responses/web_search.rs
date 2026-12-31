use super::*;

pub(super) fn web_search_item_keys(data: &Value, item: Option<&Value>) -> Vec<String> {
    let mut keys = Vec::with_capacity(2);
    if let Some(item_id) = item
        .and_then(|value| value.get("id"))
        .and_then(Value::as_str)
        .or_else(|| data.get("item_id").and_then(Value::as_str))
        .filter(|item_id| !item_id.is_empty())
    {
        keys.push(format!("web-search:{item_id}"));
    }
    if let Some(output_index) = data.get("output_index").and_then(Value::as_u64) {
        keys.push(format!("web-search:out:{output_index}"));
    }
    keys
}

pub(super) fn web_search_result_events(
    index: u32,
    tool_use_id: &str,
    content: Value,
) -> [Bytes; 2] {
    [
        anthropic_sse(
            "content_block_start",
            &json!({
                "type":"content_block_start",
                "index":index,
                "content_block":{
                    "type":"web_search_tool_result",
                    "tool_use_id":tool_use_id,
                    "content":content,
                    "caller":{"type":"direct"}
                }
            }),
        ),
        anthropic_sse(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":index}),
        ),
    ]
}

pub(super) fn take_web_search_result_events(
    id_order: &[String],
    results_by_id: &mut HashMap<String, Vec<Value>>,
    errors_by_id: &mut HashMap<String, Value>,
    result_index_by_id: &mut HashMap<String, u32>,
    next_content_index: &mut u32,
) -> Vec<Bytes> {
    let mut events = Vec::new();
    for search_id in id_order {
        let index = result_index_by_id.remove(search_id).unwrap_or_else(|| {
            let index = *next_content_index;
            *next_content_index += 1;
            index
        });
        let results = results_by_id.remove(search_id).unwrap_or_default();
        let content = errors_by_id
            .remove(search_id)
            .unwrap_or(Value::Array(results));
        events.extend(web_search_result_events(index, search_id, content));
    }
    events
}

pub(super) fn reserve_web_search_result_index(
    search_id: &str,
    result_index_by_id: &mut HashMap<String, u32>,
    next_content_index: &mut u32,
) {
    result_index_by_id
        .entry(search_id.to_string())
        .or_insert_with(|| {
            let index = *next_content_index;
            *next_content_index += 1;
            index
        });
}

pub(super) fn take_open_web_search_block_stop_events(
    open_indices: &mut HashSet<u32>,
    web_search_id_by_index: &HashMap<u32, String>,
) -> Vec<Bytes> {
    let mut indices: Vec<u32> = open_indices
        .iter()
        .copied()
        .filter(|index| web_search_id_by_index.contains_key(index))
        .collect();
    indices.sort_unstable();
    indices
        .into_iter()
        .map(|index| {
            open_indices.remove(&index);
            anthropic_sse(
                "content_block_stop",
                &json!({"type":"content_block_stop","index":index}),
            )
        })
        .collect()
}

pub(super) fn web_search_limit_stop_events(
    web_search_count: u64,
    has_tool_use: bool,
) -> [Bytes; 2] {
    let stop_reason = if has_tool_use { "tool_use" } else { "end_turn" };
    [
        anthropic_sse(
            "message_delta",
            &json!({
                "type":"message_delta",
                "delta":{"stop_reason":stop_reason,"stop_sequence":null},
                "usage":{
                    "input_tokens":0,
                    "output_tokens":0,
                    "server_tool_use":{"web_search_requests":web_search_count}
                }
            }),
        ),
        anthropic_sse("message_stop", &json!({"type":"message_stop"})),
    ]
}

pub(super) fn append_unique_web_search_results(target: &mut Vec<Value>, results: Vec<Value>) {
    merge_web_search_result_metadata(target, &results);
    let mut seen: HashSet<String> = target
        .iter()
        .filter_map(|result| result.get("url").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect();
    for result in results {
        let Some(url) = result.get("url").and_then(Value::as_str) else {
            continue;
        };
        if seen.insert(url.to_string()) {
            target.push(result);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WebSearchCallDisposition {
    Accepted,
    LimitExceeded,
    Ignored,
}

pub(super) struct WebSearchRecordState<'a> {
    pub(super) ids_seen: &'a mut HashSet<String>,
    pub(super) id_order: &'a mut Vec<String>,
    pub(super) results_by_id: &'a mut HashMap<String, Vec<Value>>,
    pub(super) errors_by_id: &'a mut HashMap<String, Value>,
    pub(super) request_count: &'a mut u64,
    pub(super) max_uses: Option<u64>,
    pub(super) limit_exceeded_id: &'a mut Option<String>,
}

pub(super) fn record_web_search_call(
    search_id: &str,
    item: &Value,
    state: &mut WebSearchRecordState<'_>,
) -> WebSearchCallDisposition {
    if state.ids_seen.contains(search_id) {
        if state.limit_exceeded_id.as_deref() == Some(search_id) {
            return WebSearchCallDisposition::LimitExceeded;
        }
        if !state.id_order.iter().any(|existing| existing == search_id) {
            return WebSearchCallDisposition::Ignored;
        }
    } else {
        state.ids_seen.insert(search_id.to_string());
        if state
            .max_uses
            .is_some_and(|limit| *state.request_count >= limit)
        {
            if state.limit_exceeded_id.is_some() {
                return WebSearchCallDisposition::Ignored;
            }
            *state.limit_exceeded_id = Some(search_id.to_string());
            state.id_order.push(search_id.to_string());
            state
                .errors_by_id
                .insert(search_id.to_string(), web_search_max_uses_exceeded_error());
            return WebSearchCallDisposition::LimitExceeded;
        }
        *state.request_count += 1;
        state.id_order.push(search_id.to_string());
    }
    append_unique_web_search_results(
        state
            .results_by_id
            .entry(search_id.to_string())
            .or_default(),
        web_search_results_from_action(item),
    );
    if let Some(error) = web_search_tool_result_error(item) {
        state.errors_by_id.insert(search_id.to_string(), error);
    } else {
        // A later successful/terminal item is authoritative if an earlier
        // lifecycle event was still in progress or transiently carried an
        // error field. Compatible gateways sometimes omit the final status.
        state.errors_by_id.remove(search_id);
    }
    WebSearchCallDisposition::Accepted
}

#[derive(Default)]
struct WebSearchResultOrderingState {
    waiting_tool_use_id: Option<String>,
    server_block_index: Option<u64>,
    result_block_index: Option<u64>,
}

impl WebSearchResultOrderingState {
    fn is_waiting(&self) -> bool {
        self.waiting_tool_use_id.is_some()
    }

    fn can_emit(&self, event: Option<&Value>) -> bool {
        if !self.is_waiting() {
            return true;
        }
        let Some(event) = event else {
            return false;
        };
        let event_type = event.get("type").and_then(Value::as_str);
        if matches!(event_type, Some("ping" | "error")) {
            return true;
        }
        let event_index = event.get("index").and_then(Value::as_u64);
        if let Some(result_index) = self.result_block_index {
            return event_index == Some(result_index)
                && matches!(
                    event_type,
                    Some("content_block_delta" | "content_block_stop")
                );
        }
        if event_index == self.server_block_index
            && matches!(
                event_type,
                Some("content_block_delta" | "content_block_stop")
            )
        {
            return true;
        }
        event_type == Some("content_block_start")
            && event.pointer("/content_block/type").and_then(Value::as_str)
                == Some("web_search_tool_result")
            && event
                .pointer("/content_block/tool_use_id")
                .and_then(Value::as_str)
                == self.waiting_tool_use_id.as_deref()
    }

    fn observe_emitted(&mut self, event: Option<&Value>, hosted_web_search_name: &str) {
        let Some(event) = event else {
            return;
        };
        let event_type = event.get("type").and_then(Value::as_str);
        if !self.is_waiting()
            && event_type == Some("content_block_start")
            && event.pointer("/content_block/type").and_then(Value::as_str)
                == Some("server_tool_use")
            && event.pointer("/content_block/name").and_then(Value::as_str)
                == Some(hosted_web_search_name)
        {
            self.waiting_tool_use_id = event
                .pointer("/content_block/id")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            self.server_block_index = event.get("index").and_then(Value::as_u64);
            return;
        }
        if !self.is_waiting() {
            return;
        }
        if self.result_block_index.is_none()
            && event_type == Some("content_block_start")
            && event.pointer("/content_block/type").and_then(Value::as_str)
                == Some("web_search_tool_result")
            && event
                .pointer("/content_block/tool_use_id")
                .and_then(Value::as_str)
                == self.waiting_tool_use_id.as_deref()
        {
            self.result_block_index = event.get("index").and_then(Value::as_u64);
            return;
        }
        if self.result_block_index.is_some()
            && event_type == Some("content_block_stop")
            && event.get("index").and_then(Value::as_u64) == self.result_block_index
        {
            *self = Self::default();
        }
    }
}

fn anthropic_event_value(bytes: &Bytes) -> Option<Value> {
    let body = std::str::from_utf8(bytes).ok()?;
    let data = body
        .lines()
        .filter_map(|line| strip_sse_field(line, "data"))
        .collect::<Vec<_>>()
        .join("\n");
    serde_json::from_str(data.trim()).ok()
}

pub(super) fn order_anthropic_web_search_result_stream(
    stream: impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    hosted_web_search_name: String,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let mut state = WebSearchResultOrderingState::default();
        let mut pending = VecDeque::<Bytes>::new();
        let mut upstream_done = false;
        tokio::pin!(stream);

        loop {
            let can_emit_pending = pending.front().is_some_and(|bytes| {
                let event = anthropic_event_value(bytes);
                state.can_emit(event.as_ref())
            });
            if can_emit_pending {
                let Some(bytes) = pending.pop_front() else {
                    continue;
                };
                let event = anthropic_event_value(&bytes);
                state.observe_emitted(event.as_ref(), &hosted_web_search_name);
                yield Ok(bytes);
                continue;
            }

            if upstream_done {
                if state.is_waiting() {
                    yield Ok(anthropic_error_sse(
                        "Responses upstream ended before a hosted web-search result could be ordered",
                        "stream_truncated",
                    ));
                }
                break;
            }

            match stream.next().await {
                Some(Ok(bytes)) => {
                    let event = anthropic_event_value(&bytes);
                    if event
                        .as_ref()
                        .and_then(|value| value.get("type"))
                        .and_then(Value::as_str)
                        == Some("error")
                    {
                        pending.clear();
                        yield Ok(bytes);
                        break;
                    }
                    if state.can_emit(event.as_ref()) {
                        state.observe_emitted(event.as_ref(), &hosted_web_search_name);
                        yield Ok(bytes);
                    } else {
                        pending.push_back(bytes);
                        // Keep the downstream stream observably active while semantic
                        // content waits for the paired hosted-search result.
                        yield Ok(anthropic_ping_sse());
                    }
                }
                Some(Err(error)) => {
                    yield Err(error);
                    break;
                }
                None => upstream_done = true,
            }
        }
    }
}
