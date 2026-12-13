//! Read the same provider and model list that a native OMP edit would retain.
//! Never resolve apiKey, expand commands or hand the caller any field values.
use super::{
    lock_omp_file, read_models_snapshot, resolve_omp_paths, utf8, yaml_patch, OmpFileStatus,
};
use crate::error::AppError;
use serde_yaml::{Mapping, Value};

fn ambiguous() -> AppError {
    AppError::Config("omp_headers_ambiguous".into())
}

fn explicit(map: &Mapping) -> Result<&Mapping, AppError> {
    // A YAML merge can introduce headers that a direct lookup would miss.
    if map.contains_key("<<") || map.keys().any(|k| k.as_str().is_none()) {
        return Err(ambiguous());
    }
    Ok(map)
}

/// False means the selected provider does not exist. Only a new destination
/// may legitimately lack a provider. Never substitute another ID or profile.
pub(crate) fn observe_header_names(
    id: &str,
    mut visit: impl FnMut(&str),
) -> Result<bool, AppError> {
    let _guard = lock_omp_file()?;
    let paths = resolve_omp_paths()?;
    let snapshot = read_models_snapshot(&paths.models_path, &paths.legacy_json_path)?;
    match snapshot.status {
        OmpFileStatus::NotFound => return Ok(false),
        OmpFileStatus::Ok => {}
        _ => return Err(ambiguous()),
    }
    let text = utf8(&snapshot.bytes, "omp models")?;
    let root = yaml_patch::parse_single_root_mapping(text, "omp models")?;
    let Some(providers) = explicit(&root)?.get("providers") else {
        return Ok(false);
    };
    let providers = explicit(providers.as_mapping().ok_or_else(ambiguous)?)?;
    let Some(entry) = providers.get(id) else {
        return Ok(false);
    };
    let mut inspect = |item: &Value| -> Result<(), AppError> {
        let item = explicit(item.as_mapping().ok_or_else(ambiguous)?)?;
        if let Some(headers) = item.get("headers") {
            for key in headers.as_mapping().ok_or_else(ambiguous)?.keys() {
                visit(key.as_str().ok_or_else(ambiguous)?);
            }
        }
        Ok(())
    };
    inspect(entry)?;
    if let Some(models) = entry.get("models") {
        for model in models.as_sequence().ok_or_else(ambiguous)? {
            inspect(model)?;
        }
    }
    Ok(true)
}
