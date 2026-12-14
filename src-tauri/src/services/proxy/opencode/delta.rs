//! The subscription owns one previously absent provider entry and the root
//! model selector. No other provider, credential or document is stored here.
use super::*;
use crate::services::opencode_models::is_managed_proxy_provider_id as reserved;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delta {
    version: u8,
    original: Original,
    owner: Owner,
    // Used only to preserve exact formatting of an untouched document.
    postimage_sha256: String,
    use_original: bool,
    phase: Phase,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Original {
    path_sha256: String,
    file_sha256: Option<String>,
    had_provider: bool,
    model: Selector,
}

#[derive(Serialize, Deserialize)]
enum Selector {
    Missing,
    Null,
    Selected(String),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    id: String,
    fields_sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Phase {
    Publishing {
        before_sha256: Option<String>,
        previous: Option<Owner>,
    },
    Active,
    Restoring {
        expected_sha256: Option<String>,
    },
}

pub(super) fn validate_slots(config: &Value, owned: Option<&str>) -> Result<(), String> {
    if !config.is_object() {
        return Err(CONFLICT.into());
    }
    for key in ["provider", "providers"] {
        if let Some(providers) = config.get(key) {
            for (id, provider) in providers.as_object().ok_or(CONFLICT)? {
                if key == "provider" && Some(id.as_str()) == owned {
                    continue;
                }
                if reserved(id) || is_proxy_slot(id, provider) {
                    return Err(CONFLICT.into());
                }
            }
        }
    }
    if owned.is_none()
        && config
            .get("model")
            .and_then(Value::as_str)
            .is_some_and(reserved)
    {
        return Err(CONFLICT.into());
    }
    Ok(())
}

fn is_proxy_slot(id: &str, provider: &Value) -> bool {
    id.starts_with("fyagent-")
        && provider.pointer("/options/apiKey").and_then(Value::as_str)
            == Some(PROXY_TOKEN_PLACEHOLDER)
        && provider
            .pointer("/options/baseURL")
            .and_then(Value::as_str)
            .is_some_and(|url| url.ends_with("/opencode/v1") && is_local_proxy_url(url))
}

pub(super) fn taken_over(config: &Value) -> bool {
    config
        .get("provider")
        .and_then(Value::as_object)
        .is_some_and(|providers| {
            providers
                .iter()
                .any(|(id, provider)| is_proxy_slot(id, provider))
        })
}

fn owned_fields(config: &Value, id: &str) -> Result<Value, String> {
    validate_slots(config, Some(id))?;
    let entry = config
        .get("provider")
        .and_then(|providers| providers.get(id))
        .ok_or(CONFLICT)?;
    let selector = config
        .get("model")
        .and_then(Value::as_str)
        .ok_or(CONFLICT)?;
    let (selected_id, model) = selector.split_once('/').ok_or(CONFLICT)?;
    if !reserved(id)
        || selected_id != id
        || model.is_empty()
        || !is_proxy_slot(id, entry)
        || entry.get("npm").and_then(Value::as_str) != Some("@ai-sdk/openai")
        || !entry
            .get("models")
            .and_then(Value::as_object)
            .is_some_and(|models| models.len() == 1 && models.contains_key(model))
    {
        return Err(CONFLICT.into());
    }
    // A JSONC formatter may reorder object keys without changing a field.
    let mut fields = json!([selector, entry]);
    fields.sort_all_objects();
    Ok(fields)
}

impl Original {
    fn capture(path: &Path, config: &Value, before: Option<&[u8]>) -> Result<Self, String> {
        validate_slots(config, None)?;
        let model = match config.get("model") {
            None => Selector::Missing,
            Some(Value::Null) => Selector::Null,
            Some(Value::String(value)) => Selector::Selected(value.clone()),
            _ => return Err(CONFLICT.into()),
        };
        Ok(Self {
            path_sha256: hash(path.as_os_str().as_encoded_bytes()),
            file_sha256: before.map(hash),
            had_provider: config.get("provider").is_some(),
            model,
        })
    }

    fn fingerprint(&self, config: &Value, id: &str) -> Result<String, String> {
        let fields = owned_fields(config, id)?;
        let data = serde_json::to_vec(&(self, fields)).map_err(|_| RECOVERY)?;
        Ok(hash(&data))
    }

    fn remove(&self, mut config: Value, id: &str) -> Result<Value, String> {
        let root = config.as_object_mut().ok_or(CONFLICT)?;
        let providers = root
            .get_mut("provider")
            .and_then(Value::as_object_mut)
            .ok_or(CONFLICT)?;
        providers.remove(id).ok_or(CONFLICT)?;
        if providers.is_empty() && !self.had_provider {
            root.remove("provider");
        }
        match &self.model {
            Selector::Missing => {
                root.remove("model");
            }
            Selector::Null => {
                root.insert("model".into(), Value::Null);
            }
            Selector::Selected(model) => {
                root.insert("model".into(), json!(model));
            }
        }
        validate_slots(&config, None)?;
        Ok(config)
    }
}

impl Delta {
    pub(super) fn validate_path(&self, path: &Path) -> Result<(), String> {
        if self.version != 2
            || self.original.path_sha256 != hash(path.as_os_str().as_encoded_bytes())
        {
            return Err(RECOVERY.into());
        }
        Ok(())
    }

    fn verify(&self, owner: &Owner, config: &Value) -> Result<(), String> {
        if self.original.fingerprint(config, &owner.id)? != owner.fields_sha256 {
            return Err(CONFLICT.into());
        }
        Ok(())
    }

    pub(super) fn admit(&self, config: &Value) -> Result<(), String> {
        if !matches!(self.phase, Phase::Active) {
            return Err(RECOVERY.into());
        }
        self.verify(&self.owner, config)
    }

    pub(super) fn project(
        current: Option<Self>,
        path: &Path,
        before: Option<&[u8]>,
        config: &mut Value,
        provider: &Provider,
        proxy_url: &str,
    ) -> Result<Self, String> {
        let before_sha256 = before.map(hash);
        let (original, previous, use_original) = if let Some(old) = current {
            old.validate_path(path)?;
            old.admit(config)?;
            let exact = old.use_original && before_sha256.as_ref() == Some(&old.postimage_sha256);
            config["provider"]
                .as_object_mut()
                .ok_or(CONFLICT)?
                .remove(&old.owner.id);
            (old.original, Some(old.owner), exact)
        } else {
            (Original::capture(path, config, before)?, None, true)
        };
        let id = provider.id.clone();
        if !reserved(&id) || config["provider"].get(&id).is_some() {
            return Err(CONFLICT.into());
        }
        config["provider"][&id] = projected_provider(provider, proxy_url)?;
        config["model"] = json!(format!("{id}/{}", selected_model(provider)?));
        let fields_sha256 = original.fingerprint(config, &id)?;
        let projected = crate::opencode_config::project_opencode_config_bytes(config)
            .map_err(|_| UNAVAILABLE)?;
        Ok(Self {
            version: 2,
            original,
            owner: Owner { id, fields_sha256 },
            postimage_sha256: hash(&projected),
            use_original,
            phase: Phase::Publishing {
                before_sha256,
                previous,
            },
        })
    }

    pub(super) fn activate(&mut self, written: &[u8]) -> Result<(), String> {
        if self.postimage_sha256 != hash(written) {
            return Err(CONFLICT.into());
        }
        self.verify(&self.owner, &parse_config(Some(written))?)?;
        self.phase = Phase::Active;
        Ok(())
    }

    pub(super) fn restore(
        &mut self,
        path: &Path,
        current: Option<&[u8]>,
        config: Value,
    ) -> Result<Option<Vec<u8>>, String> {
        self.validate_path(path)?;
        let digest = current.map(hash);
        match &mut self.phase {
            Phase::Restoring { expected_sha256 } if *expected_sha256 == digest => {
                validate_slots(&config, None)?;
                return Ok(current.map(<[u8]>::to_vec));
            }
            Phase::Publishing {
                before_sha256,
                previous,
            } if *before_sha256 == digest => {
                // The process stopped before replacing the file. On rebind the
                // previous proof still identifies exactly what to remove.
                let Some(previous) = previous.take() else {
                    validate_slots(&config, None)?;
                    return Ok(current.map(<[u8]>::to_vec));
                };
                self.owner = previous;
                self.postimage_sha256 = digest.clone().ok_or(CONFLICT)?;
            }
            _ => {}
        }
        self.verify(&self.owner, &config)?;
        let desired = self.original.remove(config, &self.owner.id)?;
        let unchanged = self.use_original && digest.as_ref() == Some(&self.postimage_sha256);
        let restored = if unchanged && self.original.file_sha256.is_none() && desired == json!({}) {
            None
        } else if let Some(bytes) = unchanged
            .then(|| self.exact_original(path, &desired))
            .flatten()
        {
            Some(bytes)
        } else {
            // Start with the actual bytes we verified, retaining user changes
            // and comments. A rotating sidecar alone never authorizes a write.
            let mut document = parse_document(current.ok_or(CONFLICT)?)?;
            document.apply(&desired).map_err(|_| CONFLICT)?;
            Some(
                document
                    .validated_source()
                    .map_err(|_| CONFLICT)?
                    .into_bytes(),
            )
        };
        self.phase = Phase::Restoring {
            expected_sha256: restored.as_deref().map(hash),
        };
        Ok(restored)
    }

    fn exact_original(&self, path: &Path, desired: &Value) -> Option<Vec<u8>> {
        let expected = self.original.file_sha256.as_ref()?;
        let bytes =
            crate::config::read_user_file(&path.with_file_name("opencode.json.backup")).ok()??;
        (hash(&bytes) == *expected && parse_config(Some(&bytes)).ok().as_ref() == Some(desired))
            .then_some(bytes)
    }
}

// V1 has no portable field ownership proof. Only a byte-identical projection
// whose complete semantic difference is our own pair of fields can be undone.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Legacy {
    version: u8,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    original: Option<Vec<u8>>,
    #[serde(rename = "before", deserialize_with = "Deserialize::deserialize")]
    _before: Option<Vec<u8>>,
    projected: Value,
    postimage_sha256: String,
}

impl Legacy {
    pub(super) fn restore(
        self,
        path: &Path,
        current: Option<&[u8]>,
        config: Value,
    ) -> Result<Option<Vec<u8>>, String> {
        if self.version != 1 {
            return Err(RECOVERY.into());
        }
        let original = parse_config(self.original.as_deref())?;
        let prior = Original::capture(path, &original, self.original.as_deref())?;
        let (id, _) = self
            .projected
            .get("model")
            .and_then(Value::as_str)
            .and_then(|selected| selected.split_once('/'))
            .ok_or(RECOVERY)?;
        owned_fields(&self.projected, id)?;
        if prior.remove(self.projected.clone(), id)? != original
            || (current != self.original.as_deref()
                && (current.map(hash).as_ref() != Some(&self.postimage_sha256)
                    || config != self.projected))
        {
            return Err(RECOVERY.into());
        }
        Ok(self.original)
    }
}
