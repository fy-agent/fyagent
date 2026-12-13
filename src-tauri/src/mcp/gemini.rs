//! Gemini MCP 同步和导入模块

use serde_json::Value;
use std::collections::HashMap;

use crate::app_config::{McpApps, McpConfig, McpServer, MultiAppConfig};
use crate::error::AppError;

use super::validation::{extract_server_spec, validate_server_spec};

pub(super) fn should_sync_gemini_mcp() -> bool {
    // Gemini 未安装/未初始化时：~/.gemini 目录不存在。
    // 按用户偏好：目录缺失时跳过写入/删除，不创建任何文件或目录。
    crate::gemini_config::get_gemini_dir().exists()
}

/// 返回已启用的 MCP 服务器（过滤 enabled==true）
fn collect_enabled_servers(cfg: &McpConfig) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    for (id, entry) in cfg.servers.iter() {
        let enabled = entry
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !enabled {
            continue;
        }
        match extract_server_spec(entry) {
            Ok(spec) => {
                out.insert(id.clone(), spec);
            }
            Err(err) => {
                log::warn!("跳过无效的 MCP 条目 '{id}': {err}");
            }
        }
    }
    out
}

/// 将 config.json 中 Gemini 的 enabled==true 项写入 Gemini MCP 配置
pub fn sync_enabled_to_gemini(config: &MultiAppConfig) -> Result<(), AppError> {
    if !should_sync_gemini_mcp() {
        return Ok(());
    }
    let enabled = collect_enabled_servers(&config.mcp.gemini);
    crate::gemini_mcp::set_mcp_servers_map(&enabled)
}

/// 从 Gemini MCP 配置导入到统一结构（v3.7.0+）
/// 已存在的服务器将启用 Gemini 应用，不覆盖其他字段和应用状态
pub fn import_from_gemini(config: &mut MultiAppConfig) -> Result<usize, AppError> {
    let map = crate::gemini_mcp::read_mcp_servers_map()?;
    if map.is_empty() {
        return Ok(0);
    }

    // 确保新结构存在
    let servers = config.mcp.servers.get_or_insert_with(HashMap::new);

    let mut changed = 0;
    let mut errors = Vec::new();

    for (id, spec) in map.iter() {
        // 校验：单项失败不中止，收集错误继续处理
        if let Err(e) = validate_server_spec(spec) {
            log::warn!("跳过无效 MCP 服务器 '{id}': {e}");
            errors.push(format!("{id}: {e}"));
            continue;
        }

        if let Some(existing) = servers.get_mut(id) {
            // 已存在：仅启用 Gemini 应用
            if !existing.apps.gemini {
                existing.apps.gemini = true;
                changed += 1;
                log::info!("MCP 服务器 '{id}' 已启用 Gemini 应用");
            }
        } else {
            // 新建服务器：默认仅启用 Gemini
            servers.insert(
                id.clone(),
                McpServer {
                    id: id.clone(),
                    name: id.clone(),
                    server: spec.clone(),
                    apps: McpApps {
                        gemini: true,
                        ..McpApps::default()
                    },
                    description: None,
                    homepage: None,
                    docs: None,
                    tags: Vec::new(),
                },
            );
            changed += 1;
            log::info!("导入新 MCP 服务器 '{id}'");
        }
    }

    if !errors.is_empty() {
        log::warn!("导入完成，但有 {} 项失败: {:?}", errors.len(), errors);
    }

    Ok(changed)
}

/// 将单个 MCP 服务器同步到 Gemini live 配置
pub fn sync_single_server_to_gemini(id: &str, server_spec: &Value) -> Result<(), AppError> {
    if !should_sync_gemini_mcp() {
        return Ok(());
    }
    crate::gemini_mcp::update_server(id, Some(server_spec))
}

/// 从 Gemini live 配置中移除单个 MCP 服务器
pub fn remove_server_from_gemini(id: &str) -> Result<(), AppError> {
    if !should_sync_gemini_mcp() {
        return Ok(());
    }
    crate::gemini_mcp::update_server(id, None)
}

