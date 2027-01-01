use super::*;

impl ResponseState {
    pub(super) fn terminal_response<'a>(
        &'a mut self,
        event_name: &'a str,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            let response_obj = response_object_from_event(data);
            if let Some(usage) = response_obj.get("usage") {
                self.observer.observe_openai(usage);
            }
            if matches!(
                response_obj.get("status").and_then(Value::as_str),
                Some("failed" | "cancelled")
            ) || response_obj
                .get("error")
                .is_some_and(|error| !error.is_null())
            {
                let (message, error_type) = responses_error_details(
                    data,
                    "Responses upstream returned a failed terminal response",
                );
                yield Ok(anthropic_error_sse(&message, &error_type));
                self.terminated = true;
                return;
            }
            if self.next_content_index == 0
                && !self.has_substantive_output
                && response_obj.get("output").and_then(Value::as_array).is_some()
            {
                let mut terminal_body = response_obj.clone();
                if terminal_body.get("status").and_then(Value::as_str).is_none() {
                    terminal_body["status"] = json!(if event_name == "response.incomplete" {
                        "incomplete"
                    } else {
                        "completed"
                    });
                }
                for event in responses_json_to_anthropic_sse(
                    terminal_body,
                    Some(self.hosted_web_search_name.as_str()),
                    self.max_web_search_uses,
                ) {
                    if self.has_sent_message_start
                        && event.starts_with(b"event: message_start\n")
                    {
                        continue;
                    }
                    yield Ok(event);
                }
                self.terminated = true;
                return;
            }
            if !self.has_sent_message_start {
                if let Some(id) = response_obj.get("id").and_then(Value::as_str) {
                    self.message_id = Some(id.to_string());
                }
                if let Some(model) =
                    response_obj.get("model").and_then(Value::as_str)
                {
                    self.current_model = Some(model.to_string());
                }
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

            let mut terminal_web_search_results =
                std::mem::take(&mut self.pending_web_search_results);
            let mut terminal_message_items = Vec::new();
            let mut terminal_web_search_limit_exceeded = false;
            let mut terminal_reusable_text_index = None;
            if let Some(output) =
                response_obj.get("output").and_then(Value::as_array)
            {
                let has_web_search_output = output.iter().any(|item| {
                    item.get("type").and_then(Value::as_str)
                        == Some("web_search_call")
                });
                if has_web_search_output {
                    if self.can_preserve_web_search_citations {
                        self.preserve_web_search_citations = true;
                    }
                    if let Some(text_index) = self.current_text_index.take() {
                        let was_open = self.open_indices.remove(&text_index);
                        if was_open {
                            yield Ok(anthropic_sse(
                                "content_block_stop",
                                &json!({"type":"content_block_stop","index":text_index}),
                            ));
                        } else if self.preserve_web_search_citations {
                            terminal_reusable_text_index = Some(text_index);
                        }
                        if self.fallback_open_index == Some(text_index) {
                            self.fallback_open_index = None;
                        }
                    }
                }

                for (output_index, item) in output.iter().enumerate() {
                    if item.get("type").and_then(Value::as_str)
                        == Some("message")
                    {
                        terminal_message_items
                            .push((output_index as u64, item.clone()));
                    }
                    if item.get("type").and_then(Value::as_str)
                        == Some("web_search_call")
                    {
                        self.has_substantive_output = true;
                        let provisional_index = self.index_by_key
                            .get(&format!(
                                "web-search:out:{output_index}"
                            ))
                            .copied();
                        let search_id = provisional_index
                            .and_then(|index| {
                                self.web_search_id_by_index.get(&index).cloned()
                            })
                            .or_else(|| {
                                item.get("id")
                                    .and_then(Value::as_str)
                                    .filter(|id| !id.is_empty())
                                    .map(ToString::to_string)
                            })
                            .or_else(|| {
                                provisional_index.map(|index| {
                                    format!("ws_stream_{index}")
                                })
                            })
                            .unwrap_or_else(|| {
                                format!("ws_terminal_{output_index}")
                            });
                        let disposition = record_web_search_call(
                            &search_id,
                            item,
                            &mut WebSearchRecordState {
                                ids_seen: &mut self.web_search_ids_seen,
                                id_order: &mut self.web_search_id_order,
                                results_by_id:
                                    &mut self.web_search_results_by_id,
                                errors_by_id:
                                    &mut self.web_search_errors_by_id,
                                request_count: &mut self.web_search_count,
                                max_uses: self.max_web_search_uses,
                                limit_exceeded_id:
                                    &mut self.web_search_limit_exceeded_id,
                            },
                        );
                        if disposition
                            == WebSearchCallDisposition::Ignored
                        {
                            continue;
                        }

                        if !self.web_search_ids_completed.contains(&search_id) {
                            let index = self.web_search_index_by_item_id
                                .get(&search_id)
                                .copied()
                                .or(provisional_index)
                                .unwrap_or_else(|| {
                                    let assigned = self.next_content_index;
                                    self.next_content_index += 1;
                                    assigned
                                });
                            self.web_search_index_by_item_id
                                .insert(search_id.clone(), index);
                            self.web_search_id_by_index
                                .insert(index, search_id.clone());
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
                        }
                        if disposition
                            == WebSearchCallDisposition::LimitExceeded
                        {
                            terminal_web_search_limit_exceeded = true;
                            break;
                        }
                    }

                    for result in web_search_results_from_output_item(item) {
                        let Some(url) =
                            result.get("url").and_then(Value::as_str)
                        else {
                            continue;
                        };
                        if self.seen_web_search_result_urls
                            .insert(url.to_string())
                        {
                            terminal_web_search_results.push(result);
                        }
                    }
                }
            }
            if terminal_web_search_limit_exceeded {
                terminal_message_items.clear();
                terminal_web_search_results.clear();
            }

            for (search_id, results) in &mut self.web_search_results_by_id {
                if !self.web_search_errors_by_id.contains_key(search_id) {
                    merge_web_search_result_metadata(
                        results,
                        &terminal_web_search_results,
                    );
                }
            }
            let attributed_web_search_urls: HashSet<String> =
                self.web_search_results_by_id
                    .iter()
                    .filter(|(search_id, _)| {
                        !self.web_search_errors_by_id.contains_key(*search_id)
                    })
                    .flat_map(|(_, results)| results)
                    .filter_map(|result| {
                        result
                            .get("url")
                            .and_then(Value::as_str)
                            .map(ToString::to_string)
                    })
                    .collect();
            // Final-message citations have no search-call ID.
            // Prefer action.sources recorded for each call,
            // then put only otherwise-unassigned citations on
            // the last call. Every earlier call still receives
            // an empty successful result rather than remaining
            // structurally unmatched.
            if let Some(last_search_id) = self.web_search_id_order
                .iter()
                .rev()
                .find(|search_id| {
                    !self.web_search_errors_by_id.contains_key(*search_id)
                })
                .cloned()
            {
                terminal_web_search_results.retain(|result| {
                    result
                        .get("url")
                        .and_then(Value::as_str)
                        .is_some_and(|url| {
                            !attributed_web_search_urls.contains(url)
                        })
                });
                append_unique_web_search_results(
                    self.web_search_results_by_id
                        .entry(last_search_id)
                        .or_default(),
                    terminal_web_search_results,
                );
            }

            if !self.web_search_id_order.is_empty() {
                if let Some(text_index) = self.current_text_index.take() {
                    let was_open = self.open_indices.remove(&text_index);
                    if was_open {
                        yield Ok(anthropic_sse(
                            "content_block_stop",
                            &json!({"type":"content_block_stop","index":text_index}),
                        ));
                    } else if self.preserve_web_search_citations
                        && terminal_reusable_text_index.is_none()
                    {
                        terminal_reusable_text_index = Some(text_index);
                    }
                    if self.fallback_open_index == Some(text_index) {
                        self.fallback_open_index = None;
                    }
                }
                // An incomplete terminal response can arrive before
                // output_item.done. Close any still-open server tool
                // block before emitting its paired error result.
                for search_id in self.web_search_id_order.clone() {
                    if self.web_search_ids_completed.contains(&search_id) {
                        continue;
                    }
                    let Some(index) = self.web_search_index_by_item_id
                        .get(&search_id)
                        .copied()
                    else {
                        continue;
                    };
                    if self.open_indices.contains(&index) {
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
                    }
                    if self.open_indices.remove(&index) {
                        yield Ok(anthropic_sse(
                            "content_block_stop",
                            &json!({"type":"content_block_stop","index":index}),
                        ));
                    }
                    self.web_search_ids_completed.insert(search_id);
                }
                for search_id in self.web_search_id_order.clone() {
                    let index = self.web_search_result_index_by_id
                        .remove(&search_id)
                        .unwrap_or_else(|| {
                            let index = self.next_content_index;
                            self.next_content_index += 1;
                            index
                        });
                    let results = self.web_search_results_by_id
                        .remove(&search_id)
                        .unwrap_or_default();
                    let content = self.web_search_errors_by_id
                        .remove(&search_id)
                        .unwrap_or(Value::Array(results));
                    for event in
                        web_search_result_events(index, &search_id, content)
                    {
                        yield Ok(event);
                    }
                }
            }

            for (output_index, item) in terminal_message_items {
                let buffered_citations =
                    self.preserve_web_search_citations
                        .then_some(&mut self.buffered_citation_text);
                let missing_text = missing_message_text_parts(
                    &item,
                    Some(output_index),
                    &mut self.streamed_text,
                    buffered_citations,
                );
                if missing_text.is_empty() {
                    continue;
                }
                self.has_substantive_output = true;
                let mut reusable_text_index =
                    terminal_reusable_text_index.take();
                if let Some(text_index) = self.current_text_index.take() {
                    let was_open = self.open_indices.remove(&text_index);
                    if was_open {
                        yield Ok(anthropic_sse(
                            "content_block_stop",
                            &json!({"type":"content_block_stop","index":text_index}),
                        ));
                    } else if self.preserve_web_search_citations {
                        reusable_text_index.get_or_insert(text_index);
                    }
                    if self.fallback_open_index == Some(text_index) {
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
            if self.preserve_web_search_citations {
                let pending_text =
                    self.buffered_citation_text.render_pending_parts();
                let mut reusable_text_index =
                    terminal_reusable_text_index.take();
                if !pending_text.is_empty() {
                    self.has_substantive_output = true;
                    if let Some(text_index) = self.current_text_index.take() {
                        let was_open = self.open_indices.remove(&text_index);
                        if was_open {
                            yield Ok(anthropic_sse(
                                "content_block_stop",
                                &json!({"type":"content_block_stop","index":text_index}),
                            ));
                        } else {
                            reusable_text_index.get_or_insert(text_index);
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

            let terminal_status = response_obj
                .get("status")
                .and_then(Value::as_str)
                .or(match event_name {
                    "response.incomplete" => Some("incomplete"),
                    "response.completed" => Some("completed"),
                    _ => None,
                });
            let stop_reason = map_responses_stop_reason(
                terminal_status,
                self.has_tool_use,
                response_obj
                    .pointer("/incomplete_details/reason")
                    .and_then(|r| r.as_str()),
            );

            // Zero-usage max_tokens stops are upstream request
            // rejections, not truncation; report them as an
            // error instead of a fabricated limit hit.
            if stop_reason == Some("max_tokens")
                && !self.has_substantive_output
                && is_unprocessed_max_output_rejection(
                    response_obj,
                    terminal_status,
                )
            {
                log::warn!(
                    "[Claude/Responses] terminal incomplete with zero usage \
        and no content; emitting api_error for the unprocessed upstream rejection instead of max_tokens"
                );
                yield Ok(anthropic_error_sse(
                    UNPROCESSED_REJECTION_MESSAGE,
                    "api_error",
                ));
                self.terminated = true;
                return;
            }

            // Best effort: close any dangling blocks before message_delta/message_stop.
            if !self.open_indices.is_empty() {
                let mut remaining: Vec<u32> = self.open_indices.iter().copied().collect();
                remaining.sort_unstable();
                for index in remaining {
                    let stop_event = json!({
                        "type": "content_block_stop",
                        "index": index
                    });
                    let stop_sse = format!("event: content_block_stop\ndata: {}\n\n",
                        serde_json::to_string(&stop_event).unwrap_or_default());
                    yield Ok(Bytes::from(stop_sse));
                    self.open_indices.remove(&index);
                }
            }
            self.fallback_open_index = None;

            // Defensive: Always build usage_json, even if usage field missing
            // Some() wrapper with fallback to {} ensures build_anthropic_usage_from_responses
            // always receives valid input, preventing null pointer errors in VSCode Extension
            let mut usage_json = build_anthropic_usage_from_responses(
                Some(response_obj.get("usage").unwrap_or(&json!({})))
            );
            if self.web_search_count > 0 {
                usage_json["server_tool_use"] = json!({
                    "web_search_requests": self.web_search_count
                });
            }

            // Emit message_delta (with usage + stop_reason)
            let delta_event = json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": stop_reason,
                    "stop_sequence": null
                },
                "usage": usage_json
            });
            let sse = format!("event: message_delta\ndata: {}\n\n",
                serde_json::to_string(&delta_event).unwrap_or_default());
            log::debug!("[Claude/Responses] >>> Anthropic SSE: message_delta");
            yield Ok(Bytes::from(sse));

            // Emit message_stop
            let stop_event = json!({"type": "message_stop"});
            let stop_sse = format!("event: message_stop\ndata: {}\n\n",
                serde_json::to_string(&stop_event).unwrap_or_default());
            log::debug!("[Claude/Responses] >>> Anthropic SSE: message_stop");
            yield Ok(Bytes::from(stop_sse));
            self.terminated = true;
        }
    }
}
