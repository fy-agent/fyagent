use super::*;

enum EmittedUnkeyedTerminalMatch {
    NoMatch,
    FullyEmitted(Vec<Value>),
    MissingSuffix {
        suffix: String,
        emitted_annotations: Vec<Value>,
    },
}

impl BufferedCitationTextState {
    fn was_emitted(
        &self,
        output_key: Option<(u64, u64)>,
        item_key: Option<&(String, u64)>,
    ) -> bool {
        output_key.is_some_and(|key| self.emitted_output_parts.contains(&key))
            || item_key.is_some_and(|key| self.emitted_item_parts.contains(key))
    }

    pub(super) fn mark_emitted(
        &mut self,
        output_key: Option<(u64, u64)>,
        item_key: Option<(String, u64)>,
    ) {
        if self.key_pair_conflicts(output_key, item_key.as_ref()) {
            return;
        }
        if let Some(key) = output_key {
            self.emitted_output_parts.insert(key);
        }
        if let Some(key) = item_key.as_ref() {
            self.emitted_item_parts.insert(key.clone());
        }
        if let Some(index) = self.existing_keyed_part_index(output_key, item_key.as_ref()) {
            self.bind_keys(index, output_key, item_key);
            self.mark_part_emitted(index);
        }
    }

    pub(super) fn collect_annotations(
        &self,
        output_key: Option<(u64, u64)>,
        item_key: Option<&(String, u64)>,
        part: Option<&Value>,
    ) -> Vec<Value> {
        let matching_parts = self
            .parts
            .iter()
            .filter(|buffered| {
                !buffered.discarded
                    && (output_key.is_some_and(|key| buffered.output_keys.contains(&key))
                        || item_key.is_some_and(|key| buffered.item_keys.contains(key)))
            })
            .collect::<Vec<_>>();
        let emitted_annotations = matching_parts
            .iter()
            .flat_map(|buffered| &buffered.annotations)
            .filter(|annotation| annotation.emitted)
            .map(|annotation| &annotation.value)
            .collect::<Vec<_>>();
        let mut annotations = Vec::new();
        let mut append = |candidate: &Value| {
            if !annotations.contains(candidate) {
                annotations.push(candidate.clone());
            }
        };
        if let Some(part_annotations) = part
            .and_then(|part| part.get("annotations"))
            .and_then(Value::as_array)
        {
            for annotation in part_annotations {
                if !emitted_annotations.contains(&annotation) {
                    append(annotation);
                }
            }
        }
        for buffered in matching_parts {
            for annotation in buffered
                .annotations
                .iter()
                .filter(|annotation| !annotation.emitted)
            {
                append(&annotation.value);
            }
        }
        annotations
    }

    fn consume_part_annotations(
        part: &mut BufferedCitationPart,
        consumed_chars: usize,
        consume_all: bool,
    ) -> Vec<Value> {
        let mut consumed = Vec::new();
        let mut remaining = Vec::new();
        for mut annotation in std::mem::take(&mut part.annotations) {
            if consume_all || annotation.observed_text_end <= consumed_chars {
                if !consumed.contains(&annotation.value) {
                    consumed.push(annotation.value);
                }
            } else {
                annotation.observed_text_end -= consumed_chars;
                remaining.push(annotation);
            }
        }
        part.annotations = remaining;
        consumed
    }

    fn consume_emitted_unkeyed_annotations(
        &mut self,
        consumed_chars: usize,
        consume_all: bool,
    ) -> Vec<Value> {
        let mut consumed = Vec::new();
        let mut remaining = Vec::new();
        for mut annotation in std::mem::take(&mut self.emitted_unkeyed_annotations) {
            if consume_all || annotation.observed_text_end <= consumed_chars {
                if !consumed.contains(&annotation.value) {
                    consumed.push(annotation.value);
                }
            } else {
                annotation.observed_text_end -= consumed_chars;
                remaining.push(annotation);
            }
        }
        self.emitted_unkeyed_annotations = remaining;
        consumed
    }

    fn reconcile_unkeyed_terminal_text(
        &mut self,
        terminal_text: &str,
        has_terminal_key: bool,
    ) -> Vec<Value> {
        if !has_terminal_key {
            return Vec::new();
        }

        let Some(index) = self.parts.iter().position(|part| {
            !part.discarded
                && Self::has_pending_output(part)
                && part.originated_unkeyed
                && part.output_keys.is_empty()
                && part.item_keys.is_empty()
                && !part.text.is_empty()
        }) else {
            return Vec::new();
        };
        let unkeyed_text = self.parts[index].text.clone();
        if let Some(remaining) = unkeyed_text.strip_prefix(terminal_text) {
            let consumed_chars = terminal_text.chars().count();
            let consume_all = remaining.is_empty();
            let annotations =
                Self::consume_part_annotations(&mut self.parts[index], consumed_chars, consume_all);
            self.parts[index].text = remaining.to_string();
            if consume_all {
                self.mark_part_emitted(index);
            }
            return annotations;
        }
        if terminal_text.starts_with(&unkeyed_text) {
            let annotations = Self::consume_part_annotations(
                &mut self.parts[index],
                unkeyed_text.chars().count(),
                true,
            );
            self.parts[index].text.clear();
            self.mark_part_emitted(index);
            return annotations;
        }

        log::warn!(
            "[Claude/Responses] Terminal text did not match the next unkeyed buffered part; preferring the terminal snapshot"
        );
        self.mark_part_emitted(index);
        Vec::new()
    }

