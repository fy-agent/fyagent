pub(crate) mod preferences;
pub(crate) mod recorded;
use std::collections::BTreeMap;

use indexmap::{map::Entry, IndexMap};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AppError;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatchToggleOperation {
    pub id: String,
    pub target: String,
    pub enabled: bool,
    /// Optional MCP library identity observed by the caller before confirmation.
    #[serde(default)]
    pub expected_identity: Option<Value>,
}

#[derive(Default, Serialize)]
pub(crate) struct Observation {
    pub(crate) changes: Vec<bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) preferences: BTreeMap<String, Option<String>>,
    pub(crate) drift: Vec<bool>,
    identities: Vec<Option<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) skill_sources: BTreeMap<String, (std::path::PathBuf, String)>,
    pub(crate) files: BTreeMap<std::path::PathBuf, Option<String>>,
}

impl Observation {
    pub(crate) fn observe(&mut self, changed: bool, drift: bool, binding: Option<String>) {
        self.changes.push(changed);
        self.drift.push(drift);
        self.identities.push(binding);
    }
}

pub(crate) fn check_limit(count: usize) -> Result<(), AppError> {
    if count > 512 {
        return Err(AppError::InvalidInput("单次最多分配 512 项".into()));
    }
    Ok(())
}

pub(crate) fn normalize(
    operations: Option<Vec<BatchToggleOperation>>,
    ids: Option<Vec<String>>,
    target: Option<String>,
    enabled: Option<bool>,
    expected_identities: Option<BTreeMap<String, Value>>,
    parse_target: impl Fn(&str) -> Result<&'static str, AppError>,
) -> Result<Vec<BatchToggleOperation>, AppError> {
    let operations = match operations {
        Some(operations) if !operations.is_empty() => {
            check_limit(operations.len())?;
            operations
        }
        Some(operations) if ids.is_none() && target.is_none() && enabled.is_none() => operations,
        _ => {
            let (Some(ids), Some(target), Some(enabled)) = (ids, target, enabled) else {
                return Err(AppError::InvalidInput(
                    "批量分配缺少条目、目标或启停状态".into(),
                ));
            };
            check_limit(ids.len())?;
            let target = parse_target(&target)?;
            ids.into_iter()
                .map(|id| BatchToggleOperation {
                    id,
                    target: target.to_owned(),
                    enabled,
                    expected_identity: None,
                })
                .collect()
        }
    };

    let mut cells = IndexMap::new();
    for mut op in operations {
        if op.id.trim().is_empty() || op.id.len() > 1024 {
            return Err(AppError::InvalidInput("批量分配条目标识无效".into()));
        }
        let target = parse_target(&op.target)?;
        op.target = target.to_owned();
        if let Some(mapped) = expected_identities.as_ref().and_then(|map| map.get(&op.id)) {
            match &op.expected_identity {
                None => op.expected_identity = Some(mapped.clone()),
                Some(existing) if existing != mapped => {
                    return Err(AppError::InvalidInput(
                        "同一条目和目标存在冲突的批量操作".into(),
                    ));
                }
                Some(_) => {}
            }
        }
        match cells.entry((op.id.clone(), target)) {
            Entry::Vacant(cell) => {
                cell.insert(op);
            }
            Entry::Occupied(cell) => {
                let previous = cell.get();
                if op.enabled != previous.enabled
                    || op.expected_identity != previous.expected_identity
                {
                    return Err(AppError::InvalidInput(
                        "同一条目和目标存在冲突的批量操作".into(),
                    ));
                }
            }
        }
    }
    Ok(cells.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::McpTargetId;
    use serde_json::json;

    fn target_name(target: &str) -> Result<&'static str, AppError> {
        target.parse::<McpTargetId>().map(McpTargetId::as_str)
    }

    #[test]
    fn bulk_assignment_accepts_legacy_arguments_and_per_id_identities() {
        let identity = json!({"name":"first"});
        let operations = normalize(
            None,
            Some(vec!["a".into(), "b".into(), "a".into()]),
            Some("Codex".into()),
            Some(false),
            Some(BTreeMap::from([("a".into(), identity.clone())])),
            target_name,
        )
        .unwrap();
        assert_eq!(operations.len(), 2);
        assert_eq!(operations[0].expected_identity.as_ref(), Some(&identity));
        assert_eq!(operations[1].expected_identity, None);
        assert!(operations
            .iter()
            .all(|op| op.target == "codex" && !op.enabled));
        assert!(normalize(None, None, None, None, None, target_name).is_err());
    }

    #[test]
    fn bulk_assignment_checks_matrix_duplicates_and_limit_before_writing() {
        let operation: BatchToggleOperation = serde_json::from_value(json!({
            "id":"a", "target":"Codex", "enabled":true, "expectedIdentity":{"name":"a"}
        }))
        .unwrap();
        let mut duplicate = operation.clone();
        duplicate.target = "codex".into();
        let parse = |operations| normalize(Some(operations), None, None, None, None, target_name);
        let normalized = parse(vec![operation.clone(), duplicate.clone()]).unwrap();
        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0].expected_identity, Some(json!({"name":"a"})));
        duplicate.enabled = false;
        assert!(parse(vec![operation.clone(), duplicate]).is_err());
        assert!(parse(vec![operation.clone(); 512]).is_ok());
        assert!(parse(vec![operation; 513]).is_err());
    }

    #[test]
    fn bulk_assignment_rejects_blank_overlong_ids_and_conflicting_identity_sources() {
        for bad_id in ["", "   ", &"a".repeat(1025)] {
            assert!(normalize(
                None,
                Some(vec![bad_id.into()]),
                Some("codex".into()),
                Some(true),
                None,
                target_name,
            )
            .is_err());
        }
        let op = BatchToggleOperation {
            id: "a".into(),
            target: "codex".into(),
            enabled: true,
            expected_identity: Some(json!({"name": "v1"})),
        };
        assert!(normalize(
            Some(vec![op.clone()]),
            None,
            None,
            None,
            Some(BTreeMap::from([("a".into(), json!({"name": "v1"}))])),
            target_name,
        )
        .is_ok());
        assert!(normalize(
            Some(vec![op]),
            None,
            None,
            None,
            Some(BTreeMap::from([("a".into(), json!({"name": "v2"}))])),
            target_name,
        )
        .is_err());
    }
}
