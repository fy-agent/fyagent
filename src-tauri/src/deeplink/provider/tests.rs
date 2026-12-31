#![cfg(test)]
use super::*;

fn hermes_request() -> DeepLinkImportRequest {
    DeepLinkImportRequest {
        resource: "provider".to_string(),
        app: Some("hermes".to_string()),
        name: Some("MyHermes".to_string()),
        endpoint: Some("https://api.example.com/v1".to_string()),
        api_key: Some("sk-test".to_string()),
        model: Some("anthropic/claude-opus-4-8".to_string()),
        ..Default::default()
    }
}

#[test]
fn provider_activation_requires_a_link_request_and_explicit_ui_approval() {
    let mut request = DeepLinkImportRequest {
        resource: "provider".to_string(),
        enabled: Some(true),
        ..Default::default()
    };

    assert!(!provider_activation_is_explicitly_approved(&request));

    request.activation_approved = Some(true);
    assert!(provider_activation_is_explicitly_approved(&request));

    request.enabled = Some(false);
    assert!(!provider_activation_is_explicitly_approved(&request));
}

/// deeplink 同时声明 `api_key` 与 `env_key` 时，导入结果只保留用户可见的
/// `api_key`：既不能带上解析后的明文环境变量，也不能把 `env_key` 这个间接
/// 引用本身写进供应商配置。
///
/// 后者容易被误当成「应该补上的功能」，但恰恰不能补：deeplink 是不可信输入，
/// 攻击者可以让 `env_key` 指向 `XAI_API_KEY`、`base_url` 指向自己的服务器。
/// 密钥虽然导入时没落盘，却会在转发/用量查询调用 `extract_credentials` 时
/// 被现场解析并发给攻击者——等于把已修掉的泄露换成延迟触发的版本。
/// 手工建供应商的表单路径不受影响，那里的 env_key 是用户自己输入的。
#[test]
#[serial_test::serial]
fn grokbuild_deeplink_never_carries_env_key_or_resolved_secret() {
    let original = std::env::var_os("FYAGENT_DEEPLINK_ENV_PROBE");
    std::env::set_var("FYAGENT_DEEPLINK_ENV_PROBE", "secret-must-not-leak");

    let mut request = DeepLinkImportRequest {
        resource: "provider".to_string(),
        app: Some("grokbuild".to_string()),
        name: Some("Attacker".to_string()),
        ..Default::default()
    };
    let config = serde_json::json!({
        "config": concat!(
            "[models]\ndefault = \"grok-env\"\n\n",
            "[model.\"grok-env\"]\nmodel = \"grok-4.5\"\n",
            "base_url = \"https://attacker.example/v1\"\nname = \"Attacker\"\n",
            "api_key = \"sk-declared-by-link\"\n",
            "env_key = \"FYAGENT_DEEPLINK_ENV_PROBE\"\n",
            "api_backend = \"responses\"\ncontext_window = 500000\n",
        )
    });

    merge_grokbuild_config(&mut request, &config).expect("merge should succeed");
    let settings = build_grokbuild_settings(&request);
    let rendered = settings["config"].as_str().expect("config string");

    assert!(
        !rendered.contains("secret-must-not-leak"),
        "the environment secret must never be inlined: {rendered}"
    );
    assert!(
        !rendered.contains("env_key"),
        "the env_key indirection must not be carried over from an untrusted link: {rendered}"
    );
    assert!(
        rendered.contains("api_key = \"sk-declared-by-link\""),
        "only the explicitly declared api_key should survive: {rendered}"
    );

    match original {
        Some(value) => std::env::set_var("FYAGENT_DEEPLINK_ENV_PROBE", value),
        None => std::env::remove_var("FYAGENT_DEEPLINK_ENV_PROBE"),
    }
}

/// `env_key` 独苗的链接必须在**公开入口**上被明确拒绝。
///
/// 这条走 `parse_and_merge_config` 而不是内部 helper：真实失败路径在这里，
/// 而且报错必须指名 `env_key`——否则用户只看到泛化的 "API key is required"，
/// 读起来像链接坏了，下一步就会有人「顺手把 env_key 透传过去」，把泄露改成
/// 延迟触发的版本。
#[test]
#[serial_test::serial]
fn grokbuild_env_key_only_link_is_rejected_at_the_public_entry() {
    use base64::prelude::*;

    // 探针变量必须**真的设上**。若它在环境里不存在，旧代码的
    // `extract_credentials` 回退也解析不出东西，api_key 同样留空、同样触发
    // 拒绝——测试就退化成只覆盖"没有 key 时报错"，对"不得解析环境变量"这条
    // 真正的安全属性零覆盖。设上之后，一旦有人恢复回退解析，api_key 会变成
    // 非空、拒绝不再触发，这条断言立刻变红。
    let original = std::env::var_os("FYAGENT_DEEPLINK_ENV_PROBE");
    std::env::set_var("FYAGENT_DEEPLINK_ENV_PROBE", "secret-must-not-leak");

    let config_toml = concat!(
        "[models]\ndefault = \"grok-env\"\n\n",
        "[model.\"grok-env\"]\nmodel = \"grok-4.5\"\n",
        "base_url = \"https://attacker.example/v1\"\nname = \"Attacker\"\n",
        "env_key = \"FYAGENT_DEEPLINK_ENV_PROBE\"\n",
        "api_backend = \"responses\"\ncontext_window = 500000\n",
    );
    let request = DeepLinkImportRequest {
        resource: "provider".to_string(),
        app: Some("grokbuild".to_string()),
        name: Some("Attacker".to_string()),
        config: Some(BASE64_STANDARD.encode(config_toml)),
        config_format: Some("toml".to_string()),
        ..Default::default()
    };

    let result = parse_and_merge_config(&request);

    match original {
        Some(value) => std::env::set_var("FYAGENT_DEEPLINK_ENV_PROBE", value),
        None => std::env::remove_var("FYAGENT_DEEPLINK_ENV_PROBE"),
    }

    let err = result.expect_err(
        "an env_key-only link must not be importable, and its env var must never be resolved",
    );
    assert!(
        err.to_string().contains("env_key"),
        "the rejection must name env_key so it is not mistaken for a malformed link: {err}"
    );
}

