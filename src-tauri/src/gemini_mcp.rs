use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::Path;

use crate::config::{atomic_write, read_user_file};
use crate::error::AppError;
use crate::gemini_config::get_gemini_settings_path;

fn read_settings(path: &Path) -> Result<Value, AppError> {
    let Some(bytes) = read_user_file(path)? else {
        return Ok(json!({}));
    };
    let root: Value = serde_json::from_slice(&bytes).map_err(|e| AppError::json(path, e))?;
    if !root.is_object()
        || root
            .get("mcpServers")
            .is_some_and(|servers| !servers.is_object())
    {
        return Err(AppError::Config(
            "请检查 Gemini 配置文件和 MCP 服务列表的格式。".into(),
        ));
    }
    Ok(root)
}

fn write_settings(path: &Path, root: &Value) -> Result<(), AppError> {
    let bytes =
        serde_json::to_vec_pretty(root).map_err(|source| AppError::JsonSerialize { source })?;
    atomic_write(path, &bytes)
}

/// Gemini 区分 HTTP 的 httpUrl 与 SSE 的 url。冲突的原始字段不能互相覆盖。
pub(crate) fn decode_server(mut spec: Value) -> Result<Value, AppError> {
    if let Some(obj) = spec.as_object_mut() {
        let conflict = || AppError::McpValidation("Gemini MCP 的连接地址或类型冲突。".into());
        let transport = match (
            obj.contains_key("command"),
            obj.contains_key("url"),
            obj.contains_key("httpUrl"),
        ) {
            (true, false, false) => "stdio",
            (false, true, false) => "sse",
            (false, false, true) => {
                if let Some(value) = obj.remove("httpUrl") {
                    obj.insert("url".into(), value);
                }
                "http"
            }
            (false, false, false) => return Ok(spec),
            _ => return Err(conflict()),
        };
        if obj.get("type").is_some_and(|kind| kind != transport) {
            return Err(conflict());
        }
        obj.insert("type".into(), transport.into());
    }
    Ok(spec)
}

pub fn read_mcp_servers_map() -> Result<HashMap<String, Value>, AppError> {
    let mut root = read_settings(&get_gemini_settings_path())?;
    let mut result = HashMap::new();
    if let Some(servers) = root.get_mut("mcpServers").and_then(Value::as_object_mut) {
        for (id, spec) in servers {
            result.insert(id.clone(), decode_server(spec.take())?);
        }
    }
    Ok(result)
}

fn timeout_ms(
    seconds: Option<Value>,
    millis: Option<Value>,
    default: u64,
) -> Result<u64, AppError> {
    let invalid = || AppError::McpValidation("Gemini MCP 的超时时间无效。".into());
    let (value, factor) = match (seconds, millis) {
        (Some(value), _) => (value, 1000),
        (None, Some(value)) => (value, 1),
        (None, None) => return Ok(default),
    };
    if let Some(n) = value.as_u64() {
        return n.checked_mul(factor).ok_or_else(invalid);
    }
    let ms = value.as_f64().ok_or_else(invalid)? * factor as f64;
    if !(0.0..u64::MAX as f64).contains(&ms) {
        return Err(invalid());
    }
    Ok(ms as u64)
}

/// 只对待写入的一项转换传输字段、界面元数据和毫秒超时。
pub(crate) fn encode_server(spec: &Value) -> Result<Value, AppError> {
    crate::mcp::validate_server_spec(spec)?;
    let mut obj = spec
        .as_object()
        .cloned()
        .ok_or_else(|| AppError::McpValidation("Gemini MCP 服务必须是对象。".into()))?;
    if obj.contains_key("httpUrl") || (obj.contains_key("command") && obj.contains_key("url")) {
        return Err(AppError::McpValidation(
            "Gemini MCP 的连接地址或类型冲突。".into(),
        ));
    }
    if obj.get("type").and_then(Value::as_str) == Some("http") {
        if let Some(url) = obj.remove("url") {
            obj.insert("httpUrl".into(), url);
        }
    }
    for key in [
        "type",
        "enabled",
        "source",
        "id",
        "name",
        "description",
        "tags",
        "homepage",
        "docs",
    ] {
        obj.remove(key);
    }

    // A native timeout is already in milliseconds. Only synthesize a timeout
    // for servers that do not carry one, using the existing launch/tool defaults.
    let startup = timeout_ms(
        obj.remove("startup_timeout_sec"),
        obj.remove("startup_timeout_ms"),
        10_000,
    )?;
    let tool = timeout_ms(
        obj.remove("tool_timeout_sec"),
        obj.remove("tool_timeout_ms"),
        60_000,
    )?;
    match obj.get("timeout") {
        Some(native) if !native.is_u64() => {
            return Err(AppError::McpValidation(
                "Gemini MCP 的超时时间无效。".into(),
            ))
        }
        Some(_) => {}
        None => {
            obj.insert("timeout".into(), startup.max(tool).into());
        }
    }
    Ok(Value::Object(obj))
}

/// 单项启停只读一次原始文档。不能反向导入再投影同级条目，否则会
/// 改掉它们的 timeout、禁用状态、来源和第三方配置。
pub(crate) fn update_server(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let path = get_gemini_settings_path();
    let mut root = read_settings(&path)?;
    if let Some(spec) = spec {
        let projected = encode_server(spec)?;
        if root.get("mcpServers").and_then(|map| map.get(id)) == Some(&projected) {
            return Ok(());
        }
        root["mcpServers"][id] = projected;
    } else if root
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .and_then(|servers| servers.shift_remove(id))
        .is_none()
    {
        return Ok(());
    }
    write_settings(&path, &root)
}

/// 旧的全量同步入口保留整体替换语义，与单项写入共用同一编码器。
pub fn set_mcp_servers_map(servers: &HashMap<String, Value>) -> Result<(), AppError> {
    let path = get_gemini_settings_path();
    let mut root = read_settings(&path)?;
    let mut out = Map::new();
    for (id, spec) in servers {
        out.insert(
            id.clone(),
            encode_server(spec.get("server").unwrap_or(spec))?,
        );
    }
    root["mcpServers"] = Value::Object(out);
    write_settings(&path, &root)
}