    fn reconcile_emitted_unkeyed_terminal_text(
        &mut self,
        terminal_text: &str,
    ) -> EmittedUnkeyedTerminalMatch {
        if self.emitted_unkeyed_history.is_empty() {
            return EmittedUnkeyedTerminalMatch::NoMatch;
        }

        let emitted = self.emitted_unkeyed_history.clone();
        if let Some(remaining) = emitted.strip_prefix(terminal_text) {
            let consumed_chars = terminal_text.chars().count();
            let consume_all = remaining.is_empty();
            let emitted_annotations =
                self.consume_emitted_unkeyed_annotations(consumed_chars, consume_all);
            self.emitted_unkeyed_history = remaining.to_string();
            return EmittedUnkeyedTerminalMatch::FullyEmitted(emitted_annotations);
        }
        if let Some(suffix) = terminal_text.strip_prefix(&emitted) {
            let emitted_annotations =
                self.consume_emitted_unkeyed_annotations(emitted.chars().count(), true);
            self.emitted_unkeyed_history.clear();
            return if suffix.is_empty() {
                EmittedUnkeyedTerminalMatch::FullyEmitted(emitted_annotations)
            } else {
                EmittedUnkeyedTerminalMatch::MissingSuffix {
                    suffix: suffix.to_string(),
                    emitted_annotations,
                }
            };
        }

        EmittedUnkeyedTerminalMatch::NoMatch
    }

    pub(super) fn render_pending_parts(&mut self) -> Vec<String> {
        let mut rendered = Vec::new();
        for index in 0..self.parts.len() {
            if let Some(text) = self.render_part_pending(index) {
                rendered.push(text);
            }
        }
        rendered
    }