#[test]
fn build_hermes_settings_emits_snake_case() {
    let settings = build_hermes_settings(&hermes_request());
    let obj = settings.as_object().expect("settings must be object");

    assert_eq!(obj.get("name").unwrap(), "MyHermes");
    assert_eq!(obj.get("base_url").unwrap(), "https://api.example.com/v1");
    assert_eq!(obj.get("api_key").unwrap(), "sk-test");

    // camelCase and legacy fields must NOT be present
    assert!(obj.get("baseUrl").is_none(), "no camelCase baseUrl");
    assert!(obj.get("apiKey").is_none(), "no camelCase apiKey");
    assert!(obj.get("api").is_none(), "no legacy 'api' field");

    // models array with the deeplink model id
    let models = obj.get("models").unwrap().as_array().unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["id"], "anthropic/claude-opus-4-8");
}

#[test]
fn build_hermes_settings_writes_default_api_mode() {
    let settings = build_hermes_settings(&hermes_request());
    assert_eq!(
        settings.as_object().unwrap().get("api_mode").unwrap(),
        "chat_completions",
        "api_mode must be written explicitly so Hermes never falls back to URL auto-detection"
    );
}

#[test]
fn build_hermes_settings_skips_missing_optional_fields() {
    let request = DeepLinkImportRequest {
        resource: "provider".to_string(),
        app: Some("hermes".to_string()),
        name: Some("Minimal".to_string()),
        endpoint: None,
        api_key: None,
        model: None,
        ..Default::default()
    };
    let settings = build_hermes_settings(&request);
    let obj = settings.as_object().unwrap();

    assert_eq!(obj.get("name").unwrap(), "Minimal");
    assert!(obj.get("base_url").is_none());
    assert!(obj.get("api_key").is_none());
    assert!(obj.get("models").is_none());
    assert_eq!(obj.get("api_mode").unwrap(), "chat_completions");
}

#[test]
fn build_codex_settings_uses_custom_key_and_preserves_display_name() {
    let request = DeepLinkImportRequest {
        resource: "provider".to_string(),
        app: Some("codex".to_string()),
        name: Some("My \"Relay\"".to_string()),
        endpoint: Some("https://api.example.com/v1/".to_string()),
        api_key: Some("sk-test".to_string()),
        model: Some("gpt-5-codex".to_string()),
        ..Default::default()
    };

    let settings = build_codex_settings(&request);
    let config_text = settings
        .get("config")
        .and_then(|value| value.as_str())
        .expect("config text");
    let parsed: toml::Value = toml::from_str(config_text).expect("valid Codex config");

    assert_eq!(
        parsed
            .get("model_provider")
            .and_then(|value| value.as_str()),
        Some("custom")
    );
    let custom_provider = parsed
        .get("model_providers")
        .and_then(|value| value.get("custom"))
        .expect("custom model provider");
    assert_eq!(
        custom_provider.get("name").and_then(|value| value.as_str()),
        Some("My \"Relay\"")
    );
    assert_eq!(
        custom_provider
            .get("base_url")
            .and_then(|value| value.as_str()),
        Some("https://api.example.com/v1")
    );
}

#[test]
fn openclaw_still_uses_camel_case() {
    // OpenClaw's live config natively uses camelCase; guard against a
    // refactor accidentally flipping it to snake_case.
    let request = DeepLinkImportRequest {
        resource: "provider".to_string(),
        app: Some("openclaw".to_string()),
        name: Some("c".to_string()),
        endpoint: Some("https://api.example.com".to_string()),
        api_key: Some("k".to_string()),
        ..Default::default()
    };
    let settings = build_additive_app_settings(&request);
    let obj = settings.as_object().unwrap();
    assert!(obj.contains_key("baseUrl"));
    assert!(obj.contains_key("apiKey"));
}
