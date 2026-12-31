use super::*;

#[inline]
pub(super) fn tool_item_key_from_added(data: &Value, item: &Value) -> Option<String> {
    if let Some(item_id) = item.get("id").and_then(|v| v.as_str()) {
        return Some(format!("tool:{item_id}"));
    }
    if let Some(item_id) = data.get("item_id").and_then(|v| v.as_str()) {
        return Some(format!("tool:{item_id}"));
    }
    if let Some(output_index) = data.get("output_index").and_then(|v| v.as_u64()) {
        return Some(format!("tool:out:{output_index}"));
    }
    None
}

#[inline]
pub(super) fn tool_item_key_from_event(data: &Value) -> Option<String> {
    if let Some(item_id) = data.get("item_id").and_then(|v| v.as_str()) {
        return Some(format!("tool:{item_id}"));
    }
    if let Some(output_index) = data.get("output_index").and_then(|v| v.as_u64()) {
        return Some(format!("tool:out:{output_index}"));
    }
    None
}

#[inline]
pub(super) fn reasoning_item_key(data: &Value, item: Option<&Value>) -> Option<String> {
    if let Some(item_id) = item
        .and_then(|value| value.get("id"))
        .and_then(Value::as_str)
        .or_else(|| data.get("item_id").and_then(Value::as_str))
    {
        return Some(format!("reasoning:{item_id}"));
    }
    data.get("output_index")
        .and_then(Value::as_u64)
        .map(|index| format!("reasoning:out:{index}"))
}

