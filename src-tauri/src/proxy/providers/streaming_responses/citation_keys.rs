use super::*;

impl BufferedCitationTextState {
    pub(super) fn keys(data: &Value) -> BufferedCitationKeys {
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
        (output_key, item_key)
    }

    pub(super) fn append_annotation(part: &mut BufferedCitationPart, annotation: &Value) {
        let observed_text_end = part.text.chars().count();
        if !part.annotations.iter().any(|buffered| {
            buffered.value == *annotation && buffered.observed_text_end == observed_text_end
        }) {
            part.annotations.push(BufferedCitationAnnotation {
                value: annotation.clone(),
                observed_text_end,
                emitted: false,
            });
        }
    }

    pub(super) fn pending_annotation_values(part: &BufferedCitationPart) -> Vec<Value> {
        let mut values = Vec::new();
        for annotation in part
            .annotations
            .iter()
            .filter(|annotation| !annotation.emitted)
        {
            if !values.contains(&annotation.value) {
                values.push(annotation.value.clone());
            }
        }
        values
    }

    pub(super) fn has_pending_output(part: &BufferedCitationPart) -> bool {
        part.emitted_bytes < part.text.len()
            || part
                .annotations
                .iter()
                .any(|annotation| !annotation.emitted)
    }

    pub(super) fn push_part(
        &mut self,
        output_key: Option<(u64, u64)>,
        item_key: Option<(String, u64)>,
        originated_unkeyed: bool,
    ) -> usize {
        let mut part = BufferedCitationPart {
            originated_unkeyed,
            ..BufferedCitationPart::default()
        };
        if let Some(key) = output_key {
            part.output_keys.push(key);
        }
        if let Some(key) = item_key {
            part.item_keys.push(key);
        }
        self.parts.push(part);
        self.parts.len() - 1
    }

    fn output_part_index(&self, key: (u64, u64)) -> Option<usize> {
        self.parts
            .iter()
            .rposition(|part| !part.discarded && part.output_keys.contains(&key))
    }

    fn item_part_index(&self, key: &(String, u64)) -> Option<usize> {
        self.parts
            .iter()
            .rposition(|part| !part.discarded && part.item_keys.contains(key))
    }

    pub(super) fn key_pair_conflicts(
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

    pub(super) fn mark_part_emitted(&mut self, index: usize) {
        if self.parts.get(index).is_none_or(|part| part.discarded) {
            return;
        }
        let output_keys = self.parts[index].output_keys.clone();
        let item_keys = self.parts[index].item_keys.clone();
        self.parts[index].emitted_bytes = self.parts[index].text.len();
        for annotation in &mut self.parts[index].annotations {
            annotation.emitted = true;
        }
        self.emitted_output_parts.extend(output_keys);
        self.emitted_item_parts.extend(item_keys);
        if self.open_part == Some(index) {
            self.open_part = None;
            if self.parts[index].originated_unkeyed {
                self.last_unkeyed_part = Some(index);
            }
        }
    }

    pub(super) fn bind_keys(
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
            if part.emitted_bytes > 0
                || part.annotations.iter().any(|annotation| annotation.emitted)
            {
                self.emitted_output_parts.insert(key);
            }
        }
        if let Some(key) = item_key {
            if !part.item_keys.contains(&key) {
                part.item_keys.push(key.clone());
            }
            if part.emitted_bytes > 0
                || part.annotations.iter().any(|annotation| annotation.emitted)
            {
                self.emitted_item_parts.insert(key);
            }
        }
    }

