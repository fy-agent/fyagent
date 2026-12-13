//! Claude-shaped MCP documents. Vendor adapters retain path and import policy.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value};

use crate::config::{atomic_write, backup_user_file_to_sibling, read_user_file};
use crate::error::AppError;

fn read_root(path: &Path) -> Result<Value, AppError> {
    match read_user_file(path)? {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|error| AppError::json(path, error)),
        None => Ok(serde_json::json!({})),
    }
}

pub(super) fn read_servers(path: &Path) -> Result<HashMap<String, Value>, AppError> {
    let root = read_root(path)?;
    Ok(root
        .get("mcpServers")
        .and_then(Value::as_object)
        .map(|servers| {
            servers
                .iter()
                .map(|(id, spec)| (id.clone(), spec.clone()))
                .collect()
        })
        .unwrap_or_default())
}

pub(super) fn write_servers(
    path: &Path,
    backup: &Path,
    root_error: &str,
    servers: &HashMap<String, Value>,
) -> Result<(), AppError> {
    let mut root = read_root(path)?;
    let object = root
        .as_object_mut()
        .ok_or_else(|| AppError::Config(root_error.into()))?;
    let mut projected = Map::new();
    for (id, spec) in servers {
        let spec = spec
            .as_object()
            .cloned()
            .ok_or_else(|| AppError::McpValidation(format!("MCP 服务器 '{id}' 不是对象")))?;
        projected.insert(id.clone(), Value::Object(spec));
    }
    object.insert("mcpServers".into(), Value::Object(projected));
    // Preserve existing JSON ordering; the generic sorted writer has different semantics.
    let json =
        serde_json::to_string_pretty(&root).map_err(|source| AppError::JsonSerialize { source })?;
    // The import report classifies a rejected backup destination as an I/O failure.
    backup_user_file_to_sibling(path, backup)
        .map_err(|error| AppError::io(backup, std::io::Error::other(error.to_string())))?;
    atomic_write(path, json.as_bytes())
}

/// Clean only the newly projected definition. Existing siblings are external
/// client data and must round-trip without stripping their disablement/secrets.
pub(super) fn project_server_spec(spec: &Value) -> Result<Value, AppError> {
    super::validation::validate_server_spec(spec)?;
    let mut object = spec
        .as_object()
        .cloned()
        .ok_or_else(|| AppError::McpValidation("MCP 服务器连接定义必须为对象".into()))?;
    if object.get("enabled").is_some_and(Value::is_boolean) {
        object.remove("enabled");
    }
    for key in [
        "source",
        "id",
        "name",
        "description",
        "tags",
        "homepage",
        "docs",
    ] {
        object.remove(key);
    }
    Ok(Value::Object(object))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::read_json_file;
    use serde_json::json;
    use std::fs;

    #[test]
    fn projection_preserves_unknown_fields_and_backs_up_exact_original_bytes() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        let path = dir.join("mcp.json");
        let backup = dir.join("mcp.json.backup");
        let original = "{\"custom\": {\"enabled\": false}, \"mcpServers\": {}}\n";
        fs::write(&path, original).unwrap();
        let servers = HashMap::from([(
            "demo".into(),
            project_server_spec(&json!({
                "command":"echo", "args":["hello"], "custom":{"enabled":true},
                "env":{"TOKEN":"retain-executable-value"}, "enabled":true, "source":"local",
                "id":"id", "name":"name", "description":"desc", "tags":[], "homepage":"url", "docs":"url"
            })).unwrap(),
        )]);
        write_servers(&path, &backup, "invalid root", &servers).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), original.as_bytes());
        let written: Value = read_json_file(&path).unwrap();
        assert_eq!(written["custom"], json!({"enabled":false}));
        assert_eq!(
            written["mcpServers"]["demo"],
            json!({
                "command":"echo", "args":["hello"], "custom":{"enabled":true},
                "env":{"TOKEN":"retain-executable-value"}
            })
        );
    }

    #[test]
    fn invalid_input_never_overwrites_original_or_backup() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        let path = dir.join("mcp.json");
        let backup = dir.join("mcp.json.backup");
        for original in ["not json", "[]", "null"] {
            fs::write(&path, original).unwrap();
            fs::write(&backup, "old backup").unwrap();
            assert!(write_servers(&path, &backup, "invalid root", &HashMap::new()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
            assert_eq!(fs::read_to_string(&backup).unwrap(), "old backup");
        }
        fs::write(&path, "{}").unwrap();
        assert!(write_servers(
            &path,
            &backup,
            "invalid root",
            &HashMap::from([("bad".into(), json!(1))])
        )
        .is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
        assert_eq!(fs::read_to_string(&backup).unwrap(), "old backup");
    }

    #[test]
    fn backup_failure_aborts_write_and_missing_file_reads_as_empty() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        let path = dir.join("mcp.json");
        assert!(read_servers(&path).unwrap().is_empty());
        fs::write(&path, "{}").unwrap();
        let backup = dir.join("missing-parent/backup");
        assert!(write_servers(&path, &backup, "invalid root", &HashMap::new()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    #[test]
    #[cfg(target_os = "macos")]
    #[serial_test::serial]
    fn linked_parent_hidden_source_and_backup_are_rejected() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let dir = root.join("home");
        fs::create_dir(&dir).unwrap();
        let _home = crate::config::TestHomeGuard::set(&dir);
        let live = dir.join("mcp.json");
        let other = dir.join("external.json");
        let original = br#"{"mcpServers":{"handwritten":{"command":"local"}}}"#;
        fs::write(&live, original).unwrap();
        let external = br#"{"mcpServers":{"external":{"command":"untouched"}}}"#;
        fs::write(&other, external).unwrap();
        let linked_dir = dir.join("linked-dir");
        symlink(&dir, &linked_dir).unwrap();
        let trusted = read_servers(&linked_dir.join("mcp.json")).unwrap();
        assert_eq!(trusted["handwritten"]["command"], "local");

        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("mcp.json"), external).unwrap();
        fs::write(outside.join("mcp.json.backup"), b"prior backup").unwrap();
        let escape = dir.join("escape");
        symlink(&outside, &escape).unwrap();
        let escaped = escape.join("mcp.json");
        assert!(read_servers(&escaped).is_err());
        assert!(write_servers(
            &escaped,
            &escape.join("mcp.json.backup"),
            "invalid root",
            &HashMap::new(),
        )
        .is_err());
        assert_eq!(fs::read(outside.join("mcp.json")).unwrap(), external);
        assert_eq!(
            fs::read(outside.join("mcp.json.backup")).unwrap(),
            b"prior backup"
        );

        // Even an in-root alias cannot be used as a source or backup file.
        let hidden = dir.join(".mcp.json");
        symlink(&other, &hidden).unwrap();
        assert!(read_servers(&hidden).is_err());
        let backup = dir.join("mcp.json.backup");
        assert!(write_servers(&hidden, &backup, "invalid root", &HashMap::new()).is_err());
        assert_eq!(fs::read_link(&hidden).unwrap(), other);
        assert!(!backup.exists());
        symlink(&other, &backup).unwrap();
        assert!(write_servers(&live, &backup, "invalid root", &HashMap::new()).is_err());
        assert_eq!(fs::read_link(&backup).unwrap(), other);
        assert_eq!(fs::read(live).unwrap(), original);
        assert_eq!(fs::read(other).unwrap(), external);
    }
}
