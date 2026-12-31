use super::*;

#[derive(Default)]
struct StreamedTextPart {
    text: String,
    output_keys: Vec<(u64, u64)>,
    item_keys: Vec<(String, u64)>,
    discarded: bool,
}

#[derive(Default)]
pub(super) struct StreamedTextState {
    parts: Vec<StreamedTextPart>,
    by_output_part: HashMap<(u64, u64), usize>,
    by_item_part: HashMap<(String, u64), usize>,
    active_keyed_part: Option<usize>,
    unkeyed: String,
    unkeyed_follows_keyed: bool,
}

impl StreamedTextState {
    fn output_part_index(&self, key: (u64, u64)) -> Option<usize> {
        self.by_output_part
            .get(&key)
            .copied()
            .filter(|index| self.parts.get(*index).is_some_and(|part| !part.discarded))
    }

    fn item_part_index(&self, key: &(String, u64)) -> Option<usize> {
        self.by_item_part
            .get(key)
            .copied()
            .filter(|index| self.parts.get(*index).is_some_and(|part| !part.discarded))
    }

    fn key_pair_conflicts(
        &self,
        output_key: Option<(u64, u64)>,
        item_key: Option<&(String, u64)>,
    ) -> bool {
        let output_index = output_key.and_then(|key| self.output_part_index(key));
        let item_index = item_key.and_then(|key| self.item_part_index(key));
        if let (Some(output_index), Some(item_key)) = (output_index, item_key) {
            let part = &self.parts[output_index];
            if !part.item_keys.is_empty() && !part.item_keys.contains(item_key) {
                return true;
            }
        }
        if let (Some(item_index), Some(output_key)) = (item_index, output_key) {
            let part = &self.parts[item_index];
            if !part.output_keys.is_empty() && !part.output_keys.contains(&output_key) {
                return true;
            }
        }
        false
    }

    fn push_part(
        &mut self,
        output_key: Option<(u64, u64)>,
        item_key: Option<(String, u64)>,
    ) -> usize {
        let index = self.parts.len();
        let mut part = StreamedTextPart::default();
        if let Some(key) = output_key {
            part.output_keys.push(key);
            self.by_output_part.insert(key, index);
        }
        if let Some(key) = item_key {
            part.item_keys.push(key.clone());
            self.by_item_part.insert(key, index);
        }
        self.parts.push(part);
        index
    }

    fn bind_keys(
        &mut self,
        index: usize,
        output_key: Option<(u64, u64)>,
        item_key: Option<(String, u64)>,
    ) {
        let Some(part) = self.parts.get_mut(index).filter(|part| !part.discarded) else {
            return;
        };
        if let Some(key) = output_key {
            if !part.output_keys.contains(&key) {
                part.output_keys.push(key);
            }
            self.by_output_part.insert(key, index);
        }
        if let Some(key) = item_key {
            if !part.item_keys.contains(&key) {
                part.item_keys.push(key.clone());
            }
            self.by_item_part.insert(key, index);
        }
    }

    fn merge_part_indices(&mut self, first: usize, second: usize) -> usize {
        if first == second {
            return first;
        }
        // Parts are created by their first delta, so index order is also delta
        // arrival order. Distinct pre-alias delta streams are additive even when
        // their payload text happens to be identical.
        let (keep, discard) = if first < second {
            (first, second)
        } else {
            (second, first)
        };
        let discarded = std::mem::take(&mut self.parts[discard]);
        self.parts[discard].discarded = true;
        self.parts[keep].text.push_str(&discarded.text);
        for key in discarded.output_keys {
            if !self.parts[keep].output_keys.contains(&key) {
                self.parts[keep].output_keys.push(key);
            }
            self.by_output_part.insert(key, keep);
        }
        for key in discarded.item_keys {
            if !self.parts[keep].item_keys.contains(&key) {
                self.parts[keep].item_keys.push(key.clone());
            }
            self.by_item_part.insert(key, keep);
        }
        if self.active_keyed_part == Some(discard) {
            self.active_keyed_part = Some(keep);
        }
        keep
    }

    fn existing_keyed_part_index(
        &mut self,
        output_key: Option<(u64, u64)>,
        item_key: Option<&(String, u64)>,
    ) -> Option<usize> {
        if self.key_pair_conflicts(output_key, item_key) {
            return None;
        }
        let output_index = output_key.and_then(|key| self.output_part_index(key));
        let item_index = item_key.and_then(|key| self.item_part_index(key));
        match (output_index, item_index) {
            (Some(output), Some(item)) => Some(self.merge_part_indices(output, item)),
            (Some(index), None) | (None, Some(index)) => Some(index),
            (None, None) => None,
        }
    }

