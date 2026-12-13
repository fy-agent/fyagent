//! Offline inverse of one WorkBuddy subscription publication. The caller
//! authenticates the images and owns the revision check and durable write.
use super::document::{WorkBuddyDocument, MAX_CONFIG_BYTES};
use crate::error::AppError;
use serde_json::Value;

fn conflict() -> AppError {
    AppError::Conflict("workbuddy_subscription_drift".into())
}

// serde_json::Value accepts repeated object keys with last-wins semantics.
// That would silently erase even an unrelated user field on reserialization.
struct UniqueValue;

impl<'de> serde::de::DeserializeSeed<'de> for UniqueValue {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, input: D) -> Result<Value, D::Error> {
        input.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for UniqueValue {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON document with unique object keys")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut input: A) -> Result<Value, A::Error> {
        let mut object = serde_json::Map::new();
        while let Some(key) = input.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(serde::de::Error::custom("duplicate configuration key"));
            }
            object.insert(key, input.next_value_seed(UniqueValue)?);
        }
        Ok(Value::Object(object))
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut input: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = input.next_element_seed(UniqueValue)? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

fn parse(bytes: &[u8]) -> Result<Value, AppError> {
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(conflict());
    }
    use serde::de::DeserializeSeed;
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let root = UniqueValue
        .deserialize(&mut decoder)
        .map_err(|_| conflict())?;
    decoder.end().map_err(|_| conflict())?;
    // The normal parser materializes absent "models" in memory. Keep the
    // unmodified root too, so a previously absent collection can be removed.
    WorkBuddyDocument::parse(root.clone()).map_err(|_| conflict())?;
    Ok(root)
}

fn rows(root: &Value) -> &[Value] {
    root.as_array()
        .or_else(|| root.get("models")?.as_array())
        .map_or(&[], Vec::as_slice)
}

fn id(row: &Value) -> Option<&str> {
    row.get("id")?.as_str().map(str::trim)
}

struct Projection<'a> {
    model: &'a str,
    old: Vec<&'a Value>,
    written: Vec<&'a Value>,
    added_availability: bool,
    added_collection: bool,
}

impl<'a> Projection<'a> {
    fn compare(before: &'a Value, projected: &'a Value) -> Result<Self, AppError> {
        if before.is_array() != projected.is_array() {
            return Err(conflict());
        }
        let original = rows(before);
        let published = rows(projected);
        // The writer patches every existing occurrence of a single ID, or
        // appends one new model. No matching by the current array position.
        let added_availability = before.get("availableModels") != projected.get("availableModels");
        let model = published
            .iter()
            .enumerate()
            .find(|(index, row)| original.get(*index) != Some(*row))
            .and_then(|(_, row)| id(row))
            .or_else(|| {
                projected
                    .get("availableModels")?
                    .as_array()?
                    .last()?
                    .as_str()
            })
            .ok_or_else(conflict)?;
        let matches = |row: &&Value| id(row) == Some(model);
        let old: Vec<_> = original.iter().filter(matches).collect();
        let written: Vec<_> = published.iter().filter(matches).collect();
        if written.len() != old.len().max(1) {
            return Err(conflict());
        }
        if added_availability {
            let list = before
                .get("availableModels")
                .and_then(Value::as_array)
                .ok_or_else(conflict)?;
            if list.is_empty()
                || list
                    .iter()
                    .any(|entry| !entry.is_string() || entry == model)
            {
                return Err(conflict());
            }
        }
        let projection = Self {
            model,
            old,
            written,
            added_availability,
            added_collection: before.is_object() && before.get("models").is_none(),
        };
        // A changed application template or unrelated publication must not
        // authorize modifying other fields in the user's current document.
        if projection.remove(projected.clone())? != *before {
            return Err(conflict());
        }
        Ok(projection)
    }

    fn remove(&self, mut root: Value) -> Result<Value, AppError> {
        let models = if root.is_array() {
            root.as_array_mut()
        } else {
            root.get_mut("models").and_then(Value::as_array_mut)
        }
        .ok_or_else(conflict)?;
        let indices: Vec<_> = models
            .iter()
            .enumerate()
            .filter_map(|(index, row)| (id(row) == Some(self.model)).then_some(index))
            .collect();
        if indices.len() != self.written.len() {
            return Err(conflict());
        }
        if self.old.is_empty() {
            if models[indices[0]] != *self.written[0] {
                return Err(conflict());
            }
            models.remove(indices[0]);
        } else {
            for ((source, expected), index) in self.old.iter().zip(&self.written).zip(indices) {
                let live = &mut models[index];
                if live["id"] != expected["id"] || (self.old.len() > 1 && live != *expected) {
                    return Err(conflict());
                }
                let row = live.as_object_mut().ok_or_else(conflict)?;
                for field in ["url", "apiKey"] {
                    // A previous key must never be restored to a different URL.
                    // Check the pair even if publication left one member unchanged.
                    if row.get(field) != expected.get(field) {
                        return Err(conflict());
                    }
                    if source.get(field) == expected.get(field) {
                        continue;
                    }
                    if let Some(previous) = source.get(field) {
                        row.insert(field.into(), previous.clone());
                    } else {
                        row.shift_remove(field);
                    }
                }
            }
        }
        if self.added_collection && models.is_empty() {
            root.as_object_mut()
                .ok_or_else(conflict)?
                .shift_remove("models");
        }
        if self.added_availability {
            let list = root
                .get_mut("availableModels")
                .and_then(Value::as_array_mut)
                .ok_or_else(conflict)?;
            if !list.iter().all(Value::is_string)
                || list.iter().filter(|item| **item == self.model).count() != 1
            {
                return Err(conflict());
            }
            list.retain(|item| item != self.model);
        }
        Ok(root)
    }
}

pub(crate) fn restore_projection(
    before: Option<&[u8]>,
    projected: &[u8],
    current: &[u8],
) -> Result<Option<Vec<u8>>, AppError> {
    let original = before
        .map(parse)
        .transpose()?
        .unwrap_or_else(|| serde_json::json!({}));
    let published = parse(projected)?;
    let live = parse(current)?;
    if published.is_array() != live.is_array() {
        return Err(conflict());
    }
    if original == published {
        return Ok(Some(current.to_vec()));
    }
    let delta = Projection::compare(&original, &published)?;
    if before.is_some() && live == original {
        return Ok(Some(current.to_vec()));
    }
    if live == published {
        return Ok(before.map(<[u8]>::to_vec));
    }
    let restored = delta.remove(live)?;
    WorkBuddyDocument::parse(restored.clone()).map_err(|_| conflict())?;
    let mut bytes = serde_json::to_vec_pretty(&restored).map_err(|_| conflict())?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(conflict());
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests;
