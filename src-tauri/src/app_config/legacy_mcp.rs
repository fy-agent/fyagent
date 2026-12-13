//! Preserve separate application choices. A shared ID may be collapsed only
//! when its definition and any overlapping metadata agree.
use super::*;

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
