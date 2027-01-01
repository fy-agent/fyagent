//! Preserve separate application choices. A shared ID may be collapsed only
//! when its definition and any overlapping metadata agree.
use super::*;
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

// Value keeps the last copy of a key. Replay only assignment maps from the
// original input, leaving snippets and executable server settings opaque.
#[derive(Clone, Copy)]
enum Section {
    Config,
    Mcp,
    Client,
    LegacyServers,
    UnifiedServers,
    LegacyEntry,
    UnifiedEntry,
    Apps,
    Leaf,
}

struct AssignmentKeys<'a>(Section, &'a Value);

impl<'de> DeserializeSeed<'de> for AssignmentKeys<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, input: D) -> Result<(), D::Error> {
        input.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for AssignmentKeys<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a map with unique tool assignments")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
        use Section::*;
        let mut seen = std::collections::HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            let next = match (self.0, key.as_str()) {
                (Config, "mcp") => Mcp,
                (Mcp, "servers") => UnifiedServers,
                (Mcp, _) => Client,
                (Client, "servers") => LegacyServers,
                (Client, "environments") | (LegacyEntry, "enabled") => Leaf,
                (LegacyServers, _) => LegacyEntry,
                (UnifiedServers, _) => UnifiedEntry,
                (UnifiedEntry, "apps") => Apps,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                    continue;
                }
            };
            let child = &self.1[&key];
            if !seen.insert(key) {
                return Err(serde::de::Error::custom("duplicate tool assignment"));
            }
            match next {
                Apps => {
                    map.next_value::<McpApps>()?;
                }
                UnifiedEntry if !child.is_object() => {
                    return Err(serde::de::Error::custom("expected a named tool definition"));
                }
                _ if !matches!(next, Leaf) && child.is_object() => {
                    map.next_value_seed(AssignmentKeys(next, child))?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}

/// Check per-client records before Serde drops unknown McpRoot fields.
/// Keep unrelated metadata and empty compatibility sections admissible.
pub(super) fn check_targets(content: &str, config: &Value) -> Result<(), AppError> {
    let Some(mcp) = config.get("mcp") else {
        return Ok(());
    };
    // Serde can also decode structs from positional arrays. Only the keyed
    // format preserves the client names needed for a safe migration.
    let root = mcp.as_object().ok_or_else(|| {
        AppError::Config("旧配置中的工具列表格式不完整，请在原版本里核对。".into())
    })?;
    for (key, entry) in root {
        // The unified map can itself contain servers named "environments" or "servers".
        if key == "servers" {
            continue;
        }
        let nonempty = |field: &str| match entry.get(field) {
            Some(Value::Object(records)) => !records.is_empty(),
            Some(Value::Array(records)) => !records.is_empty(),
            _ => false,
        };
        let known = serde_json::from_value::<AppType>(key.as_str().into()).is_ok();
        if nonempty("environments")
            || (nonempty("servers") && !known)
            || (entry.is_array() && known)
        {
            return Err(AppError::Config(
                "旧配置包含暂不支持的工具分配，请先在原版本里核对。".into(),
            ));
        }
    }
    AssignmentKeys(Section::Config, config)
        .deserialize(&mut serde_json::Deserializer::from_str(content))
        .map_err(|_| {
            AppError::Config("旧配置中的工具分配有重复或无法识别的设置，请在原版本里核对。".into())
        })
}

fn conflict() -> AppError {
    AppError::Config(
        "同名工具的配置或启用状态不一致。请在旧版中核对并为不同工具改名后重试。".into(),
    )
}

fn combine(target: &mut Option<String>, value: Option<String>) -> Result<(), AppError> {
    if let Some(value) = value {
        if target.as_ref().is_some_and(|old| *old != value) {
            return Err(conflict());
        }
        *target = Some(value);
    }
    Ok(())
}

pub(super) fn collect(
    root: &McpRoot,
    unified: &mut HashMap<String, McpServer>,
    app: AppType,
    config: &McpConfig,
) -> Result<(), AppError> {
    let invalid = || AppError::Config("旧配置的工具内容不完整，请在原版本中核对后重试。".into());
    for (id, entry) in &config.servers {
        let server = entry
            .get("server")
            .filter(|v| v.is_object())
            .ok_or_else(invalid)?;
        let enabled = match entry.get("enabled") {
            Some(v) => v.as_bool().ok_or_else(invalid)?,
            None => true,
        };
        let field = |key| -> Result<Option<String>, AppError> {
            match entry.get(key) {
                Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
                Some(serde_json::Value::Null) | None => Ok(None),
                _ => Err(invalid()),
            }
        };
        let item = unified.entry(id.clone()).or_insert_with(|| McpServer {
            id: id.clone(),
            name: id.clone(),
            server: server.clone(),
            apps: McpApps::default(),
            description: None,
            homepage: None,
            docs: None,
            tags: vec![],
        });
        if item.server != *server
            || root.servers.as_ref().is_some_and(|all| {
                all.contains_key(id) && item.apps.is_enabled_for(&app) != enabled
            })
        {
            return Err(conflict());
        }
        if let Some(label) = field("name")?.filter(|s| s != id) {
            if item.name != *id && item.name != label {
                return Err(conflict());
            }
            item.name = label;
        }
        combine(&mut item.description, field("description")?)?;
        combine(&mut item.docs, field("docs")?)?;
        combine(&mut item.homepage, field("homepage")?)?;
        if let Some(tags) = entry.get("tags").filter(|v| !v.is_null()) {
            for tag in tags.as_array().ok_or_else(invalid)? {
                let text = tag.as_str().ok_or_else(invalid)?;
                if !item.tags.iter().any(|known| known == text) {
                    item.tags.push(text.to_owned());
                }
            }
        }
        item.apps.set_enabled_for(&app, enabled);
    }
    Ok(())
}