    fn resolve_keyed_part(
        &mut self,
        output_key: Option<(u64, u64)>,
        item_key: Option<(String, u64)>,
    ) -> Option<usize> {
        if self.key_pair_conflicts(output_key, item_key.as_ref()) {
            return None;
        }
        let index = self
            .existing_keyed_part_index(output_key, item_key.as_ref())
            .unwrap_or_else(|| self.push_part(output_key, item_key.clone()));
        self.bind_keys(index, output_key, item_key);
        Some(index)
    }

    fn has_part_matching_terminal(
        &self,
        full_text: &str,
        output_index: Option<u64>,
        item_id: Option<&str>,
        content_index: u64,
    ) -> bool {
        output_index.is_some_and(|index| self.output_part_index((index, content_index)).is_some())
            || item_id.is_some_and(|id| {
                self.item_part_index(&(id.to_string(), content_index))
                    .is_some()
            })
            || (!self.unkeyed.is_empty()
                && (self.unkeyed.starts_with(full_text) || full_text.starts_with(&self.unkeyed)))
    }

    pub(super) fn record_delta(&mut self, data: &Value, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let content_index = data.get("content_index").and_then(Value::as_u64);
        let output_key = data
            .get("output_index")
            .and_then(Value::as_u64)
            .zip(content_index);
        let item_key = data
            .get("item_id")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .zip(content_index);
        if output_key.is_some() || item_key.is_some() {
            let Some(index) = self.resolve_keyed_part(output_key, item_key) else {
                return;
            };
            self.parts[index].text.push_str(delta);
            self.active_keyed_part = Some(index);
            return;
        }
        if self.unkeyed.is_empty() {
            self.unkeyed_follows_keyed = self.active_keyed_part.is_some();
        }
        self.unkeyed.push_str(delta);
    }

    pub(super) fn finish_part(&mut self, data: &Value) {
        let content_index = data.get("content_index").and_then(Value::as_u64);
        let output_key = data
            .get("output_index")
            .and_then(Value::as_u64)
            .zip(content_index);
        let item_key = data
            .get("item_id")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .zip(content_index);
        if output_key.is_none() && item_key.is_none() {
            self.active_keyed_part = None;
            return;
        }
        let finished = self.existing_keyed_part_index(output_key, item_key.as_ref());
        if finished.is_some() && finished == self.active_keyed_part {
            self.active_keyed_part = None;
        }
    }