/// 用实际写入和导入的同一套转换核对，其他字段必须逐值一致。
pub(crate) fn gemini_import_matches(expected: &Value, live: &Value) -> bool {
    crate::gemini_mcp::encode_server(expected)
        .and_then(crate::gemini_mcp::decode_server)
        .is_ok_and(|decoded| decoded == *live)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::McpTargetId::Gemini;
    use crate::{database::Database, services::McpService, store::AppState};
    use serde_json::json;
    use std::{fs, path::Path, sync::Arc};

    fn with_fixture(seed: &Value, run: impl FnOnce(&Path)) {
        struct Settings(crate::settings::AppSettings);
        impl Drop for Settings {
            fn drop(&mut self) {
                crate::settings::replace_settings_in_memory_for_test(std::mem::take(&mut self.0));
            }
        }
        let home = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(home.path());
        let _settings = Settings(crate::settings::get_settings());
        crate::settings::replace_settings_in_memory_for_test(Default::default());
        let path = home.path().join(".gemini/settings.json");
        assert_eq!(crate::gemini_config::get_gemini_settings_path(), path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, serde_json::to_vec(seed).unwrap()).unwrap();
        run(&path);
    }

    fn read(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    #[serial_test::serial]
    fn gemini_toggle_projects_and_imports_only_the_selected_server() {
        let seed = json!({"model":{"name":"keep"},"mcpServers":{
            "B":{"command":"b","timeout":12345},
            "C":{"httpUrl":"https://example.test","enabled":false,"source":"external","extra":{"type":"keep"}}
        }});
        with_fixture(&seed, |path| {
            let state = AppState::new(Arc::new(Database::memory().unwrap()));
            let server: McpServer = serde_json::from_value(json!({
                "id":"A","name":"A","server":{"type":"stdio","command":"a"},"apps":{"gemini":false}
            }))
            .unwrap();
            state.db.save_mcp_server(&server).unwrap();
            McpService::toggle_target(&state, "A", Gemini, true).unwrap();
            let enabled = read(path);
            let mut imported = MultiAppConfig::default();
            import_from_gemini(&mut imported).unwrap();
            let live = &imported.mcp.servers.as_ref().unwrap()["A"];
            assert_eq!(
                live.server,
                json!({"type":"stdio","command":"a","timeout":60000})
            );
            assert!(gemini_import_matches(&server.server, &live.server));
            assert!(state.db.get_mcp_server("A").unwrap().unwrap().apps.gemini);
            McpService::toggle_target(&state, "A", Gemini, false).unwrap();
            assert!(!state.db.get_mcp_server("A").unwrap().unwrap().apps.gemini);
            assert_eq!(
                enabled["mcpServers"]["A"],
                json!({"command":"a","timeout":60000})
            );
            assert_eq!(enabled["mcpServers"]["B"], seed["mcpServers"]["B"]);
            assert_eq!(enabled["mcpServers"]["C"], seed["mcpServers"]["C"]);
            assert_eq!(read(path), seed);
        });
    }

    #[test]
    #[serial_test::serial]
    fn gemini_remove_preserves_other_servers_and_missing_removal_is_byte_noop() {
        let seed = json!({"mcpServers":{"A":{"command":"a"},"B":{"command":"b","timeout":12345,"tags":["keep"]}}});
        with_fixture(&seed, |path| {
            remove_server_from_gemini("A").unwrap();
            let mut expected = seed.clone();
            expected["mcpServers"].as_object_mut().unwrap().remove("A");
            assert_eq!(read(path), expected);
            let bytes = serde_json::to_vec(&expected).unwrap();
            fs::write(path, &bytes).unwrap();
            remove_server_from_gemini("missing").unwrap();
            assert_eq!(fs::read(path).unwrap(), bytes);
        });
    }

    #[test]
    #[serial_test::serial]
    fn gemini_projection_preserves_explicit_native_timeout() {
        let seed = json!({"mcpServers":{"A":{"httpUrl":"https://example.test","timeout":12345}}});
        with_fixture(&seed, |path| {
            let map = crate::gemini_mcp::read_mcp_servers_map().unwrap();
            sync_single_server_to_gemini("A", &map["A"]).unwrap();
            assert_eq!(read(path), seed);
        });
    }

    #[test]
    #[serial_test::serial]
    fn gemini_invalid_server_map_is_never_replaced() {
        with_fixture(&json!({"mcpServers":["unexpected"]}), |path| {
            let original = fs::read(path).unwrap();
            assert!(sync_single_server_to_gemini("A", &json!({"command":"a"})).is_err());
            assert!(remove_server_from_gemini("A").is_err());
            assert_eq!(fs::read(path).unwrap(), original);
        });
    }

    #[test]
    #[serial_test::serial]
    fn gemini_readback_allows_only_the_actual_transport_and_timeout_projection() {
        with_fixture(&json!({"theme":"keep"}), |path| {
            for (kind, key) in [("http", "httpUrl"), ("sse", "url")] {
                let expected = json!({
                    "type":kind,"url":"https://example.test","startup_timeout_sec":72.5,
                    "tool_timeout_ms":65000,"headers":{"X-Test":"one"},"extra":{"name":"keep"}
                });
                sync_single_server_to_gemini("A", &expected).unwrap();
                let root = read(path);
                assert_eq!(root["mcpServers"]["A"][key], "https://example.test");
                let map = crate::gemini_mcp::read_mcp_servers_map().unwrap();
                let live = &map["A"];
                assert_eq!(live["type"], kind);
                assert_eq!(live["timeout"], 72500);
                assert!(gemini_import_matches(&expected, live));
                for (field, value) in [
                    ("type", json!("stdio")),
                    ("url", json!("https://other.test")),
                    ("headers", json!({"X-Test":"other"})),
                    ("timeout", json!(60000)),
                    ("extra", json!({"name":"changed"})),
                    ("unexpected", json!(true)),
                ] {
                    let mut drifted = live.clone();
                    drifted[field] = value;
                    assert!(!gemini_import_matches(&expected, &drifted), "{field}");
                }
                let mut missing = live.clone();
                missing.as_object_mut().unwrap().remove("timeout");
                assert!(!gemini_import_matches(&expected, &missing));
            }
        });
    }

    #[test]
    fn gemini_ambiguous_transport_and_overflow_are_not_readback_evidence() {
        let url = "https://example.test";
        for spec in [
            json!({"url":url,"httpUrl":url}),
            json!({"url":url,"type":"http"}),
            json!({"httpUrl":url,"command":"a"}),
        ] {
            assert!(crate::gemini_mcp::decode_server(spec).is_err());
        }
        assert!(!gemini_import_matches(
            &json!({"command":"a","tool_timeout_sec":u64::MAX}),
            &json!({"command":"a","type":"stdio","timeout":60000})
        ));
    }
}