    fn render_part_pending(&mut self, index: usize) -> Option<String> {
        let part = self
            .parts
            .get(index)
            .filter(|part| !part.discarded && Self::has_pending_output(part))?;
        let emitted_bytes = part.emitted_bytes.min(part.text.len());
        let missing = part.text[emitted_bytes..].to_string();
        let annotations = Self::pending_annotation_values(part);
        let unkeyed = part.output_keys.is_empty() && part.item_keys.is_empty();
        let emitted_unkeyed_annotations = if unkeyed {
            let emitted_chars = part.text[..emitted_bytes].chars().count();
            let missing_chars = missing.chars().count();
            part.annotations
                .iter()
                .filter(|annotation| !annotation.emitted)
                .map(|annotation| {
                    (
                        annotation.value.clone(),
                        annotation
                            .observed_text_end
                            .saturating_sub(emitted_chars)
                            .min(missing_chars),
                    )
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if unkeyed {
            let history_chars = self.emitted_unkeyed_history.chars().count();
            self.emitted_unkeyed_history.push_str(&missing);
            for (value, relative_end) in emitted_unkeyed_annotations {
                let observed_text_end = history_chars + relative_end;
                if !self.emitted_unkeyed_annotations.iter().any(|annotation| {
                    annotation.value == value && annotation.observed_text_end == observed_text_end
                }) {
                    self.emitted_unkeyed_annotations
                        .push(BufferedCitationAnnotation {
                            value,
                            observed_text_end,
                            emitted: true,
                        });
                }
            }
        }
        self.mark_part_emitted(index);

        if emitted_bytes == 0 && !missing.is_empty() {
            return Some(text_with_url_citations(&missing, &annotations));
        }
        let sources = text_with_url_citations("", &annotations);
        match (missing.is_empty(), sources.is_empty()) {
            (false, false) => Some(format!("{missing}\n\n{sources}")),
            (false, true) => Some(missing),
            (true, false) => Some(sources),
            (true, true) => None,
        }
    }

    fn append_part_annotations(&mut self, index: usize, value: &Value) {
        if let Some(annotations) = value.get("annotations").and_then(Value::as_array) {
            for annotation in annotations {
                Self::append_annotation(&mut self.parts[index], annotation);
            }
        }
    }

    fn remember_rendered_terminal_part(
        &mut self,
        text: &str,
        annotations: &[Value],
        output_key: Option<(u64, u64)>,
        item_key: Option<(String, u64)>,
    ) {
        if output_key.is_none() && item_key.is_none() {
            return;
        }
        if self.key_pair_conflicts(output_key, item_key.as_ref()) {
            return;
        }
        let index = self
            .existing_keyed_part_index(output_key, item_key.as_ref())
            .unwrap_or_else(|| self.push_part(output_key, item_key.clone(), false));
        self.bind_keys(index, output_key, item_key);
        Self::merge_snapshot(&mut self.parts[index], text);
        for annotation in annotations {
            Self::append_annotation(&mut self.parts[index], annotation);
        }
        self.mark_part_emitted(index);
    }

    pub(super) fn render_message_part(
        &mut self,
        part: &Value,
        output_index: Option<u64>,
        item_id: Option<&str>,
        content_index: u64,
    ) -> Option<String> {
        let output_key = output_index.map(|index| (index, content_index));
        let item_key = item_id.map(|id| (id.to_string(), content_index));
        if self.key_pair_conflicts(output_key, item_key.as_ref()) {
            return None;
        }
        let keyed_index = self.existing_keyed_part_index(output_key, item_key.as_ref());
        let text = part
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())?;
        if let Some(index) = keyed_index.filter(|index| {
            Self::has_pending_output(&self.parts[*index])
                && Self::snapshot_matches(&self.parts[*index], text)
        }) {
            self.bind_keys(index, output_key, item_key.clone());
            Self::merge_snapshot(&mut self.parts[index], text);
            self.append_part_annotations(index, part);
            return self.render_part_pending(index);
        }
        match self.reconcile_emitted_unkeyed_terminal_text(text) {
            EmittedUnkeyedTerminalMatch::FullyEmitted(emitted_annotations) => {
                let annotations = part
                    .get("annotations")
                    .and_then(Value::as_array)
                    .map(|annotations| {
                        annotations
                            .iter()
                            .filter(|annotation| !emitted_annotations.contains(annotation))
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                if let Some(index) =
                    keyed_index.filter(|index| Self::has_pending_output(&self.parts[*index]))
                {
                    self.bind_keys(index, output_key, item_key.clone());
                    if let Some(terminal_annotations) =
                        part.get("annotations").and_then(Value::as_array)
                    {
                        for annotation in terminal_annotations {
                            Self::append_annotation(&mut self.parts[index], annotation);
                        }
                    }
                    return self.render_part_pending(index);
                }
                let terminal_annotations = part
                    .get("annotations")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                self.remember_rendered_terminal_part(
                    text,
                    terminal_annotations,
                    output_key,
                    item_key,
                );
                let sources = text_with_url_citations("", &annotations);
                return (!sources.is_empty()).then_some(sources);
            }
            EmittedUnkeyedTerminalMatch::MissingSuffix {
                suffix,
                emitted_annotations,
            } => {
                if let Some(index) = keyed_index {
                    self.bind_keys(index, output_key, item_key.clone());
                    Self::merge_snapshot(&mut self.parts[index], &suffix);
                    if let Some(annotations) = part.get("annotations").and_then(Value::as_array) {
                        for annotation in annotations
                            .iter()
                            .filter(|annotation| !emitted_annotations.contains(annotation))
                        {
                            Self::append_annotation(&mut self.parts[index], annotation);
                        }
                    }
                    return self.render_part_pending(index);
                }
                let mut annotations: Vec<Value> = part
                    .get("annotations")
                    .and_then(Value::as_array)
                    .map(|annotations| {
                        annotations
                            .iter()
                            .filter(|annotation| !emitted_annotations.contains(annotation))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                for annotation in self.reconcile_unkeyed_terminal_text(
                    &suffix,
                    output_key.is_some() || item_key.is_some(),
                ) {
                    if !annotations.contains(&annotation) {
                        annotations.push(annotation);
                    }
                }
                let mut remembered_annotations = part
                    .get("annotations")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for annotation in &annotations {
                    if !remembered_annotations.contains(annotation) {
                        remembered_annotations.push(annotation.clone());
                    }
                }
                self.remember_rendered_terminal_part(
                    text,
                    &remembered_annotations,
                    output_key,
                    item_key,
                );
                let sources = text_with_url_citations("", &annotations);
                return match (suffix.is_empty(), sources.is_empty()) {
                    (false, false) => Some(format!("{suffix}\n\n{sources}")),
                    (false, true) => Some(suffix),
                    (true, false) => Some(sources),
                    (true, true) => None,
                };
            }
            EmittedUnkeyedTerminalMatch::NoMatch => {}
        }
        if keyed_index.is_none() && self.was_emitted(output_key, item_key.as_ref()) {
            return None;
        }
        if let Some(index) = keyed_index {
            self.bind_keys(index, output_key, item_key.clone());
            Self::merge_snapshot(&mut self.parts[index], text);
            self.append_part_annotations(index, part);
            return self.render_part_pending(index);
        }
        let mut annotations = self.collect_annotations(output_key, item_key.as_ref(), Some(part));
        for annotation in
            self.reconcile_unkeyed_terminal_text(text, output_key.is_some() || item_key.is_some())
        {
            if !annotations.contains(&annotation) {
                annotations.push(annotation);
            }
        }
        let rendered = text_with_url_citations(text, &annotations);
        self.remember_rendered_terminal_part(text, &annotations, output_key, item_key);
        Some(rendered)
    }
}
