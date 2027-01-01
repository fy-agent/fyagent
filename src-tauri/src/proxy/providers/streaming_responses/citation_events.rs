use super::*;

impl BufferedCitationTextState {
    fn close_open_part(&mut self) {
        let Some(index) = self.open_part.take() else {
            return;
        };
        if self
            .parts
            .get(index)
            .is_some_and(|part| !part.discarded && part.originated_unkeyed)
        {
            self.last_unkeyed_part = Some(index);
        }
    }

    pub(super) fn finish_event_part(&mut self, data: &Value) {
        let (output_key, item_key) = Self::keys(data);
        if self.key_pair_conflicts(output_key, item_key.as_ref()) {
            return;
        }
        if output_key.is_none() && item_key.is_none() {
            self.close_open_part();
            return;
        }
        let finished = self.existing_keyed_part_index(output_key, item_key.as_ref());
        if finished.is_some() && finished == self.open_part {
            self.close_open_part();
        }
    }

    fn start_unkeyed_part(&mut self, value: &Value) {
        self.close_open_part();
        let index = self.push_part(None, None, true);
        self.open_part = Some(index);
        if let Some(text) = value
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            Self::merge_snapshot(&mut self.parts[index], text);
        }
        if let Some(annotations) = value.get("annotations").and_then(Value::as_array) {
            for annotation in annotations {
                Self::append_annotation(&mut self.parts[index], annotation);
            }
        }
    }

    pub(super) fn merge_snapshot(part: &mut BufferedCitationPart, text: &str) {
        if text.starts_with(&part.text) {
            part.text = text.to_string();
            return;
        }
        if part.text.starts_with(text) {
            return;
        }
        if part.emitted_bytes == 0 {
            part.text = text.to_string();
            return;
        }
        let emitted_prefix = &part.text[..part.emitted_bytes.min(part.text.len())];
        if text.starts_with(emitted_prefix) && text.len() > part.text.len() {
            part.text = text.to_string();
        }
    }

    fn finish_unkeyed_text(&mut self, text: &str) -> bool {
        if let Some(index) = self.open_part {
            if self.parts.get(index).is_some_and(|part| part.text == text) {
                self.close_open_part();
                return true;
            }
            if self.emitted_unkeyed_history == text {
                return false;
            }
            let cumulative_continuation = if self.emitted_unkeyed_history.is_empty() {
                None
            } else {
                text.strip_prefix(&self.emitted_unkeyed_history)
                    .filter(|continuation| !continuation.is_empty())
            };
            if let Some(continuation) = cumulative_continuation {
                let continuation_matches = self
                    .parts
                    .get(index)
                    .is_some_and(|part| Self::snapshot_matches(part, continuation));
                if continuation_matches {
                    Self::merge_snapshot(&mut self.parts[index], continuation);
                    self.close_open_part();
                    return true;
                }
                return false;
            }
            let previous_matches = self.last_unkeyed_part.is_some_and(|previous| {
                previous != index
                    && self.parts.get(previous).is_some_and(|part| {
                        !part.discarded && part.originated_unkeyed && part.text == text
                    })
            });
            let active_matches = self
                .parts
                .get(index)
                .is_some_and(|part| Self::snapshot_matches(part, text));
            if previous_matches && (!active_matches || self.parts[index].text.is_empty()) {
                return false;
            }
            if !active_matches && !self.emitted_unkeyed_history.is_empty() {
                return false;
            }
            Self::merge_snapshot(&mut self.parts[index], text);
            self.close_open_part();
            return true;
        }

        if let Some(index) = self.last_unkeyed_part.filter(|index| {
            self.parts
                .get(*index)
                .is_some_and(|part| !part.discarded && part.originated_unkeyed)
        }) {
            if self.parts[index].text.contains(text) {
                return true;
            }
            if text.starts_with(&self.parts[index].text) {
                Self::merge_snapshot(&mut self.parts[index], text);
                return true;
            }
        }

        let index = self.push_part(None, None, true);
        self.parts[index].text = text.to_string();
        self.last_unkeyed_part = Some(index);
        true
    }

    fn finish_unkeyed_part(&mut self, value: &Value) -> bool {
        if let Some(text) = value
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            if !self.finish_unkeyed_text(text) {
                return false;
            }
        } else {
            self.close_open_part();
        }
        if let Some(annotations) = value.get("annotations").and_then(Value::as_array) {
            if let Some(index) = self.last_unkeyed_part {
                for annotation in annotations {
                    Self::append_annotation(&mut self.parts[index], annotation);
                }
            }
        }
        true
    }

    fn record_text(&mut self, data: &Value, text: &str) -> bool {
        let (output_key, item_key) = Self::keys(data);
        let unkeyed = output_key.is_none() && item_key.is_none();
        if unkeyed {
            return self.finish_unkeyed_text(text);
        }
        let Some(index) = self.resolve_keyed_part(output_key, item_key, true, Some(text)) else {
            return false;
        };
        Self::merge_snapshot(&mut self.parts[index], text);
        if self.open_part == Some(index) {
            self.close_open_part();
        }
        true
    }

    fn merge_part_value(part: &mut BufferedCitationPart, value: &Value) {
        if let Some(text) = value
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            Self::merge_snapshot(part, text);
        }
        if let Some(annotations) = value.get("annotations").and_then(Value::as_array) {
            for annotation in annotations {
                Self::append_annotation(part, annotation);
            }
        }
    }

    pub(super) fn record_part(
        &mut self,
        data: &Value,
        part: &Value,
        finalize_unkeyed: bool,
    ) -> bool {
        let (output_key, item_key) = Self::keys(data);
        let unkeyed = output_key.is_none() && item_key.is_none();
        if unkeyed {
            if finalize_unkeyed {
                return self.finish_unkeyed_part(part);
            } else {
                self.start_unkeyed_part(part);
            }
            return true;
        }

        let snapshot = part
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty());
        let adopt_open_part = finalize_unkeyed
            || self.open_part.is_some_and(|index| {
                self.parts
                    .get(index)
                    .is_some_and(|candidate| candidate.text.is_empty())
            });
        if !finalize_unkeyed && !adopt_open_part {
            self.close_open_part();
        }
        let Some(index) = self.resolve_keyed_part(output_key, item_key, adopt_open_part, snapshot)
        else {
            return false;
        };
        Self::merge_part_value(&mut self.parts[index], part);
        if finalize_unkeyed {
            if self.open_part == Some(index) {
                self.close_open_part();
            }
        } else {
            self.open_part = Some(index);
        }
        true
    }

    pub(super) fn record_delta(&mut self, data: &Value, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let (output_key, item_key) = Self::keys(data);
        let unkeyed = output_key.is_none() && item_key.is_none();
        if unkeyed {
            let index = self.open_part.unwrap_or_else(|| {
                let index = self.push_part(None, None, true);
                self.open_part = Some(index);
                index
            });
            self.parts[index].text.push_str(delta);
            self.parts[index].received_delta = true;
            return;
        }
        let Some(index) = self.resolve_keyed_part(output_key, item_key, true, None) else {
            return;
        };
        self.parts[index].text.push_str(delta);
        self.parts[index].received_delta = true;
        if self.open_part != Some(index) {
            self.close_open_part();
            self.open_part = Some(index);
        }
    }

    pub(super) fn record_annotation(&mut self, data: &Value, annotation: &Value) {
        let (output_key, item_key) = Self::keys(data);
        let unkeyed = output_key.is_none() && item_key.is_none();
        if unkeyed {
            let index = self
                .open_part
                .or(self.last_unkeyed_part)
                .unwrap_or_else(|| {
                    let index = self.push_part(None, None, true);
                    self.open_part = Some(index);
                    index
                });
            Self::append_annotation(&mut self.parts[index], annotation);
            return;
        }
        let Some(index) = self.resolve_keyed_part(output_key, item_key, true, None) else {
            return;
        };
        Self::append_annotation(&mut self.parts[index], annotation);
    }

    pub(super) fn record_done_event(&mut self, data: &Value) {
        let mut accept_annotations = true;
        if let Some(part) = data.get("part") {
            accept_annotations = self.record_part(data, part, true);
        }
        if let Some(text) = data
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            if accept_annotations {
                accept_annotations = self.record_text(data, text);
            }
        }
        if !accept_annotations {
            return;
        }
        if let Some(annotation) = data.get("annotation") {
            self.record_annotation(data, annotation);
        }
        if let Some(annotations) = data.get("annotations").and_then(Value::as_array) {
            for annotation in annotations {
                self.record_annotation(data, annotation);
            }
        }
        self.finish_event_part(data);
    }
}
