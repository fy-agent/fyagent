use super::*;

impl ResponseState {
    pub(super) fn output_item_done<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            let Some(item) = data.get("item") else {
                return;
            };
            let item_type = item.get("type").and_then(Value::as_str);
            if self.can_preserve_web_search_citations
                && item_type == Some("web_search_call")
            {
                self.preserve_web_search_citations = true;
            }
            match item_type {
                Some("function_call") => {
                    self.has_tool_use = true;
                    let item_id = item
                        .get("id")
                        .and_then(Value::as_str)
                        .or_else(|| data.get("item_id").and_then(Value::as_str));
                    let index = item_id
                        .and_then(|id| self.tool_index_by_item_id.get(id).copied())
                        .or_else(|| {
                            tool_item_key_from_event(data)
                                .and_then(|key| self.index_by_key.get(&key).copied())
                        })
                        .or(self.last_tool_index);
                    if let Some(index) = index.filter(|value| self.open_indices.contains(value)) {
                        let name = self.tool_name_by_index
                            .get(&index)
                            .map(String::as_str)
                            .unwrap_or("");
                        if !self.tool_had_delta.contains(&index) || name == "Read" {
                            let raw = item
                                .get("arguments")
                                .and_then(Value::as_str)
                                .filter(|value| !value.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| {
                                    self.tool_args_by_index
                                        .get(&index)
                                        .cloned()
                                        .unwrap_or_default()
                                });
                            let arguments = if name == "Read" {
                                sanitize_anthropic_tool_use_input_json(name, &raw)
                            } else {
                                raw
                            };
                            if !arguments.is_empty() {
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
                        self.open_indices.remove(&index);
                        let event = json!({"type": "content_block_stop", "index": index});
                        let sse = format!("event: content_block_stop\ndata: {}\n\n",
                            serde_json::to_string(&event).unwrap_or_default());
                        yield Ok(Bytes::from(sse));
                        if let Some(id) = item_id {
                            self.tool_index_by_item_id.remove(id);
                        }
                        self.tool_name_by_index.remove(&index);
                        self.tool_args_by_index.remove(&index);
                        self.tool_had_delta.remove(&index);
                    }
                }
                Some("web_search_call") => {
                    self.has_substantive_output = true;
                    if self.preserve_web_search_citations {
                        let pending_text =
                            self.buffered_citation_text.render_pending_parts();
                        let mut reusable_text_index = None;
                        if !pending_text.is_empty() {
                            if let Some(text_index) =
                                self.current_text_index.take()
                            {
                                let was_open =
                                    self.open_indices.remove(&text_index);
                                if was_open {
                                    yield Ok(anthropic_sse(
                                        "content_block_stop",
                                        &json!({"type":"content_block_stop","index":text_index}),
                                    ));
                                } else {
                                    reusable_text_index =
                                        Some(text_index);
                                }
                                if self.fallback_open_index
                                    == Some(text_index)
                                {
                                    self.fallback_open_index = None;
                                }
                            }
                        }
                        for text in pending_text {
                            let index = reusable_text_index
                                .take()
                                .unwrap_or_else(|| {
                                    let index = self.next_content_index;
                                    self.next_content_index += 1;
                                    index
                                });
                            for event in text_block_events(index, &text) {
                                yield Ok(event);
                            }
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
                    let provisional_index = item_keys
                        .iter()
                        .find_map(|key| self.index_by_key.get(key).copied());
                    let search_id = provisional_index
                        .and_then(|index| {
                            self.web_search_id_by_index.get(&index).cloned()
                        })
                        .or_else(|| {
                            item.get("id")
                                .and_then(Value::as_str)
                                .or_else(|| {
                                    data.get("item_id").and_then(Value::as_str)
                                })
                                .filter(|id| !id.is_empty())
                                .map(ToString::to_string)
                        })
                        .or_else(|| {
                            provisional_index.map(|index| {
                                format!("ws_stream_{index}")
                            })
                        })
                        .unwrap_or_else(|| {
                            format!("ws_stream_{}", self.next_content_index)
                        });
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
                    if self.web_search_ids_completed.contains(&search_id) {
                        return;
                    }

                    let index = self.web_search_index_by_item_id
                        .get(&search_id)
                        .copied()
                        .or(provisional_index)
                        .unwrap_or_else(|| {
                            let assigned = self.next_content_index;
                            self.next_content_index += 1;
                            assigned
                        });
                    for key in item_keys {
                        self.index_by_key.insert(key, index);
                    }
                    self.web_search_index_by_item_id
                        .insert(search_id.clone(), index);
                    self.web_search_id_by_index.insert(index, search_id.clone());
                    reserve_web_search_result_index(
                        &search_id,
                        &mut self.web_search_result_index_by_id,
                        &mut self.next_content_index,
                    );

                    if let Some(text_index) = self.current_text_index.take() {
                        if self.open_indices.remove(&text_index) {
                            yield Ok(anthropic_sse(
                                "content_block_stop",
                                &json!({"type":"content_block_stop","index":text_index}),
                            ));
                        }
                        if self.fallback_open_index == Some(text_index) {
                            self.fallback_open_index = None;
                        }
                    }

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

                    let input = web_search_action_input(item);
                    yield Ok(anthropic_sse(
                        "content_block_delta",
                        &json!({
                            "type":"content_block_delta",
                            "index":index,
                            "delta":{
                                "type":"input_json_delta",
                                "partial_json":serde_json::to_string(&input)
                                    .unwrap_or_else(|_| "{}".to_string())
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
                    if disposition
                        == WebSearchCallDisposition::LimitExceeded
                    {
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
                }
                Some("reasoning") => {
                    let item_id = item
                        .get("id")
                        .and_then(Value::as_str)
                        .or_else(|| data.get("item_id").and_then(Value::as_str));
                    let index = item_id
                        .and_then(|id| self.reasoning_index_by_item_id.get(id).copied())
                        .or_else(|| {
                            reasoning_item_key(data, Some(item))
                                .and_then(|key| self.index_by_key.get(&key).copied())
                        })
                        .unwrap_or_else(|| {
                            let assigned = self.next_content_index;
                            self.next_content_index += 1;
                            assigned
                        });
                    self.reasoning_item_by_index.insert(index, item.clone());

                    let final_item = self.reasoning_item_by_index
                        .get(&index)
                        .cloned()
                        .unwrap_or_else(|| item.clone());
                    let full_text = reasoning_summary_text(&final_item);
                    let emitted_text = self.reasoning_text_by_index
                        .get(&index)
                        .cloned()
                        .unwrap_or_default();
                    if emitted_text.is_empty() && !full_text.is_empty() {
                        let start_event = json!({
                            "type": "content_block_start",
                            "index": index,
                            "content_block": {"type": "thinking", "thinking": ""}
                        });
                        let start_sse = format!("event: content_block_start\ndata: {}\n\n",
                            serde_json::to_string(&start_event).unwrap_or_default());
                        yield Ok(Bytes::from(start_sse));
                        self.open_indices.insert(index);
                        let delta_event = json!({
                            "type": "content_block_delta",
                            "index": index,
                            "delta": {"type": "thinking_delta", "thinking": full_text}
                        });
                        let delta_sse = format!("event: content_block_delta\ndata: {}\n\n",
                            serde_json::to_string(&delta_event).unwrap_or_default());
                        yield Ok(Bytes::from(delta_sse));
                    }

                    let encrypted = final_item
                        .get("encrypted_content")
                        .and_then(Value::as_str)
                        .is_some_and(|value| !value.is_empty());
                    if encrypted {
                        if let Some(envelope) = encode_openai_reasoning_item(&final_item) {
                            if self.open_indices.contains(&index) {
                                let signature_event = json!({
                                    "type": "content_block_delta",
                                    "index": index,
                                    "delta": {
                                        "type": "signature_delta",
                                        "signature": envelope
                                    }
                                });
                                let signature_sse = format!("event: content_block_delta\ndata: {}\n\n",
                                    serde_json::to_string(&signature_event).unwrap_or_default());
                                yield Ok(Bytes::from(signature_sse));
                            } else {
                                let start_event = json!({
                                    "type": "content_block_start",
                                    "index": index,
                                    "content_block": {
                                        "type": "redacted_thinking",
                                        "data": envelope
                                    }
                                });
                                let start_sse = format!("event: content_block_start\ndata: {}\n\n",
                                    serde_json::to_string(&start_event).unwrap_or_default());
                                yield Ok(Bytes::from(start_sse));
                                self.open_indices.insert(index);
                            }
                        }
                    }
                    if self.open_indices.remove(&index) {
                        let stop_event = json!({"type": "content_block_stop", "index": index});
                        let stop_sse = format!("event: content_block_stop\ndata: {}\n\n",
                            serde_json::to_string(&stop_event).unwrap_or_default());
                        yield Ok(Bytes::from(stop_sse));
                    }
                    if let Some(id) = item_id {
                        self.reasoning_index_by_item_id.remove(id);
                    }
                    self.reasoning_item_by_index.remove(&index);
                    self.reasoning_text_by_index.remove(&index);
                }
                Some("message") => {
                    let buffered_citations =
                        self.preserve_web_search_citations
                            .then_some(&mut self.buffered_citation_text);
                    let missing_text = missing_message_text_parts(
                        item,
                        data.get("output_index").and_then(Value::as_u64),
                        &mut self.streamed_text,
                        buffered_citations,
                    );
                    if !missing_text.is_empty() {
                        self.has_substantive_output = true;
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
                    let mut reusable_text_index = None;
                    if let Some(index) = self.current_text_index.take() {
                        let was_open = self.open_indices.remove(&index);
                        if was_open {
                            yield Ok(anthropic_sse(
                                "content_block_stop",
                                &json!({"type":"content_block_stop","index":index}),
                            ));
                        } else if self.preserve_web_search_citations {
                            reusable_text_index = Some(index);
                        }
                        if self.fallback_open_index == Some(index) {
                            self.fallback_open_index = None;
                        }
                    }
                    for text in missing_text {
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

                    let mut new_results = Vec::new();
                    for result in web_search_results_from_output_item(item) {
                        let Some(url) = result
                            .get("url")
                            .and_then(Value::as_str)
                        else {
                            continue;
                        };
                        if self.seen_web_search_result_urls
                            .insert(url.to_string())
                        {
                            new_results.push(result);
                        }
                    }
                    append_unique_web_search_results(
                        &mut self.pending_web_search_results,
                        new_results,
                    );
                }
                _ => {}
            }
        }
    }
}
