use super::*;

pub(super) fn read_content<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Content, D::Error> {
    let content = Content::deserialize(d)?;
    content
        .validate()
        .map_err(|_| serde::de::Error::custom("invalid personal revision"))?;
    Ok(content)
}

fn text(s: &str) -> Result<()> {
    if s.contains('\u{feff}')
        || s.trim().is_empty()
        || s.chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return Err(Invalid);
    }
    if s.len() > MAX_BYTES {
        return Err(TooLong);
    }
    if sensitive(s) {
        return Err(Unsafe);
    }
    Ok(())
}

impl Content {
    pub(super) fn references(&self) -> (&[Uuid], &[Uuid]) {
        match self {
            Self::Method {
                context_refs,
                capability_lock_refs,
                ..
            } => (context_refs, capability_lock_refs),
            Self::Instruction { .. } => (&[], &[]),
        }
    }

    fn inputs(&self) -> &[String] {
        match self {
            Self::Method { inputs, .. } | Self::Instruction { inputs, .. } => inputs,
        }
    }

    pub(super) fn validate(&self) -> Result<()> {
        let inputs = self.inputs();
        if inputs.len() > 64 {
            return Err(TooLong);
        }
        for key in inputs {
            if key.is_empty()
                || key.chars().count() > 64
                || !key
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
            {
                return Err(Invalid);
            }
        }
        let title = match self {
            Self::Method {
                title,
                steps,
                checklist,
                context_refs,
                capability_lock_refs,
                ..
            } => {
                for list in [steps, checklist] {
                    if list.is_empty() || list.len() > 64 {
                        return Err(Invalid);
                    }
                    for field in list {
                        text(field)?;
                    }
                }
                for refs in [context_refs, capability_lock_refs] {
                    if refs.len() > 64
                        || refs.iter().any(Uuid::is_nil)
                        || refs.iter().collect::<BTreeSet<_>>().len() != refs.len()
                    {
                        return Err(Invalid);
                    }
                }
                title
            }
            Self::Instruction {
                title,
                template,
                shortcut_tag,
                ..
            } => {
                text(template)?;
                if let Some(tag) = shortcut_tag {
                    if tag.chars().count() > 64 || tag.chars().any(char::is_control) {
                        return Err(Invalid);
                    }
                    text(tag)?;
                }
                title
            }
        };
        text(title)?;
        if title.chars().count() > 80 || title.chars().any(char::is_control) {
            return Err(Invalid);
        }
        let placeholders = inputs.iter().map(|v| (v.clone(), v.clone())).collect();
        self.render(&placeholders).map(|_| ())
    }

    fn body(&self) -> String {
        match self {
            Self::Instruction { template, .. } => template.clone(),
            Self::Method {
                title,
                steps,
                checklist,
                ..
            } => {
                let mut body = title.clone();
                for (i, step) in steps.iter().enumerate() {
                    body.push_str(&format!("\n{}. {step}", i + 1));
                }
                body.push_str("\n\n完成检查");
                for c in checklist {
                    body.push_str("\n- ");
                    body.push_str(c);
                }
                body
            }
        }
    }

    /// Only replace placeholders in the original template. Values are inert text.
    pub(super) fn render(&self, values: &BTreeMap<String, String>) -> Result<String> {
        let inputs = self.inputs();
        if inputs.len() != values.len() || inputs.iter().any(|key| !values.contains_key(key)) {
            return Err(Invalid);
        }
        for value in values.values() {
            text(value)?;
        }
        let body = self.body();
        text(&body)?;
        let mut rest = body.as_str();
        let mut seen = BTreeSet::new();
        let mut output = String::new();
        while let Some((literal, tail)) = rest.split_once("{{") {
            if literal.contains("}}") {
                return Err(Invalid);
            }
            let (key, next) = tail.split_once("}}").ok_or(Invalid)?;
            let value = values.get(key).ok_or(Invalid)?;
            if output.len() + literal.len() + value.len() > MAX_BYTES {
                return Err(TooLong);
            }
            output.push_str(literal);
            output.push_str(value);
            seen.insert(key);
            rest = next;
        }
        if rest.contains("}}") || seen.len() != inputs.len() {
            return Err(Invalid);
        }
        output.push_str(rest);
        text(&output)?;
        Ok(output)
    }
}
