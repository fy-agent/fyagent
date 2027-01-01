use super::*;

#[inline]
fn content_part_key(data: &Value) -> Option<String> {
    if let (Some(item_id), Some(content_index)) = (
        data.get("item_id").and_then(|v| v.as_str()),
        data.get("content_index").and_then(|v| v.as_u64()),
    ) {
        return Some(format!("part:{item_id}:{content_index}"));
    }
    if let (Some(output_index), Some(content_index)) = (
        data.get("output_index").and_then(|v| v.as_u64()),
        data.get("content_index").and_then(|v| v.as_u64()),
    ) {
        return Some(format!("part:out:{output_index}:{content_index}"));
    }
    None
}

/// Resolve content index for a text/refusal content part event.
///
/// Uses `content_part_key` to look up or assign a stable index, falling back to
/// `fallback_open_index` when no key is available.
#[inline]
fn resolve_content_index(
    data: &Value,
    next_content_index: &mut u32,
    index_by_key: &mut HashMap<String, u32>,
    fallback_open_index: &mut Option<u32>,
) -> u32 {
    if let Some(k) = content_part_key(data) {
        if let Some(existing) = index_by_key.get(&k).copied() {
            existing
        } else {
            let assigned = *next_content_index;
            *next_content_index += 1;
            index_by_key.insert(k, assigned);
            assigned
        }
    } else if let Some(existing) = *fallback_open_index {
        existing
    } else {
        let assigned = *next_content_index;
        *next_content_index += 1;
        *fallback_open_index = Some(assigned);
        assigned
    }
}

impl ResponseState {
    pub(super) fn content_part_added<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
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

            if let Some(part) = data.get("part") {
                let part_type = part.get("type").and_then(|t| t.as_str());
                if matches!(part_type, Some("output_text") | Some("refusal")) {
                    if self.preserve_web_search_citations
                        && part_type == Some("output_text")
                    {
                        self.buffered_citation_text.record_part(data, part, false);
                        if self.current_text_index.is_none()
                            && part
                                .get("text")
                                .and_then(Value::as_str)
                                .is_some_and(|text| !text.is_empty())
                        {
                            self.current_text_index =
                                Some(resolve_content_index(
                                    data,
                                    &mut self.next_content_index,
                                    &mut self.index_by_key,
                                    &mut self.fallback_open_index,
                                ));
                        }
                        return;
                    }

                    let index = if let Some(index) = self.current_text_index {
                        index
                    } else {
                        let index = resolve_content_index(
                            data,
                            &mut self.next_content_index,
                            &mut self.index_by_key,
                            &mut self.fallback_open_index,
                        );
                        self.current_text_index = Some(index);
                        index
                    };

                    if self.open_indices.contains(&index) {
                        return;
                    }

                    let event = json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": {
                            "type": "text",
                            "text": ""
                        }
                    });
                    let sse = format!("event: content_block_start\ndata: {}\n\n",
                        serde_json::to_string(&event).unwrap_or_default());
                    yield Ok(Bytes::from(sse));
                    self.open_indices.insert(index);
                }
            }
        }
    }

    // Text and refusal deltas share one text content block.
    pub(super) fn output_text_delta<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            if let Some(delta) = data.get("delta").and_then(|d| d.as_str()) {
                if self.preserve_web_search_citations {
                    self.buffered_citation_text.record_delta(data, delta);
                    if self.current_text_index.is_none() {
                        self.current_text_index = Some(resolve_content_index(
                            data,
                            &mut self.next_content_index,
                            &mut self.index_by_key,
                            &mut self.fallback_open_index,
                        ));
                    }
                    yield Ok(anthropic_ping_sse());
                    return;
                }
                self.streamed_text.record_delta(data, delta);
                let index = if let Some(index) = self.current_text_index {
                    index
                } else {
                    let index = resolve_content_index(
                        data,
                        &mut self.next_content_index,
                        &mut self.index_by_key,
                        &mut self.fallback_open_index,
                    );
                    self.current_text_index = Some(index);
                    index
                };

                if !self.open_indices.contains(&index) {
                    let start_event = json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": {
                            "type": "text",
                            "text": ""
                        }
                    });
                    let start_sse = format!("event: content_block_start\ndata: {}\n\n",
                        serde_json::to_string(&start_event).unwrap_or_default());
                    yield Ok(Bytes::from(start_sse));
                    self.open_indices.insert(index);
                }
                let event = json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": {
                        "type": "text_delta",
                        "text": delta
                    }
                });
                let sse = format!("event: content_block_delta\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default());
                yield Ok(Bytes::from(sse));
            }
        }
    }

    pub(super) fn refusal_delta<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            if let Some(delta) = data.get("delta").and_then(|d| d.as_str()) {
                self.streamed_text.record_delta(data, delta);
                let index = if let Some(index) = self.current_text_index {
                    index
                } else {
                    let index = resolve_content_index(
                        data,
                        &mut self.next_content_index,
                        &mut self.index_by_key,
                        &mut self.fallback_open_index,
                    );
                    self.current_text_index = Some(index);
                    index
                };

                if !self.open_indices.contains(&index) {
                    let start_event = json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": {
                            "type": "text",
                            "text": ""
                        }
                    });
                    let start_sse = format!("event: content_block_start\ndata: {}\n\n",
                        serde_json::to_string(&start_event).unwrap_or_default());
                    yield Ok(Bytes::from(start_sse));
                    self.open_indices.insert(index);
                }

                let event = json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": {
                        "type": "text_delta",
                        "text": delta
                    }
                });
                let sse = format!("event: content_block_delta\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default());
                yield Ok(Bytes::from(sse));
            }
        }
    }

    pub(super) fn refusal_done<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            self.streamed_text.finish_part(data);
            let index = self.current_text_index.take().or_else(|| {
                let key = content_part_key(data);
                if let Some(k) = key {
                    self.index_by_key.get(&k).copied()
                } else {
                    self.fallback_open_index
                }
            });
            if let Some(index) = index {
                if !self.open_indices.remove(&index) {
                    return;
                }
                let event = json!({
                    "type": "content_block_stop",
                    "index": index
                });
                let sse = format!("event: content_block_stop\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default());
                yield Ok(Bytes::from(sse));
                if self.fallback_open_index == Some(index) {
                    self.fallback_open_index = None;
                }
            }
        }
    }

    pub(super) fn output_text_done<'a>(
        &'a mut self,
        data: &'a Value,
    ) -> impl Stream<Item = Result<Bytes, std::io::Error>> + 'a {
        async_stream::stream! {
            if self.preserve_web_search_citations {
                self.buffered_citation_text.record_done_event(data);
                return;
            }
            self.streamed_text.finish_part(data);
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
        }
    }
}