    fn missing_suffix(
        &mut self,
        full_text: &str,
        output_index: Option<u64>,
        item_id: Option<&str>,
        content_index: u64,
    ) -> String {
        let output_key = output_index.map(|index| (index, content_index));
        let item_key = item_id.map(|id| (id.to_string(), content_index));
        if self.key_pair_conflicts(output_key, item_key.as_ref()) {
            return String::new();
        }
        let keyed_index = self.existing_keyed_part_index(output_key, item_key.as_ref());
        let emitted = keyed_index.map(|index| self.parts[index].text.clone());

        let missing = if !self.unkeyed.is_empty() {
            let unkeyed = self.unkeyed.clone();
            let combined = emitted.as_deref().map(|keyed| {
                if self.unkeyed_follows_keyed {
                    format!("{keyed}{unkeyed}")
                } else {
                    format!("{unkeyed}{keyed}")
                }
            });
            if let Some(suffix) = combined
                .as_deref()
                .and_then(|candidate| full_text.strip_prefix(candidate))
            {
                self.unkeyed.clear();
                self.unkeyed_follows_keyed = false;
                suffix.to_string()
            } else if self.unkeyed_follows_keyed
                && emitted.as_deref().is_some_and(|keyed| {
                    keyed.starts_with(full_text) || full_text.starts_with(keyed)
                })
            {
                emitted
                    .as_deref()
                    .and_then(|keyed| full_text.strip_prefix(keyed))
                    .unwrap_or_default()
                    .to_string()
            } else if combined
                .as_deref()
                .is_some_and(|candidate| candidate.starts_with(full_text))
            {
                if let Some(remaining) = unkeyed.strip_prefix(full_text) {
                    self.unkeyed = remaining.to_string();
                } else {
                    self.unkeyed.clear();
                    self.unkeyed_follows_keyed = false;
                }
                String::new()
            } else if let Some(remaining) = unkeyed.strip_prefix(full_text) {
                self.unkeyed = remaining.to_string();
                String::new()
            } else if let Some(suffix) = full_text.strip_prefix(&unkeyed) {
                self.unkeyed.clear();
                self.unkeyed_follows_keyed = false;
                if emitted.as_deref().is_some_and(|keyed| suffix == keyed) {
                    String::new()
                } else {
                    suffix.to_string()
                }
            } else if let Some(emitted) = emitted.as_deref() {
                if let Some(suffix) = full_text.strip_prefix(emitted) {
                    suffix.to_string()
                } else if emitted.starts_with(full_text) {
                    String::new()
                } else {
                    log::warn!(
                        "[Claude/Responses] Terminal text did not extend the streamed text; avoiding duplicate replay"
                    );
                    String::new()
                }
            } else {
                log::warn!(
                    "[Claude/Responses] Could not correlate terminal text with an unkeyed streamed delta; avoiding duplicate replay"
                );
                String::new()
            }
        } else if let Some(emitted) = emitted.as_deref() {
            if let Some(suffix) = full_text.strip_prefix(emitted) {
                suffix.to_string()
            } else if emitted.starts_with(full_text) {
                String::new()
            } else {
                log::warn!(
                    "[Claude/Responses] Terminal text did not extend the streamed text; avoiding duplicate replay"
                );
                String::new()
            }
        } else {
            full_text.to_string()
        };

        if output_key.is_some() || item_key.is_some() {
            let index = keyed_index.unwrap_or_else(|| self.push_part(output_key, item_key.clone()));
            self.bind_keys(index, output_key, item_key);
            self.parts[index].text = full_text.to_string();
            if self.active_keyed_part == Some(index) {
                self.active_keyed_part = None;
            }
        }
        missing
    }
}

pub(super) fn missing_message_text_parts(
    item: &Value,
    output_index: Option<u64>,
    streamed_text: &mut StreamedTextState,
    mut buffered_citations: Option<&mut BufferedCitationTextState>,
) -> Vec<String> {
    if item.get("type").and_then(Value::as_str) != Some("message") {
        return Vec::new();
    }
    let item_id = item.get("id").and_then(Value::as_str);
    let mut missing_parts = Vec::new();
    for (content_index, part) in item
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        match part.get("type").and_then(Value::as_str) {
            Some("output_text") => {
                if let Some(buffered) = buffered_citations.as_deref_mut() {
                    let content_index = content_index as u64;
                    if let Some(full_text) = part
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        if streamed_text.has_part_matching_terminal(
                            full_text,
                            output_index,
                            item_id,
                            content_index,
                        ) {
                            let missing = streamed_text.missing_suffix(
                                full_text,
                                output_index,
                                item_id,
                                content_index,
                            );
                            let output_key = output_index.map(|index| (index, content_index));
                            let item_key = item_id.map(|id| (id.to_string(), content_index));
                            let annotations = buffered.collect_annotations(
                                output_key,
                                item_key.as_ref(),
                                Some(part),
                            );
                            buffered.mark_emitted(output_key, item_key);
                            let sources = text_with_url_citations("", &annotations);
                            match (missing.is_empty(), sources.is_empty()) {
                                (false, false) => {
                                    missing_parts.push(format!("{missing}\n\n{sources}"));
                                }
                                (false, true) => missing_parts.push(missing),
                                (true, false) => missing_parts.push(sources),
                                (true, true) => {}
                            }
                        } else if let Some(text) =
                            buffered.render_message_part(part, output_index, item_id, content_index)
                        {
                            missing_parts.push(text);
                        }
                    }
                } else if let Some(full_text) = part
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                {
                    let missing = streamed_text.missing_suffix(
                        full_text,
                        output_index,
                        item_id,
                        content_index as u64,
                    );
                    if !missing.is_empty() {
                        missing_parts.push(missing);
                    }
                }
            }
            Some("refusal") => {
                if let Some(full_text) = part
                    .get("refusal")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                {
                    let missing = streamed_text.missing_suffix(
                        full_text,
                        output_index,
                        item_id,
                        content_index as u64,
                    );
                    if !missing.is_empty() {
                        missing_parts.push(missing);
                    }
                }
            }
            _ => {}
        }
    }
    missing_parts
}