impl ResponseState {
    pub(super) fn function_call_arguments_delta<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            if let Some(delta) = data.get("delta").and_then(|d| d.as_str()) {
                self.has_tool_use = true;
                let item_id = data.get("item_id").and_then(|v| v.as_str());
                let index = if let Some(id) = item_id {
                    self.tool_index_by_item_id.get(id).copied()
                } else {
                    None
                }
                .or_else(|| {
                    tool_item_key_from_event(data)
                        .and_then(|k| self.index_by_key.get(&k).copied())
                })
                .or(self.last_tool_index)
                .unwrap_or_else(|| {
                    let assigned = self.next_content_index;
                    self.next_content_index += 1;
                    assigned
                });

                if let Some(id) = item_id {
                    self.tool_index_by_item_id.insert(id.to_string(), index);
                }
                if let Some(name) = data.get("name").and_then(Value::as_str) {
                    self.tool_name_by_index.insert(index, name.to_string());
                } else {
                    self.tool_name_by_index.entry(index).or_default();
                }
                self.last_tool_index = Some(index);

                if !self.open_indices.contains(&index) {
                    let start_event = json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": {
                            "type": "tool_use",
                            "id": data
                                .get("call_id")
                                .and_then(|v| v.as_str())
                                .or(item_id)
                                .unwrap_or(""),
                            "name": data
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                        }
                    });
                    let start_sse = format!("event: content_block_start\ndata: {}\n\n",
                        serde_json::to_string(&start_event).unwrap_or_default());
                    yield Ok(Bytes::from(start_sse));
                    self.open_indices.insert(index);
                }

                self.tool_args_by_index
                    .entry(index)
                    .or_default()
                    .push_str(delta);
                self.tool_had_delta.insert(index);

                if self.tool_name_by_index.get(&index).map(String::as_str) == Some("Read") {
                    return;
                }

                let event = json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": {
                        "type": "input_json_delta",
                        "partial_json": delta
                    }
                });
                let sse = format!("event: content_block_delta\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default());
                yield Ok(Bytes::from(sse));
            }
        }
    }

    pub(super) fn function_call_arguments_done<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            self.has_tool_use = true;
            let item_id = data.get("item_id").and_then(|v| v.as_str());
            let index = if let Some(id) = item_id {
                self.tool_index_by_item_id.get(id).copied()
            } else {
                None
            }
            .or_else(|| {
                tool_item_key_from_event(data)
                    .and_then(|k| self.index_by_key.get(&k).copied())
            })
            .or(self.last_tool_index);
            if let Some(index) = index {
                if !self.open_indices.remove(&index) {
                    return;
                }
                if self.tool_name_by_index.get(&index).map(String::as_str) == Some("Read") {
                    let raw = data
                        .get("arguments")
                        .or_else(|| data.pointer("/item/arguments"))
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            self.tool_args_by_index
                                .get(&index)
                                .cloned()
                                .unwrap_or_default()
                        });
                    let sanitized = sanitize_anthropic_tool_use_input_json("Read", &raw);
                    if !sanitized.is_empty() {
                        let event = json!({
                            "type": "content_block_delta",
                            "index": index,
                            "delta": {
                                "type": "input_json_delta",
                                "partial_json": sanitized
                            }
                        });
                        let sse = format!("event: content_block_delta\ndata: {}\n\n",
                            serde_json::to_string(&event).unwrap_or_default());
                        yield Ok(Bytes::from(sse));
                    }
                } else if !self.tool_had_delta.contains(&index) {
                    // Some compatible gateways skip delta events and only
                    // provide the complete arguments on the done event.
                    if let Some(arguments) = data
                        .get("arguments")
                        .or_else(|| data.pointer("/item/arguments"))
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                    {
                        let event = json!({
                            "type": "content_block_delta",
                            "index": index,
                            "delta": {
                                "type": "input_json_delta",
                                "partial_json": arguments
                            }
                        });
                        let sse = format!("event: content_block_delta\ndata: {}\n\n",
                            serde_json::to_string(&event).unwrap_or_default());
                        yield Ok(Bytes::from(sse));
                    }
                }
                let event = json!({
                    "type": "content_block_stop",
                    "index": index
                });
                let sse = format!("event: content_block_stop\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default());
                yield Ok(Bytes::from(sse));
                if let Some(item_id) = item_id {
                    self.tool_index_by_item_id.remove(item_id);
                }
                self.tool_name_by_index.remove(&index);
                self.tool_args_by_index.remove(&index);
                self.tool_had_delta.remove(&index);
            }
        }
    }

    // response.reasoning.delta is a compatibility alias.
    pub(super) fn reasoning_delta<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            if let Some(delta) = data
                .get("delta")
                .or_else(|| data.get("text"))
                .and_then(|d| d.as_str())
            {
                if let Some(index) = self.current_text_index.take() {
                    if self.open_indices.remove(&index) {
                        let stop_event = json!({
                            "type": "content_block_stop",
                            "index": index
                        });
                        let stop_sse = format!("event: content_block_stop\ndata: {}\n\n",
                            serde_json::to_string(&stop_event).unwrap_or_default());
                        yield Ok(Bytes::from(stop_sse));
                    }
                    if self.fallback_open_index == Some(index) {
                        self.fallback_open_index = None;
                    }
                }
                let item_id = data.get("item_id").and_then(Value::as_str);
                let item_key = reasoning_item_key(data, None);
                let is_keyless = item_id.is_none() && item_key.is_none();
                let index = item_id
                    .and_then(|id| self.reasoning_index_by_item_id.get(id).copied())
                    .or_else(|| {
                        item_key
                            .as_ref()
                            .and_then(|key| self.index_by_key.get(key).copied())
                    })
                    .or_else(|| {
                        is_keyless
                            .then_some(self.legacy_reasoning_index)
                            .flatten()
                    })
                    .unwrap_or_else(|| {
                        let assigned = self.next_content_index;
                        self.next_content_index += 1;
                        if let Some(key) = item_key {
                            self.index_by_key.insert(key, assigned);
                        }
                        if let Some(id) = item_id {
                            self.reasoning_index_by_item_id
                                .insert(id.to_string(), assigned);
                        } else if is_keyless {
                            self.legacy_reasoning_index = Some(assigned);
                        }
                        assigned
                    });

                if !self.open_indices.contains(&index) {
                    let start_event = json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": {
                            "type": "thinking",
                            "thinking": ""
                        }
                    });
                    let start_sse = format!("event: content_block_start\ndata: {}\n\n",
                        serde_json::to_string(&start_event).unwrap_or_default());
                    yield Ok(Bytes::from(start_sse));
                    self.open_indices.insert(index);
                }

                self.reasoning_text_by_index
                    .entry(index)
                    .or_default()
                    .push_str(delta);

                let event = json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": {
                        "type": "thinking_delta",
                        "thinking": delta
                    }
                });
                let sse = format!("event: content_block_delta\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default());
                yield Ok(Bytes::from(sse));
            }
        }
    }

    // Keep the block open until output_item.done supplies encrypted_content.
    pub(super) fn reasoning_text_done<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            let item_id = data.get("item_id").and_then(Value::as_str);
            let item_key = reasoning_item_key(data, None);
            let index = item_id
                .and_then(|id| self.reasoning_index_by_item_id.get(id).copied())
                .or_else(|| {
                    item_key
                        .as_ref()
                        .and_then(|key| self.index_by_key.get(key).copied())
                })
                .or_else(|| {
                    (item_id.is_none() && item_key.is_none())
                        .then_some(self.legacy_reasoning_index)
                        .flatten()
                });
            if let Some(index) = index {
                let already_emitted = self.reasoning_text_by_index
                    .get(&index)
                    .is_some_and(|value| !value.is_empty());
                if !already_emitted {
                    if let Some(text) = data
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                    {
                        if !self.open_indices.contains(&index) {
                            let start_event = json!({
                                "type": "content_block_start",
                                "index": index,
                                "content_block": {"type": "thinking", "thinking": ""}
                            });
                            let start_sse = format!("event: content_block_start\ndata: {}\n\n",
                                serde_json::to_string(&start_event).unwrap_or_default());
                            yield Ok(Bytes::from(start_sse));
                            self.open_indices.insert(index);
                        }
                        self.reasoning_text_by_index
                            .entry(index)
                            .or_default()
                            .push_str(text);
                        let event = json!({
                            "type": "content_block_delta",
                            "index": index,
                            "delta": {"type": "thinking_delta", "thinking": text}
                        });
                        let sse = format!("event: content_block_delta\ndata: {}\n\n",
                            serde_json::to_string(&event).unwrap_or_default());
                        yield Ok(Bytes::from(sse));
                    }
                }
            }
        }
    }

    // Legacy gateways do not emit output_item.done.
    pub(super) fn reasoning_done<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            let item_id = data.get("item_id").and_then(Value::as_str);
            let item_key = reasoning_item_key(data, None);
            let index = item_id
                .and_then(|id| self.reasoning_index_by_item_id.get(id).copied())
                .or_else(|| {
                    item_key
                        .as_ref()
                        .and_then(|key| self.index_by_key.get(key).copied())
                })
                .or_else(|| {
                    (item_id.is_none() && item_key.is_none())
                        .then_some(self.legacy_reasoning_index)
                        .flatten()
                });
            if let Some(index) = index {
                if self.open_indices.remove(&index) {
                    let event = json!({"type": "content_block_stop", "index": index});
                    let sse = format!("event: content_block_stop\ndata: {}\n\n",
                        serde_json::to_string(&event).unwrap_or_default());
                    yield Ok(Bytes::from(sse));
                }
                if self.legacy_reasoning_index == Some(index) {
                    self.legacy_reasoning_index = None;
                }
            }
        }
    }
}
