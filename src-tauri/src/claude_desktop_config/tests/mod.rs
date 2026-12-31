#![cfg(test)]
use super::*;

use crate::config::write_json_file;

use crate::database::Database;

use crate::provider::{ClaudeDesktopModelRoute, ProviderMeta};

use serde_json::json;

use std::fs;

use tempfile::TempDir;

fn test_paths(home: &Path) -> ClaudeDesktopPaths {
    let mut paths = paths_from_dirs(
        home.join("Library")
            .join("Application Support")
            .join("Claude"),
        home.join("Library")
            .join("Application Support")
            .join("Claude-3p"),
    );
    paths.device = DeviceStore::at(home.join(".fyagent"));
    paths
}

fn test_db() -> Database {
    Database::memory().expect("memory db")
}

fn set_proxy_port(db: &Database, port: u16) {
    let config = crate::proxy::types::ProxyConfig {
        listen_port: port,
        ..Default::default()
    };
    futures::executor::block_on(db.update_proxy_config(config)).expect("update proxy config");
}

fn direct_provider(id: &str) -> Provider {
    let mut provider = Provider::with_id(
        id.to_string(),
        "Direct".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://gateway.example.com",
                "ANTHROPIC_AUTH_TOKEN": "test-token",
                "ANTHROPIC_MODEL": "ignored-by-desktop"
            }
        }),
        Some("https://example.com".to_string()),
    );
    provider.meta = Some(ProviderMeta {
        api_format: Some("anthropic".to_string()),
        ..Default::default()
    });
    provider
}

fn official_provider() -> Provider {
    let mut provider = Provider::with_id(
        CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID.to_string(),
        "Claude Desktop Official".to_string(),
        json!({"env": {}}),
        Some("https://claude.ai/download".to_string()),
    );
    provider.category = Some("official".to_string());
    provider
}

fn proxy_provider(id: &str) -> Provider {
    let mut provider = direct_provider(id);
    provider.name = "Proxy".to_string();
    provider.meta = Some(ProviderMeta {
        claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
        api_format: Some("openai_chat".to_string()),
        claude_desktop_model_routes: std::collections::HashMap::from([(
            "claude-sonnet-4-6".to_string(),
            ClaudeDesktopModelRoute {
                model: "kimi-k2".to_string(),
                label_override: Some("Kimi K2".to_string()),
                supports_1m: Some(true),
            },
        )]),
        ..Default::default()
    });
    provider
}

fn mimo_anthropic_proxy_provider(id: &str) -> Provider {
    let mut provider = direct_provider(id);
    provider.name = "MiMo Proxy".to_string();
    provider.settings_config = json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.xiaomimimo.com/anthropic",
            "ANTHROPIC_AUTH_TOKEN": "test-token"
        }
    });
    provider.meta = Some(ProviderMeta {
        claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
        api_format: Some("anthropic".to_string()),
        claude_desktop_model_routes: std::collections::HashMap::from([(
            "claude-sonnet-4-6".to_string(),
            ClaudeDesktopModelRoute {
                model: "mimo-v2.5-pro".to_string(),
                label_override: Some("MiMo v2.5 Pro".to_string()),
                supports_1m: Some(true),
            },
        )]),
        ..Default::default()
    });
    provider
}

fn oauth_proxy_provider(id: &str, provider_type: &str, api_format: &str) -> Provider {
    let mut provider = Provider::with_id(
        id.to_string(),
        "OAuth Proxy".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://oauth-upstream.example.com"
            }
        }),
        Some("https://example.com".to_string()),
    );
    provider.meta = Some(ProviderMeta {
        claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
        api_format: Some(api_format.to_string()),
        provider_type: Some(provider_type.to_string()),
        claude_desktop_model_routes: std::collections::HashMap::from([(
            "claude-sonnet-4-6".to_string(),
            ClaudeDesktopModelRoute {
                model: "gpt-5.4".to_string(),
                label_override: Some("GPT-5.4".to_string()),
                supports_1m: Some(false),
            },
        )]),
        ..Default::default()
    });
    provider
}

fn direct_provider_with_models(id: &str) -> Provider {
    let mut provider = direct_provider(id);
    provider.meta = Some(ProviderMeta {
        claude_desktop_mode: Some(ClaudeDesktopMode::Direct),
        api_format: Some("anthropic".to_string()),
        claude_desktop_model_routes: std::collections::HashMap::from([(
            "claude-sonnet-4-6".to_string(),
            ClaudeDesktopModelRoute {
                model: "claude-sonnet-4-6".to_string(),
                label_override: None,
                supports_1m: Some(true),
            },
        )]),
        ..Default::default()
    });
    provider
}

mod claude;
mod claude_cases;
