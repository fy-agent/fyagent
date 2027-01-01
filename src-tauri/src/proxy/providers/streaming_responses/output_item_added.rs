use super::*;

impl ResponseState {
    pub(super) fn output_item_added<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            if let Some(item) = data.get("item") {
                let item_type = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                if self.can_preserve_web_search_citations
                    && item_type == "web_search_call"
                {
                    self.preserve_web_search_citations = true;
                }
                if self.preserve_web_search_citations && item_type != "message" {
                    let pending_text =
                        self.buffered_citation_text.render_pending_parts();
                    let mut reusable_text_index = None;
                    if !pending_text.is_empty() {
                        if let Some(index) = self.current_text_index.take() {
                            let was_open = self.open_indices.remove(&index);
                            if was_open {
                                yield Ok(anthropic_sse(
                                    "content_block_stop",
                                    &json!({"type":"content_block_stop","index":index}),
                                ));
                            } else {
                                reusable_text_index = Some(index);
                            }
                            if self.fallback_open_index == Some(index) {
                                self.fallback_open_index = None;
                            }
                        }
                    }
                    for text in pending_text {
                        let index =
                            reusable_text_index.take().unwrap_or_else(|| {
                                let index = self.next_content_index;
                                self.next_content_index += 1;
                                index
                            });
                        for event in text_block_events(index, &text) {
                            yield Ok(event);
                        }
                    }
                }
                if item_type == "function_call" {
                    self.has_tool_use = true;
                    self.has_substantive_output = true;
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
                    // 确保 message_start 已发送
                    if !self.has_sent_message_start {
                        let start_event = json!({
                            "type": "message_start",
                            "message": {
                                "id": self.message_id.clone().unwrap_or_default(),
                                "type": "message",
                                "role": "assistant",
                                "model": self.current_model.clone().unwrap_or_default(),
                                "usage": { "input_tokens": 0, "output_tokens": 0 }
                            }
                        });
                        let sse = format!("event: message_start\ndata: {}\n\n",
                            serde_json::to_string(&start_event).unwrap_or_default());
                        yield Ok(Bytes::from(sse));
                        self.has_sent_message_start = true;
                    }

                    let call_id = item.get("call_id").and_then(|i| i.as_str()).unwrap_or("");
                    let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("");
                    let index = if let Some(k) = tool_item_key_from_added(data, item) {
                        if let Some(existing) = self.index_by_key.get(&k).copied() {
                            existing
                        } else {
                            let assigned = self.next_content_index;
                            self.next_content_index += 1;
                            self.index_by_key.insert(k, assigned);
                            assigned
                        }
                    } else {
                        let assigned = self.next_content_index;
                        self.next_content_index += 1;
                        assigned
                    };
                    if let Some(item_id) = item
                        .get("id")
                        .and_then(|v| v.as_str())
                        .or_else(|| data.get("item_id").and_then(|v| v.as_str()))
                    {
                        self.tool_index_by_item_id.insert(item_id.to_string(), index);
                    }
                    self.tool_name_by_index.insert(index, name.to_string());
                    self.last_tool_index = Some(index);

                    if self.open_indices.contains(&index) {
                        return;
                    }

                    self.tool_args_by_index.insert(index, String::new());

                    let event = json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": {
                            "type": "tool_use",
                            "id": call_id,
                            "name": name
                        }
                    });
                    let sse = format!("event: content_block_start\ndata: {}\n\n",
                        serde_json::to_string(&event).unwrap_or_default());
                    yield Ok(Bytes::from(sse));
                    self.open_indices.insert(index);
                } else if item_type == "web_search_call" {
                    self.has_substantive_output = true;
                    if let Some(index) = self.current_text_index.take() {
                        if self.open_indices.remove(&index) {
                            yield Ok(anthropic_sse(
                                "content_block_stop",
                                &json!({"type":"content_block_stop","index":index}),
                            ));
                        }
                        if self.fallback_open_index == Some(index) {
                            self.fallback_open_index = None;
                        }
                    }
                    if !self.has_sent_message_start {
                        yield Ok(anthropic_sse(
                            "message_start",
                            &json!({
                                "type":"message_start",
                                "message":{
                                    "id":self.message_id.clone().unwrap_or_default(),
                                    "type":"message",
                                    "role":"assistant",
                                    "model":self.current_model.clone().unwrap_or_default(),
                                    "usage":{"input_tokens":0,"output_tokens":0}
                                }
                            }),
                        ));
                        self.has_sent_message_start = true;
                    }

                    let item_keys = web_search_item_keys(data, Some(item));
                    let index = if let Some(existing) = item_keys
                        .iter()
                        .find_map(|key| self.index_by_key.get(key).copied())
                    {
                        existing
                    } else {
                        let assigned = self.next_content_index;
                        self.next_content_index += 1;
                        assigned
                    };
                    for key in item_keys {
                        self.index_by_key.insert(key, index);
                    }
                    let search_id = self.web_search_id_by_index
                        .get(&index)
                        .cloned()
                        .or_else(|| {
                            item.get("id")
                                .and_then(Value::as_str)
                                .or_else(|| {
                                    data.get("item_id").and_then(Value::as_str)
                                })
                                .filter(|id| !id.is_empty())
                                .map(ToString::to_string)
                        })
                        .unwrap_or_else(|| format!("ws_stream_{index}"));
                    let disposition = record_web_search_call(
                        &search_id,
                        item,
                        &mut WebSearchRecordState {
                            ids_seen: &mut self.web_search_ids_seen,
                            id_order: &mut self.web_search_id_order,
                            results_by_id: &mut self.web_search_results_by_id,
                            errors_by_id: &mut self.web_search_errors_by_id,
                            request_count: &mut self.web_search_count,
                            max_uses: self.max_web_search_uses,
                            limit_exceeded_id:
                                &mut self.web_search_limit_exceeded_id,
                        },
                    );
                    if disposition == WebSearchCallDisposition::Ignored {
                        return;
                    }
                    self.web_search_index_by_item_id
                        .insert(search_id.clone(), index);
                    self.web_search_id_by_index.insert(index, search_id.clone());
                    reserve_web_search_result_index(
                        &search_id,
                        &mut self.web_search_result_index_by_id,
                        &mut self.next_content_index,
                    );

                    if !self.open_indices.contains(&index) {
                        yield Ok(anthropic_sse(
                            "content_block_start",
                            &json!({
                                "type":"content_block_start",
                                "index":index,
                                "content_block":{
                                    "type":"server_tool_use",
                                    "id":search_id,
                                    "name":self.hosted_web_search_name.as_str(),
                                    "input":{},
                                    "caller":{"type":"direct"}
                                }
                            }),
                        ));
                        self.open_indices.insert(index);
                    }
                    if disposition
                        == WebSearchCallDisposition::LimitExceeded
                    {
                        yield Ok(anthropic_sse(
                            "content_block_delta",
                            &json!({
                                "type":"content_block_delta",
                                "index":index,
                                "delta":{
                                    "type":"input_json_delta",
                                    "partial_json":"{}"
                                }
                            }),
                        ));
                        if self.open_indices.remove(&index) {
                            yield Ok(anthropic_sse(
                                "content_block_stop",
                                &json!({"type":"content_block_stop","index":index}),
                            ));
                        }
                        self.web_search_ids_completed.insert(search_id);
                        for event in take_open_web_search_block_stop_events(
                            &mut self.open_indices,
                            &self.web_search_id_by_index,
                        ) {
                            yield Ok(event);
                        }
                        for event in take_web_search_result_events(
                            &self.web_search_id_order,
                            &mut self.web_search_results_by_id,
                            &mut self.web_search_errors_by_id,
                            &mut self.web_search_result_index_by_id,
                            &mut self.next_content_index,
                        ) {
                            yield Ok(event);
                        }
                        if self.open_indices.is_empty() {
                            for event in web_search_limit_stop_events(
                                self.web_search_count,
                                self.has_tool_use,
                            ) {
                                yield Ok(event);
                            }
                        } else {
                            yield Ok(anthropic_error_sse(
                                "Responses upstream started a web search beyond max_uses while another content block was incomplete",
                                "stream_truncated",
                            ));
                        }
                        self.terminated = true;
                        return;
                    }
                } else if item_type == "reasoning" {
                    if !self.has_sent_message_start {
                        let start_event = json!({
                            "type": "message_start",
                            "message": {
                                "id": self.message_id.clone().unwrap_or_default(),
                                "type": "message",
                                "role": "assistant",
                                "model": self.current_model.clone().unwrap_or_default(),
                                "usage": { "input_tokens": 0, "output_tokens": 0 }
                            }
                        });
                        let sse = format!("event: message_start\ndata: {}\n\n",
                            serde_json::to_string(&start_event).unwrap_or_default());
                        yield Ok(Bytes::from(sse));
                        self.has_sent_message_start = true;
                    }

                    let index = if let Some(key) = reasoning_item_key(data, Some(item)) {
                        if let Some(existing) = self.index_by_key.get(&key).copied() {
                            existing
                        } else {
                            let assigned = self.next_content_index;
                            self.next_content_index += 1;
                            self.index_by_key.insert(key, assigned);
                            assigned
                        }
                    } else {
                        let assigned = self.next_content_index;
                        self.next_content_index += 1;
                        assigned
                    };
                    if let Some(item_id) = item
                        .get("id")
                        .and_then(Value::as_str)
                        .or_else(|| data.get("item_id").and_then(Value::as_str))
                    {
                        self.reasoning_index_by_item_id.insert(item_id.to_string(), index);
                    }
                    self.reasoning_item_by_index.insert(index, item.clone());
                    self.reasoning_text_by_index.entry(index).or_default();
                }
                // message type output_item.added is handled via content_part.added
            }
        }
    }
}