    fn merge_part_indices(&mut self, first: usize, second: usize) -> usize {
        if first == second {
            return first;
        }
        let (keep, discard) = if first < second {
            (first, second)
        } else {
            (second, first)
        };
        let discarded = self.parts[discard].clone();
        let kept_text = self.parts[keep].text.clone();
        let discarded_text = discarded.text.clone();
        let kept_emitted =
            kept_text[..self.parts[keep].emitted_bytes.min(kept_text.len())].to_string();
        let discarded_emitted =
            discarded_text[..discarded.emitted_bytes.min(discarded_text.len())].to_string();
        let additive_histories = self.parts[keep].received_delta && discarded.received_delta;
        let concatenated = !kept_text.is_empty()
            && !discarded_text.is_empty()
            && (additive_histories
                || (!discarded_text.contains(kept_text.as_str())
                    && !kept_text.contains(discarded_text.as_str())));
        let merged_text = if additive_histories {
            format!("{kept_text}{discarded_text}")
        } else if kept_text.is_empty() || discarded_text.contains(kept_text.as_str()) {
            discarded_text.clone()
        } else if discarded_text.is_empty() || kept_text.contains(discarded_text.as_str()) {
            kept_text.clone()
        } else {
            format!("{kept_text}{discarded_text}")
        };
        let mut emitted_bytes = [kept_emitted.as_str(), discarded_emitted.as_str()]
            .into_iter()
            .filter(|prefix| merged_text.starts_with(prefix))
            .map(str::len)
            .max()
            .unwrap_or_default();
        if concatenated && self.parts[keep].emitted_bytes == kept_text.len() {
            let concatenated_emitted = format!("{kept_text}{discarded_emitted}");
            if merged_text.starts_with(&concatenated_emitted) {
                emitted_bytes = emitted_bytes.max(concatenated_emitted.len());
            }
        }
        let merged_text_end = merged_text.chars().count();

        {
            let kept = &mut self.parts[keep];
            kept.text = merged_text;
            kept.emitted_bytes = emitted_bytes;
            for annotation in discarded.annotations {
                if let Some(existing) = kept
                    .annotations
                    .iter_mut()
                    .find(|candidate| candidate.value == annotation.value)
                {
                    existing.emitted |= annotation.emitted;
                } else {
                    kept.annotations.push(BufferedCitationAnnotation {
                        value: annotation.value,
                        observed_text_end: merged_text_end,
                        emitted: annotation.emitted,
                    });
                }
            }
            for key in discarded.output_keys {
                if !kept.output_keys.contains(&key) {
                    kept.output_keys.push(key);
                }
            }
            for key in discarded.item_keys {
                if !kept.item_keys.contains(&key) {
                    kept.item_keys.push(key);
                }
            }
            kept.originated_unkeyed |= discarded.originated_unkeyed;
            kept.received_delta |= discarded.received_delta;
        }
        self.parts[discard].discarded = true;
        self.parts[discard].emitted_bytes = self.parts[discard].text.len();
        if self.open_part == Some(discard) {
            self.open_part = Some(keep);
        }
        if self.last_unkeyed_part == Some(discard) {
            self.last_unkeyed_part = Some(keep);
        }
        if self.parts[keep].emitted_bytes > 0 {
            self.emitted_output_parts
                .extend(self.parts[keep].output_keys.iter().copied());
            self.emitted_item_parts
                .extend(self.parts[keep].item_keys.iter().cloned());
        }
        keep
    }

    pub(super) fn existing_keyed_part_index(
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

    pub(super) fn snapshot_matches(part: &BufferedCitationPart, text: &str) -> bool {
        part.text.is_empty() || part.text.starts_with(text) || text.starts_with(&part.text)
    }

    fn keys_allow_open_part_adoption(
        part: &BufferedCitationPart,
        output_key: Option<(u64, u64)>,
        item_key: Option<&(String, u64)>,
    ) -> bool {
        let has_keys = !part.output_keys.is_empty() || !part.item_keys.is_empty();
        if !has_keys {
            return part.originated_unkeyed;
        }
        let shares_key = output_key.is_some_and(|key| part.output_keys.contains(&key))
            || item_key.is_some_and(|key| part.item_keys.contains(key));
        let output_conflicts = output_key
            .is_some_and(|key| !part.output_keys.is_empty() && !part.output_keys.contains(&key));
        let item_conflicts =
            item_key.is_some_and(|key| !part.item_keys.is_empty() && !part.item_keys.contains(key));
        shares_key && !output_conflicts && !item_conflicts
    }

    pub(super) fn resolve_keyed_part(
        &mut self,
        output_key: Option<(u64, u64)>,
        item_key: Option<(String, u64)>,
        adopt_open_part: bool,
        snapshot: Option<&str>,
    ) -> Option<usize> {
        if self.key_pair_conflicts(output_key, item_key.as_ref()) {
            return None;
        }
        let existing = self.existing_keyed_part_index(output_key, item_key.as_ref());
        let index = existing
            .or_else(|| {
                adopt_open_part
                    .then_some(self.open_part)
                    .flatten()
                    .filter(|index| {
                        self.parts.get(*index).is_some_and(|part| {
                            !part.discarded
                                && Self::keys_allow_open_part_adoption(
                                    part,
                                    output_key,
                                    item_key.as_ref(),
                                )
                        })
                    })
            })
            .or_else(|| {
                snapshot.and_then(|text| {
                    self.last_unkeyed_part.filter(|index| {
                        self.parts.get(*index).is_some_and(|part| {
                            !part.discarded
                                && Self::has_pending_output(part)
                                && part.originated_unkeyed
                                && Self::keys_allow_open_part_adoption(
                                    part,
                                    output_key,
                                    item_key.as_ref(),
                                )
                                && Self::snapshot_matches(part, text)
                        })
                    })
                })
            })
            .unwrap_or_else(|| self.push_part(output_key, item_key.clone(), false));
        self.bind_keys(index, output_key, item_key);
        Some(index)
    }
}
