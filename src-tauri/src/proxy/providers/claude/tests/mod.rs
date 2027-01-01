#![cfg(test)]
use super::*;

use crate::provider::ProviderMeta;

use serde_json::json;

fn create_provider(config: serde_json::Value) -> Provider {
    Provider {
        id: "test".to_string(),
        name: "Test Claude".to_string(),
        settings_config: config,
        website_url: None,
        category: Some("claude".to_string()),
        created_at: None,
        sort_index: None,
        notes: None,
        meta: None,
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    }
}

fn create_provider_with_meta(config: serde_json::Value, meta: ProviderMeta) -> Provider {
    Provider {
        id: "test".to_string(),
        name: "Test Claude".to_string(),
        settings_config: config,
        website_url: None,
        category: Some("claude".to_string()),
        created_at: None,
        sort_index: None,
        notes: None,
        meta: Some(meta),
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    }
}

// ==================== normalize_deepseek_thinking_disabled_strip_effort 测试 ====================

fn deepseek_official_provider() -> Provider {
    create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic",
            "ANTHROPIC_API_KEY": "test-key"
        }
    }))
}

mod deepseek;
mod extract;
mod transform;
